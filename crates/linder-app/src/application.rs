// SPDX-License-Identifier: GPL-3.0-or-later
//! The `GtkApplication` that owns the windows.

use std::cell::RefCell;
use std::process::ExitCode;
use std::rc::Rc;

use gtk4::gdk;
use gtk4::prelude::*;
use linder_core::backend::Backend;
use linder_core::{APP_ID, State, prefs};

use crate::live_prefs::LivePrefs;
use crate::{icons, style, window};

/// Runs the application until the last window closes.
pub fn run(backend: Rc<dyn Backend>) -> ExitCode {
    let app = gtk4::Application::builder().application_id(APP_ID).build();
    let state = Rc::new(RefCell::new(State::load(
        &State::default_path(),
        &prefs::default_path(),
    )));
    let live = LivePrefs::start();
    app.connect_startup({
        let live = live.clone();
        move |_| {
            if let Some(display) = gdk::Display::default() {
                icons::apply(&display, live.get().icon_theme);
                style::install(&display);
            }
            // The icon theme is for the whole app, so it is switched here, once.
            live.connect_changed(|prefs, changes| {
                if changes.icon_theme
                    && let Some(display) = gdk::Display::default()
                {
                    icons::apply(&display, prefs.icon_theme);
                }
            });
        }
    });
    app.connect_activate(move |app| {
        window::present(app, backend.clone(), state.clone(), live.clone());
    });
    // Our own arguments were already handled; keep GTK from parsing them.
    let code = app.run_with_args(&[env!("CARGO_BIN_NAME")]);
    ExitCode::from(code.get())
}
