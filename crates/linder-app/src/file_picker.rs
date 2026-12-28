// SPDX-License-Identifier: GPL-3.0-or-later
//! The portal backend that other programs reach for a file dialog (D-057): the D-Bus side, and
//! the commands that choose it. The window is in `picker_window`.

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{gdk, gio, glib};
use linder_core::backend::Backend;
use linder_core::clipboard::to_uri;
use linder_core::picker::{Kind, Rule};
use linder_core::{paths, picker};

use crate::i18n::tr;
use crate::live_prefs::LivePrefs;
use crate::picker_window::{self, Answer, Request};
use crate::{icons, style};

const APP_ID: &str = "io.github.B4E5Y9S3.Linder.FilePicker";
const BUS_NAME: &str = "org.freedesktop.impl.portal.desktop.linder";
const PATH: &str = "/org/freedesktop/portal/desktop";

const INTERFACES: &str = r#"<node>
  <interface name="org.freedesktop.impl.portal.FileChooser">
    <method name="OpenFile">
      <arg type="o" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/>
      <arg type="s" direction="in"/><arg type="a{sv}" direction="in"/>
      <arg type="u" direction="out"/><arg type="a{sv}" direction="out"/>
    </method>
    <method name="SaveFile">
      <arg type="o" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/>
      <arg type="s" direction="in"/><arg type="a{sv}" direction="in"/>
      <arg type="u" direction="out"/><arg type="a{sv}" direction="out"/>
    </method>
    <method name="SaveFiles">
      <arg type="o" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/>
      <arg type="s" direction="in"/><arg type="a{sv}" direction="in"/>
      <arg type="u" direction="out"/><arg type="a{sv}" direction="out"/>
    </method>
  </interface>
  <interface name="org.freedesktop.impl.portal.Request">
    <method name="Close"/>
  </interface>
</node>"#;

/// A byte-string option, which the portal ends with a NUL.
fn bytes(mut raw: Vec<u8>) -> OsString {
    if raw.last() == Some(&0) {
        raw.pop();
    }
    OsString::from_vec(raw)
}

type NamedFilter = (String, Vec<Rule>);
type Choice = (String, String, Vec<(String, String)>, String);

/// Reads the arguments of a call. `None` if they are not what the interface says.
fn read(method: &str, parameters: &glib::Variant) -> Option<(Request, Vec<(String, String)>)> {
    if parameters.n_children() != 5 {
        return None;
    }
    let parent: String = parameters.child_value(2).get()?;
    let title: String = parameters.child_value(3).get()?;
    let options = glib::VariantDict::new(Some(&parameters.child_value(4)));
    let flag = |key| options.lookup::<bool>(key).ok().flatten().unwrap_or(false);
    let text = |key| options.lookup::<String>(key).ok().flatten();
    let path = |key| {
        options
            .lookup::<Vec<u8>>(key)
            .ok()
            .flatten()
            .map(|raw| PathBuf::from(bytes(raw)))
    };

    let mut folder = path("current_folder");
    let mut suggested = None;
    let kind = match method {
        "OpenFile" => Kind::Open {
            multiple: flag("multiple"),
            directory: flag("directory"),
        },
        "SaveFile" => {
            let mut name = text("current_name").unwrap_or_default();
            // Saving over an existing file: start where it is.
            if let Some(file) = path("current_file") {
                if let Some(file_name) = file.file_name() {
                    name = file_name.to_string_lossy().into_owned();
                }
                folder = file.parent().map(PathBuf::from);
                suggested = Some(file);
            }
            Kind::Save { name }
        }
        "SaveFiles" => Kind::SaveFiles {
            names: options
                .lookup::<Vec<Vec<u8>>>("files")
                .ok()
                .flatten()
                .unwrap_or_default()
                .into_iter()
                .filter_map(|raw| PathBuf::from(bytes(raw)).file_name().map(Into::into))
                .collect(),
        },
        _ => return None,
    };
    let mut filters = options
        .lookup::<Vec<NamedFilter>>("filters")
        .ok()
        .flatten()
        .unwrap_or_default();
    let current = options
        .lookup::<NamedFilter>("current_filter")
        .ok()
        .flatten();
    let filter = match current {
        Some(current) => filters
            .iter()
            .position(|f| *f == current)
            .unwrap_or_else(|| {
                filters.push(current);
                filters.len() - 1
            }),
        None => 0,
    };
    // Extra choices a program may add are not shown; it gets their defaults back.
    let choices = options
        .lookup::<Vec<Choice>>("choices")
        .ok()
        .flatten()
        .unwrap_or_default()
        .into_iter()
        .map(|(id, _, offered, default)| {
            let fallback = offered.first().map_or("false", |o| o.0.as_str());
            let value = if default.is_empty() {
                fallback.to_owned()
            } else {
                default
            };
            (id, value)
        })
        .collect();
    let request = Request {
        kind,
        title,
        accept_label: text("accept_label"),
        folder,
        suggested,
        filters,
        filter,
        parent,
    };
    Some((request, choices))
}

