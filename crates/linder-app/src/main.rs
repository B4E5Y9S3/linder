// SPDX-License-Identifier: GPL-3.0-or-later
//! Linder: a Miller-columns file manager for Linux.

mod a11y;
mod app_chooser;
mod application;
mod column;
mod columns_view;
mod conflict_dialog;
mod dnd;
mod entry_object;
mod errors;
mod file_clipboard;
mod file_manager;
mod file_ops;
mod file_picker;
mod i18n;
mod icons;
mod jobs_panel;
mod keymap;
mod leaving;
mod live_prefs;
mod logging;
mod menu;
mod motion;
mod pathbar;
mod picker_window;
mod pool;
mod preview_pane;
mod quick_look;
mod search_panel;
mod server_dialog;
mod sidebar;
mod style;
mod tabs;
mod view_menu;
mod window;

use std::process::ExitCode;
use std::rc::Rc;

use linder_core::backend::Backend;
use linder_core::backend::gio::GioBackend;

const USAGE: &str = "\
Linder: a Miller-columns file manager for Linux

USAGE:
    linder [OPTIONS] [PATH | file:// URI]...

A folder opens in a tab, a file opens its folder with the file selected.
If Linder is already running, a new window opens there.

OPTIONS:
        --debug      Log at debug level (file paths appear in logs at this level)
    -h, --help       Print this help
    -V, --version    Print the version
        --use-as-file-manager
                     Answer other programs' \"Show in folder\" with Linder, for this user
        --undo-use-as-file-manager
                     Leave that choice to the system again
        --use-as-file-picker
                     Choose files with Linder when other programs ask (Hyprland)
        --undo-use-as-file-picker
                     Leave that choice to the system again

ENVIRONMENT:
    LINDER_LOG       Log filter, e.g. LINDER_LOG=linder_core=trace (overrides --debug)
";

struct Args {
    debug: bool,
    /// Folders and files to open, as written on the command line.
    paths: Vec<String>,
    /// Serve file dialogs to other programs instead of opening a window.
    file_picker: bool,
}

enum Parsed {
    Run(Args),
    Exit(ExitCode),
}

fn parse_args(args: impl Iterator<Item = String>) -> Parsed {
    let mut debug = false;
    let mut file_picker = false;
    let mut paths = Vec::new();
    for arg in args {
        match arg.as_str() {
            "--debug" => debug = true,
            "--file-picker-service" => file_picker = true,
            "--use-as-file-manager" => return Parsed::Exit(file_manager::set_priority(true)),
            "--undo-use-as-file-manager" => {
                return Parsed::Exit(file_manager::set_priority(false));
            }
            "--use-as-file-picker" => return Parsed::Exit(file_picker::set_choice(true)),
            "--undo-use-as-file-picker" => return Parsed::Exit(file_picker::set_choice(false)),
            // How the session bus starts us; GTK reads it.
            "--gapplication-service" => paths.push(arg),
            "-h" | "--help" => {
                print!("{USAGE}");
                return Parsed::Exit(ExitCode::SUCCESS);
            }
            "-V" | "--version" => {
                println!("linder {}", env!("CARGO_PKG_VERSION"));
                return Parsed::Exit(ExitCode::SUCCESS);
            }
            other if other.starts_with('-') && other != "-" => {
                eprintln!("linder: unknown argument '{other}'\n\n{USAGE}");
                return Parsed::Exit(ExitCode::from(2));
            }
            path => paths.push(path.to_owned()),
        }
    }
    Parsed::Run(Args {
        debug,
        paths,
        file_picker,
    })
}

fn main() -> ExitCode {
    i18n::init_locale();
    let args = match parse_args(std::env::args().skip(1)) {
        Parsed::Run(args) => args,
        Parsed::Exit(code) => return code,
    };
    let _log_guard = logging::init(args.debug);
    i18n::init();
    // Composition root: the only place that picks a concrete backend.
    let backend: Rc<dyn Backend> = Rc::new(GioBackend::new());
    if args.file_picker {
        return file_picker::run(backend);
    }
    application::run(backend, &args.paths)
}
