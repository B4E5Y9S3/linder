// SPDX-License-Identifier: GPL-3.0-or-later
//! The sidebar: Favorites (standard folders and pinned folders) and Locations (the computer,
//! mounted drives and the trash).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use linder_core::Location;
use linder_core::backend::Volume;
use linder_core::paths::{Favorite, FavoriteKind};

use crate::dnd;
use crate::i18n::tr;
use crate::menu;

type OpenHandler = Rc<dyn Fn(Location)>;
type EjectHandler = Rc<dyn Fn(String)>;

#[derive(Default)]
struct State {
    favorites: Vec<Favorite>,
    pins: Vec<Location>,
    volumes: Vec<Volume>,
    /// The location whose row is highlighted.
    current: Option<Location>,
    /// Set where the trash has no business, as in the file picker.
    without_trash: bool,
}

struct Inner {
    root: gtk4::ScrolledWindow,
    list: gtk4::ListBox,
    state: RefCell<State>,
    /// What each row of the list opens, by row index (headers open nothing).
    targets: RefCell<Vec<Option<Location>>>,
    on_open: RefCell<Option<OpenHandler>>,
    on_eject: RefCell<Option<EjectHandler>>,
    on_mount: RefCell<Option<EjectHandler>>,
    on_server: RefCell<Option<Rc<dyn Fn()>>>,
    /// Where the "Connect to Server…" row is.
    server_row: Cell<i32>,
    /// The row of each drive, by name: a drive's id changes when it is mounted.
    drive_rows: RefCell<Vec<(String, gtk4::ListBoxRow)>>,
    /// Drives that have just appeared, to fade in.
    fresh: RefCell<Vec<String>>,
    /// The rows of drives that are not mounted, with their ids.
    unmounted: RefCell<Vec<(i32, String)>>,
    on_unpin: RefCell<Option<OpenHandler>>,
    on_drop: RefCell<Option<dnd::Dropper>>,
}

/// The sidebar widget. Cloning gives another handle to the same sidebar.
#[derive(Clone)]
pub struct Sidebar {
    inner: Rc<Inner>,
}

impl Sidebar {
    /// Creates an empty sidebar (it already offers the computer and the trash).
    pub fn new() -> Self {
        let list = gtk4::ListBox::builder()
            .selection_mode(gtk4::SelectionMode::Single)
            .build();
        crate::a11y::label(&list, &tr("Sidebar"));
        let root = gtk4::ScrolledWindow::builder()
            .child(&list)
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vexpand(true)
            .width_request(170)
            .css_classes(["linder-sidebar"])
            .build();
        let inner = Rc::new(Inner {
            root,
            list,
            state: RefCell::new(State::default()),
            targets: RefCell::new(Vec::new()),
            on_open: RefCell::new(None),
            on_eject: RefCell::new(None),
            on_mount: RefCell::new(None),
            on_server: RefCell::new(None),
            server_row: Cell::new(-1),
            unmounted: RefCell::default(),
            drive_rows: RefCell::default(),
            fresh: RefCell::default(),
            on_unpin: RefCell::new(None),
            on_drop: RefCell::new(None),
        });

        // `row-activated` only fires for clicks and Enter, never for selections we make
        // ourselves, so highlighting the current place cannot navigate.
        let weak = Rc::downgrade(&inner);
        inner.list.connect_row_activated(move |_, row| {
            let Some(inner) = weak.upgrade() else { return };
            let target = inner
                .targets
                .borrow()
                .get(row.index() as usize)
                .cloned()
                .flatten();
            let handler = inner.on_open.borrow().clone();
            if let (Some(target), Some(handler)) = (target, handler) {
                handler(target);
            }
            let server = inner.on_server.borrow().clone();
            if row.index() == inner.server_row.get()
                && let Some(server) = server
            {
                server();
            }
            let id = inner
                .unmounted
                .borrow()
                .iter()
                .find(|(at, _)| *at == row.index())
                .map(|(_, id)| id.clone());
            let mount = inner.on_mount.borrow().clone();
            if let (Some(id), Some(mount)) = (id, mount) {
                mount(id);
            }
        });

        let sidebar = Self { inner };
        sidebar.rebuild();
        sidebar
    }

    /// The widget to put into a window.
    pub fn widget(&self) -> &gtk4::ScrolledWindow {
        &self.inner.root
    }

