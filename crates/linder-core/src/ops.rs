// SPDX-License-Identifier: GPL-3.0-or-later
//! File operations as command objects, run as cancellable jobs (D-035).

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsString;
use std::future::Future;
use std::rc::Rc;

use futures::future::{AbortHandle, abortable};
use futures::{FutureExt, StreamExt};

use crate::backend::Backend;
use crate::error::CoreError;
use crate::location::Location;
use crate::telemetry::next_op_id;
use crate::transfer::{
    self, Choice, Decision, Failure, Item, Mode, Observer, Resolver, TransferProgress,
};
use crate::undo::{Change, Changes};

/// One thing to do to the filesystem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operation {
    /// Create a folder called `base`, or `base 2`, `base 3`... if that is taken.
    NewFolder { parent: Location, base: String },
    /// Rename an item within its folder.
    Rename { item: Location, name: OsString },
    /// Move items to the trash.
    Trash { items: Vec<Location> },
    /// Remove items for good.
    Delete { items: Vec<Location> },
    /// Put trashed items back.
    Restore { items: Vec<Location> },
    /// Remove everything in the trash.
    EmptyTrash,
    /// Copy or move items into folders (D-039).
    Transfer { mode: Mode, items: Vec<Item> },
}

/// What a finished operation produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing to point at.
    Done,
    /// The item now found at this location (created, renamed or restored).
    At(Location),
    /// Done, except for these items.
    Incomplete(Vec<Failure>),
}

/// What a job needs from the outside world.
#[derive(Clone, Default)]
pub struct Hooks {
    /// Called with how far the job has come.
    pub observer: Option<Observer>,
    /// Asked what to do when a copy or move finds something at the destination. Without it,
    /// such items are skipped.
    pub resolver: Option<Resolver>,
    /// Filled with what the job does, for undo.
    pub changes: Option<Changes>,
}

struct Context {
    observer: Observer,
    resolver: Resolver,
    /// A file that is half written, to delete if the job is cancelled.
    partial: Rc<RefCell<Option<Location>>>,
    changes: Changes,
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
            Self::Transfer {
                mode: Mode::Copy, ..
            } => "copy",
            Self::Transfer {
                mode: Mode::Move, ..
            } => "move",
        }
    }

    /// The same operation, for only the items that failed.
    pub fn retry(&self, failures: &[Failure]) -> Option<Operation> {
        let items = || failures.iter().map(|f| f.item.clone()).collect();
        Some(match self {
            Self::Trash { .. } => Self::Trash { items: items() },
            Self::Delete { .. } => Self::Delete { items: items() },
            Self::Restore { .. } => Self::Restore { items: items() },
            Self::EmptyTrash => Self::EmptyTrash,
            Self::Transfer { mode, .. } => Self::Transfer {
                mode: *mode,
                items: failures
                    .iter()
                    .filter_map(|f| {
                        Some(Item {
                            src: f.item.clone(),
                            dest_dir: f.dest_dir.clone()?,
                        })
                    })
                    .collect(),
            },
            _ => return None,
        })
    }

    async fn perform(self, backend: &dyn Backend, context: &Context) -> Result<Outcome, CoreError> {
        let report = |done: u64, total: u64| {
            (context.observer)(&TransferProgress {
                items_done: done,
                items_total: total,
                ..TransferProgress::default()
            });
        };
        match self {
            Self::NewFolder { parent, base } => {
                let note = |at: Location| {
                    context
                        .changes
                        .borrow_mut()
                        .push(Change::Appeared(at.clone()));
                    Outcome::At(at)
                };
                let mut n = 1;
                loop {
                    let name = if n == 1 {
                        base.clone()
                    } else {
                        format!("{base} {n}")
                    };
                    match backend.make_dir(&parent, name.as_ref()).await {
                        Err(CoreError::AlreadyExists) => n += 1,
                        other => return other.map(note),
                    }
                }
            }
            Self::Rename { item, name } => {
                let renamed = backend.rename(&item, &name).await?;
                context.changes.borrow_mut().push(Change::Moved {
                    from: item,
                    to: renamed.clone(),
                });
                Ok(Outcome::At(renamed))
            }
            Self::Trash { items } => {
                each(&items, &report, |item| {
                    let (trashing, item) = (backend.trash(item), item.clone());
                    let changes = context.changes.clone();
                    async move {
                        trashing.await?;
                        changes.borrow_mut().push(Change::Gone(item));
                        Ok(())
                    }
                    .boxed_local()
                })
                .await
            }
            Self::Delete { items } => {
                let total = items.len() as u64;
                let mut failures = Vec::new();
                for (removed, item) in items.iter().enumerate() {
                    let before = removed as u64;
                    let progress = Rc::new({
                        let observer = context.observer.clone();
                        move |n| {
                            observer(&TransferProgress {
                                items_done: before + n,
                                items_total: total,
                                ..TransferProgress::default()
                            });
                        }
                    });
                    if let Err(error) = backend.delete(item, progress).await {
                        failures.push(Failure {
                            item: item.clone(),
                            dest_dir: None,
                            error,
                        });
                    }
                }
                finish(items.len(), failures)
            }
            Self::Restore { items } if items.len() == 1 => {
                backend.restore(&items[0]).await.map(Outcome::At)
            }
            Self::Restore { items } => {
                each(&items, &report, |item| {
                    backend.restore(item).map(|r| r.map(drop)).boxed_local()
                })
                .await
            }
            Self::EmptyTrash => {
                let mut batches = backend.list(&Location::trash());
                let mut items = Vec::new();
                while let Some(batch) = batches.next().await {
                    items.extend(batch?.into_iter().map(|e| e.location));
                }
                // One stubborn item must not keep the rest.
                let mut failures = Vec::new();
                for (done, item) in items.iter().enumerate() {
                    if let Err(error) = backend.delete(item, Rc::new(|_| {})).await {
                        failures.push(Failure {
                            item: item.clone(),
                            dest_dir: None,
                            error,
                        });
                    }
                    report(done as u64 + 1, items.len() as u64);
                }
                finish(items.len(), failures)
            }
            Self::Transfer { mode, items } => {
                let failures = transfer::run(
                    backend,
                    mode,
                    items,
                    context.resolver.clone(),
                    context.observer.clone(),
                    context.partial.clone(),
                    context.changes.clone(),
                )
                .await?;
                Ok(if failures.is_empty() {
                    Outcome::Done
                } else {
                    Outcome::Incomplete(failures)
                })
            }
        }
    }
}

