// SPDX-License-Identifier: GPL-3.0-or-later
//! One Miller column: a virtualized list of a directory's entries, with a drag handle on its
//! right edge to resize it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{gio, pango};
use linder_core::{Entry, EntryKind, Listing, ListingChange, Location, mime};

use crate::entry_object::EntryObject;

/// Width of a new column, in pixels.
pub const DEFAULT_WIDTH: i32 = 240;
/// Narrowest a column can be dragged.
pub const MIN_WIDTH: i32 = 160;
/// Widest a column can be dragged.
pub const MAX_WIDTH: i32 = 600;
/// Width of the grab area between two columns.
const HANDLE_WIDTH: i32 = 7;

/// Called when the user right-clicks a row: the row's entry, the row widget and the click
/// position inside it.
type MenuCallback = Rc<dyn Fn(Entry, gtk4::Widget, f64, f64)>;

/// A column showing one directory. Cloning gives another handle to the same widgets.
#[derive(Clone)]
pub struct Column {
    frame: gtk4::Box,
    list: gtk4::ListView,
    selection: gtk4::SingleSelection,
    store: gio::ListStore,
    error: gtk4::Label,
    notice: gtk4::Label,
    menu: Rc<RefCell<Option<MenuCallback>>>,
}

impl Column {
    /// Creates an empty column.
    pub fn new() -> Self {
        let store = gio::ListStore::new::<EntryObject>();
        // Nothing is selected until the user (or a key press) selects something: an automatic
        // selection would open folder after folder.
        let selection = gtk4::SingleSelection::builder()
            .model(&store)
            .autoselect(false)
            .can_unselect(true)
            .build();

        let menu: Rc<RefCell<Option<MenuCallback>>> = Rc::new(RefCell::new(None));
        let factory = gtk4::SignalListItemFactory::new();
        factory.connect_setup({
            let menu = menu.clone();
            move |_, item| {
                let Some(item) = item.downcast_ref::<gtk4::ListItem>() else {
                    return;
                };
                let row = build_row();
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
                            callback(entry, row.clone().upcast(), x, y);
                        }
                    }
                });
                row.add_controller(click);
                item.set_child(Some(&row));
            }
        });
        factory.connect_bind(|_, item| {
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
        });

        let list = gtk4::ListView::new(Some(selection.clone()), Some(factory));
        let scrolled = gtk4::ScrolledWindow::builder()
            .child(&list)
            .vexpand(true)
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .build();

        let error = message_label("error");
        let notice = message_label("warning");

        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        content.set_width_request(DEFAULT_WIDTH);
        content.append(&error);
        content.append(&scrolled);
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
        }
    }

    /// The widget to put into the columns container.
    pub fn widget(&self) -> &gtk4::Box {
        &self.frame
    }

    /// Mirrors listing changes into the list model.
    pub fn apply(&self, changes: Vec<ListingChange>, listing: &Listing) {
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

    /// The selected entry, if any.
    pub fn selected_entry(&self) -> Option<Entry> {
        self.selection
            .selected_item()
            .and_downcast::<EntryObject>()
            .map(|object| object.entry())
    }

    /// The selected entry's location, if any.
    pub fn selected_location(&self) -> Option<Location> {
        self.selection
            .selected_item()
            .and_downcast::<EntryObject>()
            .map(|object| object.location())
    }

    /// The selected position, if any.
    pub fn selected_position(&self) -> Option<u32> {
        match self.selection.selected() {
            gtk4::INVALID_LIST_POSITION => None,
            position => Some(position),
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

    /// Selects a position without scrolling or moving focus.
    pub fn select_silently(&self, position: u32) {
        self.selection.set_selected(position);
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
        self.selection.set_selected(gtk4::INVALID_LIST_POSITION);
    }

    /// Calls `f` when the user right-clicks a row.
    pub fn connect_context_menu(&self, f: impl Fn(Entry, gtk4::Widget, f64, f64) + 'static) {
        *self.menu.borrow_mut() = Some(Rc::new(f));
    }

    /// Moves keyboard focus into the list.
    pub fn focus(&self) {
        self.list.grab_focus();
    }

    /// Calls `f` whenever the selection changes (including when the selected item moves or
    /// disappears).
    pub fn connect_selection_changed(&self, f: impl Fn() + 'static) {
        self.selection.connect_selected_notify(move |_| f());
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
    row.append(&icon);
    row.append(&label);
    row.append(&link_badge);
    row.append(&chevron);
    row
}

fn bind_row(row: &gtk4::Box, entry: &Entry) {
    let icon = row.first_child().and_downcast::<gtk4::Image>();
    let label = icon.as_ref().and_then(|w| w.next_sibling());
    let badge = label.as_ref().and_then(|w| w.next_sibling());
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

/// Themed icon names for an entry, most specific first: a folder, a warning for a broken link,
/// or the icon of the file's content type (the bundled theme has one for the common types and
/// falls back to a generic document).
fn icon_names(entry: &Entry) -> Vec<String> {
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
