// SPDX-License-Identifier: GPL-3.0-or-later
//! The path bar: every folder from the top down to the current one, each clickable.

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::prelude::*;
use linder_core::{Location, Scheme, paths};

use crate::dnd;
use crate::i18n::tr;

type NavigateHandler = Rc<dyn Fn(Location)>;

/// The path bar widget. Cloning gives another handle to the same bar.
#[derive(Clone)]
pub struct PathBar {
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
        Self {
            root,
            row,
            on_navigate: Rc::new(RefCell::new(None)),
            on_drop: Rc::default(),
        }
    }

    /// The widget to put into a window.
    pub fn widget(&self) -> &gtk4::ScrolledWindow {
        &self.root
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
        while let Some(child) = self.row.first_child() {
            self.row.remove(&child);
        }
        let mut chain = vec![current.clone()];
        while let Some(parent) = chain.last().and_then(Location::parent) {
            chain.push(parent);
        }
        chain.reverse();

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
