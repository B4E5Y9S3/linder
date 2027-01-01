// SPDX-License-Identifier: GPL-3.0-or-later
//! Carries out what the columns ask for: runs operations, builds the context menus and shows
//! the dialogs.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gtk4::glib;
use gtk4::prelude::*;
use linder_core::backend::Backend;
use linder_core::clipboard::ClipboardFiles;
use linder_core::telemetry::next_op_id;
use linder_core::transfer::{
    self, Failure, Item as TransferItem, Mode, Resolver, TransferProgress,
};
use linder_core::undo::{Changes, Journal, Record, Reverting, UndoError};
use linder_core::{
    CoreError, Entry, Hooks, Jobs, Location, Operation, Outcome, Scheme, State, state, terminal,
};

use crate::app_chooser;
use crate::columns_view::{Action, ColumnsView, is_trashed_item};
use crate::conflict_dialog;
use crate::dnd::Dest;
use crate::errors::message_for_operation;
use crate::file_clipboard::FileClipboard;
use crate::i18n::tr;
use crate::jobs_panel::JobsPanel;
use crate::leaving;
use crate::live_prefs::LivePrefs;
use crate::menu::{self, Item};
use crate::sidebar::Sidebar;
use crate::window::save_state;

/// Finds the view of the active tab.
type ViewSource = Rc<dyn Fn() -> Option<ColumnsView>>;

/// Opens a folder in a new tab.
type NewTab = Rc<dyn Fn(Location)>;

struct Inner {
    backend: Rc<dyn Backend>,
    jobs: Jobs,
    panel: JobsPanel,
    clipboard: FileClipboard,
    /// The open conflict dialog of each job, to close it when the job is cancelled.
    dialogs: RefCell<HashMap<u64, glib::WeakRef<gtk4::Window>>>,
    /// The view of the active tab, set by the window.
    view_source: RefCell<Option<ViewSource>>,
    /// Opens a folder in a new tab, set by the window.
    new_tab: RefCell<Option<NewTab>>,
    /// Told after every operation, for lists that do not follow the filesystem.
    after: RefCell<Option<Rc<dyn Fn()>>>,
    window: glib::WeakRef<gtk4::Window>,
    sidebar: Sidebar,
    settings: Rc<RefCell<State>>,
    prefs: LivePrefs,
}

/// The file operations of one window.
#[derive(Clone)]
pub struct FileOps(Rc<Inner>);

impl FileOps {
    pub fn new(
        backend: &Rc<dyn Backend>,
        window: &impl IsA<gtk4::Window>,
        sidebar: &Sidebar,
        settings: &Rc<RefCell<State>>,
        prefs: &LivePrefs,
    ) -> Self {
        Self(Rc::new(Inner {
            backend: backend.clone(),
            jobs: Jobs::default(),
            panel: JobsPanel::new(),
            clipboard: FileClipboard::new(window.upcast_ref::<gtk4::Window>().clipboard()),
            dialogs: RefCell::default(),
            view_source: RefCell::new(None),
            new_tab: RefCell::new(None),
            after: RefCell::new(None),
            window: window.upcast_ref::<gtk4::Window>().downgrade(),
            sidebar: sidebar.clone(),
            settings: settings.clone(),
            prefs: prefs.clone(),
        }))
    }

    /// Says how to find the view that file operations should show their results in.
    pub fn set_view_source(&self, source: impl Fn() -> Option<ColumnsView> + 'static) {
        *self.0.view_source.borrow_mut() = Some(Rc::new(source));
    }

    /// Calls `f` after each operation and undo.
    pub fn connect_after(&self, f: impl Fn() + 'static) {
        *self.0.after.borrow_mut() = Some(Rc::new(f));
    }

    /// Says how to open a folder in a new tab.
    pub fn set_new_tab(&self, open: impl Fn(Location) + 'static) {
        *self.0.new_tab.borrow_mut() = Some(Rc::new(open));
    }

    fn view(&self) -> Option<ColumnsView> {
        let source = self.0.view_source.borrow().clone();
        source.and_then(|source| source())
    }