/// A single failed item is an error of its own; several are an incomplete job.
fn finish(count: usize, mut failures: Vec<Failure>) -> Result<Outcome, CoreError> {
    match (count, failures.pop()) {
        (_, None) => Ok(Outcome::Done),
        (1, Some(failure)) => Err(failure.error),
        (_, Some(last)) => {
            failures.push(last);
            Ok(Outcome::Incomplete(failures))
        }
    }
}

/// Runs `step` for each item, collecting failures.
async fn each(
    items: &[Location],
    report: &impl Fn(u64, u64),
    step: impl Fn(&Location) -> crate::backend::UnitFuture,
) -> Result<Outcome, CoreError> {
    let mut failures = Vec::new();
    for (done, item) in items.iter().enumerate() {
        if let Err(error) = step(item).await {
            failures.push(Failure {
                item: item.clone(),
                dest_dir: None,
                error,
            });
        }
        report(done as u64 + 1, items.len() as u64);
    }
    finish(items.len(), failures)
}

/// The running operations. Cloning gives another handle to the same set.
#[derive(Clone, Default)]
pub struct Jobs {
    running: Rc<RefCell<HashMap<u64, AbortHandle>>>,
}

type JobFuture = std::pin::Pin<Box<dyn Future<Output = Result<Outcome, CoreError>>>>;

impl Jobs {
    /// [`Jobs::start_with`] without anyone watching or answering questions.
    pub fn start(
        &self,
        backend: Rc<dyn Backend>,
        operation: Operation,
    ) -> (
        u64,
        impl Future<Output = Result<Outcome, CoreError>> + use<>,
    ) {
        self.start_with(backend, operation, Hooks::default())
    }

    /// Prepares a job. The returned future does the work and must be driven by the caller;
    /// it ends with `Cancelled` if [`Jobs::cancel`] is called with the returned id, after
    /// removing a file that was half written.
    pub fn start_with(
        &self,
        backend: Rc<dyn Backend>,
        operation: Operation,
        hooks: Hooks,
    ) -> (
        u64,
        impl Future<Output = Result<Outcome, CoreError>> + use<>,
    ) {
        let id = next_op_id();
        let what = operation.label();
        tracing::debug!(op = id, ?operation, "operation requested");
        let latest = Rc::new(RefCell::new(TransferProgress::default()));
        let observer: Observer = {
            let (latest, outer) = (latest.clone(), hooks.observer);
            Rc::new(move |progress| {
                *latest.borrow_mut() = progress.clone();
                if let Some(outer) = &outer {
                    outer(progress);
                }
            })
        };
        let resolver: Resolver = hooks.resolver.unwrap_or_else(|| {
            Rc::new(|_| {
                std::future::ready(Decision {
                    choice: Choice::Skip,
                    apply_to_all: true,
                })
                .boxed_local()
            })
        });
        let partial = Rc::new(RefCell::new(None));
        let context = Context {
            observer,
            resolver,
            partial: partial.clone(),
            changes: hooks.changes.unwrap_or_default(),
        };
        let work_backend = backend.clone();
        let (work, handle) =
            abortable(async move { operation.perform(&*work_backend, &context).await });
        self.running.borrow_mut().insert(id, handle);
        let running = self.running.clone();
        let future: JobFuture = Box::pin(async move {
            tracing::info!(op = id, what, "operation started");
            let result = match work.await {
                Ok(result) => result,
                Err(_aborted) => {
                    let half_written = partial.borrow_mut().take();
                    if let Some(half_written) = half_written {
                        let _ = backend.delete(&half_written, Rc::new(|_| {})).await;
                    }
                    Err(CoreError::Cancelled)
                }
            };
            running.borrow_mut().remove(&id);
            let error = result.as_ref().err().map(CoreError::kind);
            tracing::info!(
                op = id,
                what,
                items = latest.borrow().items_done,
                ?error,
                "operation finished"
            );
            result
        });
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
            let (_, job) = jobs.start(
                Rc::new(fake.clone()),
                Operation::Trash { items: vec![item] },
            );
            block_on(job).unwrap();
        }
        let (_, job) = jobs.start(Rc::new(fake.clone()), Operation::EmptyTrash);
        assert_eq!(block_on(job), Ok(Outcome::Done));
        assert!(block_on(fake.list(&Location::trash()).next()).is_none());
    }
}
