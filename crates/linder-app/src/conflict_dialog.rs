// SPDX-License-Identifier: GPL-3.0-or-later
//! "An item with that name is already here": Replace, Skip, Keep Both or Cancel.

use futures::FutureExt;
use futures::channel::oneshot;
use futures::future::LocalBoxFuture;
use gtk4::glib;
use gtk4::prelude::*;
use linder_core::EntryKind;
use linder_core::transfer::{Choice, Conflict, Decision};

use crate::i18n::tr;
use crate::preview_pane::format_time;

/// Shows the dialog. The future ends with the answer; closing the window means Cancel. The
/// returned window lets the caller close it, for example when the job is cancelled elsewhere.
pub fn show(
    parent: Option<&gtk4::ApplicationWindow>,
    conflict: &Conflict,
) -> (
    LocalBoxFuture<'static, Decision>,
    glib::WeakRef<gtk4::Window>,
) {
    let (sender, receiver) = oneshot::channel::<Decision>();
    let sender = std::rc::Rc::new(std::cell::RefCell::new(Some(sender)));

    let window = gtk4::Window::builder()
        .modal(true)
        .title(tr("Item already exists"))
        .resizable(false)
        .build();
    window.set_transient_for(parent);

    let name = &conflict.source.display_name;
    let folder = conflict.dest_dir.display_name();
    let heading = gtk4::Label::builder()
        .label(format!("“{name}” {} “{folder}”.", tr("already exists in")))
        .wrap(true)
        .max_width_chars(48)
        .xalign(0.0)
        .css_classes(["title-4"])
        .build();
    let mut lines = vec![
        format!("{}  {}", tr("Already there:"), describe(&conflict.existing)),
        format!("{}  {}", tr("New:"), describe(&conflict.source)),
    ];
    if !conflict.can_replace() {
        lines.push(tr(
            "A folder can’t be replaced by a file, or the other way round.",
        ));
    }
    let detail = gtk4::Label::builder()
        .label(lines.join("\n"))
        .wrap(true)
        .max_width_chars(56)
        .xalign(0.0)
        .build();
    let all = gtk4::CheckButton::with_label(&tr("Apply to all"));

    let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    buttons.set_halign(gtk4::Align::End);
    let add = |label: String, choice: Choice, class: Option<&str>| {
        let button = gtk4::Button::with_label(&label);
        if let Some(class) = class {
            button.add_css_class(class);
        }
        let (sender, window, all) = (sender.clone(), window.downgrade(), all.downgrade());
        button.connect_clicked(move |_| {
            let apply_to_all = all.upgrade().is_some_and(|all| all.is_active());
            if let Some(sender) = sender.borrow_mut().take() {
                let _ = sender.send(Decision {
                    choice,
                    apply_to_all,
                });
            }
            if let Some(window) = window.upgrade() {
                window.close();
            }
        });
        buttons.append(&button);
        button
    };
    add(tr("Cancel"), Choice::Cancel, None);
    add(tr("Skip"), Choice::Skip, None);
    let keep = add(tr("Keep Both"), Choice::KeepBoth, Some("suggested-action"));
    if conflict.can_replace() {
        add(tr("Replace"), Choice::Replace, Some("destructive-action"));
    }

    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    content.set_margin_top(18);
    content.set_margin_bottom(18);
    content.set_margin_start(18);
    content.set_margin_end(18);
    content.append(&heading);
    content.append(&detail);
    content.append(&all);
    content.append(&buttons);
    window.set_child(Some(&content));
    window.set_default_widget(Some(&keep));
    window.present();
    keep.grab_focus();

    let handle = window.downgrade();
    let future = async move {
        receiver.await.unwrap_or(Decision {
            choice: Choice::Cancel,
            apply_to_all: false,
        })
    }
    .boxed_local();
    (future, handle)
}

/// "12 KB, modified 3/4/26", or "Folder".
fn describe(entry: &linder_core::Entry) -> String {
    let what = match entry.kind {
        EntryKind::Dir => tr("Folder"),
        _ => entry
            .size
            .map(|s| glib::format_size(s).to_string())
            .unwrap_or_default(),
    };
    match entry.modified.and_then(format_time) {
        Some(time) => format!("{what}, {} {time}", tr("modified")),
        None => what,
    }
}