    fn open_in_new_tab(&self, location: Location) {
        let open = self.0.new_tab.borrow().clone();
        if let Some(open) = open {
            open(location);
        }
    }

    /// The button for the header bar.
    pub fn jobs_button(&self) -> &gtk4::MenuButton {
        self.0.panel.button()
    }

    pub fn handle(&self, action: Action) {
        match action {
            Action::Open(entries) => self.open(&entries, None),
            Action::QuickLook => {
                if let (Some(window), Some(view)) = (self.0.window.upgrade(), self.view()) {
                    let ops = self.clone();
                    let open = Rc::new(move |entries: Vec<Entry>| ops.open(&entries, None));
                    crate::quick_look::show(&window, Rc::new(view), Some(open));
                }
            }
            Action::Rename { item, name } => self.start(Operation::Rename {
                item,
                name: name.into(),
            }),
            Action::Trash(entries) => self.start(Operation::Trash {
                items: locations(&entries),
            }),
            Action::Delete(entries) => self.confirm_delete(locations(&entries)),
            Action::NewFolder(parent) => self.new_folder(parent),
            Action::Drop { files, dest, mode } => self.drop_files(files, dest, mode),
            Action::Copy(entries) => self.copy_to_clipboard(&entries, false),
            Action::Cut(entries) => self.copy_to_clipboard(&entries, true),
            Action::Paste(dir) => self.paste(dir),
            Action::Duplicate(entries) => self.duplicate(&entries),
            Action::Menu {
                entries,
                dir,
                widget,
                x,
                y,
            } => {
                let items = if entries.is_empty() {
                    self.folder_menu(dir)
                } else {
                    self.item_menu(entries, dir)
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
            move || ops.start(Operation::EmptyTrash),
        );
    }

    fn new_folder(&self, parent: Location) {
        self.start(Operation::NewFolder {
            parent,
            base: tr("untitled folder"),
        });
    }

    // ---- clipboard --------------------------------------------------------------------------

    fn copy_to_clipboard(&self, entries: &[Entry], cut: bool) {
        self.0.clipboard.set(&ClipboardFiles {
            cut,
            items: locations(entries),
        });
    }

    fn paste(&self, dest_dir: Location) {
        let ops = self.clone();
        glib::spawn_future_local(async move {
            let Some(files) = ops.0.clipboard.read().await else {
                return;
            };
            let mode = if files.cut { Mode::Move } else { Mode::Copy };
            let items: Vec<TransferItem> = files
                .items
                .into_iter()
                .map(|src| TransferItem {
                    src,
                    dest_dir: dest_dir.clone(),
                })
                .collect();
            if ops.start_transfer(mode, items) && files.cut {
                // What was cut is moved once; a second paste would find nothing.
                ops.0.clipboard.clear();
            }
        });
    }

    /// What files dragged somewhere turn into: the same jobs as paste and Move to Trash.
    pub fn drop_files(&self, files: Vec<Location>, dest: Dest, mode: Mode) {
        // Nothing leaves the trash by dragging.
        let files: Vec<Location> = files
            .into_iter()
            .filter(|f| f.scheme() == Scheme::Local)
            .collect();
        if files.is_empty() {
            return;
        }
        match dest {
            Dest::Trash => self.start(Operation::Trash { items: files }),
            Dest::Folder(dest_dir) => {
                let items = linder_core::dnd::movable(&files, &dest_dir)
                    .into_iter()
                    .map(|src| TransferItem {
                        src,
                        dest_dir: dest_dir.clone(),
                    })
                    .collect();
                self.start_transfer(mode, items);
            }
        }
    }

    fn duplicate(&self, entries: &[Entry]) {
        let items = entries
            .iter()
            .filter_map(|entry| {
                Some(TransferItem {
                    src: entry.location.clone(),
                    dest_dir: entry.location.parent()?,
                })
            })
            .collect();
        self.start_transfer(Mode::Copy, items);
    }

    /// Starts a copy or move, unless it makes no sense. Returns whether it was started.
    fn start_transfer(&self, mode: Mode, items: Vec<TransferItem>) -> bool {
        if items.is_empty() {
            return false;
        }
        if let Err(error) = transfer::check(&items) {
            self.alert(tr("This can’t be done."), message_for_operation(&error));
            return false;
        }
        self.start(Operation::Transfer { mode, items });
        true
    }

    // ---- running operations -----------------------------------------------------------------

    /// Starts an operation: quick ones run silently, the others get a place in the panel.
    fn start(&self, operation: Operation) {
        if leaving::blocks(&operation) {
            self.alert(
                tr("Still being deleted"),
                tr("Wait until that has finished."),
            );
            return;
        }
        // What is going leaves the columns now, not when the work is done.
        if let Operation::Trash { items } | Operation::Delete { items } = &operation {
            leaving::add(items);
            if let Some(view) = self.view() {
                view.hide(items);
            }
        }
        let background = match &operation {
            Operation::Transfer { .. } | Operation::Delete { .. } | Operation::EmptyTrash => true,
            Operation::Trash { items } | Operation::Restore { items } => items.len() > 1,
            Operation::NewFolder { .. } | Operation::Rename { .. } => false,
        };
        if background {
            self.background(operation);
        } else {
            self.run(operation);
        }
    }

    /// Files what an operation did, so that it can be undone.
    fn remember(&self, operation: &Operation, changes: &Changes) {
        // Ended, however it ended: what is still there shows again.
        if let Operation::Trash { items } | Operation::Delete { items } = operation {
            leaving::remove(items);
            if let Some(view) = self.view() {
                view.reread(|dir| items.iter().any(|i| i.parent().as_ref() == Some(dir)));
            }
        }
        self.refresh_unannounced();
        let Some(label) = undo_label(operation) else {
            return;
        };
        let (backend, changes) = (self.0.backend.clone(), changes.take());
        glib::spawn_future_local(async move {
            if let Some(record) = Record::new(&*backend, label, changes).await {
                JOURNAL.with_borrow_mut(|journal| journal.push(record));
            }
        });
    }

    fn refresh_unannounced(&self) {
        let after = self.0.after.borrow().clone();
        if let Some(after) = after {
            after();
        }
        if let Some(view) = self.view() {
            view.refresh_unannounced();
        }
    }

    /// Takes the last action back, or with `redo` does it again (D-064).
    pub fn undo(&self, redo: bool) {
        // One at a time: the next depends on how this one ends.
        if REVERTING.get() {
            return;
        }
        let Some(record) = JOURNAL.with_borrow_mut(|journal| journal.take(redo)) else {
            return;
        };
        REVERTING.set(true);
        // Listed like a copy; it shows itself only if it takes a while.
        let id = next_op_id();
        let state = Rc::new(RefCell::new(TransferProgress::default()));
        let run = Reverting::new({
            let state = state.clone();
            move |progress| *state.borrow_mut() = progress.clone()
        });
        let verb = if redo { tr("Redo") } else { tr("Undo") };
        let stopper = run.stopper();
        self.0
            .panel
            .add(id, &format!("{verb} {}", record.label), state, move || {
                stopper.stop();
            });
        let ops = self.clone();
        glib::spawn_future_local(async move {
            let label = record.label.clone();
            let reverted = record.revert(&*ops.0.backend, &run).await;
            REVERTING.set(false);
            ops.0.panel.done(id);
            ops.refresh_unannounced();
            match reverted {
                Ok(reverted) => {
                    if let Some(back) = reverted.done {
                        for (from, to) in back.moves() {
                            ops.follow_pins(from, to);
                        }
                        JOURNAL.with_borrow_mut(|journal| journal.put_back(back, redo));
                    }
                    // Stopped: the rest can still be taken back.
                    if let Some(left) = reverted.left {
                        JOURNAL.with_borrow_mut(|journal| journal.put_back(left, !redo));
                    }
                }
                Err(error) => {
                    let title = if redo {
                        tr("Can’t redo")
                    } else {
                        tr("Can’t undo")
                    };
                    let detail = match error {
                        UndoError::Changed => {
                            tr("Something has changed since, so nothing was touched.")
                        }
                        UndoError::Failed(error) => message_for_operation(&error),
                    };
                    ops.alert(format!("{title} “{label}”"), detail);
                }
            }
        });
    }

    /// Runs a quick operation; the columns follow the filesystem's own change events.
    fn run(&self, operation: Operation) {
        let changes = Changes::default();
        let hooks = Hooks {
            changes: Some(changes.clone()),
            ..Hooks::default()
        };
        let (_, job) = self
            .0
            .jobs
            .start_with(self.0.backend.clone(), operation.clone(), hooks);
        let ops = self.clone();
        glib::spawn_future_local(async move {
            let result = job.await;
            ops.remember(&operation, &changes);
            ops.finished(operation, result);
        });
    }

    fn finished(&self, operation: Operation, result: Result<Outcome, CoreError>) {
        let Some(view) = self.view() else {
            return;
        };
        match result {
            Ok(outcome) => match (&operation, outcome) {
                (Operation::NewFolder { parent, .. }, Outcome::At(made)) => {
                    view.reveal(parent.clone(), made, true);
                }
                (Operation::Rename { item, .. }, Outcome::At(now)) => {
                    self.follow_pins(item, &now);
                    if let Some(dir) = item.parent() {
                        view.reveal(dir, now, false);
                    }
                }
                // The row that had focus is gone; keep the keyboard in its column.
                (
                    Operation::Trash { items }
                    | Operation::Delete { items }
                    | Operation::Restore { items },
                    _,
                ) => {
                    if let Some(dir) = items.first().and_then(Location::parent) {
                        view.focus_dir(&dir);
                    }
                }
                _ => {}
            },
            Err(CoreError::Cancelled) => {}
            Err(error) => self.report(operation, &error),
        }
    }

    /// Runs a long operation with progress in the panel.
    fn background(&self, operation: Operation) {
        let title = title_of(&operation);
        let state = Rc::new(RefCell::new(TransferProgress::default()));
        let id_cell = Rc::new(Cell::new(0_u64));
        let changes = Changes::default();
        let hooks = Hooks {
            changes: Some(changes.clone()),
            observer: Some(Rc::new({
                let state = state.clone();
                move |progress| *state.borrow_mut() = progress.clone()
            })),
            resolver: Some(self.resolver(id_cell.clone())),
        };
        let (id, job) = self
            .0
            .jobs
            .start_with(self.0.backend.clone(), operation.clone(), hooks);
        id_cell.set(id);
        let ops = self.clone();
        self.0.panel.add(id, &title, state, {
            let ops = ops.clone();
            move || {
                ops.0.jobs.cancel(id);
                if let Some(dialog) = ops.0.dialogs.borrow_mut().remove(&id)
                    && let Some(dialog) = dialog.upgrade()
                {
                    dialog.close();
                }
            }
        });
        glib::spawn_future_local(async move {
            let result = job.await;
            ops.0.dialogs.borrow_mut().remove(&id);
            // Also after a failure or a cancel: what was done stays done, and can be undone.
            ops.remember(&operation, &changes);
            ops.background_finished(id, &operation, result);
        });
    }

    fn background_finished(
        &self,
        id: u64,
        operation: &Operation,
        result: Result<Outcome, CoreError>,
    ) {
        match result {
            Ok(Outcome::Incomplete(failures)) => self.failed(id, operation, &failures),
            Ok(_) => {
                self.0.panel.done(id);
                self.finished(operation.clone(), Ok(Outcome::Done));
            }
            Err(CoreError::Cancelled) => self.0.panel.remove(id),
            Err(error) => {
                let retry = Some(self.retry_button(id, operation.clone()));
                self.0
                    .panel
                    .fail(id, &message_for_operation(&error), &[], retry);
            }
        }
    }

    fn failed(&self, id: u64, operation: &Operation, failures: &[Failure]) {
        let mut lines: Vec<String> = failures
            .iter()
            .map(|f| {
                format!(
                    "“{}”: {}",
                    f.item.display_name(),
                    message_for_operation(&f.error)
                )
            })
            .collect();
        lines.dedup();
        let message = tr("Not everything could be done:");
        // A trash that does not exist is not a reason to retry, but to delete instead.
        let no_trash = matches!(operation, Operation::Trash { .. })
            && failures.iter().all(|f| f.error == CoreError::Unsupported);
        let action: (String, Box<dyn Fn()>) = if no_trash {
            let ops = self.clone();
            let items: Vec<Location> = failures.iter().map(|f| f.item.clone()).collect();
            (
                tr("Delete Immediately…"),
                Box::new(move || ops.confirm_delete(items.clone())),
            )
        } else if let Some(retry) = operation.retry(failures) {
            self.retry_button(id, retry)
        } else {
            self.0.panel.fail(id, &message, &lines, None);
            return;
        };
        self.0.panel.fail(id, &message, &lines, Some(action));
    }

    fn retry_button(&self, _id: u64, operation: Operation) -> (String, Box<dyn Fn()>) {
        let ops = self.clone();
        (
            tr("Retry"),
            Box::new(move || ops.background(operation.clone())),
        )
    }

    /// Builds what asks the person about conflicts for the job whose id will be in `id`.
    fn resolver(&self, id: Rc<Cell<u64>>) -> Resolver {
        let ops = self.clone();
        Rc::new(move |conflict| {
            let (answer, dialog) =
                conflict_dialog::show(ops.0.window.upgrade().as_ref(), &conflict);
            ops.0.dialogs.borrow_mut().insert(id.get(), dialog);
            answer
        })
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
            Operation::Transfer { .. } => tr("The item couldn’t be copied or moved."),
        };
        let no_trash = match (&operation, error) {
            (Operation::Trash { items }, CoreError::Unsupported) => Some(items.clone()),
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
            Some(items) => ops.start(Operation::Delete {
                items: items.clone(),
            }),
            None => ops.start(operation.clone()),
        });
    }

