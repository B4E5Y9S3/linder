// SPDX-License-Identifier: GPL-3.0-or-later
//! Carries out what the columns ask for: runs operations, builds the context menus and shows
//! the dialogs.

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::glib;
use gtk4::prelude::*;
use linder_core::backend::Backend;
use linder_core::{
    CoreError, Entry, Jobs, Location, Operation, Outcome, Scheme, Settings, config, terminal,
};

use crate::app_chooser;
use crate::columns_view::{Action, ColumnsView, WeakColumnsView, is_trashed_item};
use crate::errors::message_for_operation;
use crate::i18n::tr;
use crate::menu::{self, Item};
use crate::sidebar::Sidebar;
use crate::window::save_settings;

struct Inner {
    backend: Rc<dyn Backend>,
    jobs: Jobs,
    view: WeakColumnsView,
    window: glib::WeakRef<gtk4::ApplicationWindow>,
    sidebar: Sidebar,
    settings: Rc<RefCell<Settings>>,
}

/// The file operations of one window.
#[derive(Clone)]
pub struct FileOps(Rc<Inner>);

impl FileOps {
    pub fn new(
        backend: &Rc<dyn Backend>,
        view: &ColumnsView,
        window: &gtk4::ApplicationWindow,
        sidebar: &Sidebar,
        settings: &Rc<RefCell<Settings>>,
    ) -> Self {
        Self(Rc::new(Inner {
            backend: backend.clone(),
            jobs: Jobs::default(),
            view: view.downgrade(),
            window: window.downgrade(),
            sidebar: sidebar.clone(),
            settings: settings.clone(),
        }))
    }

    pub fn handle(&self, action: Action) {
        match action {
            Action::Open(entry) => self.open(&entry, None),
            Action::Rename { item, name } => self.run(Operation::Rename {
                item,
                name: name.into(),
            }),
            Action::Trash(entry) => self.run(Operation::Trash {
                item: entry.location,
            }),
            Action::Delete(entry) => self.confirm_delete(entry.location),
            Action::NewFolder(parent) => self.new_folder(parent),
            Action::Menu {
                entry,
                dir,
                widget,
                x,
                y,
            } => {
                let items = match entry {
                    Some(entry) => self.item_menu(entry, dir),
                    None => self.folder_menu(dir),
                };
                if !items.is_empty() {
                    menu::show(&widget, x, y, items);
                }
            }
        }
    }

    pub fn empty_trash(&self) {
        let ops = self.clone();
        self.confirm(
            tr("Empty the Trash?"),
            tr("All items in the Trash will be deleted. You can’t undo this action."),
            tr("Empty Trash"),
            move || ops.run(Operation::EmptyTrash),
        );
    }

    fn new_folder(&self, parent: Location) {
        self.run(Operation::NewFolder {
            parent,
            base: tr("untitled folder"),
        });
    }

    /// Starts an operation; the columns follow the filesystem's own change events.
    fn run(&self, operation: Operation) {
        let (_, job) = self.0.jobs.start(self.0.backend.clone(), operation.clone());
        let ops = self.clone();
        glib::spawn_future_local(async move {
            let result = job.await;
            ops.finished(operation, result);
        });
    }

    fn finished(&self, operation: Operation, result: Result<Outcome, CoreError>) {
        let Some(view) = self.0.view.upgrade() else {
            return;
        };
        match result {
            Ok(outcome) => match (&operation, outcome) {
                (Operation::NewFolder { parent, .. }, Outcome::At(made)) => {
                    view.reveal(parent.clone(), made, true);
                }
                (Operation::Rename { item, .. }, Outcome::At(now)) => {
                    if let Some(dir) = item.parent() {
                        view.reveal(dir, now, false);
                    }
                }
                // The row that had focus is gone; keep the keyboard in its column.
                (Operation::Trash { item } | Operation::Delete { item }, _)
                | (Operation::Restore { item }, _) => {
                    if let Some(dir) = item.parent() {
                        view.focus_dir(&dir);
                    }
                }
                _ => {}
            },
            Err(CoreError::Cancelled) => {}
            Err(error) => self.report(operation, &error),
        }
    }

    /// Says what failed and offers to try again, or to delete where there is no trash.
    fn report(&self, operation: Operation, error: &CoreError) {
        let message = match &operation {
            Operation::NewFolder { .. } => tr("The folder couldn’t be created."),
            Operation::Rename { .. } => tr("The item couldn’t be renamed."),
            Operation::Trash { .. } => tr("The item couldn’t be moved to the Trash."),
            Operation::Delete { .. } => tr("The item couldn’t be deleted."),
            Operation::Restore { .. } => tr("The item couldn’t be put back."),
            Operation::EmptyTrash => tr("Not everything in the Trash could be deleted."),
        };
        let no_trash = match (&operation, error) {
            (Operation::Trash { item }, CoreError::Unsupported) => Some(item.clone()),
            _ => None,
        };
        let (detail, button) = if no_trash.is_some() {
            (
                tr("This location has no Trash. Deleting immediately can’t be undone."),
                tr("Delete Immediately"),
            )
        } else {
            (message_for_operation(error), tr("Retry"))
        };
        let ops = self.clone();
        self.confirm(message, detail, button, move || match &no_trash {
            Some(item) => ops.run(Operation::Delete { item: item.clone() }),
            None => ops.run(operation.clone()),
        });
    }

    fn confirm_delete(&self, item: Location) {
        let ops = self.clone();
        self.confirm(
            format!("{} “{}”?", tr("Delete immediately"), item.display_name()),
            tr("You can’t undo this action."),
            tr("Delete"),
            move || ops.run(Operation::Delete { item: item.clone() }),
        );
    }

