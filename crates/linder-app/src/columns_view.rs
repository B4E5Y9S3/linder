// SPDX-License-Identifier: GPL-3.0-or-later
//! [`ColumnsView`]: the Miller-column browser.
//!
//! Owns the core [`Navigation`] state and one [`Column`] per open directory. The widgets never
//! decide what to open: selections go into `Navigation`, and the returned [`NavChange`]s are
//! applied here. Each column runs one task that loads its directory and then keeps it up to date
//! from the backend's change events; dropping a column aborts its task.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use futures::StreamExt;
use futures::future::{AbortHandle, abortable};
use gtk4::prelude::*;
use gtk4::{gdk, glib};
use linder_core::backend::{Backend, WatchEvent};
use linder_core::dnd::{Deeper, deeper_columns};
use linder_core::listing::EntryFilter;
use linder_core::preview;
use linder_core::session::TabSnapshot;
use linder_core::transfer::Mode;
use linder_core::{
    Action as KeyAction, Bindings, CoreError, Entry, History, Listing, ListingChange,
    ListingConfig, Location, NavChange, Navigation, Place, Scheme, TypeAhead, validate_name,
};

use crate::column::Column;
use crate::dnd::{self, Dest};
use crate::errors::{message_for_listing, message_for_name};
use crate::i18n::tr;
use crate::leaving;
use crate::preview_pane::PreviewPane;

/// How long the place must stay put before it becomes a history entry, so that holding Down
/// over a list of folders does not fill the history with every folder passed.
const HISTORY_SETTLE: Duration = Duration::from_millis(500);

/// Something the user asked for that the view itself does not carry out.
pub enum Action {
    Open(Vec<Entry>),
    QuickLook,
    Rename {
        item: Location,
        name: String,
    },
    Trash(Vec<Entry>),
    Delete(Vec<Entry>),
    NewFolder(Location),
    /// Files were dragged here.
    Drop {
        files: Vec<Location>,
        dest: Dest,
        mode: Mode,
    },
    Copy(Vec<Entry>),
    Cut(Vec<Entry>),
    /// Paste the clipboard into this folder.
    Paste(Location),
    /// Copy next to the originals.
    Duplicate(Vec<Entry>),
    /// Show a context menu at `(x, y)` in `widget`: for these entries (the selection, or the
    /// one that was clicked), or for empty space in `dir` when there are none.
    Menu {
        entries: Vec<Entry>,
        dir: Location,
        widget: gtk4::Widget,
        x: f64,
        y: f64,
    },
}

type ActionHandler = Rc<dyn Fn(Action)>;

/// Told when the ordering or filter of the columns changes.
type ConfigListener = Rc<dyn Fn(ListingConfig)>;

/// True for items directly in the trash, the only ones that can be put back or deleted.
pub fn is_trashed_item(location: &Location) -> bool {
    location.parent() == Some(Location::trash())
}

struct Slot {
    column: Column,
    listing: Listing,
    task: AbortHandle,
    /// A folder to select as soon as it is listed (used when rebuilding a remembered place).
    pending_select: Rc<RefCell<Option<Location>>>,
    /// Set when Right-arrow entered a column that was still empty: select its first item as
    /// soon as one arrives.
    select_first: Rc<Cell<bool>>,
    /// When the column was opened, until its first rows were shown (for the debug log).
    opened: Rc<Cell<Option<std::time::Instant>>>,
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct Inner {
    backend: Rc<dyn Backend>,
    nav: RefCell<Navigation>,
    slots: RefCell<Vec<Slot>>,
    container: gtk4::Box,
    /// Which scroll and which closing animation is the current one.
    glide: Rc<Cell<u64>>,
    closing: Rc<Cell<u64>>,
    scrolled: gtk4::ScrolledWindow,
    preview: PreviewPane,
    /// How every column orders and filters its listing.
    config: Cell<ListingConfig>,
    column_width: Cell<i32>,
    bindings: RefCell<Bindings>,
    view_listeners: RefCell<Vec<ConfigListener>>,
    typeahead: RefCell<TypeAhead>,
    /// Index of the column that has (or last had) keyboard focus.
    active: Cell<usize>,
    /// While true, selection changes caused by list updates are ignored.
    suppress: Cell<bool>,
    /// Column (or, when equal to the column count, the preview pane) to scroll into view as
    /// soon as it has been given a size.
    pending_visible: Cell<Option<usize>>,
    history: RefCell<History>,
    /// The place most recently announced to listeners.
    last_place: RefCell<Option<Place>>,
    /// True while a remembered place is being shown again (back/forward), which must not
    /// create a history entry.
    replaying: Cell<bool>,
    record_timer: RefCell<Option<glib::SourceId>>,
    listeners: RefCell<Vec<Rc<dyn Fn()>>>,
    actions: RefCell<Option<ActionHandler>>,
    /// Which entries the columns list at all, besides the hidden-files setting.
    filter: RefCell<Option<EntryFilter>>,
    selection_listeners: RefCell<Vec<Rc<dyn Fn()>>>,
    /// An item to select (and maybe rename) as soon as its folder lists it.
    reveal: RefCell<Option<(Location, Location, bool)>>,
}

/// The widget showing the columns. Cloning gives another handle to the same view.
#[derive(Clone)]
pub struct ColumnsView {
    inner: Rc<Inner>,
}

/// A weak handle to a [`ColumnsView`], for closures stored inside the view itself.
#[derive(Clone)]
pub struct WeakColumnsView(Weak<Inner>);

impl WeakColumnsView {
    /// The view, if it is still alive.
    pub fn upgrade(&self) -> Option<ColumnsView> {
        self.0.upgrade().map(|inner| ColumnsView { inner })
    }
}

impl ColumnsView {
    /// A weak handle to this view.
    pub fn downgrade(&self) -> WeakColumnsView {
        WeakColumnsView(Rc::downgrade(&self.inner))
    }

