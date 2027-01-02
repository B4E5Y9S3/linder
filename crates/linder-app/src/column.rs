// SPDX-License-Identifier: GPL-3.0-or-later
//! One Miller column: a virtualized list of a directory's entries, with a drag handle on its
//! right edge to resize it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{gio, pango};
use linder_core::dnd::Gesture;
use linder_core::transfer::Mode;
use linder_core::{Entry, EntryKind, Listing, ListingChange, Location, Scheme, mime};

use crate::dnd;
use crate::entry_object::EntryObject;

/// Width of a new column, in pixels.
pub const DEFAULT_WIDTH: i32 = 240;
/// Narrowest a column can be dragged.
pub const MIN_WIDTH: i32 = 160;
/// Widest a column can be dragged.
pub const MAX_WIDTH: i32 = 600;

/// A batch with at least this many new rows, in a list up to `BULK_LIMIT` rows long, is
/// applied as one change.
const BULK_INSERTS: usize = 8;
const BULK_LIMIT: usize = 20_000;
/// Width of the grab area between two columns.
const HANDLE_WIDTH: i32 = 7;

/// Called when the user right-clicks: the row's entry (`None` on empty space), the widget
/// that was clicked and the click position inside it.
type MenuCallback = Rc<dyn Fn(Option<Entry>, gtk4::Widget, f64, f64)>;

/// Returns why a name cannot be used.
type NameCheck = Rc<dyn Fn(&str) -> Option<String>>;

/// A name being edited in place. It lives in the column, not the row, because rows are
/// recycled.
struct Edit {
    location: Location,
    text: String,
    /// Characters selected when editing starts: the name without its extension.
    stem: i32,
    error: Option<String>,
    check: NameCheck,
    commit: Rc<dyn Fn(String)>,
}

type EditState = Rc<RefCell<Option<Edit>>>;

type Dir = Rc<RefCell<Option<Location>>>;

/// What to tell about drags over a column.
#[derive(Clone, Default)]
struct DndCallbacks {
    drop: Rc<RefCell<Option<dnd::Dropper>>>,
    /// A drag rested on this folder.
    spring: Rc<RefCell<Option<SpringCallback>>>,
}

type SpringCallback = Rc<dyn Fn(Entry)>;

/// How long a drag rests on a folder before it opens.
const SPRING_DELAY: std::time::Duration = std::time::Duration::from_millis(700);

impl DndCallbacks {
    fn drop_files(&self, files: Vec<Location>, dest: dnd::Dest, mode: Mode) {
        let callback = self.drop.borrow().clone();
        if let Some(callback) = callback {
            callback(files, dest, mode);
        }
    }
}

/// Makes a row draggable and, if it shows a folder, a place to drop files on.
fn wire_dnd(
    row: &gtk4::Box,
    item: &gtk4::ListItem,
    selection: &gtk4::MultiSelection,
    store: &gtk4::gio::ListStore,
    callbacks: &DndCallbacks,
) {
    let entry = {
        let item = item.downgrade();
        Rc::new(move || {
            item.upgrade()
                .and_then(|item| item.item().and_downcast::<EntryObject>())
                .map(|object| object.entry())
        })
    };
    dnd::add_source(row, {
        let (entry, selection, store) = (entry.clone(), selection.clone(), store.clone());
        move || {
            let Some(pressed) = entry() else {
                return Vec::new();
            };
            if pressed.location.scheme() == Scheme::Trash {
                return Vec::new();
            }
            // Dragging one of the selected rows drags them all.
            let bitset = selection.selection();
            let selected: Vec<Location> = (0..bitset.size())
                .filter_map(|i| {
                    store
                        .item(bitset.nth(i as u32))
                        .and_downcast::<EntryObject>()
                })
                .map(|object| object.location())
                .collect();
            if selected.contains(&pressed.location) {
                selected
            } else {
                vec![pressed.location]
            }
        }
    });
    let folder = {
        let entry = entry.clone();
        Rc::new(move || entry().filter(|e| e.is_dir_like() && e.location.scheme() == Scheme::Local))
    };
    dnd::add_target(
        row,
        {
            let folder = folder.clone();
            move || folder().map(|e| dnd::Dest::Folder(e.location))
        },
        {
            let callbacks = callbacks.clone();
            move |files, dest, mode| callbacks.drop_files(files, dest, mode)
        },
    );
    dnd::on_hover(row, SPRING_DELAY, {
        let callbacks = callbacks.clone();
        move || {
            let callback = callbacks.spring.borrow().clone();
            if let (Some(entry), Some(callback)) = (folder(), callback) {
                callback(entry);
            }
        }
    });
}

/// How many characters of `name` to select for renaming: all of a folder's name, and a file's
/// name up to its extension.
fn stem_length(name: &str, is_dir: bool) -> i32 {
    let stem = match name.rfind('.') {
        Some(dot) if dot > 0 && !is_dir => &name[..dot],
        _ => name,
    };
    stem.chars().count() as i32
}

