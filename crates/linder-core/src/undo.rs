// SPDX-License-Identifier: GPL-3.0-or-later
//! Undo and redo (D-064). Every change an operation makes is one of three things: something
//! appeared, something went to the trash, or something moved. Reverting one gives another of
//! the three, so redo is undo run on what undo returned.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::SystemTime;

use futures::StreamExt;
use futures::future::{AbortHandle, FutureExt, LocalBoxFuture, abortable};

use crate::backend::Backend;
use crate::entry::{Entry, EntryKind};
use crate::error::CoreError;
use crate::location::Location;
use crate::transfer::TransferProgress;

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

#[derive(Default)]
struct StopState {
    stopped: Cell<bool>,
    /// The copy under way, which is what there is to interrupt.
    copying: RefCell<Option<AbortHandle>>,
}

/// Stops an undo between two changes, or in the middle of copying between drives.
#[derive(Clone, Default)]
pub struct Stopper(Rc<StopState>);

impl Stopper {
    pub fn stop(&self) {
        self.0.stopped.set(true);
        if let Some(copying) = self.0.copying.borrow().as_ref() {
            copying.abort();
        }
    }
}

type ProgressObserver = Rc<dyn Fn(&TransferProgress)>;

/// Watches, and can stop, one undo or redo.
pub struct Reverting {
    observer: ProgressObserver,
    stopper: Stopper,
    progress: Rc<RefCell<TransferProgress>>,
}

impl Reverting {
    /// `observer` hears how far it is. Only copying between drives takes long enough to say.
    pub fn new(observer: impl Fn(&TransferProgress) + 'static) -> Self {
        Self {
            observer: Rc::new(observer),
            stopper: Stopper::default(),
            progress: Rc::default(),
        }
    }

    pub fn stopper(&self) -> Stopper {
        self.stopper.clone()
    }

    fn tell(&self) {
        (self.observer)(&self.progress.borrow());
    }
}

/// What came of an undo or redo.
#[derive(Debug)]
pub struct Reverted {
    /// What was taken back; reverting it does it again.
    pub done: Option<Record>,
    /// What was not, because it was stopped; still there to be taken back.
    pub left: Option<Record>,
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

