// SPDX-License-Identifier: GPL-3.0-or-later
//! The `GtkApplication` that owns the windows.

use std::cell::RefCell;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{gdk, gio};
use linder_core::backend::Backend;
use linder_core::launch::{self, LaunchTab};
use linder_core::{APP_ID, State, prefs};

use crate::live_prefs::LivePrefs;
use crate::{file_manager, icons, style, window};

/// Runs the application until the last window closes. `arguments` are the folders and files
/// named on the command line; GTK turns them into files and passes them to `open`.
pub fn run(backend: Rc<dyn Backend>, arguments: &[String]) -> ExitCode {
    let app = gtk4::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_OPEN)
        .build();
    let state = Rc::new(RefCell::new(State::load(
        &State::default_path(),
        &prefs::default_path(),
    )));
    let live = LivePrefs::start();
    let requested = {
        let (backend, state, live) = (backend.clone(), state.clone(), live.clone());
        Rc::new(
            move |app: &gtk4::Application, opening: Vec<LaunchTab>, startup_id: &str| {
                window::show(
                    app,
                    backend.clone(),
                    state.clone(),
                    live.clone(),
                    opening,
                    startup_id,
                );
            },
        )
    };
    let show = {
        let (backend, state, live) = (backend, state, live.clone());
        Rc::new(move |app: &gtk4::Application, opening: Vec<LaunchTab>| {
            window::present(
                app,
                backend.clone(),
                state.clone(),
                live.clone(),
                opening,
                "",
                // With no window yet, folders named on the command line join the saved tabs
                // (D-060); replacing them would lose them when this window closes.
                app.active_window().is_none(),
            );
        })
    };
    app.connect_startup({
        move |app| {
            file_manager::serve(app, requested.clone());
            crate::motion::follow(live.get().animations);
            if let Some(display) = gdk::Display::default() {
                icons::apply(&display, live.get().icon_theme);
                style::install(&display);
            }
            gtk4::Window::set_default_icon_name(APP_ID);
            watch_for_stalls();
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
    app.connect_activate({
        let show = show.clone();
        move |app| show(app, Vec::new())
    });
    app.connect_open(move |app, files, _| {
        let paths: Vec<PathBuf> = files
            .iter()
            .filter_map(|file| {
                let path = file.path();
                if path.is_none() {
                    tracing::warn!("only folders and files on this computer can be opened");
                }
                path
            })
            .collect();
        let (tabs, skipped) = launch::tabs_for(&paths);
        if skipped > 0 {
            tracing::warn!(skipped, "some of the paths do not exist");
        }
        show(app, tabs);
    });
    // GTK turns the paths into files; our own options were already handled.
    let mut gtk_args = vec![env!("CARGO_BIN_NAME").to_owned()];
    gtk_args.extend(arguments.iter().cloned());
    let code = app.run_with_args(&gtk_args);
    ExitCode::from(code.get())
}

/// With `--debug`, says in the log whenever the interface was blocked for a noticeable time: a
/// timer that should fire every 20 ms and did not.
fn watch_for_stalls() {
    if !tracing::enabled!(tracing::Level::DEBUG) {
        return;
    }
    let last = Rc::new(std::cell::Cell::new(std::time::Instant::now()));
    gtk4::glib::timeout_add_local(std::time::Duration::from_millis(20), move || {
        let now = std::time::Instant::now();
        let gap = now.duration_since(last.replace(now));
        if gap > std::time::Duration::from_millis(100) {
            tracing::debug!(ms = gap.as_millis() as u64, "the interface was blocked");
        }
        gtk4::glib::ControlFlow::Continue
    });
}
