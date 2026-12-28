// SPDX-License-Identifier: GPL-3.0-or-later
//! Undo and redo (D-064). Every change an operation makes is one of three things: something
//! appeared, something went to the trash, or something moved. Reverting one gives another of
//! the three, so redo is undo run on what undo returned.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::SystemTime;

use futures::StreamExt;
use futures::future::{FutureExt, LocalBoxFuture};

use crate::backend::Backend;
use crate::entry::{Entry, EntryKind};
use crate::error::CoreError;
use crate::location::Location;

/// How many actions can be taken back.
pub const DEPTH: usize = 20;

/// One thing an operation did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// A new item: made, copied, duplicated or brought back from the trash.
    Appeared(Location),
    /// An item that was here went to the trash.
    Gone(Location),
    /// Moved or renamed.
    Moved { from: Location, to: Location },
}

/// Where a running operation notes what it does.
pub type Changes = Rc<RefCell<Vec<Change>>>;

/// What an item looked like, to notice that someone has touched it since.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Stamp {
    File(Option<u64>, Option<SystemTime>),
    /// The names in it. Its own time changes when something is put in and taken out again.
    Folder(Vec<String>),
}

#[derive(Debug, Clone)]
struct Step {
    change: Change,
    /// Of the item the change left behind; none for `Gone`.
    stamp: Option<Stamp>,
}

/// One action of the person's, which is undone as a whole.
#[derive(Debug, Clone)]
pub struct Record {
    /// What the person did, such as "Move".
    pub label: String,
    steps: Vec<Step>,
}

/// Why undo stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndoError {
    /// Something is no longer as the action left it. Nothing was touched.
    Changed,
    Failed(CoreError),
}

impl From<CoreError> for UndoError {
    fn from(error: CoreError) -> Self {
        match error {
            CoreError::NotFound | CoreError::AlreadyExists => Self::Changed,
            other => Self::Failed(other),
        }
    }
}

impl Record {
    /// Notes how things look now. `None` if there is nothing that could be taken back.
    pub async fn new(backend: &dyn Backend, label: String, changes: Vec<Change>) -> Option<Self> {
        let mut steps = Vec::new();
        for change in changes {
            let stamp = match left_behind(&change) {
                Some(at) => match stamp(backend, at).await {
                    Ok(stamp) => Some(stamp),
                    Err(_) => continue,
                },
                None => None,
            };
            steps.push(Step { change, stamp });
        }
        (!steps.is_empty()).then_some(Self { label, steps })
    }

    /// Where things moved from and to, for what keeps track of places, such as pins.
    pub fn moves(&self) -> impl Iterator<Item = (&Location, &Location)> {
        self.steps.iter().filter_map(|step| match &step.change {
            Change::Moved { from, to } => Some((from, to)),
            _ => None,
        })
    }

    /// Takes the whole action back and returns the record that redoes it.
    pub async fn revert(self, backend: &dyn Backend) -> Result<Self, UndoError> {
        // Everything is looked at before anything is touched.
        for step in &self.steps {
            check(backend, step).await?;
        }
        let mut done = Vec::new();
        for step in self.steps.into_iter().rev() {
            // Past the checks, something may already be done: never report it as untouched.
            done.push(revert(backend, step).await.map_err(UndoError::Failed)?);
        }
        Ok(Self {
            label: self.label,
            steps: done,
        })
    }
}

fn left_behind(change: &Change) -> Option<&Location> {
    match change {
        Change::Appeared(at) | Change::Moved { to: at, .. } => Some(at),
        Change::Gone(_) => None,
    }
}

async fn children(backend: &dyn Backend, dir: &Location) -> Result<Vec<Entry>, CoreError> {
    let mut batches = backend.list(dir);
    let mut all = Vec::new();
    while let Some(batch) = batches.next().await {
        all.extend(batch?);
    }
    Ok(all)
}

async fn stamp(backend: &dyn Backend, at: &Location) -> Result<Stamp, CoreError> {
    let entry = backend.stat(at).await?;
    if entry.kind != EntryKind::Dir {
        return Ok(Stamp::File(entry.size, entry.modified));
    }
    let mut names: Vec<String> = children(backend, at)
        .await?
        .into_iter()
        .map(|e| e.display_name)
        .collect();
    names.sort();
    Ok(Stamp::Folder(names))
}

async fn absent(backend: &dyn Backend, at: &Location) -> Result<(), UndoError> {
    match backend.stat(at).await {
        Err(CoreError::NotFound) => Ok(()),
        Ok(_) => Err(UndoError::Changed),
        Err(error) => Err(error.into()),
    }
}