    /// A dialog with Cancel (the default, also on Escape) and one other button.
    fn confirm(&self, message: String, detail: String, button: String, run: impl Fn() + 'static) {
        let cancel = tr("Cancel");
        let dialog = gtk4::AlertDialog::builder()
            .modal(true)
            .message(message)
            .detail(detail)
            .buttons([cancel.as_str(), button.as_str()])
            .cancel_button(0)
            .default_button(0)
            .build();
        dialog.choose(
            self.0.window.upgrade().as_ref(),
            gtk4::gio::Cancellable::NONE,
            move |choice| {
                if matches!(choice, Ok(1)) {
                    run();
                }
            },
        );
    }

    fn alert(&self, message: String, detail: String) {
        gtk4::AlertDialog::builder()
            .message(message)
            .detail(detail)
            .build()
            .show(self.0.window.upgrade().as_ref());
    }

    fn open(&self, entry: &Entry, app: Option<String>) {
        let terminal = terminal::command(|name| std::env::var_os(name));
        let opening = self
            .0
            .backend
            .open(&entry.location, app.as_deref(), terminal.as_deref());
        let ops = self.clone();
        glib::spawn_future_local(async move {
            if let Err(error) = opening.await {
                let detail = match error {
                    CoreError::Unsupported => {
                        tr("No application is set to open this kind of file.")
                    }
                    other => message_for_operation(&other),
                };
                ops.alert(tr("The item couldn’t be opened."), detail);
            }
        });
    }

    fn choose_app(&self, entry: Entry) {
        let ops = self.clone();
        app_chooser::show(
            self.0.window.upgrade().as_ref(),
            &entry.display_name.clone(),
            self.0.backend.all_apps(),
            move |id| ops.open(&entry, Some(id)),
        );
    }

    fn open_terminal(&self, dir: &Location) {
        let result = match terminal::command(|name| std::env::var_os(name)) {
            Some(command) => self.0.backend.open_terminal(dir, &command),
            None => Err(CoreError::NotFound),
        };
        if result.is_err() {
            self.alert(
                tr("The terminal couldn’t be started."),
                tr("Set LINDER_TERMINAL to the command of your terminal."),
            );
        }
    }

    fn item(&self, label: String, run: impl Fn(&FileOps) + 'static) -> Item {
        let ops = self.clone();
        Item::action(label, move || run(&ops))
    }

    fn item_menu(&self, entry: Entry, dir: Location) -> Vec<Item> {
        let location = entry.location.clone();
        let mut items = Vec::new();
        if location.scheme() == Scheme::Trash {
            if is_trashed_item(&location) {
                let item = location.clone();
                items.push(self.item(tr("Put Back"), move |ops| {
                    ops.run(Operation::Restore { item: item.clone() });
                }));
                items.push(self.item(tr("Delete Immediately"), move |ops| {
                    ops.confirm_delete(location.clone());
                }));
            }
            return items;
        }
        // Folders open by being selected.
        items.push(self.item(tr("Open"), {
            let (entry, dir) = (entry.clone(), dir.clone());
            move |ops| {
                if !entry.is_dir_like() {
                    ops.open(&entry, None);
                } else if let Some(view) = ops.0.view.upgrade() {
                    view.reveal(dir.clone(), entry.location.clone(), false);
                }
            }
        }));
        if !entry.is_dir_like() {
            let mut apps: Vec<Item> = entry
                .content_type
                .as_deref()
                .map(|kind| self.0.backend.apps_for(kind))
                .unwrap_or_default()
                .into_iter()
                .map(|app| {
                    let entry = entry.clone();
                    self.item(app.name, move |ops| ops.open(&entry, Some(app.id.clone())))
                })
                .collect();
            apps.push(self.item(tr("Other…"), {
                let entry = entry.clone();
                move |ops| ops.choose_app(entry.clone())
            }));
            items.push(Item::Submenu(tr("Open With"), apps));
        }
        items.push(self.item(tr("Rename"), {
            let location = location.clone();
            move |ops| {
                if let Some(view) = ops.0.view.upgrade() {
                    view.reveal(dir.clone(), location.clone(), true);
                }
            }
        }));
        items.push(self.item(tr("Move to Trash"), {
            let item = location.clone();
            move |ops| ops.run(Operation::Trash { item: item.clone() })
        }));
        if entry.is_dir_like() {
            items.push(self.item(tr("Open in Terminal"), {
                let location = location.clone();
                move |ops| ops.open_terminal(&location)
            }));
            let pinned = self.0.settings.borrow().is_pinned(&location);
            if pinned || config::pin_string(&location).is_some() {
                let label = if pinned {
                    tr("Remove from Sidebar")
                } else {
                    tr("Add to Sidebar")
                };
                items.push(self.item(label, move |ops| ops.toggle_pin(&location)));
            }
        }
        items
    }

    fn folder_menu(&self, dir: Location) -> Vec<Item> {
        if dir.scheme() == Scheme::Trash {
            return Vec::new();
        }
        let terminal_dir = dir.clone();
        vec![
            self.item(tr("New Folder"), move |ops| ops.new_folder(dir.clone())),
            self.item(tr("Open in Terminal"), move |ops| {
                ops.open_terminal(&terminal_dir);
            }),
        ]
    }

    fn toggle_pin(&self, location: &Location) {
        let mut settings = self.0.settings.borrow_mut();
        if settings.is_pinned(location) {
            settings.remove_pin(location);
        } else {
            settings.add_pin(location);
        }
        save_settings(&settings);
        self.0.sidebar.set_pins(settings.pinned_locations());
    }
}
