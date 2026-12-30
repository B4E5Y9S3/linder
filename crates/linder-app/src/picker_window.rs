// SPDX-License-Identifier: GPL-3.0-or-later
//! The file picker's window: sidebar, columns and path bar, with a bar to accept or cancel.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{gdk, glib};
use linder_core::backend::Backend;
use linder_core::keys::Action as KeyAction;
use linder_core::listing::EntryFilter;
use linder_core::picker::{self, Kind, Refusal, Rule};
use linder_core::{Entry, Location, Place, State, paths, prefs};

use crate::columns_view::{Action, ColumnsView};
use crate::file_ops::FileOps;
use crate::i18n::tr;
use crate::live_prefs::LivePrefs;
use crate::menu;
use crate::pathbar::PathBar;
use crate::search_panel::{self, SearchPanel};
use crate::sidebar::Sidebar;

/// What to ask the user for.
pub struct Request {
    pub kind: Kind,
    pub title: String,
    pub accept_label: Option<String>,
    pub folder: Option<PathBuf>,
    /// The file being saved over, to select it.
    pub suggested: Option<PathBuf>,
    pub filters: Vec<(String, Vec<Rule>)>,
    /// Which of `filters` to start with.
    pub filter: usize,
    /// The caller's window, as the portal names it (`wayland:HANDLE`).
    pub parent: String,
}

/// What the user chose.
pub struct Answer {
    pub chosen: Vec<Location>,
    pub filter: Option<(String, Vec<Rule>)>,
}

/// Answers the request with a choice, or with `None` for cancelled. Only the first call counts.
type Finish = Rc<dyn Fn(Option<Vec<Location>>)>;

