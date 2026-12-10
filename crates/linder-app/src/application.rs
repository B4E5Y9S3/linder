// SPDX-License-Identifier: GPL-3.0-or-later
//! The `GtkApplication` that owns the windows.

use std::process::ExitCode;
use std::rc::Rc;

use gtk4::prelude::*;
use linder_core::APP_ID;
use linder_core::backend::Backend;

use crate::window;

/// Runs the application until the last window closes.
pub fn run(backend: Rc<dyn Backend>) -> ExitCode {
    let app = gtk4::Application::builder().application_id(APP_ID).build();
    app.connect_activate(move |app| window::present(app, backend.clone()));
    // Our own arguments were already handled; keep GTK from parsing them.
    let code = app.run_with_args(&[env!("CARGO_BIN_NAME")]);
    ExitCode::from(code.get())
}