async fn check(backend: &dyn Backend, step: &Step) -> Result<(), UndoError> {
    match &step.change {
        Change::Appeared(at) => {
            if Some(stamp(backend, at).await?) != step.stamp {
                return Err(UndoError::Changed);
            }
        }
        Change::Gone(original) => absent(backend, original).await?,
        Change::Moved { from, to } => {
            // What is inside a moved folder may well have changed; moving it back keeps it.
            let same = match (stamp(backend, to).await?, &step.stamp) {
                (Stamp::Folder(_), Some(Stamp::Folder(_))) => true,
                (now, then) => Some(&now) == then.as_ref(),
            };
            if !same {
                return Err(UndoError::Changed);
            }
            absent(backend, from).await?;
        }
    }
    Ok(())
}

async fn revert(backend: &dyn Backend, step: Step) -> Result<Step, CoreError> {
    Ok(match step.change {
        Change::Appeared(at) => {
            backend.trash(&at).await?;
            Step {
                change: Change::Gone(at),
                stamp: None,
            }
        }
        Change::Gone(original) => {
            let trashed = backend.find_trashed(&original).await?;
            let at = backend.restore(&trashed).await?;
            Step {
                stamp: Some(stamp(backend, &at).await?),
                change: Change::Appeared(at),
            }
        }
        Change::Moved { from, to } => {
            // A merge takes its emptied folders away; put back what is needed.
            if let Some(parent) = from.parent() {
                ensure_folder(backend, &parent).await?;
            }
            relocate(backend, &to, &from).await?;
            Step {
                stamp: Some(stamp(backend, &from).await?),
                change: Change::Moved { from: to, to: from },
            }
        }
    })
}

fn ensure_folder<'a>(
    backend: &'a dyn Backend,
    dir: &'a Location,
) -> LocalBoxFuture<'a, Result<(), CoreError>> {
    async move {
        if backend.stat(dir).await != Err(CoreError::NotFound) {
            return Ok(());
        }
        let (Some(parent), Some(name)) = (dir.parent(), dir.file_name()) else {
            return Err(CoreError::NotFound);
        };
        ensure_folder(backend, &parent).await?;
        backend.make_dir(&parent, name).await.map(drop)
    }
    .boxed_local()
}

/// Moves `from` to exactly `to`, which must be free, also across filesystems.
async fn relocate(backend: &dyn Backend, from: &Location, to: &Location) -> Result<(), CoreError> {
    match backend.move_item(from, to, false).await {
        Err(CoreError::Unsupported) => {
            let entry = backend.stat(from).await?;
            // All of it is there before any of the original goes.
            copy_tree(backend, &entry, to).await?;
            backend.delete(from, Rc::new(|_| {})).await
        }
        other => other,
    }
}

fn copy_tree<'a>(
    backend: &'a dyn Backend,
    from: &'a Entry,
    to: &'a Location,
) -> LocalBoxFuture<'a, Result<(), CoreError>> {
    async move {
        backend
            .copy_item(&from.location, to, false, Rc::new(|_| {}))
            .await?;
        if from.kind == EntryKind::Dir {
            for child in children(backend, &from.location).await? {
                if let Some(name) = child.location.file_name() {
                    copy_tree(backend, &child, &to.child(name)).await?;
                }
            }
            let _ = backend.copy_folder_attributes(&from.location, to).await;
        }
        Ok(())
    }
    .boxed_local()
}

/// The actions that can be undone and redone. One for all windows.
#[derive(Debug, Default)]
pub struct Journal {
    undo: Vec<Record>,
    redo: Vec<Record>,
}

impl Journal {
    /// A new action: what had been undone can no longer be redone.
    pub fn push(&mut self, record: Record) {
        self.redo.clear();
        self.undo.push(record);
        if self.undo.len() > DEPTH {
            self.undo.remove(0);
        }
    }

    /// The label of what Undo (or Redo) would do.
    pub fn next(&self, redo: bool) -> Option<&str> {
        let stack = if redo { &self.redo } else { &self.undo };
        stack.last().map(|r| r.label.as_str())
    }

    pub fn take(&mut self, redo: bool) -> Option<Record> {
        if redo {
            self.redo.pop()
        } else {
            self.undo.pop()
        }
    }