/// Shows the window. `done` is called once; the returned closure cancels.
pub fn open(
    backend: Rc<dyn Backend>,
    live: LivePrefs,
    request: Request,
    done: impl FnOnce(Option<Answer>) + 'static,
) -> Rc<dyn Fn()> {
    let request = Rc::new(request);
    let settings = Rc::new(RefCell::new(State::load(
        &State::default_path(),
        &prefs::default_path(),
    )));
    let start = request
        .folder
        .clone()
        .filter(|f| f.is_absolute() && f.is_dir())
        .unwrap_or_else(paths::home_dir);

    let view = ColumnsView::new(backend.clone(), Location::local(&start));
    let prefs = live.get();
    view.set_listing_config(prefs.view.listing_config());
    view.set_column_width(prefs.view.column_width);
    view.set_bindings(prefs.keys.clone());

    let title = if request.title.is_empty() {
        tr("Choose a file")
    } else {
        request.title.clone()
    };
    let window = gtk4::Window::builder()
        .title(&title)
        .default_width(900)
        .default_height(560)
        .modal(true)
        .build();

    let sidebar = Sidebar::new();
    sidebar.hide_trash();
    crate::window::load_sidebar_contents(&backend, &sidebar, &settings);
    let connect =
        crate::window::wire_drives(&backend, &sidebar, window.upcast_ref(), &settings, false, {
            let view = view.downgrade();
            move |location| {
                if let Some(view) = view.upgrade() {
                    view.go_to(Place::new(location));
                    view.focus_first();
                }
            }
        });
    let ops = FileOps::new(&backend, &window, &sidebar, &settings, &live);
    ops.set_view_source({
        let view = view.downgrade();
        move || view.upgrade()
    });
    let header = gtk4::HeaderBar::new();
    header.pack_end(ops.jobs_button());
    let search_button = gtk4::Button::from_icon_name("system-search-symbolic");
    crate::a11y::label(&search_button, &tr("Search"));
    header.pack_end(&search_button);
    window.set_titlebar(Some(&header));

    let pathbar = PathBar::new();
    pathbar.connect_server(connect);
    pathbar.set_location(view.place().current_dir());
    // The columns, or the search page in their place. Nothing can be opened or changed from
    // the results here: they are a way to get to a file, which Open then chooses.
    let pages = gtk4::Stack::new();
    pages.add_child(view.widget());
    let search = {
        let close: Rc<dyn Fn()> = {
            let (pages, view) = (pages.downgrade(), view.downgrade());
            Rc::new(move || {
                if let (Some(pages), Some(view)) = (pages.upgrade(), view.upgrade()) {
                    pages.set_visible_child(view.widget());
                    view.focus_active();
                }
            })
        };
        let host = search_panel::Host {
            act: None,
            reveal: Rc::new({
                let (close, view) = (close.clone(), view.downgrade());
                move |entry: Entry| {
                    close();
                    if let Some(view) = view.upgrade()
                        && let Some(dir) = entry.location.parent()
                    {
                        crate::window::show_typed(&view, dir, Some(entry.location));
                    }
                }
            }),
            close,
        };
        SearchPanel::new(backend.clone(), live.clone(), host)
    };
    pages.add_child(search.widget());
    let open_search: Rc<dyn Fn()> = {
        let (search, pages, view) = (search.clone(), pages.downgrade(), view.downgrade());
        Rc::new(move || {
            if let (Some(pages), Some(view)) = (pages.upgrade(), view.upgrade()) {
                pages.set_visible_child(search.widget());
                search.open(view.place().current_dir().clone());
            }
        })
    };
    let paned = gtk4::Paned::builder()
        .start_child(sidebar.widget())
        .end_child(&pages)
        .resize_start_child(false)
        .shrink_start_child(false)
        .vexpand(true)
        .build();

    let save = matches!(request.kind, Kind::Save { .. });
    let folders_only = matches!(
        request.kind,
        Kind::Open {
            directory: true,
            ..
        } | Kind::SaveFiles { .. }
    );
    let name = gtk4::Entry::builder().hexpand(true).visible(save).build();
    crate::a11y::label(&name, &tr("Name"));
    if let Kind::Save { name: suggested } = &request.kind {
        name.set_text(suggested);
    }
    let names: Vec<&str> = request.filters.iter().map(|f| f.0.as_str()).collect();
    let filters = gtk4::DropDown::from_strings(&names);
    filters.set_visible(!names.is_empty() && !folders_only);
    let new_folder = gtk4::Button::with_label(&tr("New Folder"));
    let message = gtk4::Label::builder()
        .css_classes(["error"])
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    let spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    spacer.set_hexpand(!save);
    let cancel = gtk4::Button::with_label(&tr("Cancel"));
    let default_label = match request.kind {
        Kind::Open { .. } => tr("Open"),
        _ => tr("Save"),
    };
    let accept = gtk4::Button::builder()
        .label(request.accept_label.as_deref().unwrap_or(&default_label))
        .use_underline(true)
        .css_classes(["suggested-action"])
        .build();
    let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    bar.set_margin_top(8);
    bar.set_margin_bottom(8);
    bar.set_margin_start(8);
    bar.set_margin_end(8);
    for widget in [
        new_folder.upcast_ref::<gtk4::Widget>(),
        name.upcast_ref(),
        message.upcast_ref(),
        spacer.upcast_ref(),
        filters.upcast_ref(),
        cancel.upcast_ref(),
        accept.upcast_ref(),
    ] {
        bar.append(widget);
    }
    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    content.append(&paned);
    content.append(pathbar.widget());
    content.append(&bar);
    window.set_child(Some(&content));

    let apply_filter = {
        let (view, request) = (view.downgrade(), request.clone());
        move |selected: u32| {
            let Some(view) = view.upgrade() else { return };
            let rules = request.filters.get(selected as usize).map(|f| f.1.clone());
            if folders_only {
                view.set_filter(Some(Rc::new(|e: &Entry| e.is_dir_like())));
            } else {
                view.set_filter(rules.map(|rules| {
                    Rc::new(move |e: &Entry| picker::passes(&rules, e)) as EntryFilter
                }));
            }
        }
    };
    filters.set_selected(u32::try_from(request.filter).unwrap_or(0));
    apply_filter(u32::try_from(request.filter).unwrap_or(0));
    filters.connect_selected_notify(move |f| apply_filter(f.selected()));

    search_button.connect_clicked({
        let open_search = open_search.clone();
        move |_| open_search()
    });
    let done = Rc::new(Cell::new(Some(
        Box::new(done) as Box<dyn FnOnce(Option<Answer>)>
    )));
    let finish: Finish = {
        let (window, filters, request) = (window.downgrade(), filters.clone(), request.clone());
        Rc::new(move |chosen| {
            let Some(done) = done.take() else { return };
            let filter = request.filters.get(filters.selected() as usize).cloned();
            done(chosen.map(|chosen| Answer { chosen, filter }));
            if let Some(window) = window.upgrade() {
                window.destroy();
            }
        })
    };

    let confirm = {
        let (view, name, message, window) = (
            view.downgrade(),
            name.clone(),
            message.clone(),
            window.downgrade(),
        );
        let (backend, finish, request) = (backend.clone(), finish.clone(), request.clone());
        Rc::new(move || {
            let (Some(view), Some(window)) = (view.upgrade(), window.upgrade()) else {
                return;
            };
            let place = view.place();
            let chosen = picker::choose(
                &request.kind,
                &view.selection(),
                place.current_dir(),
                &name.text(),
            );
            match chosen {
                Ok(chosen) if matches!(request.kind, Kind::Open { .. }) => finish(Some(chosen)),
                Ok(chosen) => replace_then(&window, &backend, chosen, finish.clone()),
                Err(refusal) => message.set_text(&match refusal {
                    Refusal::NothingChosen => tr("Select a file first."),
                    Refusal::OnlyOne => tr("Select only one file."),
                    Refusal::BadName => tr("That name cannot be used."),
                    Refusal::NotHere => tr("Files cannot be chosen here."),
                }),
            }
        })
    };

    accept.connect_clicked({
        let confirm = confirm.clone();
        move |_| confirm()
    });
    name.connect_activate({
        let confirm = confirm.clone();
        move |_| confirm()
    });
    cancel.connect_clicked({
        let finish = finish.clone();
        move |_| finish(None)
    });
    window.connect_close_request({
        let finish = finish.clone();
        move |_| {
            finish(None);
            glib::Propagation::Proceed
        }
    });
    let keys = gtk4::EventControllerKey::new();
    keys.connect_key_pressed({
        let (finish, pathbar, live) = (finish.clone(), pathbar.clone(), live.clone());
        let open_search = open_search.clone();
        move |_, key, _, state| {
            let accel = crate::keymap::accel_of(key, state);
            if live.get().keys.action_for(&accel) == Some(KeyAction::Search) {
                open_search();
                return glib::Propagation::Stop;
            }
            if live.get().keys.action_for(&accel) == Some(KeyAction::EditLocation) {
                pathbar.edit();
                return glib::Propagation::Stop;
            }
            if key == gdk::Key::Escape {
                finish(None);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        }
    });
    window.add_controller(keys);
    new_folder.connect_clicked({
        let (view, ops) = (view.downgrade(), ops.clone());
        move |_| {
            if let Some(view) = view.upgrade() {
                ops.handle(Action::NewFolder(view.place().current_dir().clone()));
            }
        }
    });

    // Of everything the columns can ask for, a dialog only does these.
    view.connect_action({
        let (ops, confirm, name) = (ops.clone(), confirm.clone(), name.clone());
        let (view, window) = (view.downgrade(), window.downgrade());
        move |action| match action {
            // No "Open" button: in a dialog that would read as choosing the file.
            Action::QuickLook => {
                if let (Some(window), Some(view)) = (window.upgrade(), view.upgrade()) {
                    crate::quick_look::show(&window, Rc::new(view), None);
                }
            }
            Action::Open(entries) => {
                if save && let Some(entry) = entries.first() {
                    name.set_text(&entry.display_name);
                }
                confirm();
            }
            Action::NewFolder(_) | Action::Rename { .. } => ops.handle(action),
            Action::Menu {
                entries,
                dir,
                widget,
                x,
                y,
            } if entries.is_empty() => {
                let ops = ops.clone();
                let new_folder = menu::Item::action(tr("New Folder"), move || {
                    ops.handle(Action::NewFolder(dir.clone()));
                });
                menu::show(&widget, x, y, vec![new_folder]);
            }
            _ => {}
        }
    });
    view.connect_selection({
        let (view, name, message) = (view.downgrade(), name.clone(), message.clone());
        move || {
            message.set_text("");
            if let Some(view) = view.upgrade()
                && save
                && let [only] = view.selection().as_slice()
                && !only.is_dir_like()
            {
                name.set_text(&only.display_name);
            }
        }
    });
    view.connect_place_changed({
        let (view, pathbar, sidebar) = (view.downgrade(), pathbar.clone(), sidebar.clone());
        move || {
            if let Some(view) = view.upgrade() {
                let place = view.place();
                pathbar.set_location(place.current_dir());
                sidebar.set_current(Some(place.current_dir().clone()));
            }
        }
    });
    sidebar.connect_open({
        let view = view.downgrade();
        move |location| {
            if let Some(view) = view.upgrade() {
                view.go_to(Place::new(location));
            }
        }
    });
    pathbar.enable_typing(
        backend.clone(),
        {
            let view = view.downgrade();
            move |dir, file| {
                if let Some(view) = view.upgrade() {
                    crate::window::show_typed(&view, dir, file);
                }
            }
        },
        {
            let view = view.downgrade();
            move || {
                if let Some(view) = view.upgrade() {
                    view.focus_active();
                }
            }
        },
    );
    pathbar.connect_navigate({
        let view = view.downgrade();
        move |location| {
            if let Some(view) = view.upgrade() {
                view.open_path_segment(location);
            }
        }
    });
    // The view lives as long as its window.
    window.connect_destroy({
        let view = RefCell::new(Some(view.clone()));
        move |_| {
            view.take();
        }
    });

    if let Some(file) = &request.suggested {
        view.reveal(Location::local(&start), Location::local(file), false);
    }
    attach(&window, &request.parent);
    window.present();
    if save {
        name.grab_focus();
        // Select the name without its extension, ready to be typed over.
        let text = name.text();
        let stem = text.rfind('.').filter(|&at| at > 0).unwrap_or(text.len());
        let chars = i32::try_from(text[..stem].chars().count()).unwrap_or(-1);
        name.select_region(0, chars);
    } else {
        view.focus_first();
    }
    Rc::new(move || finish(None))
}

/// Answers with `chosen`, after asking if that would replace files.
fn replace_then(
    window: &gtk4::Window,
    backend: &Rc<dyn Backend>,
    chosen: Vec<Location>,
    finish: Finish,
) {
    let (window, backend) = (window.clone(), backend.clone());
    glib::spawn_future_local(async move {
        let mut existing = 0;
        for location in &chosen {
            if backend.stat(location).await.is_ok() {
                existing += 1;
            }
        }
        if existing == 0 {
            finish(Some(chosen));
            return;
        }
        let dialog = gtk4::AlertDialog::builder()
            .modal(true)
            .message(tr("Replace the existing file?"))
            .detail(tr("A file with this name is already there."))
            .buttons([tr("Cancel"), tr("Replace")])
            .cancel_button(0)
            .default_button(0)
            .build();
        if dialog.choose_future(Some(&window)).await == Ok(1) {
            finish(Some(chosen));
        }
    });
}

/// Keeps the dialog with the window that asked for it.
fn attach(window: &gtk4::Window, parent: &str) {
    let Some(handle) = parent.strip_prefix("wayland:") else {
        return;
    };
    WidgetExt::realize(window);
    if let Some(toplevel) = window
        .surface()
        .and_downcast::<gdk4_wayland::WaylandToplevel>()
        && !toplevel.set_transient_for_exported(handle)
    {
        tracing::warn!("the compositor did not attach the dialog to the caller");
    }
}
