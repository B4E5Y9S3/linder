// SPDX-License-Identifier: GPL-3.0-or-later
//! `org.freedesktop.FileManager1` on the session bus, and the commands that give Linder priority
//! for it.

use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{gio, glib};
use linder_core::launch::LaunchTab;
use linder_core::{filemanager, paths};

use crate::i18n::tr;

const PATH: &str = "/org/freedesktop/FileManager1";

const INTERFACE: &str = r#"<node>
  <interface name="org.freedesktop.FileManager1">
    <method name="ShowFolders">
      <arg type="as" name="URIs" direction="in"/>
      <arg type="s" name="StartupId" direction="in"/>
    </method>
    <method name="ShowItems">
      <arg type="as" name="URIs" direction="in"/>
      <arg type="s" name="StartupId" direction="in"/>
    </method>
    <method name="ShowItemProperties">
      <arg type="as" name="URIs" direction="in"/>
      <arg type="s" name="StartupId" direction="in"/>
    </method>
  </interface>
</node>"#;

/// Opens a window for a request: its tabs and its startup ID.
pub type Show = Rc<dyn Fn(&gtk4::Application, Vec<LaunchTab>, &str)>;

/// Answers other programs for as long as the application runs. `show` gets the tabs of one
/// request and its startup ID, which lets the new window take focus.
pub fn serve(app: &gtk4::Application, show: Show) {
    let Some(connection) = app.dbus_connection() else {
        tracing::warn!("no session bus, so other programs cannot ask to show files");
        return;
    };
    let Some(interface) = gio::DBusNodeInfo::for_xml(INTERFACE)
        .ok()
        .and_then(|node| node.lookup_interface(filemanager::BUS_NAME))
    else {
        tracing::error!("the file manager interface description is broken");
        return;
    };
    let registered = connection
        .register_object(PATH, &interface)
        .method_call({
            let app = app.downgrade();
            move |_, _, _, _, method, parameters, invocation| {
                let Some((uris, startup_id)) = parameters.get::<(Vec<String>, String)>() else {
                    invocation.return_dbus_error(
                        "org.freedesktop.DBus.Error.InvalidArgs",
                        "expected (as, s)",
                    );
                    return;
                };
                // Selecting an item shows its preview, which is what "properties" means here.
                let tabs = match method {
                    "ShowFolders" => filemanager::folder_tabs(&uris),
                    _ => filemanager::item_tabs(&uris),
                };
                tracing::info!(
                    method,
                    asked = uris.len(),
                    tabs = tabs.len(),
                    "asked to show"
                );
                invocation.return_value(None);
                // With nothing to show, a window on the home folder would only puzzle.
                if let Some(app) = app.upgrade()
                    && !tabs.is_empty()
                {
                    show(&app, tabs, &startup_id);
                }
            }
        })
        .build();
    if let Err(error) = registered {
        tracing::warn!(%error, "could not offer the file manager interface");
        return;
    }
    // Waits in line if another file manager has the name, and gets it when that one quits.
    gio::bus_own_name_on_connection(
        &connection,
        filemanager::BUS_NAME,
        gio::BusNameOwnerFlags::NONE,
        |_, _| tracing::debug!("answering file manager requests"),
        |_, _| tracing::debug!("another program answers file manager requests"),
    );
}

/// `--use-as-file-manager` and `--undo-use-as-file-manager`.
pub fn set_priority(wanted: bool) -> ExitCode {
    let data_home = paths::data_home();
    let done = if wanted {
        // Inside an AppImage the running binary is at a path that goes away with it.
        std::env::var_os("APPIMAGE")
            .map(PathBuf::from)
            .map_or_else(std::env::current_exe, Ok)
            .and_then(|program| filemanager::take_priority(&data_home, &program))
            .map(|_| tr("Linder now answers \u{201c}Show in folder\u{201d} for you."))
    } else {
        filemanager::give_up_priority(&data_home).map(|removed| {
            if removed {
                tr("Removed. The system decides again which file manager answers.")
            } else {
                tr("There was nothing to undo.")
            }
        })
    };
    match done {
        Ok(message) => {
            println!("{message}");
            if !reload_bus() {
                println!("{}", tr("Log out and in again for this to take effect."));
            } else if wanted {
                println!(
                    "{}",
                    tr(
                        "If another file manager is running, quit it first (for example: nautilus -q)."
                    )
                );
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("linder: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Makes the bus read its service files again.
fn reload_bus() -> bool {
    gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
        .and_then(|bus| {
            bus.call_sync(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
                "ReloadConfig",
                None::<&glib::Variant>,
                None,
                gio::DBusCallFlags::NONE,
                5000,
                gio::Cancellable::NONE,
            )
        })
        .is_ok()
}
