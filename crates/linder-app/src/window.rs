// SPDX-License-Identifier: GPL-3.0-or-later
//! The main window: a Finder-style toolbar, the sidebar, the columns and the path bar.

use std::cell::RefCell;
use std::rc::Rc;

use futures::StreamExt;
use gtk4::glib;
use gtk4::prelude::*;
use linder_core::backend::Backend;
use linder_core::{Entry, Location, Place, Settings, config, paths};

use crate::columns_view::ColumnsView;
use crate::errors::message_for_eject;
use crate::i18n::tr;
use crate::menu;
use crate::pathbar::{self, PathBar};
use crate::sidebar::Sidebar;

const SIDEBAR_WIDTH: i32 = 210;

/// Builds and presents a window showing the home directory.
pub fn present(app: &gtk4::Application, backend: Rc<dyn Backend>, settings: Rc<RefCell<Settings>>) {
    let view = ColumnsView::new(backend.clone(), Location::local(paths::home_dir()));
    let sidebar = Sidebar::new();
    let pathbar = PathBar::new();

    // Toolbar: back and forward on the left, the current folder in the middle.
    let back = toolbar_button("go-previous-symbolic", &tr("Back"));
    let forward = toolbar_button("go-next-symbolic", &tr("Forward"));
    let navigation = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    navigation.add_css_class("linked");
    navigation.append(&back);
    navigation.append(&forward);
    let title_icon = gtk4::Image::new();
    let title_label = gtk4::Label::new(None);
    let title = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    title.add_css_class("linder-title");
    title.append(&title_icon);
    title.append(&title_label);
    let header = gtk4::HeaderBar::new();
    header.add_css_class("linder-toolbar");
    header.pack_start(&navigation);
    header.set_title_widget(Some(&title));

    let paned = gtk4::Paned::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .start_child(sidebar.widget())
        .end_child(view.widget())
        .position(SIDEBAR_WIDTH)
        .resize_start_child(false)
        .shrink_start_child(false)
        .vexpand(true)
        .build();
    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    content.append(&paned);
    content.append(pathbar.widget());

    let window = gtk4::ApplicationWindow::builder()
        .application(app)
        .title(tr("Linder"))
        .default_width(1100)
        .default_height(680)
        .child(&content)
        .build();
    window.set_titlebar(Some(&header));

    // Everything that mirrors where the user is.
    let update = {
        let weak_view = view.downgrade();
        let (sidebar, pathbar, back, forward) = (
            sidebar.clone(),
            pathbar.clone(),
            back.clone(),
            forward.clone(),
        );
        let (title_icon, title_label, window) =
            (title_icon.clone(), title_label.clone(), window.clone());
        move || {
            let Some(view) = weak_view.upgrade() else {
                return;
            };
            let place = view.place();
            let (icon, name) = pathbar::describe(place.current_dir());
            title_icon.set_icon_name(Some(icon));
            title_label.set_text(&name);
            window.set_title(Some(&name));
            pathbar.set_location(place.current_dir());
            sidebar.set_current(Some(place.root.clone()));
            back.set_sensitive(view.can_go_back());
            forward.set_sensitive(view.can_go_forward());
        }
    };
    view.connect_place_changed(update.clone());
    update();

    back.connect_clicked({
        let weak = view.downgrade();
        move |_| {
            if let Some(view) = weak.upgrade() {
                view.go_back();
            }
        }
    });
    forward.connect_clicked({
        let weak = view.downgrade();
        move |_| {
            if let Some(view) = weak.upgrade() {
                view.go_forward();
            }
        }
    });

    sidebar.connect_open({
        let weak = view.downgrade();
        move |location| {
            if let Some(view) = weak.upgrade() {
                view.go_to(Place::new(location));
            }
        }
    });
    pathbar.connect_navigate({
        let weak = view.downgrade();
        move |location| {
            if let Some(view) = weak.upgrade() {
                view.open_path_segment(location);
            }
        }
    });

    wire_pins(&view, &sidebar, &settings);
    wire_eject(&backend, &sidebar, &window);
    load_sidebar_contents(&backend, &sidebar, &settings);

    // The window owns the view: the closure lives as long as the window does.
    let keep_alive = view.clone();
    window.connect_close_request(move |_| {
        let _ = &keep_alive;
        glib::Propagation::Proceed
    });

    window.present();
    view.focus_first();
    tracing::info!("window presented");
}