/// A column showing one directory. Cloning gives another handle to the same widgets.
#[derive(Clone)]
pub struct Column {
    frame: gtk4::Box,
    list: gtk4::ListView,
    selection: gtk4::MultiSelection,
    store: gio::ListStore,
    error: gtk4::Label,
    notice: gtk4::Label,
    menu: Rc<RefCell<Option<MenuCallback>>>,
    edit: EditState,
    /// The folder this column lists.
    dir: Dir,
    dnd: DndCallbacks,
    /// Where a rectangle swept over the list has got to.
    sweep: Rc<Cell<Option<Gesture>>>,
    /// The modifiers of the last click or key in the list: Ctrl or Shift extend a selection.
    modifiers: Rc<Cell<gtk4::gdk::ModifierType>>,
    /// Whether only the open folder was selected when that click or key arrived.
    from_open: Rc<Cell<bool>>,
    /// The folder that the next column shows.
    open_folder: Dir,
    /// Every row widget ever made, to find the one showing a given entry.
    items: Rc<RefCell<Vec<gtk4::glib::WeakRef<gtk4::ListItem>>>>,
}

impl Column {
    /// Creates an empty column.
    pub fn new() -> Self {
        let store = gio::ListStore::new::<EntryObject>();
        // Nothing is selected until the user (or a key press) selects something: an automatic
        // selection would open folder after folder.
        let selection = gtk4::MultiSelection::new(Some(store.clone()));

        let menu: Rc<RefCell<Option<MenuCallback>>> = Rc::new(RefCell::new(None));
        let edit: EditState = Rc::default();
        let dir: Dir = Rc::default();
        let open_folder: Dir = Rc::default();
        let callbacks = DndCallbacks::default();
        let items: Rc<RefCell<Vec<gtk4::glib::WeakRef<gtk4::ListItem>>>> = Rc::default();
        let factory = gtk4::SignalListItemFactory::new();
        factory.connect_setup({
            let menu = menu.clone();
            let (selection, store, callbacks) =
                (selection.clone(), store.clone(), callbacks.clone());
            let (edit, items) = (edit.clone(), items.clone());
            move |_, item| {
                let Some(item) = item.downcast_ref::<gtk4::ListItem>() else {
                    return;
                };
                let row = build_row();
                items.borrow_mut().push(item.downgrade());
                wire_editor(&row, item, &edit);
                wire_dnd(&row, item, &selection, &store, &callbacks);
                // Right-click asks the owner of the column to show a menu for this row's entry.
                // The list item is held weakly: it owns the row, which owns this handler.
                let weak_item = item.downgrade();
                let click = gtk4::GestureClick::builder().button(3).build();
                click.connect_pressed({
                    let (menu, row) = (menu.clone(), row.clone());
                    move |gesture, _, x, y| {
                        let entry = weak_item
                            .upgrade()
                            .and_then(|item| item.item().and_downcast::<EntryObject>())
                            .map(|object| object.entry());
                        let callback = menu.borrow().clone();
                        if let (Some(entry), Some(callback)) = (entry, callback) {
                            gesture.set_state(gtk4::EventSequenceState::Claimed);
                            // Keys pressed after the menu closes belong to this column.
                            if let (Some(list), Some(item)) = (
                                row.ancestor(gtk4::ListView::static_type())
                                    .and_downcast::<gtk4::ListView>(),
                                weak_item.upgrade(),
                            ) {
                                list.scroll_to(item.position(), gtk4::ListScrollFlags::FOCUS, None);
                                list.grab_focus();
                            }
                            callback(Some(entry), row.clone().upcast(), x, y);
                        }
                    }
                });
                row.add_controller(click);
                item.set_child(Some(&row));
            }
        });
        let bind_edit = edit.clone();
        let bind_open = open_folder.clone();
        factory.connect_bind(move |_, item| {
            let Some(item) = item.downcast_ref::<gtk4::ListItem>() else {
                return;
            };
            let (Some(object), Some(row)) = (
                item.item().and_downcast::<EntryObject>(),
                item.child().and_downcast::<gtk4::Box>(),
            ) else {
                return;
            };
            bind_row(&row, &object.entry());
            show_editor(&row, &object.location(), &bind_edit);
            mark_open(&row, &object.location(), &bind_open);
        });

        let list = gtk4::ListView::new(Some(selection.clone()), Some(factory));
        // GTK only applies its own rubber band when the button is released (see `lasso`).
        list.set_enable_rubberband(false);
        let scrolled = gtk4::ScrolledWindow::builder()
            .child(&list)
            .vexpand(true)
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .build();

        // Right-click below the last row. Rows claim their own clicks first.
        let background = gtk4::GestureClick::builder().button(3).build();
        background.connect_pressed({
            let menu = menu.clone();
            let scrolled = scrolled.downgrade();
            move |gesture, _, x, y| {
                let callback = menu.borrow().clone();
                if let (Some(callback), Some(widget)) = (callback, scrolled.upgrade()) {
                    gesture.set_state(gtk4::EventSequenceState::Claimed);
                    if let Some(list) = widget.child() {
                        list.grab_focus();
                    }
                    callback(None, widget.upcast(), x, y);
                }
            }
        });
        scrolled.add_controller(background);
        // Dropping below the rows puts files into this column's folder.
        dnd::add_target(
            &scrolled,
            {
                let dir = dir.clone();
                move || dir.borrow().as_ref().and_then(dnd::dest_for)
            },
            {
                let callbacks = callbacks.clone();
                move |files, dest, mode| callbacks.drop_files(files, dest, mode)
            },
        );
        dnd::autoscroll(&scrolled, gtk4::Orientation::Vertical);

        let lasso = gtk4::Box::builder()
            .css_classes(["linder-lasso"])
            .halign(gtk4::Align::Start)
            .valign(gtk4::Align::Start)
            .can_target(false)
            .visible(false)
            .build();
        let overlay = gtk4::Overlay::new();
        overlay.set_vexpand(true);
        overlay.set_child(Some(&scrolled));
        overlay.add_overlay(&lasso);
        let from_open: Rc<Cell<bool>> = Rc::default();
        let modifiers = track_modifiers(&list, {
            let (selection, open_folder, from_open) =
                (selection.clone(), open_folder.clone(), from_open.clone());
            move || from_open.set(only_open_folder(&selection, &open_folder))
        });
        let sweep: Rc<Cell<Option<Gesture>>> = Rc::default();
        wire_lasso(
            &list,
            &selection,
            &items,
            &overlay,
            &lasso,
            &sweep,
            &open_folder,
        );

        let error = message_label("error");
        let notice = message_label("warning");

        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        content.set_width_request(DEFAULT_WIDTH);
        content.append(&error);
        content.append(&overlay);
        // Below the list, so a notice never moves the rows the user is pointing at.
        content.append(&notice);

        let frame = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        frame.add_css_class("linder-column");
        frame.append(&content);
        frame.append(&resize_handle(&content));

        Self {
            frame,
            list,
            selection,
            store,
            error,
            notice,
            menu,
            edit,
            dir,
            dnd: callbacks,
            sweep,
            modifiers,
            from_open,
            open_folder,
            items,
        }
    }

