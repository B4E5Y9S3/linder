// SPDX-License-Identifier: GPL-3.0-or-later
//! The path bar: every folder from the top down to the current one, each clickable. It turns
//! into a text field to type a path instead (D-058).

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{gdk, gio, glib};
use linder_core::backend::Backend;
use linder_core::server::{self, AddressError};
use linder_core::{Location, Scheme, paths, typed_path};

use crate::dnd;
use crate::i18n::tr;

type NavigateHandler = Rc<dyn Fn(Location)>;
type Go = Rc<dyn Fn(Location, Option<Location>)>;
type Connect = Rc<dyn Fn(String)>;

/// The path bar widget. Cloning gives another handle to the same bar.
#[derive(Clone)]
pub struct PathBar {
    /// Holds the breadcrumbs (`root`) and the text field.
    stack: gtk4::Stack,
    field: gtk4::Entry,
    current: Rc<RefCell<Option<Location>>>,
    editing: Rc<Cell<bool>>,
    on_server: Rc<RefCell<Option<Connect>>>,
    root: gtk4::ScrolledWindow,
    row: gtk4::Box,
    on_navigate: Rc<RefCell<Option<NavigateHandler>>>,
    on_drop: Rc<RefCell<Option<dnd::Dropper>>>,
}

impl PathBar {
    /// Creates an empty path bar.
    pub fn new() -> Self {
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        crate::a11y::label(&row, &crate::i18n::tr("Location"));
        let root = gtk4::ScrolledWindow::builder()
            .child(&row)
            .hscrollbar_policy(gtk4::PolicyType::External)
            .vscrollbar_policy(gtk4::PolicyType::Never)
            .css_classes(["linder-pathbar"])
            .build();
        // Long paths scroll so the current folder (the last segment) stays visible.
        let adjustment = root.hadjustment();
        adjustment.connect_upper_notify(|a| a.set_value(a.upper() - a.page_size()));
        let field = gtk4::Entry::builder()
            .css_classes(["linder-path-field"])
            .build();
        crate::a11y::label(&field, &tr("Location"));
        let stack = gtk4::Stack::builder()
            .transition_type(gtk4::StackTransitionType::Crossfade)
            .transition_duration(crate::motion::DURATION_MS)
            .build();
        stack.add_child(&root);
        stack.add_child(&field);
        Self {
            stack,
            field,
            current: Rc::default(),
            editing: Rc::default(),
            on_server: Rc::default(),
            root,
            row,
            on_navigate: Rc::new(RefCell::new(None)),
            on_drop: Rc::default(),
        }
    }

    /// The widget to put into a window.
    pub fn widget(&self) -> &gtk4::Stack {
        &self.stack
    }

