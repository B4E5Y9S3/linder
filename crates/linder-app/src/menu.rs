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
    let list = focused_list(parent);
    popover.connect_closed(move |popover| {
        let (popover, list) = (popover.clone(), list.clone());
        glib::idle_add_local_once(move || {
            popover.unparent();
            // The keyboard goes back to the list the menu was for; left alone it lands
            // somewhere else, and the next key acts there.
            if let Some(list) = list {
                list.grab_focus();
            }
        });
    });
    popover.popup();
}

/// The list that has the keyboard: for a column's menu, the column that was clicked, which
/// takes the focus before the menu opens. `parent` may hold several columns, so it cannot
/// say which.
fn focused_list(parent: &gtk4::Widget) -> Option<gtk4::ListView> {
    let focus = parent.root()?.focus()?;
    focus
        .clone()
        .downcast::<gtk4::ListView>()
        .ok()
        .or_else(|| focus.ancestor(gtk4::ListView::static_type()).and_downcast())
}

fn build(items: Vec<Item>, actions: &gio::SimpleActionGroup, next: &mut u32) -> gio::Menu {
    let menu = gio::Menu::new();
    for item in items {
        match item {
            Item::Action(label, run) => {
                let name = format!("item{next}");
                *next += 1;
                let action = gio::SimpleAction::new(&name, None);
                // Run once the menu is gone and the focus is back, so that the action can
                // move it.
                action.connect_activate(move |_, _| {
                    let run = run.clone();
                    glib::idle_add_local_full(glib::Priority::LOW, move || {
                        run();
                        glib::ControlFlow::Break
                    });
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