    /// Makes the column this wide, within the limits dragging keeps to.
    pub fn set_width(&self, width: i32) {
        if let Some(content) = self.frame.first_child() {
            content.set_width_request(width.clamp(MIN_WIDTH, MAX_WIDTH));
        }
    }

    /// Starts editing the name of `entry` in place.
    pub fn start_rename(
        &self,
        entry: &Entry,
        check: impl Fn(&str) -> Option<String> + 'static,
        commit: impl Fn(String) + 'static,
    ) {
        *self.edit.borrow_mut() = Some(Edit {
            location: entry.location.clone(),
            text: entry.display_name.clone(),
            stem: stem_length(&entry.display_name, entry.is_dir_like()),
            error: None,
            check: Rc::new(check),
            commit: Rc::new(commit),
        });
        if let Some(row) = self.row_of(&entry.location) {
            show_editor(&row, &entry.location, &self.edit);
        }
    }

    /// The row widget currently showing `location`, if it is on screen.
    pub fn row_of(&self, location: &Location) -> Option<gtk4::Box> {
        self.items
            .borrow()
            .iter()
            .filter_map(|item| item.upgrade())
            .find(|item| {
                item.item()
                    .and_downcast::<EntryObject>()
                    .is_some_and(|object| &object.location() == location)
            })
            .and_then(|item| item.child().and_downcast::<gtk4::Box>())
    }

    /// What is changing the selection right now.
    pub fn gesture(&self) -> Gesture {
        let extending = self.modifiers.get().intersects(
            gtk4::gdk::ModifierType::CONTROL_MASK | gtk4::gdk::ModifierType::SHIFT_MASK,
        );
        self.sweep.get().unwrap_or(if extending {
            Gesture::Extend
        } else {
            Gesture::Replace
        })
    }

    /// Whether only Ctrl is held: picking items one at a time.
    pub fn is_picking(&self) -> bool {
        let held = self.modifiers.get();
        held.contains(gtk4::gdk::ModifierType::CONTROL_MASK)
            && !held.contains(gtk4::gdk::ModifierType::SHIFT_MASK)
    }

    /// Whether the selection was only the open folder before the last click or key.
    pub fn picked_from_open_folder(&self) -> bool {
        self.from_open.get()
    }

    /// Takes one item out of the selection.
    pub fn unselect_item(&self, location: &Location) {
        if let Some(position) = self.position_of(location) {
            self.selection.unselect_item(position);
        }
    }

    /// Marks the folder whose contents the next column shows, or none.
    pub fn set_open_folder(&self, folder: Option<Location>) {
        *self.open_folder.borrow_mut() = folder;
        for item in self.items.borrow().iter().filter_map(|item| item.upgrade()) {
            if let (Some(object), Some(row)) = (
                item.item().and_downcast::<EntryObject>(),
                item.child().and_downcast::<gtk4::Box>(),
            ) {
                mark_open(&row, &object.location(), &self.open_folder);
            }
        }
    }

    pub fn set_dir(&self, dir: Location) {
        *self.dir.borrow_mut() = Some(dir);
    }

