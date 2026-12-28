// SPDX-License-Identifier: GPL-3.0-or-later
//! The animations (D-063): short, and off when GTK's animations are off or the settings say so.

use std::cell::Cell;
use std::rc::Rc;

use gtk4::glib;
use gtk4::prelude::*;

/// How long everything takes. The stylesheet uses the same figure.
pub const DURATION_MS: u32 = 150;

/// Applies the setting. CSS animations and widget transitions follow GTK's switch by themselves,
/// so turning that off is all it takes; turning it back on returns it to what the desktop says.
pub fn follow(wanted: bool) {
    let Some(settings) = gtk4::Settings::default() else {
        return;
    };
    if wanted {
        settings.reset_property("gtk-enable-animations");
    } else {
        settings.set_gtk_enable_animations(false);
    }
}

fn enabled() -> bool {
    gtk4::Settings::default().is_some_and(|s| s.is_gtk_enable_animations())
}

/// Fades `widget` in, again if it just did. CSS only restarts an animation when its name
/// changes, hence the two classes that take turns.
pub fn fade_in(widget: &impl IsA<gtk4::Widget>) {
    if widget.has_css_class("linder-fade-a") {
        widget.remove_css_class("linder-fade-a");
        widget.add_css_class("linder-fade-b");
    } else {
        widget.remove_css_class("linder-fade-b");
        widget.add_css_class("linder-fade-a");
    }
}

/// Calls `step` with values easing from `from` to `to`, frame by frame. A newer tween with the
/// same `turn` takes over from an older one.
pub fn tween(
    widget: &impl IsA<gtk4::Widget>,
    turn: &Rc<Cell<u64>>,
    from: f64,
    to: f64,
    step: impl Fn(f64) + 'static,
) {
    let mine = turn.get() + 1;
    turn.set(mine);
    if !enabled() || !widget.is_mapped() {
        step(to);
        return;
    }
    let turn = turn.clone();
    let start = Cell::new(None);
    widget.add_tick_callback(move |_, clock| {
        if turn.get() != mine {
            return glib::ControlFlow::Break;
        }
        let now = clock.frame_time();
        let began = start.get().unwrap_or_else(|| {
            start.set(Some(now));
            now
        });
        let done = ((now - began) as f64 / (f64::from(DURATION_MS) * 1000.0)).min(1.0);
        // Quick at first, settling at the end.
        step(from + (to - from) * (1.0 - (1.0 - done).powi(3)));
        if done < 1.0 {
            glib::ControlFlow::Continue
        } else {
            glib::ControlFlow::Break
        }
    });
}