    /// Creates a view whose first column shows `root`.
    pub fn new(backend: Rc<dyn Backend>, root: Location) -> Self {
        let container = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        let scrolled = gtk4::ScrolledWindow::builder()
            .child(&container)
            .hexpand(true)
            .vexpand(true)
            .hscrollbar_policy(gtk4::PolicyType::Automatic)
            .vscrollbar_policy(gtk4::PolicyType::Never)
            .build();

        let inner = Rc::new(Inner {
            backend,
            nav: RefCell::new(Navigation::new(root.clone(), None)),
            slots: RefCell::new(Vec::new()),
            container,
            glide: Rc::default(),
            closing: Rc::default(),
            scrolled,
            preview: PreviewPane::new(),
            config: Cell::new(ListingConfig::default()),
            column_width: Cell::new(linder_core::prefs::DEFAULT_COLUMN_WIDTH),
            bindings: RefCell::new(Bindings::default()),
            view_listeners: RefCell::new(Vec::new()),
            typeahead: RefCell::new(TypeAhead::new()),
            active: Cell::new(0),
            suppress: Cell::new(false),
            pending_visible: Cell::new(None),
            history: RefCell::new(History::new()),
            last_place: RefCell::new(None),
            replaying: Cell::new(false),
            record_timer: RefCell::new(None),
            listeners: RefCell::new(Vec::new()),
            actions: RefCell::new(None),
            filter: RefCell::new(None),
            selection_listeners: RefCell::new(Vec::new()),
            reveal: RefCell::new(None),
        });

        // Capture phase: arrow keys must reach us before the list widgets use them to move
        // focus between columns on their own.
        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let weak = Rc::downgrade(&inner);
        keys.connect_key_pressed(move |_, key, _, state| match weak.upgrade() {
            Some(inner) => inner.on_key(key, state),
            None => glib::Propagation::Proceed,
        });
        inner.scrolled.add_controller(keys);
        dnd::autoscroll(&inner.scrolled, gtk4::Orientation::Horizontal);

        inner.add_column(root.clone());
        inner.load_identities(vec![root]);
        inner
            .history
            .borrow_mut()
            .record(Place::new(inner.nav.borrow().place().root));
        *inner.last_place.borrow_mut() = Some(inner.nav.borrow().place());
        Self { inner }
    }

    /// The selected entries of the column that has, or last had, the focus.
    pub fn selection(&self) -> Vec<Entry> {
        self.inner.selected_all(self.inner.active.get())
    }

    /// Reads servers' and phones' folders again. Many cannot say when they change, so this
    /// follows each of Linder's own operations.
    pub fn refresh_unannounced(&self) {
        self.reread(|dir| dir.local_path().is_some_and(preview::is_behind_gvfs));
    }

    /// Takes these out of the columns at once, ahead of the filesystem (D-067).
    pub fn hide(&self, items: &[Location]) {
        let slots: Vec<Listing> = self
            .inner
            .slots
            .borrow()
            .iter()
            .map(|slot| slot.listing.clone())
            .collect();
        for (index, listing) in slots.into_iter().enumerate() {
            let changes: Vec<_> = items.iter().flat_map(|i| listing.remove(i)).collect();
            // An earlier column may have closed this one.
            let same = self
                .inner
                .slots
                .borrow()
                .get(index)
                .is_some_and(|s| s.listing.same_as(&listing));
            if same && !changes.is_empty() {
                self.inner.apply_listing_changes(index, changes);
            }
        }
    }

    /// Lists again the folders that `which` picks.
    pub fn reread(&self, which: impl Fn(&Location) -> bool) {
        let place = self.place();
        let slots: Vec<(usize, Location, Listing)> = place
            .dirs()
            .zip(self.inner.slots.borrow().iter())
            .enumerate()
            .filter(|(_, (dir, _))| which(dir))
            .map(|(index, (dir, slot))| (index, dir.clone(), slot.listing.clone()))
            .collect();
        for (index, dir, listing) in slots {
            let (inner, backend) = (Rc::downgrade(&self.inner), self.inner.backend.clone());
            glib::spawn_future_local(async move {
                let mut batches = backend.list(&dir);
                let mut found = Vec::new();
                while let Some(batch) = batches.next().await {
                    match batch {
                        Ok(batch) => found.extend(batch),
                        // Better what was there than a half of what is.
                        Err(_) => return,
                    }
                }
                let present: std::collections::HashSet<Location> =
                    found.iter().map(|e| e.location.clone()).collect();
                let mut changes = Vec::new();
                for old in listing.snapshot() {
                    if !present.contains(&old.location) {
                        changes.extend(listing.remove(&old.location));
                    }
                }
                for entry in found {
                    changes.extend(listing.upsert(entry));
                }
                if let Some(inner) = inner.upgrade() {
                    // The column may have been replaced meanwhile.
                    let same = inner
                        .slots
                        .borrow()
                        .get(index)
                        .is_some_and(|s| s.listing.same_as(&listing));
                    if same && !changes.is_empty() {
                        inner.apply_listing_changes(index, changes);
                    }
                }
            });
        }
    }

    /// Selects the entry `delta` rows from the selected one in the active column.
    pub fn step(&self, delta: i32) {
        let active = self.inner.active.get();
        let Some((column, len)) = self
            .inner
            .slots
            .borrow()
            .get(active)
            .map(|s| (s.column.clone(), s.listing.len()))
        else {
            return;
        };
        if let Some(at) = column.selected_position() {
            let last = u32::try_from(len).unwrap_or(u32::MAX).saturating_sub(1);
            column.select_position(at.saturating_add_signed(delta).min(last));
        }
    }

    /// Calls `f` whenever the selection changes.
    pub fn connect_selection(&self, f: impl Fn() + 'static) {
        self.inner.selection_listeners.borrow_mut().push(Rc::new(f));
    }

    /// Lists only the entries that `filter` accepts, or all again with `None`.
    pub fn set_filter(&self, filter: Option<EntryFilter>) {
        *self.inner.filter.borrow_mut() = filter.clone();
        self.inner.suppress.set(true);
        for slot in self.inner.slots.borrow().iter() {
            let before = slot.column.selected_locations();
            let changes = slot.listing.set_filter(Some(self.inner.listed_filter()));
            slot.column.apply(changes, &slot.listing);
            slot.column.select_locations_silently(&before);
        }
        self.inner.suppress.set(false);
    }

    /// Where the user currently is.
    pub fn place(&self) -> Place {
        self.inner.nav.borrow().place()
    }

    /// Whether an earlier place is remembered.
    pub fn can_go_back(&self) -> bool {
        self.inner.flush_pending_record();
        self.inner.history.borrow().can_go_back()
    }

