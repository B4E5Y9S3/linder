// SPDX-License-Identifier: GPL-3.0-or-later
//! The main window: a Finder-style toolbar, the sidebar, the columns and the path bar.

use std::cell::RefCell;
use std::rc::Rc;

use futures::StreamExt;
use gtk4::glib;
use gtk4::prelude::*;
use linder_core::backend::Backend;
use linder_core::state::WindowState;
use linder_core::{Issue, Location, Place, Scheme, State, paths, prefs};

use crate::columns_view::ColumnsView;
use crate::errors::message_for_eject;
use crate::file_ops::FileOps;
use crate::i18n::tr;
use crate::live_prefs::LivePrefs;
use crate::pathbar::{self, PathBar};
use crate::sidebar::Sidebar;
use crate::view_menu;

const SIDEBAR_WIDTH: i32 = 210;

/// Builds and presents a window showing the home directory.
pub fn present(
    app: &gtk4::Application,
    backend: Rc<dyn Backend>,
    settings: Rc<RefCell<State>>,
    live: LivePrefs,
) {
    let view = ColumnsView::new(backend.clone(), Location::local(paths::home_dir()));
    apply_prefs(&view, &live.get(), true);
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
    let empty_trash = gtk4::Button::with_label(&tr("Empty Trash"));
    empty_trash.set_visible(false);
    header.pack_end(&empty_trash);

    let paned = gtk4::Paned::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .start_child(sidebar.widget())
        .end_child(view.widget())
        .position(SIDEBAR_WIDTH)
        .resize_start_child(false)
        .shrink_start_child(false)
        .vexpand(true)
        .build();
    let banner = Banner::new();
    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    content.append(banner.widget());
    content.append(&paned);
    content.append(pathbar.widget());

    let remembered = settings.borrow().window;
    let window = gtk4::ApplicationWindow::builder()
        .application(app)
        .title(tr("Linder"))
        .default_width(remembered.map_or(1100, |w| w.width))
        .default_height(remembered.map_or(680, |w| w.height))
        .child(&content)
        .build();
    if remembered.is_some_and(|w| w.maximized) {
        window.maximize();
    }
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
        let empty_trash = empty_trash.clone();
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
            empty_trash.set_visible(place.current_dir().scheme() == Scheme::Trash);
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

    wire_pins(&sidebar, &settings);
    wire_eject(&backend, &sidebar, &window);
    let ops = FileOps::new(&backend, &view, &window, &sidebar, &settings, &live);
    view.connect_action({
        let ops = ops.clone();
        move |action| ops.handle(action)
    });
    header.pack_end(ops.jobs_button());
    header.pack_end(&view_menu::build(&window, &view, {
        let (ops, live) = (ops.clone(), live.clone());
        move || open_settings_file(&ops, &live)
    }));
    empty_trash.connect_clicked({
        let ops = ops.clone();
        move |_| ops.empty_trash()
    });
    load_sidebar_contents(&backend, &sidebar, &settings);

    // Changes to the settings file reach this window as they are saved.
    live.connect_changed({
        let weak = view.downgrade();
        move |prefs, changes| {
            if let Some(view) = weak.upgrade() {
                if changes.view {
                    apply_prefs(&view, prefs, false);
                }
                if changes.keys {
                    view.set_bindings(prefs.keys.clone());
                }
            }
        }
    });
    live.connect_issues({
        let banner = banner.clone();
        move |issues| banner.show_issues(issues)
    });
    banner.show_issues(&live.issues());

    // The window owns the view: the closure lives as long as the window does. Closing also
    // remembers how big the window was.
    let keep_alive = view.clone();
    window.connect_close_request({
        let settings = settings.clone();
        move |window| {
            let _ = &keep_alive;
            let maximized = window.is_maximized();
            let mut state = settings.borrow_mut();
            let size = state.window.filter(|_| maximized);
            // A maximized window keeps the size it had before, to come back to.
            state.window = Some(size.map_or_else(
                || WindowState {
                    width: window.default_size().0,
                    height: window.default_size().1,
                    maximized,
                },
                |old| WindowState { maximized, ..old },
            ));
            save_state(&state);
            glib::Propagation::Proceed
        }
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

/// Unpinning from the sidebar's context menu. Pinning is in the columns' menu.
fn wire_pins(sidebar: &Sidebar, settings: &Rc<RefCell<State>>) {
    sidebar.connect_unpin({
        let (sidebar, settings) = (sidebar.clone(), settings.clone());
        move |location| {
            settings.borrow_mut().remove_pin(&location);
            save_state(&settings.borrow());
            sidebar.set_pins(settings.borrow().pinned_locations());
        }
    });
}

pub fn save_state(state: &State) {
    if let Err(error) = state.save_to(&State::default_path()) {
        tracing::warn!(kind = ?error.kind(), "could not save the state");
    }
}

/// Applies the settings that decide how folders look and which keys do what. At start the view
/// is told everything; on a reload only what changed is passed in.
fn apply_prefs(view: &ColumnsView, prefs: &prefs::Prefs, all: bool) {
    view.set_listing_config(prefs.view.listing_config());
    view.set_column_width(prefs.view.column_width);
    if all {
        view.set_bindings(prefs.keys.clone());
    }
}

/// "Settings File…": creates the file with every option commented out if it is missing, then
/// opens it.
fn open_settings_file(ops: &FileOps, live: &LivePrefs) {
    let path = live.path();
    if !path.exists() {
        let created = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| {
                use std::io::Write;
                std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(path)
                    .and_then(|mut file| file.write_all(prefs::template().as_bytes()))
            });
        if let Err(error) = created {
            tracing::warn!(kind = ?linder_core::CoreError::from(error).kind(), "could not create the settings file");
        }
    }
    ops.open_location(&Location::local(path));
}

/// A strip at the top of the window that says what is wrong with the settings file.
#[derive(Clone)]
struct Banner {
    root: gtk4::Box,
    label: gtk4::Label,
}

impl Banner {
    fn new() -> Self {
        let label = gtk4::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .wrap(true)
            .selectable(false)
            .build();
        let dismiss = gtk4::Button::with_label(&tr("Dismiss"));
        let root = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        root.add_css_class("linder-banner");
        root.append(&label);
        root.append(&dismiss);
        root.set_visible(false);
        dismiss.connect_clicked({
            let root = root.clone();
            move |_| root.set_visible(false)
        });
        Self { root, label }
    }

    fn widget(&self) -> &gtk4::Box {
        &self.root
    }

    /// Shows the problems, or hides the banner if there are none.
    fn show_issues(&self, issues: &[Issue]) {
        if issues.is_empty() {
            self.root.set_visible(false);
            return;
        }
        let mut text = tr("There are problems in settings.toml:");
        for issue in issues.iter().take(5) {
            text.push_str(&format!("\n• {issue}"));
        }
        if issues.len() > 5 {
            text.push_str(&format!("\n• … {} {}", issues.len() - 5, tr("more")));
        }
        self.label.set_text(&text);
        self.root.set_visible(true);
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
    settings: &Rc<RefCell<State>>,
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