    /// Takes the action back, telling `run` how far it is and stopping if it says so.
    pub async fn revert(
        self,
        backend: &dyn Backend,
        run: &Reverting,
    ) -> Result<Reverted, UndoError> {
        // Everything is looked at before anything is touched.
        for step in &self.steps {
            check(backend, step).await?;
        }
        let mut left = self.steps;
        let mut done = Vec::new();
        while let Some(step) = left.pop() {
            if run.stopper.0.stopped.get() {
                left.push(step);
                break;
            }
            // Past the checks, something may already be done: never report it as untouched.
            match revert(backend, step.clone(), &left, run).await {
                Ok(back) => done.push(back),
                Err(CoreError::Cancelled) => {
                    left.push(step);
                    break;
                }
                Err(error) => return Err(UndoError::Failed(error)),
            }
        }
        let record = |steps: Vec<Step>| {
            (!steps.is_empty()).then(|| Self {
                label: self.label.clone(),
                steps,
            })
        };
        Ok(Reverted {
            done: record(done),
            left: record(left),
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

/// `later` are the changes still to be taken back, to count what there is to copy.
async fn revert(
    backend: &dyn Backend,
    step: Step,
    later: &[Step],
    run: &Reverting,
) -> Result<Step, CoreError> {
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
            relocate(backend, &to, &from, later, run).await?;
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
async fn relocate(
    backend: &dyn Backend,
    from: &Location,
    to: &Location,
    later: &[Step],
    run: &Reverting,
) -> Result<(), CoreError> {
    match backend.move_item(from, to, false).await {
        Err(CoreError::Unsupported) => {}
        other => return other,
    }
    // The first time round, count everything that will have to be copied: the other changes of
    // one action are all but certainly between the same two drives.
    if run.progress.borrow().items_total == 0 {
        run.progress.borrow_mut().scanning = true;
        run.tell();
        count(backend, from, run).await?;
        for step in later {
            if let Change::Moved { to, .. } = &step.change {
                count(backend, to, run).await?;
            }
        }
        run.progress.borrow_mut().scanning = false;
    }
    let entry = backend.stat(from).await?;
    // All of it is there before any of the original goes, and only this part can be stopped.
    let (copy, handle) = abortable(copy_tree(backend, &entry, to, run));
    *run.stopper.0.copying.borrow_mut() = Some(handle);
    let copied = copy.await;
    run.stopper.0.copying.borrow_mut().take();
    let copied = match copied {
        Ok(result) if !run.stopper.0.stopped.get() => result,
        _ => Err(CoreError::Cancelled),
    };
    if let Err(error) = copied {
        // `to` was free, so all there is of it is this copy.
        if error != CoreError::AlreadyExists {
            let _ = backend.delete(to, Rc::new(|_| {})).await;
        }
        return Err(error);
    }
    backend.delete(from, Rc::new(|_| {})).await
}

/// Adds what is at and below `at` to the totals.
async fn count(backend: &dyn Backend, at: &Location, run: &Reverting) -> Result<(), CoreError> {
    let mut found = vec![backend.stat(at).await?];
    // The listings say what there is, so nothing is asked about one by one.
    while let Some(entry) = found.pop() {
        if run.stopper.0.stopped.get() {
            return Err(CoreError::Cancelled);
        }
        {
            let mut progress = run.progress.borrow_mut();
            progress.items_total += 1;
            if entry.kind == EntryKind::File {
                progress.bytes_total += entry.size.unwrap_or(0);
            }
        }
        if entry.kind == EntryKind::Dir {
            found.extend(children(backend, &entry.location).await?);
        }
    }
    Ok(())
}

fn copy_tree<'a>(
    backend: &'a dyn Backend,
    from: &'a Entry,
    to: &'a Location,
    run: &'a Reverting,
) -> LocalBoxFuture<'a, Result<(), CoreError>> {
    async move {
        let before = run.progress.borrow().bytes_done;
        run.progress.borrow_mut().current = from.display_name.clone();
        run.tell();
        let (progress, observer) = (run.progress.clone(), run.observer.clone());
        backend
            .copy_item(
                &from.location,
                to,
                false,
                Rc::new(move |more| {
                    progress.borrow_mut().bytes_done += more;
                    observer(&progress.borrow());
                }),
            )
            .await?;
        {
            let mut progress = run.progress.borrow_mut();
            progress.items_done += 1;
            if from.kind == EntryKind::File {
                progress.bytes_done = before + from.size.unwrap_or(0);
            }
        }
        run.tell();
        if from.kind == EntryKind::Dir {
            for child in children(backend, &from.location).await? {
                if let Some(name) = child.location.file_name() {
                    copy_tree(backend, &child, &to.child(name), run).await?;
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

    fn revert(record: Record, fake: &FakeBackend) -> Result<Record, UndoError> {
        let reverted = block_on(record.revert(fake, &Reverting::new(|_| {})))?;
        assert!(reverted.left.is_none());
        Ok(reverted.done.unwrap())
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
        let redo = revert(record, fake).unwrap();
        check(before, after);
        let undo = revert(redo, fake).unwrap();
        check(after, before);
        revert(undo, fake).unwrap();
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
    fn copying_back_says_how_far_it_is_and_can_be_stopped() {
        let fake = fake();
        fake.add_device("/b");
        let record = run(&fake, transfer(Mode::Move, &["/a/f", "/a/sub"], "/b"));

        let heard = Rc::new(RefCell::new(Vec::new()));
        let watch = Reverting::new({
            let heard = heard.clone();
            move |p| heard.borrow_mut().push(p.clone())
        });
        let back = block_on(record.revert(&*fake, &watch)).unwrap();
        let last = heard.borrow().last().cloned().unwrap();
        // Two files and a folder, 7 bytes, counted before the first one is copied.
        assert_eq!((last.items_done, last.items_total), (3, 3));
        assert_eq!((last.bytes_done, last.bytes_total), (7, 7));

        // Stopped while the second is being copied: the first stays done.
        let stop: Rc<RefCell<Option<Stopper>>> = Rc::default();
        let watch = Reverting::new({
            let stop = stop.clone();
            move |p| {
                if p.current == "sub"
                    && let Some(stop) = stop.borrow().as_ref()
                {
                    stop.stop();
                }
            }
        });
        *stop.borrow_mut() = Some(watch.stopper());
        let again = block_on(back.done.unwrap().revert(&*fake, &watch)).unwrap();
        assert!(again.done.is_some() && again.left.is_some());
        // Nothing is in two places or in none.
        for name in ["f", "sub/g"] {
            let (a, b) = (format!("/a/{name}"), format!("/b/{name}"));
            assert!(exists(&fake, &a) != exists(&fake, &b), "{name}");
        }
    }

    #[test]
    fn what_was_touched_since_is_left_alone() {
        let fake = fake();
        let moved = run(&fake, transfer(Mode::Move, &["/a/f"], "/b"));
        fake.add_file("/b/f", 99);
        assert_eq!(revert(moved, &fake).unwrap_err(), UndoError::Changed);
        assert!(exists(&fake, "/b/f") && !exists(&fake, "/a/f"));

        let copied = run(&fake, transfer(Mode::Copy, &["/a/sub"], "/b"));
        fake.add_file("/b/sub/more", 1);
        assert_eq!(revert(copied, &fake).unwrap_err(), UndoError::Changed);
        assert!(exists(&fake, "/b/sub/g"));
    }

    #[test]
    fn something_new_in_the_old_place_blocks_undo() {
        let fake = fake();
        let moved = run(&fake, transfer(Mode::Move, &["/a/f"], "/b"));
        fake.add_file("/a/f", 1);
        assert_eq!(revert(moved, &fake).unwrap_err(), UndoError::Changed);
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