    /// Whether a later place is remembered.
    pub fn can_go_forward(&self) -> bool {
        self.inner.history.borrow().can_go_forward()
    }

    /// Shows the previous place.
    pub fn go_back(&self) {
        self.inner.go_back();
    }

    /// Shows the next place.
    pub fn go_forward(&self) {
        self.inner.go_forward();
    }

    /// Replaces all columns with `place` (a sidebar click, for example).
    pub fn go_to(&self, place: Place) {
        self.inner.go_to_place(place, false);
    }

    /// A path-bar click on `dir`: if a column already shows it, drop the columns after it;
    /// otherwise show it from above the first column.
    pub fn open_path_segment(&self, dir: Location) {
        self.inner.open_path_segment(dir);
    }

    /// Calls `f` whenever the place changes (and again when history changes).
    pub fn connect_place_changed(&self, f: impl Fn() + 'static) {
        self.inner.listeners.borrow_mut().push(Rc::new(f));
    }

    /// Where this view is and what is selected in its last column, for saving the session.
    pub fn snapshot(&self) -> TabSnapshot {
        let place = self.place();
        let last = place.path.len();
        let selected = self
            .inner
            .nav
            .borrow()
            .column(last)
            .and_then(|c| c.selected().cloned());
        TabSnapshot { place, selected }
    }

    /// Uses these key bindings from now on.
    pub fn set_bindings(&self, bindings: Bindings) {
        *self.inner.bindings.borrow_mut() = bindings;
    }

    /// Orders and filters every column this way, now, and makes it the way new columns start.
    pub fn set_listing_config(&self, config: ListingConfig) {
        self.inner.set_config(config);
    }

    /// Makes every column this wide, now, and makes it the width new columns start with.
    pub fn set_column_width(&self, width: i32) {
        self.inner.set_column_width(width);
    }

    /// Calls `f` whenever the ordering or filter changes (also from a key press).
    pub fn connect_listing_config_changed(&self, f: impl Fn(ListingConfig) + 'static) {
        self.inner.view_listeners.borrow_mut().push(Rc::new(f));
    }

    /// Calls `f` when the user asks for something to be done to a file.
    pub fn connect_action(&self, f: impl Fn(Action) + 'static) {
        *self.inner.actions.borrow_mut() = Some(Rc::new(f));
    }

    /// Selects `item` in the column showing `dir` once it is listed, and optionally starts
    /// renaming it.
    pub fn reveal(&self, dir: Location, item: Location, rename: bool) {
        *self.inner.reveal.borrow_mut() = Some((dir, item, rename));
        self.inner.try_reveal();
    }

    /// Gives keyboard focus to the column that last had it.
    pub fn focus_active(&self) {
        let active = self.inner.active.get();
        if let Some(slot) = self.inner.slots.borrow().get(active) {
            slot.column.focus();
        }
    }

    /// Gives keyboard focus back to the column showing `dir`.
    pub fn focus_dir(&self, dir: &Location) {
        let index = self.inner.nav.borrow().column_of(dir);
        if let Some(index) = index
            && let Some(slot) = self.inner.slots.borrow().get(index)
        {
            self.inner.active.set(index);
            slot.column.focus();
        }
    }

    /// The widget to put into a window.
    pub fn widget(&self) -> &gtk4::ScrolledWindow {
        &self.inner.scrolled
    }

    /// Moves keyboard focus into the first column.
    pub fn focus_first(&self) {
        if let Some(slot) = self.inner.slots.borrow().first() {
            slot.column.focus();
        }
    }
}

impl Inner {
    fn add_column(self: &Rc<Self>, dir: Location) {
        self.add_column_with(dir, None);
    }

    /// What columns list: the view's own filter, less what is being deleted.
    fn listed_filter(&self) -> EntryFilter {
        let own = self.filter.borrow().clone();
        Rc::new(move |entry| {
            !leaving::covers(&entry.location) && own.as_ref().is_none_or(|f| f(entry))
        })
    }

    fn add_column_with(self: &Rc<Self>, dir: Location, pending: Option<Location>) {
        self.hide_preview();
        let index = self.slots.borrow().len();
        let column = Column::new();
        column.set_width(self.column_width.get());
        column.set_dir(dir.clone());
        crate::motion::fade_in(column.widget());
        if let Some(previous) = self.slots.borrow().last() {
            previous.column.set_open_folder(Some(dir.clone()));
        }
        column.connect_drop(Rc::new({
            let weak = Rc::downgrade(self);
            move |files, dest, mode| {
                if let Some(inner) = weak.upgrade() {
                    inner.act(Action::Drop { files, dest, mode });
                }
            }
        }));
        column.connect_spring({
            let (weak, dir) = (Rc::downgrade(self), dir.clone());
            move |folder: Entry| {
                if let Some(inner) = weak.upgrade() {
                    *inner.reveal.borrow_mut() = Some((dir.clone(), folder.location, false));
                    inner.try_reveal();
                }
            }
        });
        column.set_accessible_name(&format!(
            "{} {}",
            tr("Contents of"),
            crate::pathbar::describe(&dir).1
        ));
        let listing = Listing::new(self.config.get());
        listing.set_filter(Some(self.listed_filter()));
        let select_first = Rc::new(Cell::new(false));
        let pending_select = Rc::new(RefCell::new(pending));

        let weak = Rc::downgrade(self);
        column.connect_selection_changed({
            let weak = weak.clone();
            move || {
                if let Some(inner) = weak.upgrade() {
                    inner.on_selection_changed(index);
                }
            }
        });
        column.connect_focus_enter({
            let weak = weak.clone();
            move || {
                if let Some(inner) = weak.upgrade() {
                    inner.active.set(index);
                }
            }
        });
        column.connect_context_menu({
            let weak = weak.clone();
            move |entry, widget, x, y| {
                if let Some(inner) = weak.upgrade() {
                    inner.menu(index, entry, &widget, x, y);
                }
            }
        });
        column.connect_activate({
            let weak = weak.clone();
            move |position| {
                let Some(inner) = weak.upgrade() else { return };
                let entry = inner
                    .slots
                    .borrow()
                    .get(index)
                    .and_then(|s| s.listing.get(position as usize));
                // Folders already open when selected; trashed files cannot be opened.
                if let Some(entry) = entry
                    && !entry.is_dir_like()
                    && entry.location.scheme() != Scheme::Trash
                {
                    inner.act(Action::Open(vec![entry]));
                }
            }
        });
        self.container.append(column.widget());

        let (task, abort) = abortable(run_column(ColumnJob {
            backend: self.backend.clone(),
            dir,
            listing: listing.clone(),
            column: column.clone(),
            select_first: select_first.clone(),
            pending_select: pending_select.clone(),
            view: weak,
            index,
        }));
        glib::spawn_future_local(async move {
            let _ = task.await;
        });
        self.slots.borrow_mut().push(Slot {
            column,
            listing,
            task: abort,
            pending_select,
            select_first,
            opened: Rc::new(Cell::new(Some(std::time::Instant::now()))),
        });
        self.request_scroll(index);
    }