fn toolbar_button(icon: &str, tooltip: &str) -> gtk4::Button {
    let button = gtk4::Button::from_icon_name(icon);
    button.set_tooltip_text(Some(tooltip));
    button
}

/// Pinning folders from a column's context menu, and unpinning from the sidebar's.
fn wire_pins(view: &ColumnsView, sidebar: &Sidebar, settings: &Rc<RefCell<Settings>>) {
    view.connect_entry_context_menu({
        let (sidebar, settings) = (sidebar.clone(), settings.clone());
        move |entry: Entry, widget, x, y| {
            if !entry.is_dir_like() {
                return;
            }
            let location = entry.location.clone();
            let pinned = settings.borrow().is_pinned(&location);
            if !pinned && config::pin_string(&location).is_none() {
                return;
            }
            let label = if pinned {
                tr("Remove from Sidebar")
            } else {
                tr("Add to Sidebar")
            };
            let (sidebar, settings) = (sidebar.clone(), settings.clone());
            menu::show_single_item(&widget, x, y, &label, move || {
                {
                    let mut settings = settings.borrow_mut();
                    if settings.is_pinned(&location) {
                        settings.remove_pin(&location);
                    } else {
                        settings.add_pin(&location);
                    }
                }
                save_settings(&settings.borrow());
                sidebar.set_pins(settings.borrow().pinned_locations());
            });
        }
    });
    sidebar.connect_unpin({
        let (sidebar, settings) = (sidebar.clone(), settings.clone());
        move |location| {
            settings.borrow_mut().remove_pin(&location);
            save_settings(&settings.borrow());
            sidebar.set_pins(settings.borrow().pinned_locations());
        }
    });
}

fn save_settings(settings: &Settings) {
    if let Err(error) = settings.save_to(&Settings::default_path()) {
        tracing::warn!(kind = ?error.kind(), "could not save the settings");
    }
}

/// The eject button on a drive: unmount it and report a failure.
fn wire_eject(backend: &Rc<dyn Backend>, sidebar: &Sidebar, window: &gtk4::ApplicationWindow) {
    sidebar.connect_eject({
        let (backend, window) = (backend.clone(), window.clone());
        move |id| {
            let (backend, window) = (backend.clone(), window.clone());
            glib::spawn_future_local(async move {
                if let Err(error) = backend.eject(&id).await {
                    gtk4::AlertDialog::builder()
                        .message(tr("The drive could not be ejected."))
                        .detail(message_for_eject(&error))
                        .build()
                        .show(Some(&window));
                }
            });
        }
    });
}

/// Fills the sidebar: the standard folders that exist, the pins, and the live list of drives.
fn load_sidebar_contents(
    backend: &Rc<dyn Backend>,
    sidebar: &Sidebar,
    settings: &Rc<RefCell<Settings>>,
) {
    sidebar.set_pins(settings.borrow().pinned_locations());

    glib::spawn_future_local({
        let (backend, sidebar) = (backend.clone(), sidebar.clone());
        async move {
            let mut existing = Vec::new();
            for favorite in paths::favorites() {
                if backend.stat(&favorite.location).await.is_ok() {
                    existing.push(favorite);
                }
            }
            sidebar.set_favorites(existing);
        }
    });

    glib::spawn_future_local({
        let (backend, sidebar) = (backend.clone(), sidebar.clone());
        async move {
            let mut volumes = backend.watch_volumes();
            while let Some(list) = volumes.next().await {
                sidebar.set_volumes(list);
            }
        }
    });
}