/// The `(ua{sv})` the portal expects: 0 with the choice, or 1 for cancelled.
fn reply(answer: Option<Answer>, choices: &[(String, String)]) -> glib::Variant {
    let results = glib::VariantDict::new(None);
    let code: u32 = match answer {
        Some(answer) => {
            let uris: Vec<String> = answer.chosen.iter().filter_map(to_uri).collect();
            results.insert("uris", uris);
            if let Some(filter) = answer.filter {
                results.insert("current_filter", filter);
            }
            if !choices.is_empty() {
                results.insert("choices", choices.to_vec());
            }
            0
        }
        None => 1,
    };
    glib::Variant::tuple_from_iter([code.to_variant(), results.end()])
}

fn interface(name: &str) -> Option<gio::DBusInterfaceInfo> {
    gio::DBusNodeInfo::for_xml(INTERFACES)
        .ok()?
        .lookup_interface(name)
}

/// Offers the interface and takes the bus name. `ended` is called if the name is lost.
fn serve(backend: Rc<dyn Backend>, live: LivePrefs, ended: glib::MainLoop) -> bool {
    let (Ok(connection), Some(chooser)) = (
        gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE),
        interface("org.freedesktop.impl.portal.FileChooser"),
    ) else {
        tracing::error!("no session bus to offer the file picker on");
        return false;
    };
    let registered = connection
        .register_object(PATH, &chooser)
        .method_call({
            move |connection, _, _, _, method, parameters, invocation| {
                let Some((request, choices)) = read(method, &parameters) else {
                    invocation.return_dbus_error(
                        "org.freedesktop.DBus.Error.InvalidArgs",
                        "not a file chooser request",
                    );
                    return;
                };
                let handle = parameters.child_value(0);
                open(
                    &connection,
                    handle.str(),
                    request,
                    choices,
                    invocation,
                    backend.clone(),
                    live.clone(),
                );
            }
        })
        .build();
    if let Err(error) = registered {
        tracing::error!(%error, "could not offer the file picker");
        return false;
    }
    gio::bus_own_name_on_connection(
        &connection,
        BUS_NAME,
        gio::BusNameOwnerFlags::NONE,
        |_, _| {},
        move |_, _| {
            tracing::warn!("another process is already the file picker");
            ended.quit();
        },
    );
    true
}