    /// Looks up the identity of each directory shown by the columns, so that links back to any
    /// of them can be recognised. Column `i` gets the identity of `dirs[i]`.
    fn load_identities(self: &Rc<Self>, dirs: Vec<Location>) {
        let weak = Rc::downgrade(self);
        let backend = self.backend.clone();
        glib::spawn_future_local(async move {
            for (index, dir) in dirs.into_iter().enumerate() {
                if let Ok(entry) = backend.stat(&dir).await {
                    let Some(inner) = weak.upgrade() else { return };
                    let mut nav = inner.nav.borrow_mut();
                    // Only if the column is still showing that directory.
                    if nav.column(index).map(|c| c.dir()) == Some(&dir) {
                        nav.set_identity(index, entry.identity);
                    }
                }
            }
        });
    }

    fn on_selection_changed(self: &Rc<Self>, index: usize) {
        if self.suppress.get() {
            return;
        }
        let (column, selection) = {
            let slots = self.slots.borrow();
            let Some(slot) = slots.get(index) else { return };
            (slot.column.clone(), slot.column.selected_entries())
        };
        // Picking things to drag leaves the columns after this one open (D-054).
        let open_listed = self.open_folder_listed(index, &column);
        let deeper = deeper_columns(column.gesture(), selection.len(), open_listed);
        if deeper == Deeper::Wait {
            return;
        }
        let listeners = self.selection_listeners.borrow().clone();
        for listener in listeners {
            listener();
        }
        if deeper == Deeper::Keep {
            // The first Ctrl-click adds to "where you are". That folder was not something
            // picked, so it leaves the selection; it stays marked as open.
            let open = self
                .nav
                .borrow()
                .column(index)
                .and_then(|c| c.selected().cloned());
            if let Some(open) = open
                && column.is_picking()
                && column.picked_from_open_folder()
                && selection.len() == 2
                && selection.iter().any(|e| e.location == open)
            {
                self.suppress.set(true);
                column.unselect_item(&open);
                self.suppress.set(false);
            }
            return;
        }
        // Several selected items open nothing, like no selection at all.
        let entry = match selection.as_slice() {
            [only] => Some(only.clone()),
            _ => None,
        };
        column.clear_notice();

        let changes = self.nav.borrow_mut().select(index, entry.as_ref());
        for change in changes {
            match change {
                NavChange::Truncate { keep } => self.truncate_columns(keep),
                NavChange::Push { dir, .. } => self.add_column(dir),
                NavChange::CycleRefused { .. } => {
                    tracing::info!("refused to open a folder that links back to an open folder");
                    column.show_notice(&tr(
                        "This folder links back to a folder that is already open.",
                    ));
                }
                _ => tracing::warn!("ignoring a navigation change this version does not know"),
            }
        }
        self.update_preview(index, entry.as_ref(), &selection);
        self.notify_place_changed();
    }

    fn has_deeper(&self, index: usize) -> bool {
        self.slots.borrow().len() > index + 1
    }

    /// Whether the folder that the next column shows is still in the column at `index`.
    fn open_folder_listed(&self, index: usize, column: &Column) -> bool {
        let open = self
            .nav
            .borrow()
            .column(index)
            .and_then(|c| c.selected().cloned());
        self.has_deeper(index) && open.is_some_and(|folder| column.position_of(&folder).is_some())
    }

    fn truncate_columns(&self, keep: usize) {
        let last_kept = keep
            .checked_sub(1)
            .and_then(|last| self.slots.borrow().get(last).map(|s| s.column.clone()));
        if let Some(column) = last_kept {
            column.set_open_folder(None);
        }
        let removed: Vec<Slot> = self.slots.borrow_mut().split_off(keep);
        // Holding the old width while it shrinks lets the view glide back instead of jumping.
        let width = self.container.width();
        for slot in &removed {
            self.container.remove(slot.column.widget());
        }
        if !removed.is_empty() {
            let container = self.container.clone();
            crate::motion::tween(
                &self.container,
                &self.closing,
                f64::from(width),
                0.0,
                move |w| container.set_size_request(w as i32, -1),
            );
        }
        drop(removed);
        if self.active.get() >= keep {
            self.active.set(keep.saturating_sub(1));
        }
    }

    /// Mirrors listing changes into a column, keeping the user's selection stable.
    fn apply_listing_changes(self: &Rc<Self>, index: usize, changes: Vec<ListingChange>) {
        let (column, listing, select_first, pending, opened) = {
            let slots = self.slots.borrow();
            let Some(slot) = slots.get(index) else { return };
            (
                slot.column.clone(),
                slot.listing.clone(),
                slot.select_first.clone(),
                slot.pending_select.clone(),
                slot.opened.clone(),
            )
        };

        // Updating the list model can move or briefly drop the selection. Remember what was
        // selected, apply quietly, put the selection back, and only then tell navigation.
        let before = column.selected_locations();
        let had_focus = column.has_focus();
        self.suppress.set(true);
        let started = std::time::Instant::now();
        column.apply(changes, &listing);
        let took = started.elapsed();
        if took > std::time::Duration::from_millis(50) {
            tracing::debug!(
                ms = took.as_millis() as u64,
                rows = listing.len(),
                "a list update took long"
            );
        }
        if !listing.is_empty()
            && let Some(since) = opened.take()
        {
            tracing::debug!(
                ms = since.elapsed().as_millis() as u64,
                "the first rows of a folder were shown"
            );
        }
        // Removing the focused row (trash, delete) would hand the keyboard to the sidebar.
        if had_focus && !column.has_focus() {
            column.focus();
        }
        if column.selected_locations() != before {
            column.select_locations_silently(&before);
        }
        // Rebuilding a remembered place: select the folder that leads to the next column. Until
        // that folder has been listed there is no selection yet, and telling navigation about
        // an empty selection would close the columns that are being rebuilt after this one.
        let wanted = pending.borrow().clone();
        let mut waiting = false;
        if let Some(location) = wanted {
            match column.position_of(&location) {
                Some(position) => {
                    pending.borrow_mut().take();
                    column.reveal(position);
                }
                None => waiting = true,
            }
        }
        self.suppress.set(false);
        if !waiting {
            // Items leaving this column (moved or trashed) must not close the ones after
            // it, unless the open folder itself went.
            if !self.open_folder_listed(index, &column) {
                self.on_selection_changed(index);
            }
        }

        if select_first.get() && !listing.is_empty() && column.selected_position().is_none() {
            select_first.set(false);
            column.select_position(0);
        }
        self.try_reveal();
    }