    /// Calls `f` for files dropped on the column or a folder in it.
    pub fn connect_drop(&self, f: dnd::Dropper) {
        *self.dnd.drop.borrow_mut() = Some(f);
    }

    /// Calls `f` when a drag rests on a folder.
    pub fn connect_spring(&self, f: impl Fn(Entry) + 'static) {
        *self.dnd.spring.borrow_mut() = Some(Rc::new(f));
    }

    /// Calls `f` when a row is activated (double click).
    pub fn connect_activate(&self, f: impl Fn(u32) + 'static) {
        self.list.connect_activate(move |_, position| f(position));
    }

    /// The widget to put into the columns container.
    pub fn widget(&self) -> &gtk4::Box {
        &self.frame
    }

    /// Mirrors listing changes into the list model.
    pub fn apply(&self, changes: Vec<ListingChange>, listing: &Listing) {
        // While a small folder is still loading, almost every inserted row lands in the part
        // that is on screen, and one `items_changed` per row makes the list redo its rows each
        // time. One change for the whole batch costs a single pass.
        let only_inserts = changes
            .iter()
            .all(|c| matches!(c, ListingChange::Insert { .. }));
        if only_inserts && changes.len() >= BULK_INSERTS && listing.len() <= BULK_LIMIT {
            let objects: Vec<EntryObject> = listing
                .snapshot()
                .into_iter()
                .map(EntryObject::new)
                .collect();
            self.store.splice(0, self.store.n_items(), &objects);
            return;
        }
        for change in changes {
            match change {
                ListingChange::Reset => {
                    let objects: Vec<EntryObject> = listing
                        .snapshot()
                        .into_iter()
                        .map(EntryObject::new)
                        .collect();
                    self.store.remove_all();
                    self.store.extend_from_slice(&objects);
                }
                ListingChange::Insert { index, entry } => {
                    self.store.insert(index as u32, &EntryObject::new(entry));
                }
                ListingChange::Remove { index } => self.store.remove(index as u32),
                ListingChange::Update { index, entry } => {
                    let position = index as u32;
                    if let Some(object) = self.store.item(position).and_downcast::<EntryObject>() {
                        object.set_entry(entry);
                        self.store.items_changed(position, 1, 1);
                    }
                }
                _ => tracing::warn!("ignoring a listing change this version does not know"),
            }
        }
        tracing::debug!(items = self.store.n_items(), "column updated");
    }

    /// The positions of everything selected, in order.
    fn selected_positions(&self) -> Vec<u32> {
        let bitset = self.selection.selection();
        (0..bitset.size()).map(|i| bitset.nth(i as u32)).collect()
    }

    /// Everything selected, in list order.
    pub fn selected_entries(&self) -> Vec<Entry> {
        self.selected_positions()
            .into_iter()
            .filter_map(|position| self.store.item(position).and_downcast::<EntryObject>())
            .map(|object| object.entry())
            .collect()
    }

    /// The selected entry, if exactly one is selected.
    pub fn selected_entry(&self) -> Option<Entry> {
        let mut selected = self.selected_entries();
        (selected.len() == 1).then(|| selected.remove(0))
    }

    /// The selected position, if exactly one is selected.
    pub fn selected_position(&self) -> Option<u32> {
        match self.selected_positions().as_slice() {
            [only] => Some(*only),
            _ => None,
        }
    }

    /// The locations of everything selected.
    pub fn selected_locations(&self) -> Vec<Location> {
        self.selected_entries()
            .into_iter()
            .map(|entry| entry.location)
            .collect()
    }

    /// Selects these locations as well, without scrolling or moving focus.
    pub fn select_locations_silently(&self, locations: &[Location]) {
        for location in locations {
            if let Some(position) = self.position_of(location) {
                self.selection.select_item(position, false);
            }
        }
    }

    /// The position of the entry with this location.
    pub fn position_of(&self, location: &Location) -> Option<u32> {
        (0..self.store.n_items()).find(|&position| {
            self.store
                .item(position)
                .and_downcast::<EntryObject>()
                .is_some_and(|object| &object.location() == location)
        })
    }

    /// Selects a position, scrolls it into view and moves focus to it.
    pub fn select_position(&self, position: u32) {
        self.list.scroll_to(
            position,
            gtk4::ListScrollFlags::SELECT | gtk4::ListScrollFlags::FOCUS,
            None,
        );
        // `FOCUS` only moves the list's cursor; make sure keyboard focus follows.
        self.list.grab_focus();
    }

    /// Scrolls a position into view and selects it, without moving keyboard focus.
    pub fn reveal(&self, position: u32) {
        self.list
            .scroll_to(position, gtk4::ListScrollFlags::SELECT, None);
    }

    /// Clears the selection.
    pub fn unselect(&self) {
        self.selection.unselect_all();
    }

    /// Calls `f` when the user right-clicks a row.
    pub fn connect_context_menu(
        &self,
        f: impl Fn(Option<Entry>, gtk4::Widget, f64, f64) + 'static,
    ) {
        *self.menu.borrow_mut() = Some(Rc::new(f));
    }