    /// Sets the standard folders that exist.
    pub fn set_favorites(&self, favorites: Vec<Favorite>) {
        self.inner.state.borrow_mut().favorites = favorites;
        self.rebuild();
    }

    /// Leaves the trash out from the next rebuild on; call before filling the sidebar.
    pub fn hide_trash(&self) {
        self.inner.state.borrow_mut().without_trash = true;
    }

    /// Sets the pinned folders.
    pub fn set_pins(&self, pins: Vec<Location>) {
        self.inner.state.borrow_mut().pins = pins;
        self.rebuild();
    }

    /// Calls `f` with a volume's id when the user opens a drive that is not mounted.
    pub fn connect_mount(&self, f: impl Fn(String) + 'static) {
        *self.inner.on_mount.borrow_mut() = Some(Rc::new(f));
    }

    /// Calls `f` when the user asks to connect to a server.
    pub fn connect_server(&self, f: impl Fn() + 'static) {
        *self.inner.on_server.borrow_mut() = Some(Rc::new(f));
    }

    /// Sets the drives and devices.
    pub fn set_volumes(&self, volumes: Vec<Volume>) {
        let before: Vec<String> = self
            .inner
            .drive_rows
            .borrow()
            .iter()
            .map(|(name, _)| name.clone())
            .collect();
        // Nothing fades when the list is first filled.
        if !before.is_empty() {
            *self.inner.fresh.borrow_mut() = volumes
                .iter()
                .map(|v| v.name.clone())
                .filter(|name| !before.contains(name))
                .collect();
        }
        let mut leaving = false;
        for (name, row) in self.inner.drive_rows.borrow().iter() {
            if !volumes.iter().any(|v| v.name == *name) {
                row.add_css_class("linder-gone");
                leaving = true;
            }
        }
        self.inner.state.borrow_mut().volumes = volumes;
        if leaving {
            // Rebuilt from the newest list once the fade is over.
            let sidebar = self.clone();
            let delay = std::time::Duration::from_millis(u64::from(crate::motion::DURATION_MS));
            glib::timeout_add_local_once(delay, move || sidebar.rebuild());
        } else {
            self.rebuild();
        }
    }

    /// Whether the current place is on the drive with this id.
    pub fn is_on(&self, id: &str) -> bool {
        let state = self.inner.state.borrow();
        let here = state.current.as_ref().and_then(Location::local_path);
        state
            .volumes
            .iter()
            .filter(|v| v.id == id)
            .filter_map(|v| v.location.as_ref()?.local_path())
            .any(|root| here.is_some_and(|here| here.starts_with(root)))
    }

    /// Highlights the row that opens `location`, if there is one.
    pub fn set_current(&self, location: Option<Location>) {
        self.inner.state.borrow_mut().current = location;
        self.select_current();
    }

    /// Moves keyboard focus to the sidebar: to the row of the current place if it has one.
    pub fn focus(&self) {
        match self.inner.list.selected_row() {
            Some(row) => {
                row.grab_focus();
            }
            None => {
                self.inner.list.grab_focus();
            }
        }
    }

    /// Whether the keyboard focus is somewhere in the sidebar.
    pub fn has_focus(&self) -> bool {
        self.inner
            .root
            .state_flags()
            .contains(gtk4::StateFlags::FOCUS_WITHIN)
    }

    /// Calls `f` when the user opens a row.
    /// Calls `f` for files dropped on a place.
    pub fn connect_drop(&self, f: dnd::Dropper) {
        *self.inner.on_drop.borrow_mut() = Some(f);
    }

    pub fn connect_open(&self, f: impl Fn(Location) + 'static) {
        *self.inner.on_open.borrow_mut() = Some(Rc::new(f));
    }

    /// Calls `f` with a volume's id when the user presses its eject button.
    pub fn connect_eject(&self, f: impl Fn(String) + 'static) {
        *self.inner.on_eject.borrow_mut() = Some(Rc::new(f));
    }

    /// Calls `f` when the user removes a pinned folder from the sidebar.
    pub fn connect_unpin(&self, f: impl Fn(Location) + 'static) {
        *self.inner.on_unpin.borrow_mut() = Some(Rc::new(f));
    }