    // ---- actions ----------------------------------------------------------------------------

    fn act(&self, action: Action) {
        let handler = self.actions.borrow().clone();
        if let Some(handler) = handler {
            handler(action);
        }
    }

    /// Reports a context menu request, in coordinates of the whole view so that the menu does
    /// not depend on a row that may be recycled.
    fn menu(&self, index: usize, entry: Option<Entry>, widget: &gtk4::Widget, x: f64, y: f64) {
        let dir = self.nav.borrow().column(index).map(|c| c.dir().clone());
        // A click inside the selection is about all of it, a click outside about that item.
        let selected = self.selected_all(index);
        let entries = match entry {
            Some(entry) if selected.iter().any(|e| e.location == entry.location) => selected,
            Some(entry) => vec![entry],
            None => Vec::new(),
        };
        let point = gtk4::graphene::Point::new(x as f32, y as f32);
        if let Some(dir) = dir
            && let Some(point) = widget.compute_point(&self.scrolled, &point)
        {
            self.act(Action::Menu {
                entries,
                dir,
                widget: self.scrolled.clone().upcast(),
                x: f64::from(point.x()),
                y: f64::from(point.y()),
            });
        }
    }

    fn selected_all(&self, index: usize) -> Vec<Entry> {
        self.slots
            .borrow()
            .get(index)
            .map(|s| s.column.selected_entries())
            .unwrap_or_default()
    }

    fn selected_in(&self, index: usize) -> Option<Entry> {
        self.slots
            .borrow()
            .get(index)
            .and_then(|s| s.column.selected_entry())
    }

    fn try_reveal(self: &Rc<Self>) {
        let Some((dir, item, rename)) = self.reveal.borrow().clone() else {
            return;
        };
        let Some(index) = self.nav.borrow().column_of(&dir) else {
            return;
        };
        let found = self.slots.borrow().get(index).and_then(|s| {
            s.column
                .position_of(&item)
                .map(|position| (s.column.clone(), position))
        });
        let Some((column, position)) = found else {
            return;
        };
        self.reveal.borrow_mut().take();
        self.active.set(index);
        column.select_position(position);
        if rename {
            self.begin_rename(index);
        }
    }

    fn begin_rename(self: &Rc<Self>, index: usize) {
        let Some(entry) = self.selected_in(index) else {
            return;
        };
        if entry.location.scheme() == Scheme::Trash {
            return;
        }
        let Some((column, listing)) = self
            .slots
            .borrow()
            .get(index)
            .map(|s| (s.column.clone(), s.listing.clone()))
        else {
            return;
        };
        let item = entry.location.clone();
        let weak = Rc::downgrade(self);
        column.start_rename(
            &entry,
            {
                let item = item.clone();
                move |name| {
                    validate_name(name, |n| listing.contains_name(n, &item))
                        .err()
                        .map(message_for_name)
                }
            },
            move |name| {
                if let Some(inner) = weak.upgrade() {
                    inner.act(Action::Rename {
                        item: item.clone(),
                        name,
                    });
                }
            },
        );
    }

    /// Delete moves to the trash; Shift+Delete, or Delete inside the trash, removes for good.
    fn delete_selected(&self, permanently: bool) {
        let mut entries = self.selected_all(self.active.get());
        if entries.is_empty() {
            return;
        }
        if entries[0].location.scheme() == Scheme::Trash {
            entries.retain(|e| is_trashed_item(&e.location));
            if !entries.is_empty() {
                self.act(Action::Delete(entries));
            }
        } else if permanently {
            self.act(Action::Delete(entries));
        } else {
            self.act(Action::Trash(entries));
        }
    }

    /// Copy or cut what is selected. Nothing in the trash can be copied or cut.
    fn copy_selected(&self, cut: bool) {
        let entries: Vec<Entry> = self
            .selected_all(self.active.get())
            .into_iter()
            .filter(|e| e.location.scheme() != Scheme::Trash)
            .collect();
        if entries.is_empty() {
            return;
        }
        self.act(if cut {
            Action::Cut(entries)
        } else {
            Action::Copy(entries)
        });
    }

    /// The Menu key: the context menu of the selected row, or of the column.
    fn keyboard_menu(&self) {
        let index = self.active.get();
        let entry = self.selected_all(index).into_iter().next();
        let widget: Option<gtk4::Widget> = self.slots.borrow().get(index).and_then(|s| {
            entry
                .as_ref()
                .and_then(|e| s.column.row_of(&e.location))
                .map(|row| row.upcast())
                .or_else(|| Some(s.column.widget().clone().upcast()))
        });
        if let Some(widget) = widget {
            self.menu(index, entry, &widget, 24.0, 20.0);
        }
    }

    // ---- keyboard ---------------------------------------------------------------------------

