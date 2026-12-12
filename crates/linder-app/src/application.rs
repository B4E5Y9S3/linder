// SPDX-License-Identifier: GPL-3.0-or-later
//! The `GtkApplication` that owns the windows.

use std::cell::RefCell;
use std::process::ExitCode;
use std::rc::Rc;

use gtk4::gdk;
use gtk4::prelude::*;
use linder_core::backend::Backend;
use linder_core::{APP_ID, Settings};

use crate::{icons, style, window};

/// Runs the application until the last window closes.
pub fn run(backend: Rc<dyn Backend>) -> ExitCode {
    let app = gtk4::Application::builder().application_id(APP_ID).build();
    let settings = Rc::new(RefCell::new(Settings::load_from(&Settings::default_path())));
    app.connect_startup(|_| {
        if let Some(display) = gdk::Display::default() {
            icons::install(&display);
            style::install(&display);
        }
    });
    app.connect_activate(move |app| window::present(app, backend.clone(), settings.clone()));
    // Our own arguments were already handled; keep GTK from parsing them.
    let code = app.run_with_args(&[env!("CARGO_BIN_NAME")]);
    ExitCode::from(code.get())
}