    fn rebuild(&self) {
        let inner = &self.inner;
        inner.list.remove_all();
        let mut targets: Vec<Option<Location>> = Vec::new();
        let state = inner.state.borrow();
        inner.unmounted.borrow_mut().clear();
        inner.drive_rows.borrow_mut().clear();

        let add_header = |title: String, targets: &mut Vec<Option<Location>>| {
            let label = gtk4::Label::builder().label(title).xalign(0.0).build();
            let row = gtk4::ListBoxRow::builder()
                .child(&label)
                .activatable(false)
                .selectable(false)
                .css_classes(["section-title"])
                .build();
            inner.list.append(&row);
            targets.push(None);
        };

        add_header(tr("Favorites"), &mut targets);
        for favorite in &state.favorites {
            self.add_row(
                &mut targets,
                favorite_icon(favorite.kind),
                &favorite.location.display_name(),
                favorite.location.clone(),
                None,
            );
        }
        for pin in &state.pins {
            let row = self.add_row(
                &mut targets,
                "folder-symbolic",
                &pin.display_name(),
                pin.clone(),
                None,
            );
            self.attach_unpin_menu(&row, pin.clone());
        }

        add_header(tr("Locations"), &mut targets);
        self.add_row(
            &mut targets,
            "drive-harddisk-symbolic",
            &tr("Computer"),
            Location::local("/"),
            None,
        );
        for volume in &state.volumes {
            let eject = volume
                .can_eject
                .then(|| self.eject_button(&volume.id, &volume.name));
            let row = self.add_row_with_themed_icon(&mut targets, volume, eject);
            if inner.fresh.borrow().contains(&volume.name) {
                crate::motion::fade_in(&row);
            }
            inner
                .drive_rows
                .borrow_mut()
                .push((volume.name.clone(), row));
        }
        let server = self.plain_row(
            &gtk4::Image::from_icon_name("network-server-symbolic"),
            &tr("Connect to Server…"),
            None,
        );
        self.inner.list.append(&server);
        inner.server_row.set(server.index());
        targets.push(None);
        if !state.without_trash {
            self.add_row(
                &mut targets,
                "user-trash-symbolic",
                &tr("Trash"),
                Location::trash(),
                None,
            );
        }
        drop(state);
        inner.fresh.borrow_mut().clear();

        *inner.targets.borrow_mut() = targets;
        self.select_current();
    }

    fn add_row(
        &self,
        targets: &mut Vec<Option<Location>>,
        icon_name: &str,
        label: &str,
        location: Location,
        trailing: Option<gtk4::Widget>,
    ) -> gtk4::ListBoxRow {
        let icon = gtk4::Image::from_icon_name(icon_name);
        self.finish_row(targets, icon, label, location, trailing)
    }

    fn add_row_with_themed_icon(
        &self,
        targets: &mut Vec<Option<Location>>,
        volume: &Volume,
        trailing: Option<gtk4::Widget>,
    ) -> gtk4::ListBoxRow {
        // Try the drive's own icon first (monochrome, like the rest of the sidebar), then
        // generic ones the theme has.
        let own = format!("{}-symbolic", volume.icon_name);
        let icon = gtk4::Image::from_gicon(&gio::ThemedIcon::from_names(&[
            own.as_str(),
            "drive-removable-media-symbolic",
            "drive-harddisk-symbolic",
        ]));
        if let Some(location) = volume.location.clone() {
            return self.finish_row(targets, icon, &volume.name, location, trailing);
        }
        // Not mounted: dimmed, and opening it mounts it.
        let row = self.plain_row(&icon, &volume.name, trailing);
        row.add_css_class("linder-unmounted");
        row.set_tooltip_text(Some(&tr("Not mounted. Click to mount.")));
        self.inner.list.append(&row);
        self.inner
            .unmounted
            .borrow_mut()
            .push((row.index(), volume.id.clone()));
        targets.push(None);
        row
    }

    fn plain_row(
        &self,
        icon: &gtk4::Image,
        label: &str,
        trailing: Option<gtk4::Widget>,
    ) -> gtk4::ListBoxRow {
        let content = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        content.append(icon);
        content.append(
            &gtk4::Label::builder()
                .label(label)
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(gtk4::pango::EllipsizeMode::End)
                .build(),
        );
        if let Some(trailing) = trailing {
            content.append(&trailing);
        }
        gtk4::ListBoxRow::builder().child(&content).build()
    }

