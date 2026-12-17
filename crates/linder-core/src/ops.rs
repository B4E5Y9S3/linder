// SPDX-License-Identifier: GPL-3.0-or-later
//! File operations as command objects, run as cancellable jobs (D-035).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::OsString;
use std::future::Future;
use std::rc::Rc;

use futures::StreamExt;
use futures::future::{AbortHandle, abortable};

use crate::backend::{Backend, Progress};
use crate::error::CoreError;
use crate::location::Location;
use crate::telemetry::next_op_id;

/// One thing to do to the filesystem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operation {
    /// Create a folder called `base`, or `base 2`, `base 3`... if that is taken.
    NewFolder { parent: Location, base: String },
    /// Rename an item within its folder.
    Rename { item: Location, name: OsString },
    /// Move an item to the trash.
    Trash { item: Location },
    /// Remove an item for good.
    Delete { item: Location },
    /// Put a trashed item back.
    Restore { item: Location },
    /// Remove everything in the trash.
    EmptyTrash,
}

/// What a finished operation produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing to point at.
    Done,
    /// The item now found at this location (created, renamed or restored).
    At(Location),
}

impl Operation {
    /// A fixed word for logs; carries no file names.
    pub fn label(&self) -> &'static str {
        match self {
            Self::NewFolder { .. } => "new folder",
            Self::Rename { .. } => "rename",
            Self::Trash { .. } => "trash",
            Self::Delete { .. } => "delete",
            Self::Restore { .. } => "restore",
            Self::EmptyTrash => "empty trash",
        }
    }

    /// The operation that would reverse this one, where there is a simple one. Nothing uses
    /// it yet: undo is not part of v1.
    pub fn inverse(&self, outcome: &Outcome) -> Option<Operation> {
        let Outcome::At(now) = outcome else {
            return None;
        };
        match self {
            Self::NewFolder { .. } | Self::Restore { .. } => {
                Some(Self::Trash { item: now.clone() })
            }
            Self::Rename { item, .. } => Some(Self::Rename {
                item: now.clone(),
                name: item.file_name()?.to_owned(),
            }),
            _ => None,
        }
    }

    async fn perform(
        self,
        backend: &dyn Backend,
        progress: Progress,
    ) -> Result<Outcome, CoreError> {
        match self {
            Self::NewFolder { parent, base } => {
                let mut n = 1;
                loop {
                    let name = if n == 1 {
                        base.clone()
                    } else {
                        format!("{base} {n}")
                    };
                    match backend.make_dir(&parent, name.as_ref()).await {
                        Err(CoreError::AlreadyExists) => n += 1,
                        other => return other.map(Outcome::At),
                    }
                }
            }
            Self::Rename { item, name } => backend.rename(&item, &name).await.map(Outcome::At),
            Self::Trash { item } => backend.trash(&item).await.map(|()| Outcome::Done),
            Self::Delete { item } => backend
                .delete(&item, progress)
                .await
                .map(|()| Outcome::Done),
            Self::Restore { item } => backend.restore(&item).await.map(Outcome::At),
            Self::EmptyTrash => {
                let mut batches = backend.list(&Location::trash());
                let mut items = Vec::new();
                while let Some(batch) = batches.next().await {
                    items.extend(batch?.into_iter().map(|e| e.location));
                }
                // One stubborn item must not keep the rest; the first failure is reported.
                let mut result = Ok(Outcome::Done);
                for (done, item) in items.iter().enumerate() {
                    if let Err(error) = backend.delete(item, Rc::new(|_| {})).await {
                        result = result.and(Err(error));
                    }
                    progress(done as u64 + 1);
                }
                result
            }
        }
    }
}

/// The running operations. Cloning gives another handle to the same set.
#[derive(Clone, Default)]
pub struct Jobs {
    running: Rc<RefCell<HashMap<u64, AbortHandle>>>,
}

