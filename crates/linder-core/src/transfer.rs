// SPDX-License-Identifier: GPL-3.0-or-later
//! Copying and moving trees of files: a scan for progress, conflict decisions, and failures
//! collected per item instead of stopping at the first one (D-039).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::rc::Rc;

use futures::StreamExt;
use futures::future::{FutureExt, LocalBoxFuture};

use crate::backend::Backend;
use crate::entry::{Entry, EntryKind};
use crate::error::CoreError;
use crate::location::Location;
use crate::undo::{Change, Changes};

/// What to do with the items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Copy,
    Move,
}

/// One thing to transfer: the item and the folder it goes into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub src: Location,
    pub dest_dir: Location,
}

/// The answer to a [`Conflict`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Replace,
    Skip,
    KeepBoth,
    /// Stop the whole job.
    Cancel,
}

/// A [`Choice`] and whether to use it for every later conflict of the job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Decision {
    pub choice: Choice,
    pub apply_to_all: bool,
}

/// Something is already at the destination. Two folders are not a conflict: they merge.
#[derive(Debug, Clone)]
pub struct Conflict {
    pub source: Entry,
    pub existing: Entry,
    /// The folder being pasted into.
    pub dest_dir: Location,
}

impl Conflict {
    /// A folder is never replaced by something else, nor something else by a folder.
    pub fn can_replace(&self) -> bool {
        self.source.kind != EntryKind::Dir && self.existing.kind != EntryKind::Dir
    }
}

/// Asks what to do about a conflict.
pub type Resolver = Rc<dyn Fn(Conflict) -> LocalBoxFuture<'static, Decision>>;

/// An item that could not be transferred.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub item: Location,
    /// Where it was going, for operations that go somewhere.
    pub dest_dir: Option<Location>,
    pub error: CoreError,
}

/// What a job reports while it runs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TransferProgress {
    /// Still counting what there is to do.
    pub scanning: bool,
    pub items_done: u64,
    pub items_total: u64,
    pub bytes_done: u64,
    pub bytes_total: u64,
    /// The name of the item being worked on.
    pub current: String,
}

impl TransferProgress {
    /// How far along the job is, from 0 to 1, if that can be told.
    pub fn fraction(&self) -> Option<f64> {
        if self.scanning {
            None
        } else if self.bytes_total > 0 {
            Some((self.bytes_done as f64 / self.bytes_total as f64).min(1.0))
        } else if self.items_total > 0 {
            Some((self.items_done as f64 / self.items_total as f64).min(1.0))
        } else {
            None
        }
    }
}

/// Receives progress. Called often: keep it cheap.
pub type Observer = Rc<dyn Fn(&TransferProgress)>;

/// Refuses a folder that would end up inside itself.
pub fn check(items: &[Item]) -> Result<(), CoreError> {
    if items.iter().any(|i| i.dest_dir.is_inside(&i.src)) {
        Err(CoreError::IntoItself)
    } else {
        Ok(())
    }
}

/// The name of a copy: `name copy`, `name copy 2`, ... with the extension kept.
pub fn copy_name(name: &OsStr, n: u32, is_dir: bool) -> OsString {
    let bytes = name.as_bytes();
    let dot = if is_dir {
        None
    } else {
        bytes.iter().rposition(|&b| b == b'.').filter(|&i| i > 0)
    };
    // `a.tar.gz` becomes `a copy.tar.gz`.
    let dot = dot.map(|i| {
        let stem = &bytes[..i];
        match stem.iter().rposition(|&b| b == b'.') {
            Some(j) if j > 0 && stem[j..].eq_ignore_ascii_case(b".tar") => j,
            _ => i,
        }
    });
    let (stem, extension) = match dot {
        Some(i) => bytes.split_at(i),
        None => (bytes, &[][..]),
    };
    let mut out = stem.to_vec();
    out.extend_from_slice(b" copy");
    if n > 1 {
        out.extend_from_slice(format!(" {n}").as_bytes());
    }
    out.extend_from_slice(extension);
    OsString::from_vec(out)
}

struct Runner<'a> {
    backend: &'a dyn Backend,
    mode: Mode,
    resolver: Resolver,
    observer: Observer,
    remembered: Cell<Option<Choice>>,
    progress: Rc<RefCell<TransferProgress>>,
    /// The file being written, which is deleted if the job is cancelled.
    partial: Rc<RefCell<Option<Location>>>,
    failures: RefCell<Vec<Failure>>,
    /// What has been done, for undo.
    changes: Changes,
    /// Above zero inside a folder that is new as a whole and noted as one.
    within_new: Cell<u32>,
    /// Bytes and items below each folder, from the scan.
    sizes: RefCell<HashMap<Location, (u64, u64)>>,
}

