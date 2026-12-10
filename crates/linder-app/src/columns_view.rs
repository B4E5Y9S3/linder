// SPDX-License-Identifier: GPL-3.0-or-later
//! [`ColumnsView`]: the Miller-column browser.
//!
//! Owns the core [`Navigation`] state and one [`Column`] per open directory. The widgets never
//! decide what to open: selections go into `Navigation`, and the returned [`NavChange`]s are
//! applied here. Each column runs one task that loads its directory and then keeps it up to date
//! from the backend's change events; dropping a column aborts its task.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use futures::StreamExt;
use futures::future::{AbortHandle, abortable};
use gtk4::glib;
use gtk4::prelude::*;
use linder_core::backend::{Backend, WatchEvent};
use linder_core::{
    CoreError, Entry, Listing, ListingChange, ListingConfig, Location, NavChange, Navigation,
};

use crate::column::Column;
use crate::errors::message_for_listing;
use crate::i18n::tr;

/// Width of the preview placeholder shown after a selected file.
const PLACEHOLDER_WIDTH: i32 = 280;

struct Slot {
    column: Column,
    listing: Listing,
    task: AbortHandle,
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
    placeholder: gtk4::Box,
    placeholder_name: gtk4::Label,
    show_hidden: Cell<bool>,
    /// Index of the column that has (or last had) keyboard focus.
    active: Cell<usize>,
    /// While true, selection changes caused by list updates are ignored.
    suppress: Cell<bool>,
    /// Column (or, when equal to the column count, the placeholder) to scroll into view as
    /// soon as it has been given a size.
    pending_visible: Cell<Option<usize>>,
}

/// The widget showing the columns. Cloning gives another handle to the same view.
#[derive(Clone)]
pub struct ColumnsView {
    inner: Rc<Inner>,
}

impl ColumnsView {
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

        let placeholder_name = gtk4::Label::builder()
            .wrap(true)
            .css_classes(["title-3"])
            .build();
        let placeholder_note = gtk4::Label::builder()
            .label(tr("No preview yet."))
            .css_classes(["dim-label"])
            .build();
        let placeholder = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        placeholder.set_width_request(PLACEHOLDER_WIDTH);
        placeholder.set_valign(gtk4::Align::Center);
        placeholder.set_margin_start(16);
        placeholder.set_margin_end(16);
        placeholder.append(&placeholder_name);
        placeholder.append(&placeholder_note);

        let inner = Rc::new(Inner {
            backend,
            nav: RefCell::new(Navigation::new(root.clone(), None)),
            slots: RefCell::new(Vec::new()),
            container,
            scrolled,
            placeholder,
            placeholder_name,
            show_hidden: Cell::new(false),
            active: Cell::new(0),
            suppress: Cell::new(false),
            pending_visible: Cell::new(None),
        });

        inner.add_column(root.clone());
        inner.load_root_identity(root);
        Self { inner }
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
        self.hide_placeholder();
        let index = self.slots.borrow().len();
        let column = Column::new();
        let listing = Listing::new(ListingConfig {
            show_hidden: self.show_hidden.get(),
            ..ListingConfig::default()
        });
        let select_first = Rc::new(Cell::new(false));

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
        self.container.append(column.widget());

        let (task, abort) = abortable(run_column(
            self.backend.clone(),
            dir,
            listing.clone(),
            column.clone(),
            select_first.clone(),
            weak,
            index,
        ));
        glib::spawn_future_local(async move {
            let _ = task.await;
        });
        self.slots.borrow_mut().push(Slot {
            column,
            listing,
            task: abort,
            select_first,
        });
        self.request_scroll(index);
    }

    /// Fills in the root column's identity so links back to it can be recognised.
    fn load_root_identity(self: &Rc<Self>, root: Location) {
        let weak = Rc::downgrade(self);
        let backend = self.backend.clone();
        glib::spawn_future_local(async move {
            if let Ok(entry) = backend.stat(&root).await
                && let Some(inner) = weak.upgrade()
            {
                inner.nav.borrow_mut().set_identity(0, entry.identity);
            }
        });
    }

    fn on_selection_changed(self: &Rc<Self>, index: usize) {
        if self.suppress.get() {
            return;
        }
        let (column, entry) = {
            let slots = self.slots.borrow();
            let Some(slot) = slots.get(index) else { return };
            (slot.column.clone(), slot.column.selected_entry())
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
        self.update_placeholder(index, entry.as_ref());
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
        let (column, listing, select_first) = {
            let slots = self.slots.borrow();
            let Some(slot) = slots.get(index) else { return };
            (
                slot.column.clone(),
                slot.listing.clone(),
                slot.select_first.clone(),
            )
        };

        // Updating the list model can move or briefly drop the selection. Remember what was
        // selected, apply quietly, put the selection back, and only then tell navigation.
        let before = column.selected_location();
        self.suppress.set(true);
        column.apply(changes, &listing);
        if let Some(location) = &before
            && column.selected_location().as_ref() != Some(location)
            && let Some(position) = column.position_of(location)
        {
            column.select_silently(position);
        }
        self.suppress.set(false);
        self.on_selection_changed(index);

        if select_first.get() && !listing.is_empty() && column.selected_position().is_none() {
            select_first.set(false);
            column.select_position(0);
        }
    }

    fn hide_placeholder(&self) {
        if self.placeholder.parent().is_some() {
            self.container.remove(&self.placeholder);
        }
    }

    /// Shows a stand-in preview after the last column when a non-folder is selected.
    fn update_placeholder(self: &Rc<Self>, index: usize, entry: Option<&Entry>) {
        self.hide_placeholder();
        let is_last = index + 1 == self.slots.borrow().len();
        match entry {
            Some(entry) if is_last && !entry.is_dir_like() => {
                self.placeholder_name.set_text(&entry.display_name);
                self.container.append(&self.placeholder);
                let target = self.slots.borrow().len();
                self.request_scroll(target);
            }
            _ => {}
        }
    }

    /// Scrolls the column at `index` (or the placeholder, when `index` equals the column count)
    /// into view as soon as layout has given it a size, which is a few frames away.
    fn request_scroll(self: &Rc<Self>, index: usize) {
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
            None if self.placeholder.parent().is_some() => self.placeholder.clone().upcast(),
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

/// Loads one directory into its column and then keeps it in sync with the filesystem.
async fn run_column(
    backend: Rc<dyn Backend>,
    dir: Location,
    listing: Listing,
    column: Column,
    select_first: Rc<Cell<bool>>,
    view: Weak<Inner>,
    index: usize,
) {
    let apply = |changes: Vec<ListingChange>| {
        if let Some(inner) = view.upgrade() {
            inner.apply_listing_changes(index, changes);
        }
    };

    // Start watching before listing so changes made while loading are not missed.
    let mut events = backend.watch(&dir);
    let loaded = listing.populate(backend.list(&dir), &apply).await;
    select_first.set(false);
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
