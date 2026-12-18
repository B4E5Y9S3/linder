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
use linder_core::{
    CoreError, Entry, History, Listing, ListingChange, ListingConfig, Location, NavChange,
    Navigation, Place, Scheme, TypeAhead, validate_name,
};

use crate::column::Column;
use crate::errors::{message_for_listing, message_for_name};
use crate::i18n::tr;
use crate::preview_pane::PreviewPane;

/// How long the place must stay put before it becomes a history entry, so that holding Down
/// over a list of folders does not fill the history with every folder passed.
const HISTORY_SETTLE: Duration = Duration::from_millis(500);

/// Something the user asked for that the view itself does not carry out.
pub enum Action {
    Open(Entry),
    Rename {
        item: Location,
        name: String,
    },
    Trash(Vec<Entry>),
    Delete(Vec<Entry>),
    NewFolder(Location),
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
    scrolled: gtk4::ScrolledWindow,
    preview: PreviewPane,
    show_hidden: Cell<bool>,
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
            scrolled,
            preview: PreviewPane::new(),
            show_hidden: Cell::new(false),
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

        inner.add_column(root.clone());
        inner.load_identities(vec![root]);
        inner
            .history
            .borrow_mut()
            .record(Place::new(inner.nav.borrow().place().root));
        *inner.last_place.borrow_mut() = Some(inner.nav.borrow().place());
        Self { inner }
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

    fn add_column_with(self: &Rc<Self>, dir: Location, pending: Option<Location>) {
        self.hide_preview();
        let index = self.slots.borrow().len();
        let column = Column::new();
        let listing = Listing::new(ListingConfig {
            show_hidden: self.show_hidden.get(),
            ..ListingConfig::default()
        });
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
                    inner.act(Action::Open(entry));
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

    fn truncate_columns(&self, keep: usize) {
        let removed: Vec<Slot> = self.slots.borrow_mut().split_off(keep);
        for slot in &removed {
            self.container.remove(slot.column.widget());
        }
        drop(removed);
        if self.active.get() >= keep {
            self.active.set(keep.saturating_sub(1));
        }
    }

    /// Mirrors listing changes into a column, keeping the user's selection stable.
    fn apply_listing_changes(self: &Rc<Self>, index: usize, changes: Vec<ListingChange>) {
        let (column, listing, select_first, pending) = {
            let slots = self.slots.borrow();
            let Some(slot) = slots.get(index) else { return };
            (
                slot.column.clone(),
                slot.listing.clone(),
                slot.select_first.clone(),
                slot.pending_select.clone(),
            )
        };

        // Updating the list model can move or briefly drop the selection. Remember what was
        // selected, apply quietly, put the selection back, and only then tell navigation.
        let before = column.selected_locations();
        let had_focus = column.has_focus();
        self.suppress.set(true);
        column.apply(changes, &listing);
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
            self.on_selection_changed(index);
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
        let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
        let shift = state.contains(gdk::ModifierType::SHIFT_MASK);
        if state.contains(gdk::ModifierType::ALT_MASK) {
            match key {
                gdk::Key::Left | gdk::Key::KP_Left => {
                    self.go_back();
                    return glib::Propagation::Stop;
                }
                gdk::Key::Right | gdk::Key::KP_Right => {
                    self.go_forward();
                    return glib::Propagation::Stop;
                }
                _ => {}
            }
        }
        if state.intersects(
            gdk::ModifierType::ALT_MASK
                | gdk::ModifierType::SUPER_MASK
                | gdk::ModifierType::META_MASK,
        ) {
            return glib::Propagation::Proceed;
        }
        match key {
            gdk::Key::F2 => {
                self.begin_rename(self.active.get());
                glib::Propagation::Stop
            }
            gdk::Key::Delete | gdk::Key::KP_Delete if !ctrl => {
                self.delete_selected(shift);
                glib::Propagation::Stop
            }
            gdk::Key::Menu => {
                self.keyboard_menu();
                glib::Propagation::Stop
            }
            gdk::Key::F10 if shift => {
                self.keyboard_menu();
                glib::Propagation::Stop
            }
            gdk::Key::n | gdk::Key::N if ctrl && shift => {
                let dir = self.nav.borrow().place().current_dir().clone();
                if dir.scheme() != Scheme::Trash {
                    self.act(Action::NewFolder(dir));
                }
                glib::Propagation::Stop
            }
            gdk::Key::c | gdk::Key::C if ctrl && !shift => {
                self.copy_selected(false);
                glib::Propagation::Stop
            }
            gdk::Key::x | gdk::Key::X if ctrl && !shift => {
                self.copy_selected(true);
                glib::Propagation::Stop
            }
            gdk::Key::v | gdk::Key::V if ctrl && !shift => {
                let dir = self.nav.borrow().place().current_dir().clone();
                if dir.scheme() != Scheme::Trash {
                    self.act(Action::Paste(dir));
                }
                glib::Propagation::Stop
            }
            gdk::Key::d | gdk::Key::D if ctrl && !shift => {
                let entries: Vec<Entry> = self
                    .selected_all(self.active.get())
                    .into_iter()
                    .filter(|e| e.location.scheme() != Scheme::Trash)
                    .collect();
                if !entries.is_empty() {
                    self.act(Action::Duplicate(entries));
                }
                glib::Propagation::Stop
            }
            // Enter opens every selected file. A folder is entered by selecting only it.
            gdk::Key::Return | gdk::Key::KP_Enter
                if !ctrl
                    && self
                        .selected_all(self.active.get())
                        .iter()
                        .any(|e| !e.is_dir_like() && e.location.scheme() != Scheme::Trash) =>
            {
                for entry in self.selected_all(self.active.get()) {
                    if !entry.is_dir_like() && entry.location.scheme() != Scheme::Trash {
                        self.act(Action::Open(entry));
                    }
                }
                glib::Propagation::Stop
            }
            gdk::Key::Right | gdk::Key::KP_Right | gdk::Key::Return | gdk::Key::KP_Enter
                if !ctrl =>
            {
                self.enter_selected();
                glib::Propagation::Stop
            }
            gdk::Key::Left | gdk::Key::KP_Left if !ctrl => {
                self.focus_parent();
                glib::Propagation::Stop
            }
            gdk::Key::h | gdk::Key::H if ctrl => {
                self.toggle_hidden();
                glib::Propagation::Stop
            }
            _ if !ctrl => match key.to_unicode() {
                Some(c) if !c.is_control() && !c.is_whitespace() => {
                    self.type_ahead(c);
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            },
            _ => glib::Propagation::Proceed,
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
        let show = !self.show_hidden.get();
        self.show_hidden.set(show);
        tracing::debug!(show, "toggled hidden files");
        let mut index = 0;
        // Applying changes can close columns, so the count is re-read each time.
        while index < self.slots.borrow().len() {
            let listing = self.slots.borrow()[index].listing.clone();
            let changes = listing.set_show_hidden(show);
            if !changes.is_empty() {
                self.apply_listing_changes(index, changes);
            }
            index += 1;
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
        if x < adjustment.value() {
            adjustment.set_value(x);
        } else if x + width > adjustment.value() + adjustment.page_size() {
            adjustment.set_value(x + width - adjustment.page_size());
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