/// Copies or moves the items. Returns what could not be done; `Err` means the job stopped:
/// it was cancelled in a conflict dialog, or the disk is full (everything not yet done is
/// then listed as failed).
pub async fn run(
    backend: &dyn Backend,
    mode: Mode,
    items: Vec<Item>,
    resolver: Resolver,
    observer: Observer,
    partial: Rc<RefCell<Option<Location>>>,
    changes: Changes,
) -> Result<Vec<Failure>, CoreError> {
    check(&items)?;
    let runner = Runner {
        backend,
        mode,
        resolver,
        observer,
        remembered: Cell::new(None),
        progress: Rc::default(),
        partial,
        failures: RefCell::default(),
        sizes: RefCell::default(),
        changes,
        within_new: Cell::new(0),
    };
    runner.progress.borrow_mut().scanning = true;
    runner.notify();

    let mut sources = Vec::new();
    for item in &items {
        match backend.stat(&item.src).await {
            Ok(entry) => sources.push(Some(entry)),
            Err(error) => {
                runner.record(&item.src, &item.dest_dir, error);
                sources.push(None);
            }
        }
    }
    let (mut bytes_total, mut items_total) = (0, 0);
    for entry in sources.iter().flatten() {
        let (bytes, count) = runner.scan(entry).await;
        bytes_total += bytes;
        items_total += count;
    }
    {
        let mut progress = runner.progress.borrow_mut();
        progress.scanning = false;
        progress.bytes_total = bytes_total;
        progress.items_total = items_total;
    }
    runner.notify();

    for (index, (item, entry)) in items.iter().zip(&sources).enumerate() {
        let Some(entry) = entry else { continue };
        match runner.node(entry, &item.dest_dir).await {
            Ok(_) => {}
            Err(CoreError::Cancelled) => return Err(CoreError::Cancelled),
            Err(fatal) => {
                // The same would happen to everything else.
                for later in &items[index + 1..] {
                    runner.record(&later.src, &later.dest_dir, fatal.clone());
                }
                break;
            }
        }
    }
    Ok(runner.failures.into_inner())
}

