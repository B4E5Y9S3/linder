// SPDX-License-Identifier: GPL-3.0-or-later
//! "Connect to Server…": an address field and the addresses used lately.

use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{gdk, glib};
use linder_core::server::{self, AddressError};

use crate::i18n::tr;

/// Asks for an address and hands a good one to `connect`.
pub fn show(parent: &gtk4::Window, recent: &[String], connect: Rc<dyn Fn(String)>) {
    let window = gtk4::Window::builder()
        .title(tr("Connect to Server"))
        .transient_for(parent)
        .modal(true)
        .destroy_with_parent(true)
        .default_width(420)
        .build();
    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);
    let field = gtk4::Entry::builder()
        .placeholder_text("smb://server/share, sftp://server")
        .build();
    crate::a11y::label(&field, &tr("Server address"));
    content.append(&field);
    let message = gtk4::Label::builder()
        .css_classes(["error"])
        .xalign(0.0)
        .wrap(true)
        .visible(false)
        .build();
    content.append(&message);

    let go: Rc<dyn Fn(&str)> = {
        let (window, message) = (window.downgrade(), message.clone());
        Rc::new(move |text| match server::parse_address(text) {
            Ok(address) => {
                if let Some(window) = window.upgrade() {
                    window.close();
                }
                connect(address);
            }
            Err(error) => {
                message.set_text(&match error {
                    AddressError::NeedsShare => {
                        tr("Add the name of the share, as in smb://server/share.")
                    }
                    AddressError::NotAServer => tr(
                        "Start the address with smb://, sftp://, ftp://, ftps://, dav://, davs:// or nfs://.",
                    ),
                });
                message.set_visible(true);
            }
        })
    };

    if !recent.is_empty() {
        let list = gtk4::ListBox::new();
        list.set_selection_mode(gtk4::SelectionMode::None);
        for address in recent {
            let label = gtk4::Label::builder()
                .label(address)
                .xalign(0.0)
                .ellipsize(gtk4::pango::EllipsizeMode::Middle)
                .build();
            list.append(&label);
        }
        let (recent, go) = (recent.to_vec(), go.clone());
        list.connect_row_activated(move |_, row| {
            if let Some(address) = usize::try_from(row.index())
                .ok()
                .and_then(|i| recent.get(i))
            {
                go(address);
            }
        });
        content.append(
            &gtk4::Label::builder()
                .label(tr("Recent"))
                .xalign(0.0)
                .css_classes(["dim-label"])
                .build(),
        );
        content.append(&list);
    }

    let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    buttons.set_halign(gtk4::Align::End);
    let cancel = gtk4::Button::with_label(&tr("Cancel"));
    let accept = gtk4::Button::with_label(&tr("Connect"));
    accept.add_css_class("suggested-action");
    buttons.append(&cancel);
    buttons.append(&accept);
    content.append(&buttons);
    window.set_child(Some(&content));

    cancel.connect_clicked({
        let window = window.downgrade();
        move |_| {
            if let Some(window) = window.upgrade() {
                window.close();
            }
        }
    });
    accept.connect_clicked({
        let (field, go) = (field.clone(), go.clone());
        move |_| go(&field.text())
    });
    field.connect_activate(move |field| go(&field.text()));
    let keys = gtk4::EventControllerKey::new();
    keys.connect_key_pressed({
        let window = window.downgrade();
        move |_, key, _, _| {
            if key == gdk::Key::Escape
                && let Some(window) = window.upgrade()
            {
                window.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        }
    });
    window.add_controller(keys);
    window.present();
    field.grab_focus();
}
