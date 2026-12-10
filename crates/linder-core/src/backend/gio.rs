// SPDX-License-Identifier: GPL-3.0-or-later
//! The GIO backend: the only place GIO's file and I/O types appear (D-005).
//!
//! GIO's async calls deliver their results through the glib main context, so the futures
//! returned by this backend must be driven by a glib main loop (the app does that; tests use
//! `MainContext::block_on`). Dropping a future or stream cancels the underlying GIO operation.

use std::time::{Duration, Instant, UNIX_EPOCH};

use ::gio::prelude::*;
use ::gio::{
    File, FileEnumerator, FileInfo, FileMonitor, FileMonitorEvent, FileMonitorFlags,
    FileQueryInfoFlags, FileType, IOErrorEnum, glib,
};
use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use futures::{FutureExt, Stream, StreamExt, stream};
use std::pin::Pin;
use std::task::{Context, Poll};

use super::{EntryBatchStream, Lister, StatFuture, WatchEvent, WatchStream, Watcher};
use crate::entry::{Entry, EntryKind, SymlinkInfo};
use crate::error::CoreError;
use crate::location::Location;
use crate::telemetry::next_op_id;

const ATTRIBUTES: &str = "standard::name,standard::display-name,standard::type,\
standard::is-hidden,standard::is-symlink,standard::symlink-target,standard::size,\
standard::content-type,time::modified,id::file,id::filesystem";

/// Entries requested from GIO per round trip.
const BATCH_SIZE: i32 = 128;

/// The GIO implementation of the backend traits.
#[derive(Debug, Clone, Copy, Default)]
pub struct GioBackend;

impl GioBackend {
    /// Creates the backend. It holds no state.
    pub fn new() -> Self {
        Self
    }
}

enum State {
    Start(Location),
    Reading {
        enumerator: FileEnumerator,
        dir: Location,
        op: u64,
        total: usize,
        started: Instant,
    },
    Done,
}

type Item = Result<Vec<Entry>, CoreError>;

impl Lister for GioBackend {
    fn list(&self, dir: &Location) -> EntryBatchStream {
        stream::unfold(State::Start(dir.clone()), step).boxed_local()
    }

    fn stat(&self, location: &Location) -> StatFuture {
        let location = location.clone();
        async move {
            let path = location.local_path().ok_or(CoreError::NotFound)?;
            let file = File::for_path(path);
            match file
                .query_info_future(
                    ATTRIBUTES,
                    FileQueryInfoFlags::NONE,
                    glib::Priority::DEFAULT,
                )
                .await
            {
                Ok(info) => Ok(entry_from_info(location.clone(), &info)),
                Err(e) => {
                    let error = map_error(&e);
                    tracing::debug!(kind = ?error.kind(), detail = %e, "stat failed");
                    Err(error)
                }
            }
        }
        .boxed_local()
    }
}

impl Watcher for GioBackend {
    fn watch(&self, dir: &Location) -> WatchStream {
        let Some(path) = dir.local_path() else {
            return stream::iter([Err(CoreError::NotFound)]).boxed_local();
        };
        let file = File::for_path(path);
        let monitor =
            match file.monitor_directory(FileMonitorFlags::WATCH_MOVES, ::gio::Cancellable::NONE) {
                Ok(monitor) => monitor,
                Err(e) => {
                    let error = map_error(&e);
                    tracing::warn!(kind = ?error.kind(), "could not watch a directory");
                    tracing::debug!(detail = %e, "watch failure detail");
                    return stream::iter([Err(error)]).boxed_local();
                }
            };
        let (sender, receiver) = unbounded();
        monitor.connect_changed(move |_, file, other, event| {
            let location = |f: &File| f.path().map(Location::local);
            let send = |event| {
                let _ = sender.unbounded_send(event);
            };
            tracing::trace!(?event, "monitor event");
            match event {
                FileMonitorEvent::Created
                | FileMonitorEvent::Changed
                | FileMonitorEvent::ChangesDoneHint
                | FileMonitorEvent::AttributeChanged
                | FileMonitorEvent::MovedIn => {
                    if let Some(l) = location(file) {
                        send(WatchEvent::Changed(l));
                    }
                }
                FileMonitorEvent::Deleted | FileMonitorEvent::MovedOut => {
                    if let Some(l) = location(file) {
                        send(WatchEvent::Removed(l));
                    }
                }
                FileMonitorEvent::Renamed => {
                    if let Some(l) = location(file) {
                        send(WatchEvent::Removed(l));
                    }
                    if let Some(l) = other.and_then(location) {
                        send(WatchEvent::Changed(l));
                    }
                }
                _ => {}
            }
        });
        Box::pin(MonitorStream { monitor, receiver })
    }
}