impl Runner<'_> {
    fn notify(&self) {
        (self.observer)(&self.progress.borrow());
    }

    fn add_done(&self, (bytes, items): (u64, u64)) {
        {
            let mut progress = self.progress.borrow_mut();
            progress.bytes_done += bytes;
            progress.items_done += items;
        }
        self.notify();
    }

    /// Notes that `src` is now at `dst`. Replaced files are not noted: they cannot come back.
    fn note(&self, src: &Location, dst: &Location) {
        if self.within_new.get() > 0 {
            return;
        }
        let change = match self.mode {
            Mode::Copy => Change::Appeared(dst.clone()),
            Mode::Move => Change::Moved {
                from: src.clone(),
                to: dst.clone(),
            },
        };
        self.changes.borrow_mut().push(change);
    }

    fn record(&self, item: &Location, dest_dir: &Location, error: CoreError) {
        self.failures.borrow_mut().push(Failure {
            item: item.clone(),
            dest_dir: Some(dest_dir.clone()),
            error,
        });
    }

    /// Records a failure of one item. A full disk is returned: it ends the job.
    fn fail(
        &self,
        item: &Location,
        dest_dir: &Location,
        error: CoreError,
    ) -> Result<(), CoreError> {
        let fatal = error == CoreError::NoSpace;
        self.record(item, dest_dir, error.clone());
        if fatal { Err(error) } else { Ok(()) }
    }

    /// Bytes and items in `entry`, itself included.
    fn weight(&self, entry: &Entry) -> (u64, u64) {
        if entry.kind == EntryKind::Dir {
            self.sizes
                .borrow()
                .get(&entry.location)
                .copied()
                .unwrap_or((0, 1))
        } else {
            (entry.size.unwrap_or(0), 1)
        }
    }

    fn scan<'a>(&'a self, entry: &'a Entry) -> LocalBoxFuture<'a, (u64, u64)> {
        async move {
            if entry.kind != EntryKind::Dir {
                return (entry.size.unwrap_or(0), 1);
            }
            let (mut bytes, mut count) = (0, 1);
            // A folder that cannot be read is reported when it is transferred.
            for child in self.children(&entry.location).await.unwrap_or_default() {
                let (b, c) = self.scan(&child).await;
                bytes += b;
                count += c;
            }
            self.sizes
                .borrow_mut()
                .insert(entry.location.clone(), (bytes, count));
            // Shows that the scan is moving.
            self.progress.borrow_mut().items_total += 1;
            self.notify();
            (bytes, count)
        }
        .boxed_local()
    }

    async fn children(&self, dir: &Location) -> Result<Vec<Entry>, CoreError> {
        let mut batches = self.backend.list(dir);
        let mut all = Vec::new();
        while let Some(batch) = batches.next().await {
            all.extend(batch?);
        }
        Ok(all)
    }

    /// Transfers one item. `Ok(true)` when all of it is done at the destination (and, for a
    /// move, gone from the source); `Err` stops the whole job.
    fn node<'a>(
        &'a self,
        src: &'a Entry,
        dest_dir: &'a Location,
    ) -> LocalBoxFuture<'a, Result<bool, CoreError>> {
        async move {
            let Some(name) = src.location.file_name() else {
                return Ok(false);
            };
            let weight = self.weight(src);
            self.progress.borrow_mut().current = name.to_string_lossy().into_owned();
            self.notify();
            let same_folder = src.location.parent().as_ref() == Some(dest_dir);
            if self.mode == Mode::Move && same_folder {
                self.add_done(weight);
                return Ok(true);
            }
            let mut dst = dest_dir.child(name);
            let mut overwrite = false;
            match self.backend.stat(&dst).await {
                Ok(existing) => {
                    let duplicate = self.mode == Mode::Copy && same_folder;
                    if !duplicate && src.kind == EntryKind::Dir && existing.kind == EntryKind::Dir {
                        return self.folder(src, &dst, true, weight, dest_dir).await;
                    }
                    let choice = if duplicate {
                        Choice::KeepBoth
                    } else {
                        self.decide(src, &existing, dest_dir).await?
                    };
                    match choice {
                        Choice::Skip | Choice::Cancel => {
                            self.add_done(weight);
                            return Ok(false);
                        }
                        Choice::KeepBoth => {
                            dst = self
                                .free_name(dest_dir, name, src.kind == EntryKind::Dir)
                                .await;
                        }
                        Choice::Replace => overwrite = true,
                    }
                }
                Err(CoreError::NotFound) => {}
                Err(error) => {
                    self.add_done(weight);
                    self.fail(&src.location, dest_dir, error)?;
                    return Ok(false);
                }
            }
            if self.mode == Mode::Move {
                match self.backend.move_item(&src.location, &dst, overwrite).await {
                    Ok(()) => {
                        if !overwrite {
                            self.note(&src.location, &dst);
                        }
                        self.add_done(weight);
                        return Ok(true);
                    }
                    // Another filesystem: copy, then delete.
                    Err(CoreError::Unsupported) => {}
                    Err(error) => {
                        self.add_done(weight);
                        self.fail(&src.location, dest_dir, error)?;
                        return Ok(false);
                    }
                }
            }
            match src.kind {
                EntryKind::Dir => self.folder(src, &dst, false, weight, dest_dir).await,
                EntryKind::Special => {
                    self.add_done(weight);
                    self.fail(&src.location, dest_dir, CoreError::Unsupported)?;
                    Ok(false)
                }
                _ => self.file(src, &dst, overwrite, weight, dest_dir).await,
            }
        }
        .boxed_local()
    }

    /// Copies one file, deleting it again if the job is cancelled half way.
    async fn copy_file(
        &self,
        src: &Entry,
        dst: &Location,
        overwrite: bool,
    ) -> Result<(), CoreError> {
        // Replacing goes through a temporary file, so only a new file can be left half done.
        *self.partial.borrow_mut() = (!overwrite).then(|| dst.clone());
        let bytes = {
            let (progress, observer) = (self.progress.clone(), self.observer.clone());
            Rc::new(move |n| {
                progress.borrow_mut().bytes_done += n;
                observer(&progress.borrow());
            })
        };
        let copied = self
            .backend
            .copy_item(&src.location, dst, overwrite, bytes)
            .await;
        *self.partial.borrow_mut() = None;
        copied
    }

    async fn file(
        &self,
        src: &Entry,
        dst: &Location,
        overwrite: bool,
        weight: (u64, u64),
        dest_dir: &Location,
    ) -> Result<bool, CoreError> {
        let mut dst = dst.clone();
        let mut copied = self.copy_file(src, &dst, overwrite).await;
        if copied == Err(CoreError::AlreadyExists)
            && !overwrite
            && let Some(name) = src.location.file_name()
        {
            // Something the lookup could not see is in the way, such as a broken link. It is a
            // conflict like any other.
            let hidden = Entry::new(dst.clone(), EntryKind::File);
            match self.decide(src, &hidden, dest_dir).await? {
                Choice::Skip | Choice::Cancel => {
                    self.add_done(weight);
                    return Ok(false);
                }
                Choice::KeepBoth => {
                    dst = self.free_name(dest_dir, name, false).await;
                    copied = self.copy_file(src, &dst, false).await;
                }
                Choice::Replace => copied = self.copy_file(src, &dst, true).await,
            }
        }
        if let Err(error) = copied {
            self.add_done((0, weight.1));
            self.fail(&src.location, dest_dir, error)?;
            return Ok(false);
        }
        self.add_done((0, weight.1));
        if self.mode == Mode::Move
            && let Err(error) = self.backend.delete(&src.location, Rc::new(|_| {})).await
        {
            // It is at the destination now, but the original could not be removed.
            self.fail(&src.location, dest_dir, error)?;
            return Ok(false);
        }
        if !overwrite {
            self.note(&src.location, &dst);
        }
        Ok(true)
    }

    async fn folder(
        &self,
        src: &Entry,
        dst: &Location,
        existed: bool,
        weight: (u64, u64),
        dest_dir: &Location,
    ) -> Result<bool, CoreError> {
        if !existed
            && let Err(error) = self
                .backend
                .copy_item(&src.location, dst, false, Rc::new(|_| {}))
                .await
        {
            self.add_done(weight);
            self.fail(&src.location, dest_dir, error)?;
            return Ok(false);
        }
        let children = match self.children(&src.location).await {
            Ok(children) => children,
            Err(error) => {
                self.add_done(weight);
                self.fail(&src.location, dest_dir, error)?;
                return Ok(false);
            }
        };
        let mut complete = true;
        let new = u32::from(!existed);
        self.within_new.set(self.within_new.get() + new);
        let mut stopped = None;
        for child in &children {
            match self.node(child, dst).await {
                Ok(done) => complete &= done,
                Err(error) => {
                    stopped = Some(error);
                    break;
                }
            }
        }
        self.within_new.set(self.within_new.get() - new);
        if let Some(error) = stopped {
            // What was copied of a new folder is there and can be taken back.
            if !existed && self.mode == Mode::Copy {
                self.note(&src.location, dst);
            }
            return Err(error);
        }
        self.add_done((0, 1));
        if !existed {
            // Best effort: the folder is usable either way.
            let _ = self
                .backend
                .copy_folder_attributes(&src.location, dst)
                .await;
        }
        if self.mode == Mode::Move && complete {
            // Everything moved out, so only the empty folder is left.
            if let Err(error) = self.backend.delete(&src.location, Rc::new(|_| {})).await {
                self.fail(&src.location, dest_dir, error)?;
                return Ok(false);
            }
        }
        // A half-moved folder is in two places; there is no one way back.
        if !existed && (complete || self.mode == Mode::Copy) {
            self.note(&src.location, dst);
        }
        Ok(complete)
    }

    async fn decide(
        &self,
        source: &Entry,
        existing: &Entry,
        dest_dir: &Location,
    ) -> Result<Choice, CoreError> {
        let conflict = Conflict {
            source: source.clone(),
            existing: existing.clone(),
            dest_dir: dest_dir.clone(),
        };
        let can_replace = conflict.can_replace();
        let choice = match self.remembered.get() {
            Some(choice) => choice,
            None => {
                let decision = (self.resolver)(conflict).await;
                if decision.apply_to_all && decision.choice != Choice::Cancel {
                    self.remembered.set(Some(decision.choice));
                }
                decision.choice
            }
        };
        match choice {
            Choice::Cancel => Err(CoreError::Cancelled),
            Choice::Replace if !can_replace => Ok(Choice::KeepBoth),
            other => Ok(other),
        }
    }

    async fn free_name(&self, dir: &Location, name: &OsStr, is_dir: bool) -> Location {
        let mut n = 1;
        loop {
            let candidate = dir.child(&copy_name(name, n, is_dir));
            if matches!(
                self.backend.stat(&candidate).await,
                Err(CoreError::NotFound)
            ) || n > 9999
            {
                return candidate;
            }
            n += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_are_named_like_in_the_finder() {
        let name = |n: &str, i, dir| copy_name(OsStr::new(n), i, dir);
        assert_eq!(name("photo.jpg", 1, false), "photo copy.jpg");
        assert_eq!(name("photo.jpg", 2, false), "photo copy 2.jpg");
        assert_eq!(name("a.tar.gz", 1, false), "a copy.tar.gz");
        assert_eq!(name(".bashrc", 1, false), ".bashrc copy");
        assert_eq!(name("my.folder", 1, true), "my.folder copy");
        assert_eq!(name("README", 3, false), "README copy 3");
    }

    #[test]
    fn a_folder_cannot_go_into_itself() {
        let item = |src: &str, dest: &str| Item {
            src: Location::local(src),
            dest_dir: Location::local(dest),
        };
        assert_eq!(check(&[item("/a", "/a/b")]), Err(CoreError::IntoItself));
        assert_eq!(check(&[item("/a", "/a")]), Err(CoreError::IntoItself));
        assert_eq!(check(&[item("/a", "/ab")]), Ok(()));
        assert_eq!(check(&[item("/a/f", "/a")]), Ok(()));
    }
}