    /// Files what [`Record::revert`] returned on the other side. `was_redo` is what was taken.
    pub fn put_back(&mut self, record: Record, was_redo: bool) {
        if was_redo {
            self.undo.push(record);
        } else {
            self.redo.push(record);
        }
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::backend::fake::FakeBackend;
    use crate::ops::{Hooks, Jobs, Operation};
    use crate::transfer::{Item, Mode};

    fn at(path: &str) -> Location {
        Location::local(path)
    }

    fn fake() -> Rc<FakeBackend> {
        let fake = FakeBackend::new();
        for dir in ["/a", "/a/sub", "/b"] {
            fake.add_dir(dir);
        }
        fake.add_file("/a/f", 3);
        fake.add_file("/a/sub/g", 4);
        Rc::new(fake)
    }

    /// Runs an operation as the app does and returns the record of it.
    fn run(fake: &Rc<FakeBackend>, operation: Operation) -> Record {
        let changes = Changes::default();
        let hooks = Hooks {
            changes: Some(changes.clone()),
            ..Hooks::default()
        };
        let (_, job) = Jobs::default().start_with(fake.clone(), operation, hooks);
        block_on(job).unwrap();
        let changes = changes.take();
        block_on(Record::new(&**fake, "x".into(), changes)).unwrap()
    }

    fn exists(fake: &FakeBackend, path: &str) -> bool {
        block_on(crate::backend::Lister::stat(fake, &at(path))).is_ok()
    }

    fn transfer(mode: Mode, src: &[&str], dest: &str) -> Operation {
        Operation::Transfer {
            mode,
            items: src
                .iter()
                .map(|s| Item {
                    src: at(s),
                    dest_dir: at(dest),
                })
                .collect(),
        }
    }

    /// Undo, redo and undo again, checking which paths exist after each.
    fn round_trip(fake: &FakeBackend, record: Record, before: &[&str], after: &[&str]) {
        let check = |want: &[&str], not: &[&str]| {
            for path in want {
                assert!(exists(fake, path), "{path} is missing");
            }
            for path in not.iter().filter(|p| !want.contains(p)) {
                assert!(!exists(fake, path), "{path} should be gone");
            }
        };
        let redo = block_on(record.revert(fake)).unwrap();
        check(before, after);
        let undo = block_on(redo.revert(fake)).unwrap();
        check(after, before);
        block_on(undo.revert(fake)).unwrap();
        check(before, after);
    }

    #[test]
    fn every_covered_operation_goes_back_and_forth() {
        let fake = fake();
        let record = run(&fake, transfer(Mode::Move, &["/a/f", "/a/sub"], "/b"));
        round_trip(&fake, record, &["/a/f", "/a/sub/g"], &["/b/f", "/b/sub/g"]);
        let record = run(&fake, transfer(Mode::Copy, &["/a/f", "/a/sub"], "/b"));
        // The originals of a copy stay where they are throughout.
        round_trip(&fake, record, &[], &["/b/f", "/b/sub/g"]);
        assert!(exists(&fake, "/a/f") && exists(&fake, "/a/sub/g"));
        let record = run(
            &fake,
            Operation::Rename {
                item: at("/a/f"),
                name: "h".into(),
            },
        );
        round_trip(&fake, record, &["/a/f"], &["/a/h"]);
        let record = run(
            &fake,
            Operation::NewFolder {
                parent: at("/a"),
                base: "new".into(),
            },
        );
        round_trip(&fake, record, &[], &["/a/new"]);
        let record = run(
            &fake,
            Operation::Trash {
                items: vec![at("/a/f"), at("/a/sub")],
            },
        );
        round_trip(&fake, record, &["/a/f", "/a/sub/g"], &[]);
    }

    #[test]
    fn a_move_between_drives_comes_back() {
        let fake = fake();
        fake.add_device("/b");
        let record = run(&fake, transfer(Mode::Move, &["/a/f", "/a/sub"], "/b"));
        round_trip(&fake, record, &["/a/f", "/a/sub/g"], &["/b/f", "/b/sub/g"]);
    }

    #[test]
    fn what_was_touched_since_is_left_alone() {
        let fake = fake();
        let moved = run(&fake, transfer(Mode::Move, &["/a/f"], "/b"));
        fake.add_file("/b/f", 99);
        assert_eq!(
            block_on(moved.revert(&*fake)).unwrap_err(),
            UndoError::Changed
        );
        assert!(exists(&fake, "/b/f") && !exists(&fake, "/a/f"));

        let copied = run(&fake, transfer(Mode::Copy, &["/a/sub"], "/b"));
        fake.add_file("/b/sub/more", 1);
        assert_eq!(
            block_on(copied.revert(&*fake)).unwrap_err(),
            UndoError::Changed
        );
        assert!(exists(&fake, "/b/sub/g"));
    }

    #[test]
    fn something_new_in_the_old_place_blocks_undo() {
        let fake = fake();
        let moved = run(&fake, transfer(Mode::Move, &["/a/f"], "/b"));
        fake.add_file("/a/f", 1);
        assert_eq!(
            block_on(moved.revert(&*fake)).unwrap_err(),
            UndoError::Changed
        );
    }

    #[test]
    fn a_new_action_ends_redo_and_old_ones_drop_off() {
        let record = |label: usize| Record {
            label: label.to_string(),
            steps: Vec::new(),
        };
        let mut journal = Journal::default();
        for n in 0..DEPTH + 2 {
            journal.push(record(n));
        }
        let undone = journal.take(false).unwrap();
        journal.put_back(undone, false);
        assert_eq!(journal.next(true), Some("21"));
        journal.push(record(99));
        assert_eq!(journal.next(true), None);
        let mut left = 0;
        while journal.take(false).is_some() {
            left += 1;
        }
        assert_eq!(left, DEPTH);
    }
}