/// Takes light or dark, and the theme, from where the desktop keeps them (nwg-look writes them
/// there). GTK would normally learn this through the portal, which this process must not ask
/// (`GDK_DEBUG=no-portals`). Read for every dialog, so a change needs no restart.
fn follow_desktop_theme() {
    const SCHEMA: &str = "org.gnome.desktop.interface";
    let Some(schema) =
        gio::SettingsSchemaSource::default().and_then(|source| source.lookup(SCHEMA, true))
    else {
        return;
    };
    let Some(gtk) = gtk4::Settings::default() else {
        return;
    };
    let desktop = gio::Settings::new(SCHEMA);
    let dark = schema.has_key("color-scheme") && desktop.string("color-scheme") == "prefer-dark";
    if schema.has_key("gtk-theme") {
        gtk.set_gtk_theme_name(Some(&desktop.string("gtk-theme")));
    }
    gtk.set_gtk_application_prefer_dark_theme(dark);
    // GTK 4.20 and later have their own setting for this.
    if let Some(property) = gtk.find_property("gtk-interface-color-scheme")
        && let Some(values) = glib::EnumClass::with_type(property.value_type())
        && let Some(value) = values.to_value_by_nick(if dark { "dark" } else { "light" })
    {
        gtk.set_property_from_value("gtk-interface-color-scheme", &value);
    }
}

/// Shows the window for one call and answers it, once.
#[allow(clippy::too_many_arguments)]
fn open(
    connection: &gio::DBusConnection,
    handle: Option<&str>,
    request: Request,
    choices: Vec<(String, String)>,
    invocation: gio::DBusMethodInvocation,
    backend: Rc<dyn Backend>,
    live: LivePrefs,
) {
    let registration: Rc<std::cell::RefCell<Option<gio::RegistrationId>>> = Rc::default();
    let done = {
        let (connection, registration) = (connection.clone(), registration.clone());
        move |answer: Option<Answer>| {
            if let Some(id) = registration.take() {
                let _ = connection.unregister_object(id);
            }
            invocation.return_value(Some(&reply(answer, &choices)));
        }
    };
    follow_desktop_theme();
    let cancel = picker_window::open(backend, live, request, done);
    // The caller takes its request back through this object.
    if let (Some(handle), Some(info)) = (handle, interface("org.freedesktop.impl.portal.Request")) {
        let id = connection
            .register_object(handle, &info)
            .method_call(move |_, _, _, _, _, _, invocation| {
                invocation.return_value(None);
                cancel();
            })
            .build();
        match id {
            Ok(id) => *registration.borrow_mut() = Some(id),
            Err(error) => tracing::warn!(%error, "the request cannot be taken back"),
        }
    }
}

/// `linder --file-picker-service`: answers requests until the session ends.
///
/// This is deliberately not a `GtkApplication`: that asks the portal for things while starting,
/// and the portal is waiting for us to start.
pub fn run(backend: Rc<dyn Backend>) -> ExitCode {
    // Window rules see this as the class of the dialog.
    glib::set_prgname(Some(APP_ID));
    if let Err(error) = gtk4::init() {
        eprintln!("linder: {error}");
        return ExitCode::FAILURE;
    }
    let live = LivePrefs::start();
    crate::motion::follow(live.get().animations);
    if let Some(display) = gdk::Display::default() {
        icons::apply(&display, live.get().icon_theme);
        style::install(&display);
    }
    let main_loop = glib::MainLoop::new(None, false);
    if !serve(backend, live, main_loop.clone()) {
        return ExitCode::FAILURE;
    }
    main_loop.run();
    ExitCode::SUCCESS
}

/// `--use-as-file-picker` and `--undo-use-as-file-picker`.
pub fn set_choice(use_linder: bool) -> ExitCode {
    const FILE: &str = "xdg-desktop-portal/hyprland-portals.conf";
    let user = paths::config_home().join(FILE);
    let system = std::fs::read_to_string(PathBuf::from("/usr/share").join(FILE))
        .unwrap_or_else(|_| "[preferred]\ndefault=hyprland;gtk\n".to_owned());
    if let Err(error) = picker::configure_file(&user, &system, use_linder) {
        eprintln!("linder: {error}");
        return ExitCode::FAILURE;
    }
    println!("{}: {}", tr("Updated"), user.display());
    // The portal reads its configuration when it starts.
    let restarted = std::process::Command::new("systemctl")
        .args(["--user", "try-restart", "xdg-desktop-portal.service"])
        .status()
        .is_ok_and(|status| status.success());
    if !restarted {
        println!("{}", tr("Log out and in again for this to take effect."));
    }
    ExitCode::SUCCESS
}