    fn finish_row(
        &self,
        targets: &mut Vec<Option<Location>>,
        icon: gtk4::Image,
        label: &str,
        location: Location,
        trailing: Option<gtk4::Widget>,
    ) -> gtk4::ListBoxRow {
        let row = self.plain_row(&icon, label, trailing);
        self.inner.list.append(&row);
        dnd::add_target(
            &row,
            {
                let location = location.clone();
                move || dnd::dest_for(&location)
            },
            {
                let weak = Rc::downgrade(&self.inner);
                move |files, dest, mode| {
                    let callback = weak.upgrade().and_then(|i| i.on_drop.borrow().clone());
                    if let Some(callback) = callback {
                        callback(files, dest, mode);
                    }
                }
            },
        );
        targets.push(Some(location));
        row
    }

    fn eject_button(&self, id: &str, name: &str) -> gtk4::Widget {
        let button = gtk4::Button::from_icon_name("media-eject-symbolic");
        button.add_css_class("flat");
        button.add_css_class("eject");
        button.set_valign(gtk4::Align::Center);
        button.set_tooltip_text(Some(&tr("Eject")));
        crate::a11y::label(&button, &format!("{} {name}", tr("Eject")));
        let weak = Rc::downgrade(&self.inner);
        let id = id.to_owned();
        button.connect_clicked(move |_| {
            let Some(inner) = weak.upgrade() else { return };
            let handler = inner.on_eject.borrow().clone();
            if let Some(handler) = handler {
                handler(id.clone());
            }
        });
        button.upcast()
    }

    fn attach_unpin_menu(&self, row: &gtk4::ListBoxRow, pin: Location) {
        let weak = Rc::downgrade(&self.inner);
        let row_widget: gtk4::Widget = row.clone().upcast();
        // The same menu for the mouse and the keyboard.
        let show = Rc::new(move |x: f64, y: f64| {
            let (weak, pin) = (weak.clone(), pin.clone());
            let remove = menu::Item::action(tr("Remove from Sidebar"), move || {
                let Some(inner) = weak.upgrade() else { return };
                let handler = inner.on_unpin.borrow().clone();
                if let Some(handler) = handler {
                    handler(pin.clone());
                }
            });
            menu::show(&row_widget, x, y, vec![remove]);
        });
        let click = gtk4::GestureClick::builder().button(3).build();
        click.connect_pressed({
            let show = show.clone();
            move |gesture, _, x, y| {
                gesture.set_state(gtk4::EventSequenceState::Claimed);
                show(x, y);
            }
        });
        row.add_controller(click);
        // Menu key and Shift+F10, as in the columns.
        let keys = gtk4::EventControllerKey::new();
        keys.connect_key_pressed(move |_, key, _, state| {
            let menu_key = key == gtk4::gdk::Key::Menu
                || (key == gtk4::gdk::Key::F10
                    && state.contains(gtk4::gdk::ModifierType::SHIFT_MASK));
            if menu_key {
                show(24.0, 20.0);
            }
            if menu_key {
                gtk4::glib::Propagation::Stop
            } else {
                gtk4::glib::Propagation::Proceed
            }
        });
        row.add_controller(keys);
    }

    fn select_current(&self) {
        let inner = &self.inner;
        let current = inner.state.borrow().current.clone();
        let index = current.and_then(|current| {
            inner
                .targets
                .borrow()
                .iter()
                .position(|target| target.as_ref() == Some(&current))
        });
        match index.and_then(|i| inner.list.row_at_index(i as i32)) {
            Some(row) => inner.list.select_row(Some(&row)),
            None => inner.list.unselect_all(),
        }
    }
}

/// The monochrome theme icon for a standard folder (the sidebar tints these, like Finder).
fn favorite_icon(kind: FavoriteKind) -> &'static str {
    match kind {
        FavoriteKind::Home => "user-home-symbolic",
        FavoriteKind::Desktop => "user-desktop-symbolic",
        FavoriteKind::Documents => "folder-documents-symbolic",
        FavoriteKind::Downloads => "folder-download-symbolic",
        // The bundled theme calls the pictures folder "folder-images".
        FavoriteKind::Pictures => "folder-images-symbolic",
        FavoriteKind::Music => "folder-music-symbolic",
        FavoriteKind::Videos => "folder-videos-symbolic",
    }
}
