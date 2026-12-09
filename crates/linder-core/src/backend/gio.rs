// SPDX-License-Identifier: GPL-3.0-or-later
//! The GIO backend: the only place GIO's file and I/O types appear (D-005).
//!
//! GIO's async calls deliver their results through the glib main context, so the futures
//! returned by this backend must be driven by a glib main loop (the app does that; tests use
//! `MainContext::block_on`). Dropping a future or stream cancels the underlying GIO operation.

use std::path::PathBuf;
use std::time::{Duration, Instant, UNIX_EPOCH};

use ::gio::prelude::*;
use ::gio::{File, FileEnumerator, FileInfo, FileQueryInfoFlags, FileType, IOErrorEnum, glib};
use futures::StreamExt;
use futures::stream;

use super::{EntryBatchStream, Lister};
use crate::entry::{Entry, EntryKind, SymlinkInfo};
use crate::error::CoreError;
use crate::location::Location;
use crate::telemetry::next_op_id;

const ATTRIBUTES: &str = "standard::name,standard::display-name,standard::type,\
standard::is-hidden,standard::is-symlink,standard::symlink-target,standard::size,\
standard::content-type,time::modified";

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
                        .map(|info| entry_from_info(&dir, info))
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

fn entry_from_info(dir: &Location, info: &FileInfo) -> Entry {
    // `standard::name` is the raw on-disk name (bytes); `display-name` is UTF-8 for people.
    let name: PathBuf = info.name();
    let location = dir.child(name.as_os_str());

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
    if !matches!(file_type, FileType::Directory) && info.has_attribute("standard::size") {
        entry.size = u64::try_from(info.size()).ok();
    }
    if info.has_attribute("time::modified") {
        entry.modified =
            Some(UNIX_EPOCH + Duration::from_secs(info.attribute_uint64("time::modified")));
    }
    entry
}
