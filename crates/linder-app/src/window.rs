// SPDX-License-Identifier: GPL-3.0-or-later
//! The main window: a Finder-style toolbar, the sidebar, the columns and the path bar.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use futures::StreamExt;
use gtk4::glib;
use gtk4::prelude::*;
use linder_core::Entry;
use linder_core::backend::Backend;
use linder_core::error::CoreError;
use linder_core::launch::LaunchTab;
use linder_core::server;
use linder_core::session::{self, TabSnapshot};
use linder_core::state::WindowState;
use linder_core::{Action, Issue, ListingConfig, Location, Place, Scheme, State, paths, prefs};

use crate::columns_view::ColumnsView;
use crate::errors::{message_for_eject, message_for_mount};
use crate::file_ops::FileOps;
use crate::i18n::tr;
use crate::live_prefs::LivePrefs;
use crate::pathbar::{self, PathBar};
use crate::search_panel::{self, SearchPanel};
use crate::sidebar::Sidebar;
use crate::tabs::{Tabs, WeakTabs};
use crate::view_menu;

const SIDEBAR_WIDTH: i32 = 210;

/// Shows a configuration in the view-options menu.
type ShowOptions = Rc<dyn Fn(ListingConfig)>;

thread_local! {
    /// The tabs of every open window, to add to one that is already there.
    static WINDOWS: RefCell<Vec<(glib::WeakRef<gtk4::ApplicationWindow>, WeakTabs)>> =
        const { RefCell::new(Vec::new()) };
}

/// Shows what another program asked for without getting in the way of what is open (D-056): tabs
/// in the window used last, or, with no window, the saved session with these tabs added.
pub fn show(
    app: &gtk4::Application,
    backend: Rc<dyn Backend>,
    settings: Rc<RefCell<State>>,
    live: LivePrefs,
    opening: Vec<LaunchTab>,
    startup_id: &str,
) {
    // GTK knows which window was focused last.
    let found = app.active_window().and_then(|active| {
        WINDOWS.with_borrow(|windows| {
            windows.iter().find_map(|(window, tabs)| {
                let window = window.upgrade().filter(|w| *w == active)?;
                Some((window, tabs.upgrade()?))
            })
        })
    });
    let Some((window, tabs)) = found else {
        present(app, backend, settings, live, opening, startup_id, true);
        return;
    };
    add_tabs(&tabs, opening);
    if !startup_id.is_empty() {
        window.set_startup_id(startup_id);
    }
    window.present();
    if let Some(view) = tabs.active_view() {
        view.focus_first();
    }
}

/// Goes to a folder typed into the path bar, selecting `file` in it.
pub fn show_typed(view: &ColumnsView, dir: Location, file: Option<Location>) {
    view.go_to(Place::new(dir.clone()));
    match file {
        Some(file) => view.reveal(dir, file, false),
        None => view.focus_first(),
    }
}

/// Adds a tab for each of `opening` and switches to the first of them.
fn add_tabs(tabs: &Tabs, opening: Vec<LaunchTab>) {
    let mut first = None;
    for tab in opening {
        tabs.add(Location::local(&tab.dir));
        first = first.or_else(|| tabs.active_position());
        if let (Some(view), Some(file)) = (tabs.active_view(), tab.select) {
            view.reveal(Location::local(&tab.dir), Location::local(file), false);
        }
    }
    if let Some(first) = first {
        tabs.select(first);
    }
}

