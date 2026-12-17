// SPDX-License-Identifier: GPL-3.0-or-later
//! "Open With ▸ Other…": a searchable list of every installed application.

use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{gdk, glib};
use linder_core::backend::AppChoice;

use crate::i18n::tr;

/// Asks for an application to open `file_name` with and passes its id to `chosen`.
pub fn show(
    parent: Option<&gtk4::ApplicationWindow>,
    file_name: &str,
    apps: Vec<AppChoice>,
    chosen: impl Fn(String) + 'static,
) {
    let window = gtk4::Window::builder()
        .modal(true)
        .title(format!("{} “{file_name}”", tr("Open")))
        .default_width(360)
        .default_height(440)
        .build();
    window.set_transient_for(parent);

    let search = gtk4::SearchEntry::new();
    search.set_placeholder_text(Some(&tr("Search applications")));
    let list = gtk4::ListBox::new();
    for app in &apps {
        let label = gtk4::Label::builder()
            .label(&app.name)
            .xalign(0.0)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(8)
            .build();
        list.append(&label);
    }
    let apps = Rc::new(apps);
    let matches = {
        let (apps, search) = (apps.clone(), search.downgrade());
        Rc::new(move |index: i32| {
            let wanted = search.upgrade().map(|s| s.text().to_lowercase());
            usize::try_from(index)
                .ok()
                .and_then(|i| apps.get(i))
                .zip(wanted)
                .is_some_and(|(app, wanted)| app.name.to_lowercase().contains(&wanted))
        })
    };
    list.set_filter_func({
        let matches = matches.clone();
        move |row| matches(row.index())
    });

    let scrolled = gtk4::ScrolledWindow::builder()
        .vexpand(true)
        .child(&list)
        .build();
    let cancel = gtk4::Button::with_label(&tr("Cancel"));
    let open = gtk4::Button::with_label(&tr("Open"));
    open.add_css_class("suggested-action");
    open.set_sensitive(false);
    let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    buttons.set_halign(gtk4::Align::End);
    buttons.append(&cancel);
    buttons.append(&open);
    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    content.set_margin_top(8);
    content.set_margin_bottom(8);
    content.set_margin_start(8);
    content.set_margin_end(8);
    content.append(&search);
    content.append(&scrolled);
    content.append(&buttons);
    window.set_child(Some(&content));

    // Opens the row at `index` and closes the chooser.
    let pick = {
        let window = window.downgrade();
        Rc::new(move |index: i32| {
            let app = usize::try_from(index).ok().and_then(|i| apps.get(i));
            if let (Some(app), Some(window)) = (app, window.upgrade()) {
                window.close();
                chosen(app.id.clone());
            }
        })
    };
    list.connect_row_selected({
        let open = open.clone();
        move |_, row| open.set_sensitive(row.is_some())
    });
    list.connect_row_activated({
        let pick = pick.clone();
        move |_, row| pick(row.index())
    });
    open.connect_clicked({
        let (pick, list) = (pick.clone(), list.downgrade());
        move |_| {
            if let Some(row) = list.upgrade().and_then(|l| l.selected_row()) {
                pick(row.index());
            }
        }
    });
    search.connect_search_changed({
        let list = list.downgrade();
        move |_| {
            if let Some(list) = list.upgrade() {
                list.unselect_all();
                list.invalidate_filter();
            }
        }
    });
    // Enter in the search field opens the first match.
    search.connect_activate({
        let list = list.downgrade();
        move |_| {
            let Some(list) = list.upgrade() else { return };
            let first = (0..)
                .map_while(|i| list.row_at_index(i))
                .find(|row| matches(row.index()));
            if let Some(row) = first {
                pick(row.index());
            }
        }
    });
    search.connect_stop_search({
        let window = window.downgrade();
        move |_| {
            if let Some(window) = window.upgrade() {
                window.close();
            }
        }
    });
    cancel.connect_clicked({
        let window = window.downgrade();
        move |_| {
            if let Some(window) = window.upgrade() {
                window.close();
            }
        }
    });
    let keys = gtk4::EventControllerKey::new();
    keys.connect_key_pressed({
        let window = window.downgrade();
        move |_, key, _, _| match window.upgrade() {
            Some(window) if key == gdk::Key::Escape => {
                window.close();
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        }
    });
    window.add_controller(keys);
    window.present();
    search.grab_focus();
}