    /// Lets a path be typed. `go` gets the folder to show and, if a file was named, the file;
    /// `done` puts the focus back where it belongs after Enter or Escape.
    pub fn enable_typing(
        &self,
        backend: Rc<dyn Backend>,
        go: impl Fn(Location, Option<Location>) + 'static,
        done: impl Fn() + 'static,
    ) {
        let go: Go = Rc::new(go);
        let done: Rc<dyn Fn()> = Rc::new(done);

        // A click on the bar, but not on one of its folders.
        let click = gtk4::GestureClick::new();
        click.connect_released({
            let bar = self.clone();
            move |gesture, _, x, y| {
                let mut widget = gesture
                    .widget()
                    .and_then(|w| w.pick(x, y, gtk4::PickFlags::DEFAULT));
                while let Some(found) = widget {
                    if found.is::<gtk4::Button>() || found.is::<gtk4::Scrollbar>() {
                        return;
                    }
                    widget = found.parent();
                }
                bar.edit();
            }
        });
        self.root.add_controller(click);

        self.field.connect_activate({
            let (bar, done) = (self.clone(), done.clone());
            move |field| {
                let server = bar.on_server.borrow().clone();
                match (server::parse_address(&field.text()), server) {
                    (Ok(address), Some(connect)) => {
                        bar.stop();
                        connect(address);
                        done();
                        return;
                    }
                    (Err(AddressError::NeedsShare), _) => {
                        field.add_css_class("error");
                        return;
                    }
                    _ => {}
                }
                let Some(path) = bar.resolve(&field.text()) else {
                    field.add_css_class("error");
                    return;
                };
                let typed = field.text();
                let location = Location::local(path);
                let looking = backend.stat(&location);
                let (bar, field, go, done) = (bar.clone(), field.clone(), go.clone(), done.clone());
                glib::spawn_future_local(async move {
                    let found = looking.await;
                    // The person may have typed on or left while we looked.
                    if !bar.editing.get() || field.text() != typed {
                        return;
                    }
                    let Ok(entry) = found else {
                        field.add_css_class("error");
                        return;
                    };
                    bar.stop();
                    match location.parent() {
                        Some(parent) if !entry.is_dir_like() => go(parent, Some(location)),
                        _ => go(location, None),
                    }
                    done();
                });
            }
        });
        self.field
            .connect_changed(|field| field.remove_css_class("error"));

        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        keys.connect_key_pressed({
            let (bar, done) = (self.clone(), done.clone());
            move |_, key, _, state| match key {
                gdk::Key::Escape => {
                    bar.stop();
                    done();
                    glib::Propagation::Stop
                }
                gdk::Key::Tab if !state.contains(gdk::ModifierType::CONTROL_MASK) => {
                    bar.complete();
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        });
        self.field.add_controller(keys);

        let focus = gtk4::EventControllerFocus::new();
        focus.connect_leave({
            let bar = self.clone();
            move |_| bar.stop()
        });
        self.field.add_controller(focus);
    }

    /// Calls `f` with a server address typed into the bar.
    pub fn connect_server(&self, f: Rc<dyn Fn(String)>) {
        *self.on_server.borrow_mut() = Some(f);
    }

    /// Turns the bar into a text field holding the current path, selected.
    pub fn edit(&self) {
        let path = self.current.borrow().as_ref().and_then(|current| {
            current
                .local_path()
                .filter(|_| current.scheme() == Scheme::Local)
                .map(|p| p.to_string_lossy().into_owned())
        });
        self.field.set_text(path.as_deref().unwrap_or_default());
        self.editing.set(true);
        self.stack.set_visible_child(&self.field);
        self.field.grab_focus();
    }

    fn stop(&self) {
        if self.editing.replace(false) {
            self.stack.set_visible_child(&self.root);
        }
    }

    fn resolve(&self, text: &str) -> Option<PathBuf> {
        let current = self.current.borrow();
        let base = current
            .as_ref()
            .filter(|c| c.scheme() == Scheme::Local)
            .and_then(Location::local_path)
            .map_or_else(paths::home_dir, PathBuf::from);
        typed_path::resolve(text, &base, |name| std::env::var_os(name))
    }

    /// Tab: completes the last name in the field.
    fn complete(&self) {
        let text = self.field.text().to_string();
        if text == "~" {
            self.field.set_text("~/");
            self.field.set_position(-1);
            return;
        }
        let (folder, name) = typed_path::split_name(&text);
        let Some(dir) = self.resolve(if folder.is_empty() { "." } else { folder }) else {
            return;
        };
        let (folder, name) = (folder.to_owned(), name.to_owned());
        let field = self.field.clone();
        glib::spawn_future_local(async move {
            // Off the main loop: the folder may be on a slow drive.
            let names = gio::spawn_blocking(move || {
                std::fs::read_dir(dir)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .filter_map(|entry| {
                        let is_dir = entry.path().is_dir();
                        Some((entry.file_name().into_string().ok()?, is_dir))
                    })
                    .collect::<Vec<_>>()
            })
            .await
            .unwrap_or_default();
            if field.text() == text
                && let Some(completed) = typed_path::complete(&name, &names)
            {
                field.set_text(&format!("{folder}{completed}"));
                field.set_position(-1);
            }
        });
    }

    /// Calls `f` with the folder of the segment the user clicked.
    pub fn connect_navigate(&self, f: impl Fn(Location) + 'static) {
        *self.on_navigate.borrow_mut() = Some(Rc::new(f));
    }

    /// Calls `f` for files dropped on a segment.
    pub fn connect_drop(&self, f: dnd::Dropper) {
        *self.on_drop.borrow_mut() = Some(f);
    }

    /// Shows the path of `current`.
    pub fn set_location(&self, current: &Location) {
        *self.current.borrow_mut() = Some(current.clone());
        while let Some(child) = self.row.first_child() {
            self.row.remove(&child);
        }
        let mut chain = vec![current.clone()];
        while let Some(parent) = chain.last().and_then(Location::parent) {
            chain.push(parent);
        }
        chain.reverse();
        // A server or phone starts its own trail; the folders gvfs keeps it in say nothing.
        if let Some(at) = chain
            .iter()
            .position(|l| l.server_or_device_name().is_some())
        {
            chain.drain(..at);
        }

        let last = chain.len() - 1;
        for (index, location) in chain.into_iter().enumerate() {
            if index > 0 {
                self.row.append(
                    &gtk4::Label::builder()
                        .label("\u{203A}")
                        .css_classes(["chevron"])
                        .build(),
                );
            }
            self.row.append(&self.segment(&location, index == last));
        }
    }

    fn segment(&self, location: &Location, is_current: bool) -> gtk4::Button {
        let (icon_name, name) = describe(location);
        let content = gtk4::Box::new(gtk4::Orientation::Horizontal, 5);
        content.append(&gtk4::Image::from_icon_name(icon_name));
        content.append(&gtk4::Label::new(Some(&name)));
        let button = gtk4::Button::builder().child(&content).build();
        if is_current {
            button.add_css_class("current");
        }
        dnd::add_target(
            &button,
            {
                let location = location.clone();
                move || dnd::dest_for(&location)
            },
            {
                let handler = self.on_drop.clone();
                move |files, dest, mode| {
                    let callback = handler.borrow().clone();
                    if let Some(callback) = callback {
                        callback(files, dest, mode);
                    }
                }
            },
        );
        let (handler, location) = (self.on_navigate.clone(), location.clone());
        button.connect_clicked(move |_| {
            let callback = handler.borrow().clone();
            if let Some(callback) = callback {
                callback(location.clone());
            }
        });
        button
    }
}

/// The icon and name a folder has in the path bar and the window title.
pub fn describe(location: &Location) -> (&'static str, String) {
    match location.scheme() {
        Scheme::Trash if location.parent().is_none() => ("user-trash", tr("Trash")),
        _ if location.parent().is_none() => ("drive-harddisk", tr("Computer")),
        _ if location.local_path() == Some(paths::home_dir().as_path()) => {
            ("user-home", location.display_name())
        }
        _ => ("folder", location.display_name()),
    }
}