    /// Whether keyboard focus is somewhere in this column.
    pub fn has_focus(&self) -> bool {
        self.frame
            .state_flags()
            .contains(gtk4::StateFlags::FOCUS_WITHIN)
    }

    /// Moves keyboard focus into the list.
    /// Names the column for screen readers, after the folder it shows.
    pub fn set_accessible_name(&self, name: &str) {
        crate::a11y::label(&self.list, name);
    }

    pub fn focus(&self) {
        self.list.grab_focus();
    }

    /// Calls `f` whenever the selection changes (including when the selected item moves or
    /// disappears).
    pub fn connect_selection_changed(&self, f: impl Fn() + 'static) {
        self.selection.connect_selection_changed(move |_, _, _| f());
    }

    /// Calls `f` whenever keyboard focus enters this column.
    pub fn connect_focus_enter(&self, f: impl Fn() + 'static) {
        let controller = gtk4::EventControllerFocus::new();
        controller.connect_enter(move |_| f());
        self.frame.add_controller(controller);
    }

    /// Shows a message about this column's directory (for example that it could not be read).
    pub fn show_error(&self, message: &str) {
        self.error.set_text(message);
        self.error.set_visible(true);
    }

    /// Shows a short-lived notice about the last action in this column.
    pub fn show_notice(&self, message: &str) {
        self.notice.set_text(message);
        self.notice.set_visible(true);
    }

    /// Hides the notice.
    pub fn clear_notice(&self) {
        self.notice.set_visible(false);
    }
}

fn message_label(css_class: &str) -> gtk4::Label {
    gtk4::Label::builder()
        .wrap(true)
        .xalign(0.0)
        .margin_start(12)
        .margin_end(12)
        .margin_top(8)
        .margin_bottom(8)
        .css_classes([css_class])
        .visible(false)
        .build()
}

/// A thin grab area that resizes `content` when dragged horizontally.
fn resize_handle(content: &gtk4::Box) -> gtk4::Box {
    let handle = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    handle.set_width_request(HANDLE_WIDTH);
    handle.set_cursor_from_name(Some("col-resize"));
    let line = gtk4::Separator::new(gtk4::Orientation::Vertical);
    line.set_halign(gtk4::Align::Center);
    line.set_vexpand(true);
    handle.append(&line);

    // The handle moves while it is dragged, so positions are measured in the window's
    // coordinates, which stay put.
    let start_x = Rc::new(Cell::new(0.0));
    let start_width = Rc::new(Cell::new(DEFAULT_WIDTH));
    let drag = gtk4::GestureDrag::new();
    drag.connect_drag_begin({
        let (handle, content) = (handle.clone(), content.clone());
        let (start_x, start_width) = (start_x.clone(), start_width.clone());
        move |_, x, y| {
            start_x.set(window_x(&handle, x, y));
            start_width.set(content.width_request());
        }
    });
    drag.connect_drag_update({
        let (handle, content) = (handle.clone(), content.clone());
        move |gesture, offset_x, offset_y| {
            let Some((x, y)) = gesture.start_point() else {
                return;
            };
            let now = window_x(&handle, x + offset_x, y + offset_y);
            let width = start_width.get() + (now - start_x.get()).round() as i32;
            content.set_width_request(width.clamp(MIN_WIDTH, MAX_WIDTH));
        }
    });
    handle.add_controller(drag);
    handle
}

/// The window-relative x coordinate of a point given in `widget`'s coordinates.
fn window_x(widget: &gtk4::Box, x: f64, y: f64) -> f64 {
    let point = gtk4::graphene::Point::new(x as f32, y as f32);
    widget
        .root()
        .and_then(|root| widget.compute_point(root.upcast_ref::<gtk4::Widget>(), &point))
        .map_or(x, |p| f64::from(p.x()))
}

fn build_row() -> gtk4::Box {
    let icon = gtk4::Image::new();
    let label = gtk4::Label::builder()
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(pango::EllipsizeMode::End)
        .build();
    let link_badge = gtk4::Image::from_icon_name("external-link-symbolic");
    let chevron = gtk4::Image::from_icon_name("go-next-symbolic");
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let editor = gtk4::Entry::builder().visible(false).build();
    editor.add_css_class("linder-rename");
    let error = message_label("error");
    error.set_margin_start(0);
    error.set_margin_end(0);
    let name = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    name.set_hexpand(true);
    name.append(&label);
    name.append(&editor);
    name.append(&error);
    row.append(&icon);
    row.append(&name);
    row.append(&link_badge);
    row.append(&chevron);
    row
}

