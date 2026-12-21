// SPDX-License-Identifier: GPL-3.0-or-later
//! The header-bar button for how folders are shown: Sort By, Descending, Folders First, Show
//! Hidden Files, and the way to the settings file. The choices last for the window's life
//! (D-045); `settings.toml` holds the defaults.

use std::cell::Cell;
use std::rc::Rc;

use gtk4::gio;
use gtk4::prelude::*;
use linder_core::{ListingConfig, SortKey};

use crate::i18n::tr;

const SORTS: [(&str, SortKey); 4] = [
    ("name", SortKey::Name),
    ("kind", SortKey::Kind),
    ("modified", SortKey::Modified),
    ("size", SortKey::Size),
];

fn sort_name(key: SortKey) -> &'static str {
    SORTS
        .iter()
        .find(|(_, k)| *k == key)
        .map_or("name", |(n, _)| n)
}

/// The button, with its actions installed on `window` under the name `view`. `apply` is told
/// every change the person makes; the returned function shows a configuration that was
/// changed elsewhere (Ctrl+H, the settings file).
pub fn build(
    window: &gtk4::ApplicationWindow,
    initial: ListingConfig,
    apply: impl Fn(ListingConfig) + 'static,
    open_settings_file: impl Fn() + 'static,
) -> (gtk4::MenuButton, Rc<dyn Fn(ListingConfig)>) {
    let group = gio::SimpleActionGroup::new();
    let current = Rc::new(Cell::new(initial));
    let apply = Rc::new(apply);

    let sort = gio::SimpleAction::new_stateful(
        "sort",
        Some(glib_string_type()),
        &sort_name(initial.sort).to_variant(),
    );
    sort.connect_change_state({
        let (current, apply) = (current.clone(), apply.clone());
        move |action, value| {
            let Some(name) = value.and_then(|v| v.get::<String>()) else {
                return;
            };
            if let Some((_, key)) = SORTS.iter().find(|(n, _)| *n == name) {
                action.set_state(&name.to_variant());
                current.set(ListingConfig {
                    sort: *key,
                    ..current.get()
                });
                apply(current.get());
            }
        }
    });
    group.add_action(&sort);

    // Each switch changes one field of the configuration.
    let switch = |name: &str, on: bool, change: fn(&mut ListingConfig, bool)| {
        let action = gio::SimpleAction::new_stateful(name, None, &on.to_variant());
        action.connect_change_state({
            let (current, apply) = (current.clone(), apply.clone());
            move |action, value| {
                let Some(on) = value.and_then(|v| v.get::<bool>()) else {
                    return;
                };
                action.set_state(&on.to_variant());
                let mut config = current.get();
                change(&mut config, on);
                current.set(config);
                apply(config);
            }
        });
        group.add_action(&action);
        action
    };
    let descending = switch("descending", initial.descending, |c, on| c.descending = on);
    let folders_first = switch("folders-first", initial.folders_first, |c, on| {
        c.folders_first = on;
    });
    let hidden = switch("hidden", initial.show_hidden, |c, on| c.show_hidden = on);

    let settings_file = gio::SimpleAction::new("settings-file", None);
    settings_file.connect_activate(move |_, _| open_settings_file());
    group.add_action(&settings_file);
    window.insert_action_group("view", Some(&group));

    let show: Rc<dyn Fn(ListingConfig)> = Rc::new(move |config| {
        current.set(config);
        sort.set_state(&sort_name(config.sort).to_variant());
        descending.set_state(&config.descending.to_variant());
        folders_first.set_state(&config.folders_first.to_variant());
        hidden.set_state(&config.show_hidden.to_variant());
    });

    let sort_menu = gio::Menu::new();
    for (name, label) in [
        ("name", tr("Name")),
        ("kind", tr("Kind")),
        ("modified", tr("Date Modified")),
        ("size", tr("Size")),
    ] {
        let item = gio::MenuItem::new(Some(&label), None);
        item.set_action_and_target_value(Some("view.sort"), Some(&name.to_variant()));
        sort_menu.append_item(&item);
    }
    let menu = gio::Menu::new();
    menu.append_submenu(Some(&tr("Sort By")), &sort_menu);
    menu.append(Some(&tr("Descending")), Some("view.descending"));
    menu.append(Some(&tr("Folders First")), Some("view.folders-first"));
    menu.append(Some(&tr("Show Hidden Files")), Some("view.hidden"));
    menu.append(Some(&tr("Settings File…")), Some("view.settings-file"));
    let button = gtk4::MenuButton::builder()
        .icon_name("view-list-symbolic")
        .tooltip_text(tr("View Options"))
        .menu_model(&menu)
        .build();
    crate::a11y::label(&button, &tr("View Options"));
    (button, show)
}

fn glib_string_type() -> &'static gtk4::glib::VariantTy {
    gtk4::glib::VariantTy::STRING
}