/// Builds and presents a window. It shows `opening`, after the saved session if `keep_session`
/// is set or there is nothing to open; with neither, one tab on the home directory.
pub fn present(
    app: &gtk4::Application,
    backend: Rc<dyn Backend>,
    settings: Rc<RefCell<State>>,
    live: LivePrefs,
    opening: Vec<LaunchTab>,
    startup_id: &str,
    keep_session: bool,
) {
    let sidebar = Sidebar::new();
    let pathbar = PathBar::new();
    let tabs = Tabs::new();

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
    let add_tab = gtk4::Button::from_icon_name("list-add-symbolic");
    add_tab.add_css_class("flat");
    add_tab.set_tooltip_text(Some(&tr("New Tab")));
    crate::a11y::label(&add_tab, &tr("New Tab"));
    tabs.set_add_button(&add_tab);

    // The columns, or the search page in their place.
    let pages = gtk4::Stack::new();
    pages.add_child(tabs.widget());
    let paned = gtk4::Paned::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .start_child(sidebar.widget())
        .end_child(&pages)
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
    if !startup_id.is_empty() {
        window.set_startup_id(startup_id);
    }

    wire_pins(&sidebar, &settings);
    let connect = wire_drives(&backend, &sidebar, window.upcast_ref(), &settings, true, {
        let tabs = tabs.downgrade();
        move |location| {
            if let Some(view) = tabs.upgrade().and_then(|t| t.active_view()) {
                view.go_to(Place::new(location));
                view.focus_first();
            }
        }
    });
    pathbar.connect_server(connect);
    let ops = FileOps::new(&backend, &window, &sidebar, &settings, &live);
    ops.set_view_source({
        let tabs = tabs.downgrade();
        move || tabs.upgrade().and_then(|t| t.active_view())
    });
    ops.set_new_tab({
        let tabs = tabs.downgrade();
        move |location| {
            if let Some(tabs) = tabs.upgrade() {
                tabs.add(location);
            }
        }
    });

    // How folders are shown is shared by the tabs: one place decides, all views follow.
    let shared = Rc::new(Cell::new(live.get().view.listing_config()));
    let show_options: Rc<RefCell<Option<ShowOptions>>> = Rc::default();
    let apply_everywhere: Rc<dyn Fn(ListingConfig)> = Rc::new({
        let (tabs, shared, show) = (tabs.downgrade(), shared.clone(), show_options.clone());
        move |config| {
            shared.set(config);
            if let Some(tabs) = tabs.upgrade() {
                for view in tabs.views() {
                    view.set_listing_config(config);
                }
            }
            let show = show.borrow().clone();
            if let Some(show) = show {
                show(config);
            }
        }
    });
    let (view_button, show) = view_menu::build(
        &window,
        shared.get(),
        {
            let apply = apply_everywhere.clone();
            move |config| apply(config)
        },
        {
            let (ops, live) = (ops.clone(), live.clone());
            move || open_settings_file(&ops, &live)
        },
    );
    *show_options.borrow_mut() = Some(show);
    header.pack_end(ops.jobs_button());
    header.pack_end(&view_button);
    empty_trash.connect_clicked({
        let ops = ops.clone();
        move |_| ops.empty_trash()
    });
    load_sidebar_contents(&backend, &sidebar, &settings);
    let dropper: crate::dnd::Dropper = Rc::new({
        let ops = ops.clone();
        move |files, dest, mode| ops.drop_files(files, dest, mode)
    });
    sidebar.connect_drop(dropper.clone());
    pathbar.connect_drop(dropper.clone());
    let search = {
        let close: Rc<dyn Fn()> = {
            let (pages, tabs) = (pages.downgrade(), tabs.downgrade());
            Rc::new(move || {
                let (Some(pages), Some(tabs)) = (pages.upgrade(), tabs.upgrade()) else {
                    return;
                };
                pages.set_visible_child(tabs.widget());
                if let Some(view) = tabs.active_view() {
                    view.focus_active();
                }
            })
        };
        let host = search_panel::Host {
            act: Some(Rc::new({
                let ops = ops.clone();
                move |action| ops.handle(action)
            })),
            reveal: Rc::new({
                let (close, tabs) = (close.clone(), tabs.downgrade());
                move |entry: Entry| {
                    close();
                    if let Some(view) = tabs.upgrade().and_then(|t| t.active_view())
                        && let Some(dir) = entry.location.parent()
                    {
                        show_typed(&view, dir, Some(entry.location));
                    }
                }
            }),
            close,
        };
        SearchPanel::new(backend.clone(), live.clone(), host)
    };
    pages.add_child(search.widget());
    ops.connect_after({
        let search = search.clone();
        move || search.prune()
    });
    let open_search: Rc<dyn Fn()> = {
        let (search, pages, tabs) = (search.clone(), pages.downgrade(), tabs.downgrade());
        Rc::new(move || {
            let (Some(pages), Some(view)) = (
                pages.upgrade(),
                tabs.upgrade().and_then(|t| t.active_view()),
            ) else {
                return;
            };
            pages.set_visible_child(search.widget());
            search.open(view.place().current_dir().clone());
        })
    };
    // Going somewhere else, by sidebar, path bar or tab, leaves the search.
    let leave_search: Rc<dyn Fn()> = {
        let (search, pages, tabs) = (search.clone(), pages.downgrade(), tabs.downgrade());
        Rc::new(move || {
            if let (Some(pages), Some(tabs)) = (pages.upgrade(), tabs.upgrade())
                && pages.visible_child().as_ref() == Some(search.widget().upcast_ref())
            {
                search.stop();
                pages.set_visible_child(tabs.widget());
            }
        })
    };
    let search_button = gtk4::Button::from_icon_name("system-search-symbolic");
    search_button.set_tooltip_text(Some(&tr("Search")));
    crate::a11y::label(&search_button, &tr("Search"));
    search_button.connect_clicked({
        let open_search = open_search.clone();
        move |_| open_search()
    });
    header.pack_end(&search_button);
    pathbar.enable_typing(
        backend.clone(),
        {
            let tabs = tabs.downgrade();
            move |dir, file| {
                if let Some(view) = tabs.upgrade().and_then(|t| t.active_view()) {
                    show_typed(&view, dir, file);
                }
            }
        },
        {
            let tabs = tabs.downgrade();
            move || {
                if let Some(view) = tabs.upgrade().and_then(|t| t.active_view()) {
                    view.focus_active();
                }
            }
        },
    );
    tabs.connect_drop(dropper);

    // Everything that mirrors where the user is in the active tab.
    let refresh = Rc::new({
        let (sidebar, pathbar, back, forward) = (
            sidebar.clone(),
            pathbar.clone(),
            back.clone(),
            forward.clone(),
        );
        let (title_icon, title_label, window) =
            (title_icon.clone(), title_label.clone(), window.clone());
        let empty_trash = empty_trash.clone();
        move |view: &ColumnsView| {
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
    });

    // A new tab's view: set up like all the others.
    tabs.set_factory({
        let (backend, ops, live) = (backend.clone(), ops.clone(), live.clone());
        let (weak_tabs, shared, refresh) = (tabs.downgrade(), shared.clone(), refresh.clone());
        let apply = apply_everywhere.clone();
        move |location| {
            let view = ColumnsView::new(backend.clone(), location);
            let prefs = live.get();
            view.set_listing_config(shared.get());
            view.set_column_width(prefs.view.column_width);
            view.set_bindings(prefs.keys.clone());
            view.connect_action({
                let ops = ops.clone();
                move |action| ops.handle(action)
            });
            // Ctrl+H in one tab changes them all.
            view.connect_listing_config_changed({
                let (shared, apply) = (shared.clone(), apply.clone());
                move |config| {
                    if config != shared.get() {
                        apply(config);
                    }
                }
            });
            view.connect_place_changed({
                let (weak_view, weak_tabs, refresh) =
                    (view.downgrade(), weak_tabs.clone(), refresh.clone());
                move || {
                    let (Some(view), Some(tabs)) = (weak_view.upgrade(), weak_tabs.upgrade())
                    else {
                        return;
                    };
                    let (_, name) = pathbar::describe(view.place().current_dir());
                    tabs.set_title(&view, &name);
                    if tabs
                        .active_view()
                        .is_some_and(|active| active.widget() == view.widget())
                    {
                        refresh(&view);
                    }
                }
            });
            view
        }
    });
    tabs.connect_switched({
        let (refresh, leave_search) = (refresh.clone(), leave_search.clone());
        move |view| {
            leave_search();
            refresh(view);
            view.focus_active();
        }
    });
    // The last tab closing closes the window; what it showed is what the session keeps.
    let last_closed: Rc<RefCell<Option<TabSnapshot>>> = Rc::default();
    tabs.connect_empty({
        let (window, last_closed) = (window.downgrade(), last_closed.clone());
        move |view| {
            *last_closed.borrow_mut() = Some(view.snapshot());
            if let Some(window) = window.upgrade() {
                window.close();
            }
        }
    });

    back.connect_clicked({
        let tabs = tabs.downgrade();
        move |_| {
            if let Some(view) = tabs.upgrade().and_then(|t| t.active_view()) {
                view.go_back();
            }
        }
    });
    forward.connect_clicked({
        let tabs = tabs.downgrade();
        move |_| {
            if let Some(view) = tabs.upgrade().and_then(|t| t.active_view()) {
                view.go_forward();
            }
        }
    });
    sidebar.connect_open({
        let (tabs, leave_search) = (tabs.downgrade(), leave_search.clone());
        move |location| {
            leave_search();
            if let Some(view) = tabs.upgrade().and_then(|t| t.active_view()) {
                view.go_to(Place::new(location));
            }
        }
    });
    pathbar.connect_navigate({
        let tabs = tabs.downgrade();
        move |location| {
            leave_search();
            if let Some(view) = tabs.upgrade().and_then(|t| t.active_view()) {
                view.open_path_segment(location);
            }
        }
    });
    add_tab.connect_clicked({
        let tabs = tabs.downgrade();
        move |_| {
            if let Some(tabs) = tabs.upgrade() {
                new_tab_here(&tabs);
            }
        }
    });

    // The tab keys belong to the window, so they work wherever the focus is.
    let bindings = Rc::new(RefCell::new(live.get().keys));
    let keys = gtk4::EventControllerKey::new();
    keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
    keys.connect_key_pressed({
        let (tabs, bindings, sidebar) = (tabs.downgrade(), bindings.clone(), sidebar.clone());
        let pathbar = pathbar.clone();
        let ops = ops.clone();
        let open_search = open_search.clone();
        move |controller, key, _, state| {
            // A text field being edited gets every key.
            let typing = controller
                .widget()
                .and_then(|w| w.root())
                .and_then(|root| root.focus())
                .is_some_and(|focus| focus.is::<gtk4::Text>());
            let Some(tabs) = tabs.upgrade().filter(|_| !typing) else {
                return glib::Propagation::Proceed;
            };
            let accel = crate::keymap::accel_of(key, state);
            let action = bindings.borrow().action_for(&accel);
            match action {
                Some(Action::NewTab) => new_tab_here(&tabs),
                Some(Action::CloseTab) => tabs.close_active(),
                Some(Action::NextTab) => tabs.step(1),
                Some(Action::PreviousTab) => tabs.step(-1),
                Some(Action::GoToTab(n)) => tabs.go_to(n),
                // F6 moves between the two halves of the window.
                Some(Action::SwitchPane) => {
                    if sidebar.has_focus() {
                        if let Some(view) = tabs.active_view() {
                            view.focus_active();
                        }
                    } else {
                        sidebar.focus();
                    }
                }
                Some(Action::EditLocation) => pathbar.edit(),
                Some(Action::Undo) => ops.undo(false),
                Some(Action::Redo) => ops.undo(true),
                Some(Action::Search) => open_search(),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        }
    });
    window.add_controller(keys);

    // Changes to the settings file reach every tab of this window as they are saved.
    live.connect_changed({
        let (tabs, shared, apply) = (tabs.downgrade(), shared.clone(), apply_everywhere.clone());
        let bindings = bindings.clone();
        move |prefs, changes| {
            let Some(tabs) = tabs.upgrade() else { return };
            if changes.view {
                shared.set(prefs.view.listing_config());
                apply(prefs.view.listing_config());
                for view in tabs.views() {
                    view.set_column_width(prefs.view.column_width);
                }
            }
            if changes.keys {
                *bindings.borrow_mut() = prefs.keys.clone();
                for view in tabs.views() {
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

    // The window owns the tabs: the closure lives as long as the window does. Closing also
    // remembers how big the window was.
    let keep_alive = tabs.clone();
    window.connect_close_request({
        let (settings, live) = (settings.clone(), live.clone());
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
            // The tabs come back next time, if the settings say so; otherwise none are kept.
            let mut snapshots: Vec<TabSnapshot> = keep_alive
                .views()
                .iter()
                .map(ColumnsView::snapshot)
                .collect();
            let mut active = keep_alive.active_position().unwrap_or(0);
            if snapshots.is_empty() {
                snapshots.extend(last_closed.borrow().clone());
                active = 0;
            }
            state.session = if live.get().restore_session {
                session::capture(&snapshots, active)
            } else {
                None
            };
            save_state(&state);
            glib::Propagation::Proceed
        }
    });

    // What was asked for joins the saved session in the first window, and stands alone in others.
    let restored = if live.get().restore_session && (keep_session || opening.is_empty()) {
        settings.borrow().session.clone()
    } else {
        None
    }
    .map(|saved| session::restore(&saved))
    .filter(|(tabs, _)| !tabs.is_empty());
    let asked = !opening.is_empty();
    let was_restored = restored.is_some() && !asked;
    if let Some((saved_tabs, active)) = restored {
        for saved in saved_tabs {
            tabs.add(saved.place.root.clone());
            if let Some(view) = tabs.active_view() {
                if !saved.place.path.is_empty() {
                    view.go_to(saved.place.clone());
                }
                if let Some(selected) = saved.selected {
                    view.reveal(saved.place.current_dir().clone(), selected, false);
                }
            }
        }
        tabs.select(active);
    }
    add_tabs(&tabs, opening);
    if tabs.len() == 0 {
        tabs.add(Location::local(paths::home_dir()));
    }
    WINDOWS.with_borrow_mut(|windows| {
        windows.retain(|(window, _)| window.upgrade().is_some());
        windows.push((window.downgrade(), tabs.downgrade()));
    });
    window.present();
    if let Some(view) = tabs.active_view() {
        if was_restored {
            view.focus_active();
        } else {
            view.focus_first();
        }
    }
    tracing::info!("window presented");
}

/// Opens a tab at the folder the active tab is showing.
fn new_tab_here(tabs: &Tabs) {
    let here = tabs.active_view().map_or_else(
        || Location::local(paths::home_dir()),
        |v| v.place().current_dir().clone(),
    );
    tabs.add(here);
    if let Some(view) = tabs.active_view() {
        view.focus_first();
    }
}

fn toolbar_button(icon: &str, tooltip: &str) -> gtk4::Button {
    let button = gtk4::Button::from_icon_name(icon);
    button.set_tooltip_text(Some(tooltip));
    crate::a11y::label(&button, tooltip);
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
        crate::a11y::label(&root, &tr("Problems in settings.toml"));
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

/// Mounting a drive from the sidebar and `open`ing it, the eject button, and connecting to a
/// server. Returns what connects to an address, for the path bar. `keep` saves the addresses
/// used, which only the file manager's own windows do.
pub fn wire_drives(
    backend: &Rc<dyn Backend>,
    sidebar: &Sidebar,
    window: &gtk4::Window,
    settings: &Rc<RefCell<State>>,
    keep: bool,
    open: impl Fn(Location) + 'static,
) -> Rc<dyn Fn(String)> {
    let open: Rc<dyn Fn(Location)> = Rc::new(open);
    let connect: Rc<dyn Fn(String)> = {
        let (backend, window, settings, open) = (
            backend.clone(),
            window.downgrade(),
            settings.clone(),
            open.clone(),
        );
        Rc::new(move |address| {
            let (backend, window, settings, open) = (
                backend.clone(),
                window.clone(),
                settings.clone(),
                open.clone(),
            );
            glib::spawn_future_local(async move {
                let ask = gtk4::MountOperation::new(window.upgrade().as_ref());
                match backend.connect(&address, Some(ask.upcast())).await {
                    Ok(location) => {
                        server::remember(&mut settings.borrow_mut().recent_servers, &address);
                        if keep {
                            save_state(&settings.borrow());
                        }
                        open(location);
                    }
                    Err(CoreError::Cancelled) => {}
                    Err(error) => gtk4::AlertDialog::builder()
                        .message(tr("Could not connect to the server."))
                        .detail(message_for_mount(&error))
                        .build()
                        .show(window.upgrade().as_ref()),
                }
            });
        })
    };
    sidebar.connect_server({
        let (window, settings, connect) = (window.downgrade(), settings.clone(), connect.clone());
        move || {
            if let Some(window) = window.upgrade() {
                let recent = settings.borrow().recent_servers.clone();
                crate::server_dialog::show(&window, &recent, connect.clone());
            }
        }
    });
    sidebar.connect_mount({
        let (backend, window) = (backend.clone(), window.downgrade());
        let busy: Rc<RefCell<Vec<String>>> = Rc::default();
        let open = open.clone();
        move |id| {
            // A second click while the first is still at it would only fail.
            if busy.borrow().contains(&id) {
                return;
            }
            busy.borrow_mut().push(id.clone());
            let (backend, window, open, busy) =
                (backend.clone(), window.clone(), open.clone(), busy.clone());
            glib::spawn_future_local(async move {
                // GTK's own dialog for passphrases, with its "remember" choices.
                let ask = gtk4::MountOperation::new(window.upgrade().as_ref());
                let mounted = backend.mount(&id, Some(ask.upcast())).await;
                busy.borrow_mut().retain(|b| *b != id);
                match mounted {
                    Ok(location) => open(location),
                    Err(CoreError::Cancelled) => {}
                    Err(error) => gtk4::AlertDialog::builder()
                        .message(tr("The drive could not be mounted."))
                        .detail(message_for_mount(&error))
                        .build()
                        .show(window.upgrade().as_ref()),
                }
            });
        }
    });
    sidebar.connect_eject({
        let (backend, window) = (backend.clone(), window.downgrade());
        let (sidebar_now, open) = (sidebar.clone(), open.clone());
        move |id| {
            let (backend, window) = (backend.clone(), window.clone());
            // Asked before the drive leaves the list.
            let was_there = sidebar_now.is_on(&id);
            let open = open.clone();
            glib::spawn_future_local(async move {
                let ejected = backend.eject(&id).await;
                // As other file managers do, leave the folder of a drive that is gone.
                if ejected.is_ok() && was_there {
                    open(Location::local(paths::home_dir()));
                }
                if let Err(error) = ejected {
                    gtk4::AlertDialog::builder()
                        .message(tr("The drive could not be ejected."))
                        .detail(message_for_eject(&error))
                        .build()
                        .show(window.upgrade().as_ref());
                }
            });
        }
    });
    connect
}

/// Fills the sidebar: the standard folders that exist, the pins, and the live list of drives.
pub fn load_sidebar_contents(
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