fn bind_row(row: &gtk4::Box, entry: &Entry) {
    let icon = row.first_child().and_downcast::<gtk4::Image>();
    let name = icon.as_ref().and_then(|w| w.next_sibling());
    let label = name.as_ref().and_then(|w| w.first_child());
    let badge = name.as_ref().and_then(|w| w.next_sibling());
    let chevron = badge.as_ref().and_then(|w| w.next_sibling());
    let (Some(icon), Some(label), Some(badge), Some(chevron)) = (
        icon,
        label.and_downcast::<gtk4::Label>(),
        badge.and_downcast::<gtk4::Image>(),
        chevron.and_downcast::<gtk4::Image>(),
    ) else {
        return;
    };

    icon.set_from_gicon(&crate::icons::themed(&icon_names(entry)));
    label.set_text(&entry.display_name);
    chevron.set_visible(entry.is_dir_like());

    match &entry.kind {
        EntryKind::Symlink(link) => {
            badge.set_visible(true);
            let tooltip = match (&link.target, link.broken) {
                (_, true) => crate::i18n::tr("Broken link: its target does not exist"),
                (Some(target), false) => {
                    format!("{} {}", crate::i18n::tr("Link to"), target.display())
                }
                (None, false) => crate::i18n::tr("Link"),
            };
            row.set_tooltip_text(Some(&tooltip));
        }
        _ => {
            badge.set_visible(false);
            row.set_tooltip_text(None);
        }
    }
}

/// Remembers which modifiers the last press in the list had.
fn track_modifiers(
    list: &gtk4::ListView,
    before: impl Fn() + 'static,
) -> Rc<Cell<gtk4::gdk::ModifierType>> {
    // Runs ahead of the list, which has not changed the selection yet.
    let before = Rc::new(before);
    let held = Rc::new(Cell::new(gtk4::gdk::ModifierType::empty()));
    let click = gtk4::GestureClick::builder()
        .button(1)
        .propagation_phase(gtk4::PropagationPhase::Capture)
        .build();
    click.connect_pressed({
        let (held, before) = (held.clone(), before.clone());
        move |gesture, _, _, _| {
            held.set(gesture.current_event_state());
            before();
        }
    });
    list.add_controller(click);
    let keys = gtk4::EventControllerKey::new();
    keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
    keys.connect_key_pressed({
        let held = held.clone();
        move |_, _, _, state| {
            held.set(state);
            before();
            gtk4::glib::Propagation::Proceed
        }
    });
    list.add_controller(keys);
    held
}

/// Whether the selection is the open folder and nothing else.
fn only_open_folder(selection: &gtk4::MultiSelection, open: &Dir) -> bool {
    let selected = selection.selection();
    selected.size() == 1
        && selection
            .item(selected.nth(0))
            .and_downcast::<EntryObject>()
            .is_some_and(|object| open.borrow().as_ref() == Some(&object.location()))
}

/// The open folder stands out quietly, apart from the selection.
fn mark_open(row: &gtk4::Box, location: &Location, open: &Dir) {
    if open.borrow().as_ref() == Some(location) {
        row.add_css_class("linder-open-folder");
    } else {
        row.remove_css_class("linder-open-folder");
    }
}

/// The bound row at each position, with its bounds inside `list`.
fn visible_rows(items: &RowRegistry, list: &gtk4::ListView) -> Vec<(u32, gtk4::graphene::Rect)> {
    items
        .borrow()
        .iter()
        .filter_map(|item| item.upgrade())
        .filter(|item| item.item().is_some())
        .filter_map(|item| {
            let bounds = item.child()?.compute_bounds(list)?;
            Some((item.position(), bounds))
        })
        .collect()
}

type RowRegistry = Rc<RefCell<Vec<gtk4::glib::WeakRef<gtk4::ListItem>>>>;