impl Jobs {
    /// Prepares a job. The returned future does the work and must be driven by the caller;
    /// it ends with `Cancelled` if [`Jobs::cancel`] is called with the returned id.
    pub fn start(
        &self,
        backend: Rc<dyn Backend>,
        operation: Operation,
    ) -> (
        u64,
        impl Future<Output = Result<Outcome, CoreError>> + use<>,
    ) {
        let id = next_op_id();
        let what = operation.label();
        tracing::debug!(op = id, ?operation, "operation requested");
        let count = Rc::new(Cell::new(0));
        let progress: Progress = Rc::new({
            let count = count.clone();
            move |done| count.set(done)
        });
        let (work, handle) = abortable(async move { operation.perform(&*backend, progress).await });
        self.running.borrow_mut().insert(id, handle);
        let running = self.running.clone();
        let future = async move {
            tracing::info!(op = id, what, "operation started");
            let result = work.await.unwrap_or(Err(CoreError::Cancelled));
            running.borrow_mut().remove(&id);
            let error = result.as_ref().err().map(CoreError::kind);
            tracing::info!(
                op = id,
                what,
                items = count.get(),
                ?error,
                "operation finished"
            );
            result
        };
        (id, future)
    }

    /// Stops a job. Work already done stays done.
    pub fn cancel(&self, id: u64) {
        if let Some(handle) = self.running.borrow().get(&id) {
            handle.abort();
        }
    }

    /// How many jobs have not finished.
    pub fn running(&self) -> usize {
        self.running.borrow().len()
    }
}

/// Why a typed name cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameError {
    /// Nothing was typed.
    Empty,
    /// `.` or `..`.
    Reserved,
    /// Names cannot contain `/`.
    Slash,
    /// Longer than the usual filesystem limit of 255 bytes.
    TooLong,
    /// Another item in the folder has this name.
    Taken,
}

/// Checks a new name. `taken` says whether another item in the folder already has it.
pub fn validate_name(name: &str, taken: impl Fn(&str) -> bool) -> Result<(), NameError> {
    match name {
        "" => Err(NameError::Empty),
        "." | ".." => Err(NameError::Reserved),
        _ if name.contains(['/', '\0']) => Err(NameError::Slash),
        _ if name.len() > 255 => Err(NameError::TooLong),
        _ if taken(name) => Err(NameError::Taken),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::Lister;
    use crate::backend::fake::FakeBackend;
    use crate::testutil::block_on;

    fn folder() -> Operation {
        Operation::NewFolder {
            parent: Location::local("/w"),
            base: "untitled folder".into(),
        }
    }

    #[test]
    fn bad_names_are_refused() {
        let taken = |n: &str| n == "a";
        assert_eq!(validate_name("", taken), Err(NameError::Empty));
        assert_eq!(validate_name("..", taken), Err(NameError::Reserved));
        assert_eq!(validate_name("x/y", taken), Err(NameError::Slash));
        assert_eq!(
            validate_name(&"x".repeat(256), taken),
            Err(NameError::TooLong)
        );
        assert_eq!(validate_name("a", taken), Err(NameError::Taken));
        assert_eq!(validate_name(".hidden", taken), Ok(()));
    }

    #[test]
    fn new_folders_are_numbered_like_in_the_finder() {
        let fake = FakeBackend::new();
        fake.add_dir("/w");
        let jobs = Jobs::default();
        for expected in ["untitled folder", "untitled folder 2", "untitled folder 3"] {
            let (_, job) = jobs.start(Rc::new(fake.clone()), folder());
            let location = Location::local("/w").child(expected.as_ref());
            assert_eq!(block_on(job), Ok(Outcome::At(location)));
        }
        assert_eq!(jobs.running(), 0);
    }

    #[test]
    fn a_cancelled_job_does_nothing() {
        let fake = FakeBackend::new();
        fake.add_dir("/w");
        let jobs = Jobs::default();
        let (id, job) = jobs.start(Rc::new(fake.clone()), folder());
        jobs.cancel(id);
        assert_eq!(block_on(job), Err(CoreError::Cancelled));
        let made = Location::local("/w/untitled folder");
        assert_eq!(block_on(fake.stat(&made)), Err(CoreError::NotFound));
    }

    #[test]
    fn emptying_the_trash_removes_every_item() {
        let fake = FakeBackend::new();
        fake.add_file("/w/a", 1);
        fake.add_file("/w/b", 1);
        let jobs = Jobs::default();
        for name in ["/w/a", "/w/b"] {
            let item = Location::local(name);
            let (_, job) = jobs.start(Rc::new(fake.clone()), Operation::Trash { item });
            block_on(job).unwrap();
        }
        let (_, job) = jobs.start(Rc::new(fake.clone()), Operation::EmptyTrash);
        assert_eq!(block_on(job), Ok(Outcome::Done));
        assert!(block_on(fake.list(&Location::trash()).next()).is_none());
    }
}