    /// Handles Finder-style keys. Up/Down and the rest are left to the focused list.
    fn on_key(self: &Rc<Self>, key: gdk::Key, state: gdk::ModifierType) -> glib::Propagation {
        // While a name is being typed, every key belongs to the text field.
        if self
            .scrolled
            .root()
            .and_then(|root| root.focus())
            .is_some_and(|focus| focus.is::<gtk4::Text>())
        {
            return glib::Propagation::Proceed;
        }
        let accel = crate::keymap::accel_of(key, state);
        let action = self.bindings.borrow().action_for(&accel);
        if let Some(action) = action {
            // Tabs belong to the window, which has already had its turn.
            if action.is_window_level() {
                return glib::Propagation::Proceed;
            }
            self.run_key_action(action);
            return glib::Propagation::Stop;
        }
        if state.intersects(
            gdk::ModifierType::CONTROL_MASK
                | gdk::ModifierType::ALT_MASK
                | gdk::ModifierType::SUPER_MASK
                | gdk::ModifierType::META_MASK,
        ) {
            return glib::Propagation::Proceed;
        }
        match key.to_unicode() {
            Some(c) if !c.is_control() && !c.is_whitespace() => {
                self.type_ahead(c);
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        }
    }

    /// Does what a key binding asks for.
    fn run_key_action(self: &Rc<Self>, action: KeyAction) {
        let active = self.active.get();
        match action {
            KeyAction::ColumnNext => self.enter_selected(),
            KeyAction::ColumnPrevious => self.focus_parent(),
            KeyAction::Back => self.go_back(),
            KeyAction::Forward => self.go_forward(),
            // Opens the selected files together; a folder is entered by selecting only it.
            // A mix of the two has no one sensible meaning.
            KeyAction::Open => {
                let selected = self.selected_all(active);
                let files: Vec<Entry> = selected
                    .iter()
                    .filter(|e| !e.is_dir_like() && e.location.scheme() != Scheme::Trash)
                    .cloned()
                    .collect();
                if files.is_empty() {
                    self.enter_selected();
                } else if files.len() == selected.len() {
                    self.act(Action::Open(files));
                }
            }
            KeyAction::QuickLook => {
                if !self.selected_all(active).is_empty() {
                    self.act(Action::QuickLook);
                }
            }
            KeyAction::Rename => self.begin_rename(active),
            KeyAction::Trash => self.delete_selected(false),
            KeyAction::DeletePermanently => self.delete_selected(true),
            KeyAction::NewFolder | KeyAction::Paste => {
                let dir = self.nav.borrow().place().current_dir().clone();
                if dir.scheme() != Scheme::Trash {
                    self.act(if action == KeyAction::Paste {
                        Action::Paste(dir)
                    } else {
                        Action::NewFolder(dir)
                    });
                }
            }
            KeyAction::Copy => self.copy_selected(false),
            KeyAction::Cut => self.copy_selected(true),
            KeyAction::Duplicate => {
                let entries: Vec<Entry> = self
                    .selected_all(active)
                    .into_iter()
                    .filter(|e| e.location.scheme() != Scheme::Trash)
                    .collect();
                if !entries.is_empty() {
                    self.act(Action::Duplicate(entries));
                }
            }
            KeyAction::ToggleHidden => self.toggle_hidden(),
            KeyAction::ContextMenu => self.keyboard_menu(),
            // Window-level actions never get here.
            KeyAction::NewTab
            | KeyAction::CloseTab
            | KeyAction::NextTab
            | KeyAction::PreviousTab
            | KeyAction::GoToTab(_)
            | KeyAction::SwitchPane
            | KeyAction::EditLocation
            | KeyAction::Undo
            | KeyAction::Redo
            | KeyAction::Search => {}
        }
    }

    /// Right arrow / Enter: move into the folder that is selected in the active column.
    /// Does nothing on a file.
    fn enter_selected(self: &Rc<Self>) {
        let active = self.active.get();
        let child = {
            let slots = self.slots.borrow();
            let Some(entry) = slots.get(active).and_then(|s| s.column.selected_entry()) else {
                return;
            };
            if !entry.is_dir_like() {
                return;
            }
            slots.get(active + 1).map(|child| {
                (
                    child.column.clone(),
                    child.listing.clone(),
                    child.select_first.clone(),
                )
            })
        };
        let Some((column, listing, select_first)) = child else {
            return;
        };
        // Focus moves programmatically, so do not wait for the focus signal to learn about it.
        self.active.set(active + 1);
        if listing.is_empty() {
            // Still loading (or empty): select the first item when one arrives.
            select_first.set(true);
            column.focus();
        } else {
            column.select_position(0);
        }
        self.request_scroll(active + 1);
    }

    /// Left arrow: move focus to the parent column. The child column stays, because the folder
    /// is still selected there.
    fn focus_parent(self: &Rc<Self>) {
        let active = self.active.get();
        if active == 0 {
            return;
        }
        self.active.set(active - 1);
        if let Some(slot) = self.slots.borrow().get(active - 1) {
            slot.column.focus();
        }
        self.request_scroll(active - 1);
    }

    /// Ctrl+H: show or hide hidden files in every column.
    fn toggle_hidden(self: &Rc<Self>) {
        let mut config = self.config.get();
        config.show_hidden = !config.show_hidden;
        self.set_config(config);
    }

    /// Changes how every column orders and filters, now.
    fn set_config(self: &Rc<Self>, config: ListingConfig) {
        if self.config.replace(config) == config {
            return;
        }
        tracing::debug!(?config, "listing configuration changed");
        let mut index = 0;
        // Applying changes can close columns, so the count is re-read each time.
        while index < self.slots.borrow().len() {
            let listing = self.slots.borrow()[index].listing.clone();
            let changes = listing.set_config(config);
            if !changes.is_empty() {
                self.apply_listing_changes(index, changes);
            }
            index += 1;
        }
        let listeners: Vec<_> = self.view_listeners.borrow().clone();
        for listener in listeners {
            listener(config);
        }
    }

    /// Makes every column this wide.
    fn set_column_width(&self, width: i32) {
        self.column_width.set(width);
        for slot in self.slots.borrow().iter() {
            slot.column.set_width(width);
        }
    }

    /// Jumps to the first entry whose name starts with the letters typed so far.
    fn type_ahead(&self, c: char) {
        let active = self.active.get();
        let (column, listing) = {
            let slots = self.slots.borrow();
            let Some(slot) = slots.get(active) else {
                return;
            };
            (slot.column.clone(), slot.listing.clone())
        };
        let (new_session, prefix) = {
            let mut typeahead = self.typeahead.borrow_mut();
            let (new_session, prefix) = typeahead.push(c, Instant::now());
            (new_session, prefix.to_owned())
        };
        // A new word searches from the top; extending one keeps looking from the current item.
        let from = if new_session {
            0
        } else {
            column.selected_position().unwrap_or(0) as usize
        };
        if let Some(position) = listing.find_prefix(&prefix, from) {
            column.select_position(position as u32);
        }
    }

    // ---- places and history -------------------------------------------------------------------

    /// Tells listeners that the place changed, and schedules a history entry once it settles.
    fn notify_place_changed(self: &Rc<Self>) {
        let place = self.nav.borrow().place();
        if self.last_place.borrow().as_ref() == Some(&place) {
            return;
        }
        *self.last_place.borrow_mut() = Some(place);
        if !self.replaying.get() {
            self.schedule_record();
        }
        self.call_listeners();
    }

    fn call_listeners(&self) {
        let listeners: Vec<Rc<dyn Fn()>> = self.listeners.borrow().clone();
        for listener in listeners {
            listener();
        }
    }

    fn schedule_record(self: &Rc<Self>) {
        if let Some(timer) = self.record_timer.borrow_mut().take() {
            timer.remove();
        }
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(HISTORY_SETTLE, move || {
            if let Some(inner) = weak.upgrade() {
                // The source has fired and is gone; forget it before anything can remove it.
                inner.record_timer.borrow_mut().take();
                inner.record_now();
            }
        });
        *self.record_timer.borrow_mut() = Some(timer);
    }

    fn record_now(&self) {
        let place = self.nav.borrow().place();
        self.history.borrow_mut().record(place);
        self.call_listeners();
    }

    /// Records the current place right away if a record is waiting for the place to settle.
    fn flush_pending_record(&self) {
        if let Some(timer) = self.record_timer.borrow_mut().take() {
            timer.remove();
            let place = self.nav.borrow().place();
            self.history.borrow_mut().record(place);
        }
    }

    fn go_back(self: &Rc<Self>) {
        self.flush_pending_record();
        let place = self.history.borrow_mut().back().cloned();
        if let Some(place) = place {
            self.go_to_place(place, true);
        }
    }

    fn go_forward(self: &Rc<Self>) {
        self.flush_pending_record();
        let place = self.history.borrow_mut().forward().cloned();
        if let Some(place) = place {
            self.go_to_place(place, true);
        }
    }

    /// Replaces every column with the folders of `place`. `replay` is true when the place comes
    /// from the history, so it is not recorded again.
    fn go_to_place(self: &Rc<Self>, place: Place, replay: bool) {
        self.replaying.set(replay);
        self.truncate_columns(0);
        self.hide_preview();
        *self.nav.borrow_mut() = Navigation::from_place(&place);
        let dirs: Vec<Location> = place.dirs().cloned().collect();
        for (index, dir) in dirs.iter().enumerate() {
            // Each column selects the folder that opens the next one.
            self.add_column_with(dir.clone(), place.path.get(index).cloned());
        }
        self.load_identities(dirs);
        self.notify_place_changed();
        self.replaying.set(false);

        let last = self.slots.borrow().len().saturating_sub(1);
        if let Some(slot) = self.slots.borrow().get(last) {
            slot.column.focus();
        }
        self.active.set(last);
        self.request_scroll(last);
    }

    fn open_path_segment(self: &Rc<Self>, dir: Location) {
        let column = self.nav.borrow().column_of(&dir);
        match column {
            Some(index) => {
                // Show `dir` as the deepest column: forget what is selected inside it.
                let column_widget = self.slots.borrow().get(index).map(|s| s.column.clone());
                if let Some(column_widget) = column_widget {
                    column_widget.unselect();
                    column_widget.focus();
                }
                self.active.set(index);
                self.request_scroll(index);
            }
            None => {
                let place = self.nav.borrow().place();
                let target = place.reroot(&dir).unwrap_or_else(|| Place::new(dir));
                self.go_to_place(target, false);
            }
        }
    }

    fn hide_preview(&self) {
        if self.preview.widget().parent().is_some() {
            self.container.remove(self.preview.widget());
        }
        self.preview.clear();
    }

    /// Shows the preview pane after the last column when a non-folder is selected.
    fn update_preview(self: &Rc<Self>, index: usize, entry: Option<&Entry>, selection: &[Entry]) {
        // Only the last column decides what the preview shows. An earlier column reporting its
        // (unchanged) selection, for example when its listing is updated, must leave it alone;
        // opening a folder hides the preview when its new column is added.
        let is_last = index + 1 == self.slots.borrow().len();
        if !is_last {
            return;
        }
        if selection.len() > 1 {
            let widget = self.preview.widget();
            if widget.parent().is_none() {
                self.container.append(widget);
                let target = self.slots.borrow().len();
                self.request_scroll(target);
            }
            let bytes = selection.iter().filter_map(|e| e.size).sum();
            self.preview.show_summary(selection.len(), bytes);
            return;
        }
        match entry {
            Some(entry) if !entry.is_dir_like() => {
                let widget = self.preview.widget();
                if widget.parent().is_none() {
                    self.container.append(widget);
                    let target = self.slots.borrow().len();
                    self.request_scroll(target);
                }
                self.preview.show(entry);
            }
            _ => self.hide_preview(),
        }
    }

    /// Scrolls the column at `index` (or the preview pane, when `index` equals the column count)
    /// into view as soon as layout has given it a size, which is a few frames away.
    fn request_scroll(self: &Rc<Self>, index: usize) {
        // Two requests can arrive before layout (opening a folder asks for its column, showing
        // the preview asks for the pane after it). Keep the one further right: it is the one that
        // makes the other visible too.
        let index = self
            .pending_visible
            .get()
            .map_or(index, |pending| pending.max(index));
        self.pending_visible.set(Some(index));
        let weak = Rc::downgrade(self);
        self.container.add_tick_callback(move |_, _| {
            let Some(inner) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            inner.scroll_pending_into_view();
            if inner.pending_visible.get().is_some() {
                glib::ControlFlow::Continue
            } else {
                glib::ControlFlow::Break
            }
        });
    }

    /// Tries to scroll the pending target into view; leaves it pending while it has no size yet.
    fn scroll_pending_into_view(&self) {
        let Some(index) = self.pending_visible.get() else {
            return;
        };
        let widget: gtk4::Widget = match self.slots.borrow().get(index) {
            Some(slot) => slot.column.widget().clone().upcast(),
            None if self.preview.widget().parent().is_some() => {
                self.preview.widget().clone().upcast()
            }
            None => {
                // The target went away (for example the columns were truncated).
                self.pending_visible.set(None);
                return;
            }
        };
        let Some(bounds) = widget.compute_bounds(&self.container) else {
            return;
        };
        if bounds.width() <= 1.0 {
            return;
        }
        let adjustment = self.scrolled.hadjustment();
        let (x, width) = (f64::from(bounds.x()), f64::from(bounds.width()));
        tracing::debug!(
            index,
            x,
            width,
            value = adjustment.value(),
            page = adjustment.page_size(),
            upper = adjustment.upper(),
            "scrolling a column into view"
        );
        let target = if x < adjustment.value() {
            x
        } else if x + width > adjustment.value() + adjustment.page_size() {
            x + width - adjustment.page_size()
        } else {
            adjustment.value()
        };
        if target != adjustment.value() {
            let scrolled = adjustment.clone();
            crate::motion::tween(
                &self.scrolled,
                &self.glide,
                adjustment.value(),
                target,
                move |value| scrolled.set_value(value),
            );
        }
        self.pending_visible.set(None);
    }
}

/// Directories up to this many entries are shown as they load; bigger ones are refreshed in
/// doubling steps, because inserting tens of thousands of rows one at a time into a live list
/// view is far slower than rebuilding it a few times.
const PROGRESSIVE_LIMIT: usize = 2000;

/// What to do with the changes of one loaded batch.
#[derive(Debug, PartialEq, Eq)]
enum Pace {
    /// Apply the batch's changes as they are.
    Incremental,
    /// Skip them and rebuild the whole list from the listing.
    Reset,
    /// Do nothing yet; a later rebuild will include this batch.
    Hold,
}

/// Decides when a loading column updates its list view.
#[derive(Debug, Default)]
struct LoadPacer {
    /// How many entries the list view currently shows.
    shown: usize,
}

impl LoadPacer {
    fn on_batch(&mut self, total: usize) -> Pace {
        if total <= PROGRESSIVE_LIMIT {
            self.shown = total;
            Pace::Incremental
        } else if total >= self.shown.saturating_mul(2) {
            self.shown = total;
            Pace::Reset
        } else {
            Pace::Hold
        }
    }