/// Selecting by dragging a rectangle over empty space, with the selection following the
/// rectangle as it moves. A plain click on empty space clears the selection.
fn wire_lasso(
    list: &gtk4::ListView,
    selection: &gtk4::MultiSelection,
    items: &RowRegistry,
    overlay: &gtk4::Overlay,
    lasso: &gtk4::Box,
    sweep: &Rc<Cell<Option<Gesture>>>,
    open_folder: &Dir,
) {
    let held: Rc<RefCell<Vec<u32>>> = Rc::default();
    let drag = gtk4::GestureDrag::builder()
        .button(1)
        .propagation_phase(gtk4::PropagationPhase::Capture)
        .build();
    drag.connect_drag_begin({
        let (list, selection, items, held, sweep, open_folder) = (
            list.clone(),
            selection.clone(),
            items.clone(),
            held.clone(),
            sweep.clone(),
            open_folder.clone(),
        );
        move |gesture, x, y| {
            let point = gtk4::graphene::Point::new(x as f32, y as f32);
            if visible_rows(&items, &list)
                .iter()
                .any(|(_, bounds)| bounds.contains_point(&point))
            {
                // A click on a row is the list's own business.
                gesture.set_state(gtk4::EventSequenceState::Denied);
                return;
            }
            // The keyboard goes where the pointer is selecting. Without this, Delete, Copy
            // and Quick Look would act on whatever the previous column has selected.
            list.grab_focus();
            sweep.set(Some(Gesture::Sweeping));
            let extend = gesture.current_event_state().intersects(
                gtk4::gdk::ModifierType::CONTROL_MASK | gtk4::gdk::ModifierType::SHIFT_MASK,
            );
            let bitset = selection.selection();
            // As with Ctrl-click: a selection that is only the open folder is where one is,
            // not something picked, so the sweep does not add to it.
            let only_open = bitset.size() == 1
                && selection
                    .item(bitset.nth(0))
                    .and_downcast::<EntryObject>()
                    .is_some_and(|object| {
                        open_folder.borrow().as_ref() == Some(&object.location())
                    });
            *held.borrow_mut() = if extend && !only_open {
                (0..bitset.size()).map(|i| bitset.nth(i as u32)).collect()
            } else {
                selection.unselect_all();
                Vec::new()
            };
        }
    });
    drag.connect_drag_update({
        let (list, selection, items, overlay, lasso) = (
            list.clone(),
            selection.clone(),
            items.clone(),
            overlay.clone(),
            lasso.clone(),
        );
        move |gesture, dx, dy| {
            let Some((sx, sy)) = gesture.start_point() else {
                return;
            };
            let (x0, y0) = (sx.min(sx + dx) as f32, sy.min(sy + dy) as f32);
            let (width, height) = (dx.abs() as f32, dy.abs() as f32);
            let rect = gtk4::graphene::Rect::new(x0, y0, width, height);
            let selected = gtk4::Bitset::new_empty();
            for position in held.borrow().iter() {
                selected.add(*position);
            }
            for (position, bounds) in visible_rows(&items, &list) {
                if bounds.intersection(&rect).is_some() {
                    selected.add(position);
                }
            }
            let mask = gtk4::Bitset::new_range(0, selection.n_items());
            selection.set_selection(&selected, &mask);
            if let Some(corner) = list.compute_point(&overlay, &gtk4::graphene::Point::new(x0, y0))
            {
                lasso.set_margin_start(corner.x() as i32);
                lasso.set_margin_top(corner.y() as i32);
                lasso.set_size_request(width as i32, height as i32);
                lasso.set_visible(true);
            }
        }
    });
    drag.connect_drag_end({
        let (list, lasso, selection, sweep) = (
            list.clone(),
            lasso.clone(),
            selection.clone(),
            sweep.clone(),
        );
        move |_, _, _| {
            lasso.set_visible(false);
            // The sweep is over: say once more what is selected, so that it is acted on.
            if sweep.get().is_some() {
                sweep.set(Some(Gesture::Swept));
                selection.selection_changed(0, selection.n_items());
                sweep.set(None);
                // Arrow keys then go on from what was caught.
                let caught = selection.selection();
                if !caught.is_empty() {
                    list.scroll_to(caught.nth(0), gtk4::ListScrollFlags::FOCUS, None);
                }
            }
        }
    });
    list.add_controller(drag);
}

/// The label, text field and message of a row.
fn name_widgets(row: &gtk4::Box) -> Option<(gtk4::Label, gtk4::Entry, gtk4::Label)> {
    let name = row.first_child()?.next_sibling()?;
    let label = name.first_child()?;
    let editor = label.next_sibling()?;
    let error = editor.next_sibling()?;
    Some((
        label.downcast().ok()?,
        editor.downcast().ok()?,
        error.downcast().ok()?,
    ))
}

/// Shows the text field if this row's entry is the one being renamed, the label otherwise.
fn show_editor(row: &gtk4::Box, location: &Location, edit: &EditState) {
    let Some((label, editor, error)) = name_widgets(row) else {
        return;
    };
    // Copied out first: setting the text runs the `changed` handler, which borrows again.
    let state = edit
        .borrow()
        .as_ref()
        .filter(|e| &e.location == location)
        .map(|e| (e.text.clone(), e.stem, e.error.clone()));
    label.set_visible(state.is_none());
    editor.set_visible(state.is_some());
    error.set_visible(false);
    let Some((text, stem, message)) = state else {
        return;
    };
    editor.set_text(&text);
    if let Some(message) = message {
        error.set_text(&message);
        error.set_visible(true);
    }
    let editor = editor.downgrade();
    // After the list has finished moving focus around for the selection.
    gtk4::glib::idle_add_local_once(move || {
        if let Some(editor) = editor.upgrade() {
            editor.grab_focus_without_selecting();
            editor.select_region(0, stem);
        }
    });
}

/// Ends editing. A name is applied only if it changed and passes the check.
fn finish_edit(row: &gtk4::Box, edit: &EditState, apply: bool) {
    let taken = edit.borrow_mut().take();
    if let Some((label, editor, error)) = name_widgets(row) {
        editor.set_visible(false);
        error.set_visible(false);
        label.set_visible(true);
        if let Some(state) = taken
            && apply
        {
            let name = editor.text().to_string();
            if name != label.text() && (state.check)(&name).is_none() {
                (state.commit)(name);
            }
        }
    }
}

