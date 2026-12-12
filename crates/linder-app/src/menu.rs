// SPDX-License-Identifier: GPL-3.0-or-later
//! A tiny one-item context menu.

use gtk4::prelude::*;
use gtk4::{gdk, glib};

/// Shows a popover with a single button at `(x, y)` inside `parent`. `on_click` runs when the
/// button is pressed; the popover closes itself and is removed afterwards.
pub fn show_single_item(
    parent: &gtk4::Widget,
    x: f64,
    y: f64,
    label: &str,
    on_click: impl Fn() + 'static,
) {
    let button = gtk4::Button::with_label(label);
    button.add_css_class("flat");
    let popover = gtk4::Popover::builder()
        .child(&button)
        .has_arrow(false)
        .halign(gtk4::Align::Start)
        .build();
    popover.set_parent(parent);
    popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));

    // The popover owns the button, which owns this handler: hold the popover weakly.
    let weak = popover.downgrade();
    button.connect_clicked(move |_| {
        if let Some(popover) = weak.upgrade() {
            popover.popdown();
        }
        on_click();
    });
    // A popover parented to a widget must be unparented before the widget goes away.
    popover.connect_closed(|popover| {
        let popover = popover.clone();
        glib::idle_add_local_once(move || popover.unparent());
    });
    popover.popup();
}
