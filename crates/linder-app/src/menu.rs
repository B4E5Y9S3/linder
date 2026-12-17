// SPDX-License-Identifier: GPL-3.0-or-later
//! Context menus.

use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{gdk, gio, glib};

/// One line of a menu.
pub enum Item {
    Action(String, Rc<dyn Fn()>),
    Submenu(String, Vec<Item>),
}

impl Item {
    pub fn action(label: String, run: impl Fn() + 'static) -> Self {
        Self::Action(label, Rc::new(run))
    }
}

/// Shows `items` in a popover at `(x, y)` inside `parent`. It removes itself when closed.
pub fn show(parent: &gtk4::Widget, x: f64, y: f64, items: Vec<Item>) {
    let actions = gio::SimpleActionGroup::new();
    let mut next = 0;
    let model = build(items, &actions, &mut next);
    // `NESTED` opens submenus beside their item, instead of sliding the menu over to them.
    let popover = gtk4::PopoverMenu::from_model_full(&model, gtk4::PopoverMenuFlags::NESTED);
    popover.insert_action_group("menu", Some(&actions));
    popover.set_has_arrow(false);
    popover.set_halign(gtk4::Align::Start);
    popover.set_parent(parent);
    popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    // Unparented later: the chosen action runs after the popover has closed.
    popover.connect_closed(|popover| {
        let popover = popover.clone();
        glib::idle_add_local_once(move || popover.unparent());
    });
    popover.popup();
}

fn build(items: Vec<Item>, actions: &gio::SimpleActionGroup, next: &mut u32) -> gio::Menu {
    let menu = gio::Menu::new();
    for item in items {
        match item {
            Item::Action(label, run) => {
                let name = format!("item{next}");
                *next += 1;
                let action = gio::SimpleAction::new(&name, None);
                // Run once the menu is gone, so that the action can move focus.
                action.connect_activate(move |_, _| {
                    let run = run.clone();
                    glib::idle_add_local_once(move || run());
                });
                actions.add_action(&action);
                // An underscore would otherwise mark a mnemonic.
                menu.append(
                    Some(&label.replace('_', "__")),
                    Some(&format!("menu.{name}")),
                );
            }
            Item::Submenu(label, children) => {
                menu.append_submenu(Some(&label), &build(children, actions, next));
            }
        }
    }
    menu
}