    fn confirm_delete(&self, items: Vec<Location>) {
        let message = match items.as_slice() {
            [] => return,
            [one] => format!("{} “{}”?", tr("Delete immediately"), one.display_name()),
            many => format!(
                "{} {} {}",
                tr("Delete"),
                many.len(),
                tr("items immediately?")
            ),
        };
        let ops = self.clone();
        self.confirm(
            message,
            tr("You can’t undo this action."),
            tr("Delete"),
            move || {
                ops.start(Operation::Delete {
                    items: items.clone(),
                })
            },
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

    fn open(&self, entries: &[Entry], app: Option<String>) {
        let configured = self.0.prefs.get().terminal;
        let terminal = terminal::command(|name| std::env::var_os(name), configured.as_deref());
        let opening = self
            .0
            .backend
            .open(&locations(entries), app.as_deref(), terminal.as_deref());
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

    fn choose_app(&self, entries: Vec<Entry>) {
        let ops = self.clone();
        let title = match entries.as_slice() {
            [only] => only.display_name.clone(),
            many => format!("{} {}", many.len(), tr("files")),
        };
        app_chooser::show(
            self.0.window.upgrade().as_ref(),
            &title,
            self.0.backend.all_apps(),
            move |id| ops.open(&entries, Some(id)),
        );
    }

    /// "Open With": the applications that can take every one of these files, and a chooser
    /// for the rest.
    fn open_with_menu(&self, entries: &[Entry]) -> Item {
        let lists = entries
            .iter()
            .map(|entry| {
                entry
                    .content_type
                    .as_deref()
                    .map(|kind| self.0.backend.apps_for(kind))
                    .unwrap_or_default()
            })
            .collect();
        let mut apps: Vec<Item> = linder_core::open::common_apps(lists)
            .into_iter()
            .map(|app| {
                let entries = entries.to_vec();
                self.item(app.name, move |ops| {
                    ops.open(&entries, Some(app.id.clone()));
                })
            })
            .collect();
        apps.push(self.item(tr("Other…"), {
            let entries = entries.to_vec();
            move |ops| ops.choose_app(entries.clone())
        }));
        Item::Submenu(tr("Open With"), apps)
    }

    /// Opens a file by its location, with the default application.
    pub fn open_location(&self, location: &Location) {
        let configured = self.0.prefs.get().terminal;
        let terminal = terminal::command(|name| std::env::var_os(name), configured.as_deref());
        let opening =
            self.0
                .backend
                .open(std::slice::from_ref(location), None, terminal.as_deref());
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

    fn open_terminal(&self, dir: &Location) {
        let configured = self.0.prefs.get().terminal;
        let result = match terminal::command(|name| std::env::var_os(name), configured.as_deref()) {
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

    fn item_menu(&self, entries: Vec<Entry>, dir: Location) -> Vec<Item> {
        let many = entries.len() > 1;
        let locations = locations(&entries);
        let mut items = Vec::new();
        if entries[0].location.scheme() == Scheme::Trash {
            let top: Vec<Location> = locations.into_iter().filter(is_trashed_item).collect();
            if !top.is_empty() {
                let put_back = top.clone();
                items.push(self.item(tr("Put Back"), move |ops| {
                    ops.start(Operation::Restore {
                        items: put_back.clone(),
                    });
                }));
                items.push(self.item(tr("Delete Immediately"), move |ops| {
                    ops.confirm_delete(top.clone());
                }));
            }
            return items;
        }
        if many && !entries.iter().any(Entry::is_dir_like) {
            items.push(self.item(tr("Open"), {
                let entries = entries.clone();
                move |ops| ops.open(&entries, None)
            }));
            items.push(self.open_with_menu(&entries));
        }
        if !many {
            let entry = entries[0].clone();
            // Folders open by being selected.
            items.push(self.item(tr("Open"), {
                let (entry, dir) = (entry.clone(), dir.clone());
                move |ops| {
                    if !entry.is_dir_like() {
                        ops.open(std::slice::from_ref(&entry), None);
                    } else if let Some(view) = ops.view() {
                        view.reveal(dir.clone(), entry.location.clone(), false);
                    }
                }
            }));
            if entry.is_dir_like() {
                let folder = entry.location.clone();
                items.push(self.item(tr("Open in New Tab"), move |ops| {
                    ops.open_in_new_tab(folder.clone());
                }));
            }
            if !entry.is_dir_like() {
                items.push(self.open_with_menu(std::slice::from_ref(&entry)));
            }
            items.push(self.item(tr("Rename"), {
                let location = entry.location.clone();
                let dir = dir.clone();
                move |ops| {
                    if let Some(view) = ops.view() {
                        view.reveal(dir.clone(), location.clone(), true);
                    }
                }
            }));
        }
        items.push(self.item(tr("Duplicate"), {
            let entries = entries.clone();
            move |ops| ops.duplicate(&entries)
        }));
        items.push(self.item(tr("Move to Trash"), {
            let items = locations.clone();
            move |ops| {
                ops.start(Operation::Trash {
                    items: items.clone(),
                })
            }
        }));
        items.push(self.item(tr("Copy"), {
            let entries = entries.clone();
            move |ops| ops.copy_to_clipboard(&entries, false)
        }));
        items.push(self.item(tr("Cut"), {
            let entries = entries.clone();
            move |ops| ops.copy_to_clipboard(&entries, true)
        }));
        if !many && entries[0].is_dir_like() && self.0.clipboard.has_files() {
            let target = entries[0].location.clone();
            let label = format!("{} “{}”", tr("Paste into"), entries[0].display_name);
            items.push(self.item(label, move |ops| ops.paste(target.clone())));
        }
        if !many && entries[0].is_dir_like() {
            let location = entries[0].location.clone();
            items.push(self.item(tr("Open in Terminal"), {
                let location = location.clone();
                move |ops| ops.open_terminal(&location)
            }));
            let pinned = self.0.settings.borrow().is_pinned(&location);
            if pinned || state::pin_string(&location).is_some() {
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
        let mut items = vec![self.item(tr("New Folder"), {
            let dir = dir.clone();
            move |ops| ops.new_folder(dir.clone())
        })];
        if self.0.clipboard.has_files() {
            let target = dir.clone();
            items.push(self.item(tr("Paste"), move |ops| ops.paste(target.clone())));
        }
        items.push(self.item(tr("Open in Terminal"), move |ops| {
            ops.open_terminal(&dir);
        }));
        for (redo, verb) in [(false, tr("Undo")), (true, tr("Redo"))] {
            let next = JOURNAL.with_borrow(|journal| journal.next(redo).map(str::to_owned));
            if let Some(label) = next {
                items.push(self.item(format!("{verb} {label}"), move |ops| ops.undo(redo)));
            }
        }
        items
    }

    /// A pinned folder that was renamed (or one inside it) keeps pointing at it.
    fn follow_pins(&self, old: &Location, new: &Location) {
        let mut state = self.0.settings.borrow_mut();
        if state.replace_pins(old, new) {
            save_state(&state);
            self.0.sidebar.set_pins(state.pinned_locations());
        }
    }

    fn toggle_pin(&self, location: &Location) {
        let mut settings = self.0.settings.borrow_mut();
        if settings.is_pinned(location) {
            settings.remove_pin(location);
        } else {
            settings.add_pin(location);
        }
        save_state(&settings);
        self.0.sidebar.set_pins(settings.pinned_locations());
    }
}

fn locations(entries: &[Entry]) -> Vec<Location> {
    entries.iter().map(|e| e.location.clone()).collect()
}

thread_local! {
    /// What can be undone, shared by all windows and gone when Linder quits.
    static JOURNAL: RefCell<Journal> = RefCell::default();
    static REVERTING: Cell<bool> = const { Cell::new(false) };
}

/// What Undo calls an operation; `None` for those that cannot be taken back.
fn undo_label(operation: &Operation) -> Option<String> {
    Some(match operation {
        Operation::NewFolder { .. } => tr("New Folder"),
        Operation::Rename { .. } => tr("Rename"),
        Operation::Trash { .. } => tr("Move to Trash"),
        Operation::Transfer {
            mode: Mode::Move, ..
        } => tr("Move"),
        Operation::Transfer { items, .. } => {
            if items
                .iter()
                .all(|i| i.src.parent().as_ref() == Some(&i.dest_dir))
            {
                tr("Duplicate")
            } else {
                tr("Copy")
            }
        }
        Operation::Delete { .. } | Operation::Restore { .. } | Operation::EmptyTrash => {
            return None;
        }
    })
}

/// What the panel calls an operation.
fn title_of(operation: &Operation) -> String {
    let count = |n: usize, one: &Location| {
        if n == 1 {
            format!("“{}”", one.display_name())
        } else {
            format!("{n} {}", tr("items"))
        }
    };
    match operation {
        Operation::Transfer { mode, items } => {
            let verb = if *mode == Mode::Copy {
                tr("Copying")
            } else {
                tr("Moving")
            };
            match items.first() {
                Some(first) => format!(
                    "{verb} {} {} “{}”",
                    count(items.len(), &first.src),
                    tr("to"),
                    first.dest_dir.display_name()
                ),
                None => verb,
            }
        }
        Operation::Delete { items } if !items.is_empty() => {
            format!("{} {}", tr("Deleting"), count(items.len(), &items[0]))
        }
        Operation::Trash { items } if !items.is_empty() => format!(
            "{} {} {}",
            tr("Moving"),
            count(items.len(), &items[0]),
            tr("to the Trash")
        ),
        Operation::Restore { items } if !items.is_empty() => {
            format!("{} {}", tr("Putting back"), count(items.len(), &items[0]))
        }
        Operation::EmptyTrash => tr("Emptying the Trash"),
        _ => tr("Working…"),
    }
}