/// Connects a new row's text field: Enter applies, Escape cancels, leaving it applies.
fn wire_editor(row: &gtk4::Box, item: &gtk4::ListItem, edit: &EditState) {
    let Some((_, editor, error)) = name_widgets(row) else {
        return;
    };
    let item = item.downgrade();
    let edits_this = {
        let edit = edit.clone();
        Rc::new(move || {
            let location = item
                .upgrade()
                .and_then(|item| item.item().and_downcast::<EntryObject>())
                .map(|object| object.location());
            edit.borrow()
                .as_ref()
                .is_some_and(|e| Some(&e.location) == location.as_ref())
        })
    };
    editor.connect_changed({
        let (edit, edits_this, error) = (edit.clone(), edits_this.clone(), error.clone());
        move |editor| {
            if edits_this()
                && let Some(state) = edit.borrow_mut().as_mut()
                && state.text != editor.text()
            {
                state.text = editor.text().to_string();
                state.error = None;
                error.set_visible(false);
            }
        }
    });
    editor.connect_activate({
        let (edit, edits_this, error) = (edit.clone(), edits_this.clone(), error.clone());
        let row = row.downgrade();
        move |editor| {
            let Some(row) = row.upgrade() else { return };
            if !edits_this() {
                return;
            }
            let check = edit.borrow().as_ref().map(|e| e.check.clone());
            let unchanged = name_widgets(&row).is_some_and(|w| w.0.text() == editor.text());
            match check.and_then(|check| check(&editor.text())) {
                Some(message) if !unchanged => {
                    error.set_text(&message);
                    error.set_visible(true);
                    if let Some(state) = edit.borrow_mut().as_mut() {
                        state.error = Some(message);
                    }
                }
                _ => {
                    finish_edit(&row, &edit, true);
                    row.parent().map(|cell| cell.grab_focus());
                }
            }
        }
    });
    let keys = gtk4::EventControllerKey::new();
    keys.connect_key_pressed({
        let edit = edit.clone();
        let row = row.downgrade();
        move |_, key, _, _| {
            if key != gtk4::gdk::Key::Escape {
                return gtk4::glib::Propagation::Proceed;
            }
            if let Some(row) = row.upgrade() {
                finish_edit(&row, &edit, false);
                row.parent().map(|cell| cell.grab_focus());
            }
            gtk4::glib::Propagation::Stop
        }
    });
    editor.add_controller(keys);
    let focus = gtk4::EventControllerFocus::new();
    focus.connect_leave({
        let (edit, row) = (edit.clone(), row.downgrade());
        move |controller| {
            let (edit, row, edits_this) = (edit.clone(), row.clone(), edits_this.clone());
            let editor = controller.widget();
            gtk4::glib::idle_add_local_once(move || {
                let (Some(row), Some(editor)) = (row.upgrade(), editor) else {
                    return;
                };
                // Switching windows keeps the field as the window's focus widget.
                let still_focused = editor
                    .root()
                    .and_then(|root| root.focus())
                    .is_some_and(|focus| focus.is_ancestor(&editor));
                if !still_focused && editor.is_mapped() && edits_this() {
                    finish_edit(&row, &edit, true);
                }
            });
        }
    });
    editor.add_controller(focus);
}

/// Themed icon names for an entry, most specific first: a folder, a warning for a broken link,
/// or the icon of the file's content type (the bundled theme has one for the common types and
/// falls back to a generic document).
pub(crate) fn icon_names(entry: &Entry) -> Vec<String> {
    match &entry.kind {
        EntryKind::Dir => vec!["folder".to_owned()],
        EntryKind::Symlink(link) if link.broken => vec!["dialog-warning".to_owned()],
        EntryKind::Symlink(link) if link.points_to_dir => vec!["folder".to_owned()],
        EntryKind::File | EntryKind::Symlink(_) => mime::icon_names(entry.content_type.as_deref()),
        EntryKind::Special => vec!["text-x-generic".to_owned()],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use linder_core::SymlinkInfo;

    fn entry(kind: EntryKind) -> Entry {
        Entry::new(Location::local("/x"), kind)
    }
    fn link(broken: bool, points_to_dir: bool) -> EntryKind {
        EntryKind::Symlink(SymlinkInfo {
            target: None,
            broken,
            points_to_dir,
        })
    }

    #[test]
    fn renaming_selects_the_name_without_its_extension() {
        assert_eq!(stem_length("photo.final.jpg", false), 11);
        assert_eq!(stem_length(".bashrc", false), 7);
        assert_eq!(stem_length("my.folder", true), 9);
        assert_eq!(stem_length("é.txt", false), 1);
    }

    #[test]
    fn icons_follow_the_kind_of_entry() {
        assert_eq!(icon_names(&entry(EntryKind::Dir)), ["folder"]);
        assert_eq!(icon_names(&entry(link(false, true))), ["folder"]);
        assert_eq!(icon_names(&entry(link(true, false))), ["dialog-warning"]);
        assert_eq!(icon_names(&entry(EntryKind::Special)), ["text-x-generic"]);
        assert_eq!(icon_names(&entry(EntryKind::File)), ["text-x-generic"]);
    }

    #[test]
    fn files_get_the_icon_of_their_content_type() {
        let mut png = entry(EntryKind::File);
        png.content_type = Some("image/png".into());
        assert_eq!(icon_names(&png)[0], "image-png");
        let mut linked = entry(link(false, false));
        linked.content_type = Some("application/pdf".into());
        assert_eq!(icon_names(&linked)[0], "application-pdf");
    }
}