    /// True when the list view is behind the listing and needs one last rebuild.
    fn needs_final_reset(&self, total: usize) -> bool {
        self.shown != total
    }
}

/// Everything the task that loads one column needs.
struct ColumnJob {
    backend: Rc<dyn Backend>,
    dir: Location,
    listing: Listing,
    column: Column,
    select_first: Rc<Cell<bool>>,
    pending_select: Rc<RefCell<Option<Location>>>,
    view: Weak<Inner>,
    index: usize,
}

/// Loads one directory into its column and then keeps it in sync with the filesystem.
async fn run_column(job: ColumnJob) {
    let ColumnJob {
        backend,
        dir,
        listing,
        column,
        select_first,
        pending_select,
        view,
        index,
    } = job;
    let apply = |changes: Vec<ListingChange>| {
        if let Some(inner) = view.upgrade() {
            inner.apply_listing_changes(index, changes);
        }
    };

    // Start watching before listing so changes made while loading are not missed.
    let mut events = backend.watch(&dir);
    let pacer = RefCell::new(LoadPacer::default());
    let loaded = listing
        .populate(backend.list(&dir), |changes| {
            match pacer.borrow_mut().on_batch(listing.len()) {
                Pace::Incremental => apply(changes),
                Pace::Reset => apply(vec![ListingChange::Reset]),
                Pace::Hold => {}
            }
        })
        .await;
    if pacer.borrow().needs_final_reset(listing.len()) {
        apply(vec![ListingChange::Reset]);
    }
    select_first.set(false);
    // A folder that was not found by now will not appear (it was deleted or is hidden).
    pending_select.borrow_mut().take();
    if let Err(error) = loaded {
        column.show_error(&message_for_listing(&error));
        return;
    }

    while let Some(event) = events.next().await {
        let changes = match event {
            Ok(WatchEvent::Changed(location)) => {
                if location == dir {
                    continue;
                }
                match backend.stat(&location).await {
                    Ok(entry) => listing.upsert(entry),
                    Err(CoreError::NotFound) => listing.remove(&location),
                    Err(error) => {
                        tracing::warn!(kind = ?error.kind(), "could not look up a changed item");
                        continue;
                    }
                }
            }
            Ok(WatchEvent::Removed(location)) => {
                if location == dir {
                    column.show_error(&message_for_listing(&CoreError::NotFound));
                    listing.clear()
                } else {
                    listing.remove(&location)
                }
            }
            Ok(_) => continue,
            Err(error) => {
                tracing::warn!(kind = ?error.kind(), "watching stopped; the column will not update live");
                break;
            }
        };
        if !changes.is_empty() {
            apply(changes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_directories_update_incrementally() {
        let mut pacer = LoadPacer::default();
        assert_eq!(pacer.on_batch(128), Pace::Incremental);
        assert_eq!(pacer.on_batch(PROGRESSIVE_LIMIT), Pace::Incremental);
        assert!(!pacer.needs_final_reset(PROGRESSIVE_LIMIT));
    }

    #[test]
    fn large_directories_rebuild_in_doubling_steps() {
        let mut pacer = LoadPacer::default();
        assert_eq!(pacer.on_batch(1900), Pace::Incremental);
        assert_eq!(pacer.on_batch(2028), Pace::Hold);
        assert_eq!(pacer.on_batch(3700), Pace::Hold);
        assert_eq!(pacer.on_batch(3800), Pace::Reset);
        assert_eq!(pacer.on_batch(7000), Pace::Hold);
        assert_eq!(pacer.on_batch(7600), Pace::Reset);
        assert!(pacer.needs_final_reset(8000));
        assert!(!pacer.needs_final_reset(7600));
    }

    #[test]
    fn the_number_of_rebuilds_grows_with_the_logarithm_of_the_size() {
        let mut pacer = LoadPacer::default();
        let mut resets = 0;
        for total in (128..=50_000).step_by(128) {
            if pacer.on_batch(total) == Pace::Reset {
                resets += 1;
            }
        }
        assert!(resets <= 6, "{resets} rebuilds");
    }
}