/// Turns a `FileMonitor` into a stream. Dropping it cancels the monitor.
struct MonitorStream {
    monitor: FileMonitor,
    receiver: UnboundedReceiver<WatchEvent>,
}

impl Stream for MonitorStream {
    type Item = Result<WatchEvent, CoreError>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.receiver.poll_next_unpin(cx).map(|item| item.map(Ok))
    }
}

impl Drop for MonitorStream {
    fn drop(&mut self) {
        self.monitor.cancel();
    }
}

async fn step(mut state: State) -> Option<(Item, State)> {
    loop {
        match state {
            State::Done => return None,
            State::Start(dir) => {
                let op = next_op_id();
                let started = Instant::now();
                tracing::info!(op, "listing started");
                tracing::debug!(op, path = ?dir, "listing target");
                let Some(path) = dir.local_path() else {
                    return Some((Err(CoreError::NotFound), State::Done));
                };
                let file = File::for_path(path);
                match file
                    .enumerate_children_future(
                        ATTRIBUTES,
                        FileQueryInfoFlags::NONE,
                        glib::Priority::DEFAULT,
                    )
                    .await
                {
                    Ok(enumerator) => {
                        state = State::Reading {
                            enumerator,
                            dir,
                            op,
                            total: 0,
                            started,
                        };
                    }
                    Err(e) => return Some((Err(log_failure(op, &e)), State::Done)),
                }
            }
            State::Reading {
                enumerator,
                dir,
                op,
                total,
                started,
            } => match enumerator
                .next_files_future(BATCH_SIZE, glib::Priority::DEFAULT)
                .await
            {
                Ok(infos) if infos.is_empty() => {
                    tracing::info!(
                        op,
                        entries = total,
                        elapsed_ms = started.elapsed().as_millis() as u64,
                        "listing finished"
                    );
                    return None;
                }
                Ok(infos) => {
                    let entries: Vec<Entry> = infos
                        .iter()
                        .map(|info| entry_from_info(dir.child(info.name().as_os_str()), info))
                        .collect();
                    tracing::debug!(op, batch = entries.len(), "listing batch");
                    let total = total + entries.len();
                    return Some((
                        Ok(entries),
                        State::Reading {
                            enumerator,
                            dir,
                            op,
                            total,
                            started,
                        },
                    ));
                }
                Err(e) => return Some((Err(log_failure(op, &e)), State::Done)),
            },
        }
    }
}

/// Logs a failed listing (kind only above `debug`) and maps the error.
fn log_failure(op: u64, e: &glib::Error) -> CoreError {
    let error = map_error(e);
    tracing::warn!(op, kind = ?error.kind(), "listing failed");
    tracing::debug!(op, detail = %e, "listing failure detail");
    error
}

/// Maps a GIO error into the core's error type.
fn map_error(e: &glib::Error) -> CoreError {
    match e.kind::<IOErrorEnum>() {
        Some(IOErrorEnum::NotFound) => CoreError::NotFound,
        Some(IOErrorEnum::PermissionDenied) => CoreError::PermissionDenied,
        Some(IOErrorEnum::NotDirectory) => CoreError::NotADirectory,
        Some(IOErrorEnum::NoSpace) => CoreError::NoSpace,
        Some(IOErrorEnum::Cancelled) => CoreError::Cancelled,
        _ => CoreError::Other(e.message().to_string()),
    }
}

fn entry_from_info(location: Location, info: &FileInfo) -> Entry {
    // The enumeration follows symlinks, so for a link `file_type` is the target's type, and
    // it stays `SymbolicLink` only when the target does not exist.
    let file_type = info.file_type();
    let kind = if info.is_symlink() {
        EntryKind::Symlink(SymlinkInfo {
            target: info.symlink_target(),
            broken: file_type == FileType::SymbolicLink,
            points_to_dir: file_type == FileType::Directory,
        })
    } else {
        match file_type {
            FileType::Regular => EntryKind::File,
            FileType::Directory => EntryKind::Dir,
            _ => EntryKind::Special,
        }
    };

    let mut entry = Entry::new(location, kind);
    entry.display_name = info.display_name().to_string();
    entry.hidden = info.is_hidden();
    entry.content_type = info.content_type().map(|t| t.to_string());
    entry.identity = match (
        info.attribute_string("id::filesystem"),
        info.attribute_string("id::file"),
    ) {
        (Some(fs), Some(file)) => Some(format!("{fs}/{file}")),
        _ => None,
    };
    if !matches!(file_type, FileType::Directory) && info.has_attribute("standard::size") {
        entry.size = u64::try_from(info.size()).ok();
    }
    if info.has_attribute("time::modified") {
        entry.modified =
            Some(UNIX_EPOCH + Duration::from_secs(info.attribute_uint64("time::modified")));
    }
    entry
}
