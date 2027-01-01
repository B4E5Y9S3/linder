// SPDX-License-Identifier: GPL-3.0-or-later
//! The GIO backend: the only place GIO's file and I/O types appear (D-005).
//!
//! GIO's async calls deliver their results through the glib main context, so the futures
//! returned by this backend must be driven by a glib main loop (the app does that; tests use
//! `MainContext::block_on`). Dropping a future or stream cancels the underlying GIO operation.

use std::ffi::{OsStr, OsString};
use std::time::{Duration, Instant, UNIX_EPOCH};

use ::gio::prelude::*;
use ::gio::{
    AppInfo, AppLaunchContext, File, FileCopyFlags, FileEnumerator, FileInfo, FileMonitor,
    FileMonitorEvent, FileMonitorFlags, FileQueryInfoFlags, FileType, IOErrorEnum, SubprocessFlags,
    SubprocessLauncher, glib,
};
use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use futures::{FutureExt, Stream, StreamExt, stream};
use std::pin::Pin;
use std::task::{Context, Poll};

use super::{
    AppChoice, Apps, ByteProgress, EjectFuture, EntryBatchStream, Lister, LocationFuture, Mutator,
    Progress, StatFuture, UnitFuture, Volume, VolumeStream, Volumes, WatchEvent, WatchStream,
    Watcher,
};
use crate::entry::{Entry, EntryKind, SymlinkInfo};
use crate::error::CoreError;
use crate::location::{Location, Scheme};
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
            let file = gio_file(&location);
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
        let file = gio_file(dir);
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
        let watched = file.clone();
        let dir = dir.clone();
        monitor.connect_changed(move |_, file, other, event| {
            // Events are reported relative to the location that was asked for, not to wherever
            // a symlink or the trash really lives, so entries keep one identity.
            let location = |f: &File| -> Option<Location> {
                if f.equal(&watched) {
                    Some(dir.clone())
                } else {
                    f.basename().map(|name| dir.child(name.as_os_str()))
                }
            };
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
                let file = gio_file(&dir);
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

/// The GIO file for a location.
fn gio_file(location: &Location) -> File {
    match location.scheme() {
        Scheme::Trash => {
            let root = File::for_uri("trash:///");
            match location.scheme_path().strip_prefix("/") {
                Ok(relative) if !relative.as_os_str().is_empty() => {
                    root.resolve_relative_path(relative)
                }
                _ => root,
            }
        }
        _ => File::for_path(location.local_path().unwrap_or(std::path::Path::new("/"))),
    }
}

/// Maps a GIO error into the core's error type.
fn map_error(e: &glib::Error) -> CoreError {
    match e.kind::<IOErrorEnum>() {
        Some(IOErrorEnum::NotFound) => CoreError::NotFound,
        Some(IOErrorEnum::PermissionDenied) => CoreError::PermissionDenied,
        Some(IOErrorEnum::NotDirectory) => CoreError::NotADirectory,
        Some(IOErrorEnum::NoSpace) => CoreError::NoSpace,
        Some(IOErrorEnum::Exists) => CoreError::AlreadyExists,
        Some(IOErrorEnum::Cancelled) => CoreError::Cancelled,
        Some(IOErrorEnum::Busy) => CoreError::Busy,
        Some(IOErrorEnum::NotSupported | IOErrorEnum::WouldRecurse | IOErrorEnum::WouldMerge) => {
            CoreError::Unsupported
        }
        _ => CoreError::Other(e.message().to_string()),
    }
}

fn entry_from_info(location: Location, info: &FileInfo) -> Entry {
    // The enumeration follows symlinks, so for a link `file_type` is the target's type, and
    // it stays `SymbolicLink` only when the target does not exist.
    let file_type = info.file_type();
    let kind = if info.has_attribute("standard::is-symlink") && info.is_symlink() {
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
    entry.hidden = info.has_attribute("standard::is-hidden") && info.is_hidden();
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

impl Volumes for GioBackend {
    fn watch_volumes(&self) -> VolumeStream {
        let monitor = ::gio::VolumeMonitor::get();
        let (sender, receiver) = unbounded();
        let _ = sender.unbounded_send(volume_snapshot(&monitor, None));

        let sender_for_volumes = sender.clone();
        let mut handlers = Vec::new();
        {
            let sender = sender.clone();
            handlers.push(monitor.connect_mount_added(move |monitor, _| {
                let _ = sender.unbounded_send(volume_snapshot(monitor, None));
            }));
        }
        {
            let sender = sender.clone();
            handlers.push(monitor.connect_mount_changed(move |monitor, _| {
                let _ = sender.unbounded_send(volume_snapshot(monitor, None));
            }));
        }
        handlers.push(monitor.connect_mount_removed(move |monitor, mount| {
            // The mount may still be listed while it is being removed.
            let gone = mount_id(mount);
            let _ = sender.unbounded_send(volume_snapshot(monitor, Some(&gone)));
        }));
        // Drives and phones that are there but not mounted.
        {
            let sender = sender_for_volumes.clone();
            handlers.push(monitor.connect_volume_added(move |monitor, _| {
                let _ = sender.unbounded_send(volume_snapshot(monitor, None));
            }));
        }
        {
            let sender = sender_for_volumes.clone();
            handlers.push(monitor.connect_volume_changed(move |monitor, _| {
                let _ = sender.unbounded_send(volume_snapshot(monitor, None));
            }));
        }
        handlers.push(monitor.connect_volume_removed(move |monitor, volume| {
            let gone = volume_id(volume);
            let _ = sender_for_volumes.unbounded_send(volume_snapshot(monitor, Some(&gone)));
        }));
        Box::pin(VolumeWatch {
            monitor,
            handlers,
            receiver,
        })
    }

    fn mount(&self, id: &str, ask: Option<::gio::MountOperation>) -> LocationFuture {
        let id = id.to_owned();
        async move {
            let volume = ::gio::VolumeMonitor::get()
                .volumes()
                .into_iter()
                .find(|v| volume_id(v) == id)
                .ok_or(CoreError::NotFound)?;
            let mounted = volume
                .mount_future(::gio::MountMountFlags::NONE, ask.as_ref())
                .await;
            if let Err(error) = mounted {
                match error.kind::<IOErrorEnum>() {
                    Some(IOErrorEnum::AlreadyMounted) => {}
                    // The person closed the password dialog, which has said all there is.
                    Some(IOErrorEnum::FailedHandled) => return Err(CoreError::Cancelled),
                    _ => return Err(change_failed("mount", &error)),
                }
            }
            // A phone has a folder only through the gvfs FUSE bridge.
            volume
                .get_mount()
                .map(|mount| mount.root())
                .or_else(|| volume.activation_root())
                .and_then(|root| root.path())
                .map(Location::local)
                .ok_or(CoreError::Unsupported)
        }
        .boxed_local()
    }

    fn connect(&self, address: &str, ask: Option<::gio::MountOperation>) -> LocationFuture {
        let file = File::for_uri(address);
        async move {
            let mounted = file
                .mount_enclosing_volume_future(::gio::MountMountFlags::NONE, ask.as_ref())
                .await;
            if let Err(error) = mounted {
                match error.kind::<IOErrorEnum>() {
                    Some(IOErrorEnum::AlreadyMounted) => {}
                    Some(IOErrorEnum::FailedHandled) => return Err(CoreError::Cancelled),
                    _ => return Err(change_failed("connect", &error)),
                }
            }
            // As with phones, the folder comes from the gvfs FUSE bridge.
            file.path()
                .map(Location::local)
                .ok_or(CoreError::Unsupported)
        }
        .boxed_local()
    }

    fn eject(&self, id: &str) -> EjectFuture {
        let id = id.to_owned();
        async move {
            let monitor = ::gio::VolumeMonitor::get();
            let Some(mount) = monitor.mounts().into_iter().find(|m| mount_id(m) == id) else {
                return Err(CoreError::NotFound);
            };
            let result = if mount.can_eject() {
                mount
                    .eject_with_operation_future(
                        ::gio::MountUnmountFlags::NONE,
                        None::<&::gio::MountOperation>,
                    )
                    .await
            } else {
                mount
                    .unmount_with_operation_future(
                        ::gio::MountUnmountFlags::NONE,
                        None::<&::gio::MountOperation>,
                    )
                    .await
            };
            result.map_err(|e| {
                let error = map_error(&e);
                tracing::warn!(kind = ?error.kind(), "could not eject a volume");
                tracing::debug!(detail = %e, "eject failure detail");
                error
            })
        }
        .boxed_local()
    }
}

/// Keeps the volume monitor's signal handlers alive and removes them on drop.
struct VolumeWatch {
    monitor: ::gio::VolumeMonitor,
    handlers: Vec<glib::SignalHandlerId>,
    receiver: UnboundedReceiver<Vec<Volume>>,
}

impl Stream for VolumeWatch {
    type Item = Vec<Volume>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.receiver.poll_next_unpin(cx)
    }
}

impl Drop for VolumeWatch {
    fn drop(&mut self) {
        for handler in self.handlers.drain(..) {
            self.monitor.disconnect(handler);
        }
    }
}

fn mount_id(mount: &::gio::Mount) -> String {
    mount.root().uri().to_string()
}

fn volume_id(volume: &::gio::Volume) -> String {
    let own = ["unix-device", "uuid"]
        .into_iter()
        .find_map(|kind| volume.identifier(kind))
        .map(|id| id.to_string())
        .or_else(|| volume.activation_root().map(|root| root.uri().to_string()))
        .unwrap_or_else(|| volume.name().to_string());
    format!("volume:{own}")
}

fn icon_name_of(icon: ::gio::Icon) -> String {
    icon.downcast::<::gio::ThemedIcon>()
        .ok()
        .and_then(|icon| icon.names().first().map(|n| n.to_string()))
        .unwrap_or_else(|| "drive-harddisk".to_owned())
}

fn mounted_volume(mount: &::gio::Mount) -> Option<Volume> {
    let path = mount.root().path()?;
    Some(Volume {
        id: mount_id(mount),
        name: mount.name().to_string(),
        location: Some(Location::local(path)),
        icon_name: icon_name_of(mount.icon()),
        can_eject: mount.can_eject() || mount.can_unmount(),
    })
}

/// Drives and devices, mounted or ready to be, then the other mounts; skipping `except`. A
/// drive keeps its place in the list when it is mounted.
fn volume_snapshot(monitor: &::gio::VolumeMonitor, except: Option<&str>) -> Vec<Volume> {
    let volumes = monitor.volumes().into_iter().filter_map(|volume| {
        let id = volume_id(&volume);
        if except == Some(id.as_str()) {
            return None;
        }
        match volume.get_mount() {
            Some(mount) if except != Some(mount_id(&mount).as_str()) => mounted_volume(&mount),
            _ => volume.can_mount().then(|| Volume {
                id,
                name: volume.name().to_string(),
                location: None,
                icon_name: icon_name_of(volume.icon()),
                can_eject: false,
            }),
        }
    });
    let others = monitor
        .mounts()
        .into_iter()
        .filter(|mount| !mount.is_shadowed() && mount.volume().is_none())
        .filter(|mount| except != Some(mount_id(mount).as_str()))
        .filter_map(|mount| mounted_volume(&mount));
    volumes.chain(others).collect()
}

/// Logs a failed change (kind only above `debug`) and maps the error.
fn change_failed(what: &'static str, e: &glib::Error) -> CoreError {
    let error = map_error(e);
    tracing::warn!(what, kind = ?error.kind(), "a file operation failed");
    tracing::debug!(what, detail = %e, "file operation failure detail");
    error
}

impl Mutator for GioBackend {
    fn make_dir(&self, parent: &Location, name: &OsStr) -> LocationFuture {
        let location = parent.child(name);
        async move {
            gio_file(&location)
                .make_directory_future(glib::Priority::DEFAULT)
                .await
                .map_err(|e| change_failed("make folder", &e))?;
            Ok(location)
        }
        .boxed_local()
    }

    fn rename(&self, item: &Location, name: &OsStr) -> LocationFuture {
        let item = item.clone();
        let name = name.to_owned();
        async move {
            let parent = item.parent().ok_or(CoreError::Unsupported)?;
            let target = parent.child(&name);
            // `move` without `OVERWRITE` refuses to replace anything, and keeps names that
            // are not UTF-8 intact.
            let (done, _progress) = gio_file(&item).move_future(
                &gio_file(&target),
                FileCopyFlags::NOFOLLOW_SYMLINKS | FileCopyFlags::NO_FALLBACK_FOR_MOVE,
                glib::Priority::DEFAULT,
            );
            done.await.map_err(|e| change_failed("rename", &e))?;
            Ok(target)
        }
        .boxed_local()
    }

    fn trash(&self, item: &Location) -> UnitFuture {
        let file = gio_file(item);
        async move {
            file.trash_future(glib::Priority::DEFAULT)
                .await
                .map_err(|e| change_failed("trash", &e))
        }
        .boxed_local()
    }

    fn delete(&self, item: &Location, progress: Progress) -> UnitFuture {
        // A local disk needs no round trip through the main loop for every file, which is many
        // times slower. Servers and phones are left to GIO, which knows how to speak to them.
        if item.scheme() == Scheme::Local
            && let Some(path) = item.local_path()
            && !crate::preview::is_behind_gvfs(path)
        {
            return delete_on_disk(path.to_path_buf(), progress);
        }
        let root = gio_file(item);
        // The trash deletes a whole item at once and does not let its contents be removed
        // one by one.
        let in_trash = item.scheme() == Scheme::Trash;
        async move {
            let mut count = 0;
            // An explicit stack, so that very deep trees cannot overflow the call stack. A
            // folder is visited twice: first to queue its contents, then to remove it.
            let mut stack = vec![(root, false)];
            while let Some((file, emptied)) = stack.pop() {
                if !emptied && !in_trash && is_real_dir(&file).await? {
                    let children = children_of(&file).await?;
                    stack.push((file, true));
                    stack.extend(children.into_iter().map(|child| (child, false)));
                    continue;
                }
                file.delete_future(glib::Priority::DEFAULT)
                    .await
                    .map_err(|e| change_failed("delete", &e))?;
                count += 1;
                progress(count);
            }
            Ok(())
        }
        .boxed_local()
    }

    fn copy_item(
        &self,
        src: &Location,
        dst: &Location,
        overwrite: bool,
        bytes: ByteProgress,
    ) -> UnitFuture {
        let (from, to) = (gio_file(src), gio_file(dst));
        async move {
            if is_real_dir(&from).await? {
                return to
                    .make_directory_future(glib::Priority::DEFAULT)
                    .await
                    .map_err(|e| change_failed("copy", &e));
            }
            let mut flags = FileCopyFlags::NOFOLLOW_SYMLINKS | FileCopyFlags::ALL_METADATA;
            if overwrite {
                flags |= FileCopyFlags::OVERWRITE;
            }
            let (copy, progress) = from.copy_future(&to, flags, glib::Priority::DEFAULT);
            let (mut copy, mut progress) = (copy.fuse(), progress.fuse());
            let mut written = 0;
            loop {
                futures::select! {
                    result = copy => return result.map_err(|e| change_failed("copy", &e)),
                    update = progress.next() => {
                        if let Some((now, _total)) = update {
                            let now = u64::try_from(now).unwrap_or(0);
                            bytes(now.saturating_sub(written));
                            written = now;
                        }
                    }
                }
            }
        }
        .boxed_local()
    }

    fn move_item(&self, src: &Location, dst: &Location, overwrite: bool) -> UnitFuture {
        let (from, to) = (gio_file(src), gio_file(dst));
        async move {
            let mut flags = FileCopyFlags::NOFOLLOW_SYMLINKS | FileCopyFlags::NO_FALLBACK_FOR_MOVE;
            if overwrite {
                flags |= FileCopyFlags::OVERWRITE;
            }
            let (done, _progress) = from.move_future(&to, flags, glib::Priority::DEFAULT);
            done.await.map_err(|e| change_failed("move", &e))
        }
        .boxed_local()
    }

    fn copy_folder_attributes(&self, src: &Location, dst: &Location) -> UnitFuture {
        let (from, to) = (gio_file(src), gio_file(dst));
        async move {
            from.copy_attributes(&to, FileCopyFlags::ALL_METADATA, ::gio::Cancellable::NONE)
                .map_err(|e| change_failed("copy attributes", &e))
        }
        .boxed_local()
    }

    fn find_trashed(&self, original: &Location) -> LocationFuture {
        let wanted = original.local_path().map(std::path::Path::to_path_buf);
        async move {
            let wanted = wanted.ok_or(CoreError::Unsupported)?;
            // The trash service can miss what was just moved there unless someone is watching,
            // and may take a moment: hold a watch and ask again for a while.
            let _watch = gio_file(&Location::trash())
                .monitor_directory(::gio::FileMonitorFlags::NONE, ::gio::Cancellable::NONE);
            for attempt in 0..25 {
                if attempt > 0 {
                    glib::timeout_future(std::time::Duration::from_millis(200)).await;
                }
                if let Some(found) = newest_in_trash(&wanted).await? {
                    return Ok(found);
                }
            }
            Err(CoreError::NotFound)
        }
        .boxed_local()
    }

    fn restore(&self, item: &Location) -> LocationFuture {
        let file = gio_file(item);
        async move {
            let info = file
                .query_info_future(
                    "trash::orig-path",
                    FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
                    glib::Priority::DEFAULT,
                )
                .await
                .map_err(|e| change_failed("restore", &e))?;
            let original = info
                .attribute_byte_string("trash::orig-path")
                .ok_or(CoreError::Unsupported)?;
            let original = std::path::PathBuf::from(original.as_str());
            let (done, _progress) = file.move_future(
                &File::for_path(&original),
                FileCopyFlags::NOFOLLOW_SYMLINKS,
                glib::Priority::DEFAULT,
            );
            done.await.map_err(|e| change_failed("restore", &e))?;
            Ok(Location::local(original))
        }
        .boxed_local()
    }
}

/// The latest item in the trash that came from `wanted`.
async fn newest_in_trash(wanted: &std::path::Path) -> Result<Option<Location>, CoreError> {
    let failed = |e: glib::Error| change_failed("look in the trash", &e);
    let files = gio_file(&Location::trash())
        .enumerate_children_future(
            "standard::name,trash::orig-path,trash::deletion-date",
            FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
            glib::Priority::DEFAULT,
        )
        .await
        .map_err(failed)?;
    // The date is ISO 8601, so the latest is also the greatest text.
    let mut latest: Option<(String, std::path::PathBuf)> = None;
    loop {
        let batch = files
            .next_files_future(200, glib::Priority::DEFAULT)
            .await
            .map_err(failed)?;
        if batch.is_empty() {
            break;
        }
        for info in batch {
            let from = info.attribute_byte_string("trash::orig-path");
            if from.is_none_or(|f| std::path::Path::new(f.as_str()) != wanted) {
                continue;
            }
            let date = info
                .attribute_string("trash::deletion-date")
                .map(|d| d.to_string())
                .unwrap_or_default();
            if latest.as_ref().is_none_or(|(best, _)| date >= *best) {
                latest = Some((date, info.name()));
            }
        }
    }
    Ok(latest.map(|(_, name)| Location::trash().child(name.as_os_str())))
}

/// Sets its flag when the future holding it is dropped, which is how a job is cancelled.
struct StopOnDrop(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Deletes `root` and all in it on a worker thread, reporting the count as it goes. Links are
/// removed, never followed.
fn delete_on_disk(root: std::path::PathBuf, progress: Progress) -> UnitFuture {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    async move {
        let (stop, done) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicU64::new(0)),
        );
        let finished = Arc::new(AtomicBool::new(false));
        let _cancel = StopOnDrop(stop.clone());
        let worker = ::gio::spawn_blocking({
            let (done, finished) = (done.clone(), finished.clone());
            move || {
                let result = remove_tree(&root, &stop, &done);
                finished.store(true, Ordering::Release);
                result
            }
        });
        // Most deletions are over before there is anything to report.
        let mut pause = 1;
        while !finished.load(Ordering::Acquire) {
            glib::timeout_future(std::time::Duration::from_millis(pause)).await;
            pause = (pause * 2).min(50);
            progress(done.load(Ordering::Relaxed));
        }
        let result = worker
            .await
            .map_err(|_| CoreError::Other("deleting stopped unexpectedly".to_owned()))?;
        progress(done.load(Ordering::Relaxed));
        result.map_err(|error| {
            use std::io::ErrorKind;
            tracing::warn!(kind = %error.kind(), "delete failed");
            match error.kind() {
                ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => {
                    CoreError::PermissionDenied
                }
                ErrorKind::NotFound => CoreError::NotFound,
                ErrorKind::ResourceBusy => CoreError::Busy,
                _ => CoreError::Other(error.to_string()),
            }
        })
    }
    .boxed_local()
}

fn remove_tree(
    root: &std::path::Path,
    stop: &std::sync::atomic::AtomicBool,
    done: &std::sync::atomic::AtomicU64,
) -> std::io::Result<()> {
    use std::sync::atomic::Ordering;

    // An explicit stack; a folder is visited twice, to queue its contents and to remove it.
    let mut stack = vec![(root.to_path_buf(), false)];
    while let Some((path, emptied)) = stack.pop() {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let folder = emptied || std::fs::symlink_metadata(&path)?.is_dir();
        if folder && !emptied {
            let children = std::fs::read_dir(&path)?
                .map(|entry| entry.map(|e| (e.path(), false)))
                .collect::<std::io::Result<Vec<_>>>()?;
            stack.push((path, true));
            stack.extend(children);
            continue;
        }
        if folder {
            std::fs::remove_dir(&path)?;
        } else {
            std::fs::remove_file(&path)?;
        }
        done.fetch_add(1, Ordering::Relaxed);
    }
    Ok(())
}

async fn default_app_for(file: &File) -> Option<String> {
    let info = file
        .query_info_future(
            "standard::content-type",
            FileQueryInfoFlags::NONE,
            glib::Priority::DEFAULT,
        )
        .await
        .ok()?;
    let app = AppInfo::default_for_type(&info.content_type()?, false)?;
    app.id().map(|id| id.to_string())
}

/// Starts one application with its files. `picked` says the person named it, rather than it
/// being the default.
async fn launch(
    id: Option<String>,
    files: Vec<(File, Option<std::path::PathBuf>)>,
    picked: bool,
    terminal: Option<&[OsString]>,
) -> Result<(), CoreError> {
    // GIO only knows a fixed list of terminals, so terminal applications are started here, in
    // the one the person uses.
    let paths: Vec<&std::path::Path> = files.iter().filter_map(|f| f.1.as_deref()).collect();
    if paths.len() == files.len()
        && let Some(entry) = id.as_deref().and_then(terminal_entry)
    {
        return run_in_terminal(&entry, &paths, terminal);
    }
    let result = match id {
        // One file with its default application, or none: GIO's own way, which also copes
        // with applications that are started over D-Bus.
        _ if !picked && files.len() == 1 => {
            let uri = files[0].0.uri();
            AppInfo::launch_default_for_uri_future(&uri, None::<&AppLaunchContext>).await
        }
        Some(id) => {
            let app = AppInfo::all()
                .into_iter()
                .find(|a| a.id().is_some_and(|found| found == id.as_str()))
                .ok_or(CoreError::NotFound)?;
            let files: Vec<File> = files.into_iter().map(|f| f.0).collect();
            app.launch(&files, None::<&AppLaunchContext>)
        }
        None => return Err(CoreError::Unsupported),
    };
    result.map_err(|e| change_failed("open", &e))
}

/// The desktop entry of an application, if it asks to run in a terminal.
fn terminal_entry(id: &str) -> Option<glib::KeyFile> {
    let entry = glib::KeyFile::new();
    entry
        .load_from_data_dirs(
            std::path::Path::new("applications").join(id),
            glib::KeyFileFlags::NONE,
        )
        .ok()?;
    entry
        .boolean("Desktop Entry", "Terminal")
        .unwrap_or(false)
        .then_some(entry)
}

/// The commands an `Exec` line gives for these files. `%F` and `%U` take them all in one;
/// `%f`, `%u` or no file code mean one command for each. Other field codes are dropped.
fn exec_commands(exec: &str, paths: &[&std::path::Path]) -> Option<Vec<Vec<OsString>>> {
    let words = glib::shell_parse_argv(exec).ok()?;
    let takes_all = words.iter().any(|w| w == "%F" || w == "%U");
    let batches: Vec<&[&std::path::Path]> = if takes_all {
        vec![paths]
    } else {
        paths.chunks(1).collect()
    };
    let commands = batches.into_iter().map(|batch| {
        let files = batch.iter().map(|p| p.as_os_str().to_owned());
        let mut arguments = Vec::new();
        let mut has_file = false;
        for word in &words {
            let text = word.to_string_lossy();
            match &*text {
                "%f" | "%F" | "%u" | "%U" => {
                    arguments.extend(files.clone());
                    has_file = true;
                }
                "%i" | "%c" | "%k" => {}
                _ => arguments.push(OsString::from(text.replace("%%", "%"))),
            }
        }
        if !has_file {
            arguments.extend(files);
        }
        arguments
    });
    Some(commands.collect())
}

fn run_in_terminal(
    entry: &glib::KeyFile,
    paths: &[&std::path::Path],
    terminal: Option<&[OsString]>,
) -> Result<(), CoreError> {
    let terminal = terminal.ok_or_else(|| {
        CoreError::Other("No terminal was found. Set LINDER_TERMINAL.".to_owned())
    })?;
    let exec = entry
        .string("Desktop Entry", "Exec")
        .map_err(|e| change_failed("open", &e))?;
    let launcher = SubprocessLauncher::new(SubprocessFlags::NONE);
    if let Some(folder) = paths.first().and_then(|p| p.parent()) {
        launcher.set_cwd(folder);
    }
    for program in exec_commands(&exec, paths).ok_or(CoreError::Unsupported)? {
        let command = crate::terminal::run_in(terminal, program);
        let command: Vec<&OsStr> = command.iter().map(OsString::as_os_str).collect();
        launcher
            .spawn(&command)
            .map_err(|e| change_failed("open", &e))?;
    }
    Ok(())
}

/// True for a folder itself, false for a link to one.
async fn is_real_dir(file: &File) -> Result<bool, CoreError> {
    let info = file
        .query_info_future(
            "standard::type",
            FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
            glib::Priority::DEFAULT,
        )
        .await
        .map_err(|e| change_failed("delete", &e))?;
    Ok(info.file_type() == FileType::Directory)
}

async fn children_of(dir: &File) -> Result<Vec<File>, CoreError> {
    let enumerator = dir
        .enumerate_children_future(
            "standard::name",
            FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
            glib::Priority::DEFAULT,
        )
        .await
        .map_err(|e| change_failed("delete", &e))?;
    let mut children = Vec::new();
    loop {
        let infos = enumerator
            .next_files_future(BATCH_SIZE, glib::Priority::DEFAULT)
            .await
            .map_err(|e| change_failed("delete", &e))?;
        if infos.is_empty() {
            return Ok(children);
        }
        children.extend(infos.iter().map(|info| dir.child(info.name())));
    }
}

impl Apps for GioBackend {
    fn apps_for(&self, content_type: &str) -> Vec<AppChoice> {
        let default = AppInfo::default_for_type(content_type, false).and_then(|a| a.id());
        let mut apps: Vec<AppChoice> = AppInfo::all_for_type(content_type)
            .into_iter()
            .filter(|app| app.should_show())
            .filter_map(|app| {
                Some(AppChoice {
                    id: app.id()?.to_string(),
                    name: app.display_name().to_string(),
                })
            })
            .collect();
        apps.sort_by_key(|app| default.as_deref() != Some(app.id.as_str()));
        apps
    }

    fn all_apps(&self) -> Vec<AppChoice> {
        let mut apps: Vec<AppChoice> = AppInfo::all()
            .into_iter()
            .filter(|app| app.should_show() && (app.supports_files() || app.supports_uris()))
            .filter_map(|app| {
                Some(AppChoice {
                    id: app.id()?.to_string(),
                    name: app.display_name().to_string(),
                })
            })
            .collect();
        apps.sort_by_key(|app| app.name.to_lowercase());
        apps
    }

    fn open(
        &self,
        items: &[Location],
        app: Option<&str>,
        terminal: Option<&[OsString]>,
    ) -> UnitFuture {
        let files: Vec<(File, Option<std::path::PathBuf>)> = items
            .iter()
            .map(|item| {
                let path = item.local_path().map(std::path::Path::to_path_buf);
                (gio_file(item), path)
            })
            .collect();
        let app = app.map(str::to_owned);
        let terminal = terminal.map(<[OsString]>::to_vec);
        async move {
            let mut chosen = Vec::new();
            for (file, path) in files {
                let id = match app.clone() {
                    Some(id) => Some(id),
                    None => default_app_for(&file).await,
                };
                chosen.push((id, (file, path)));
            }
            // Everything is tried; the first failure is the one reported.
            let mut result = Ok(());
            for (id, group) in crate::open::by_app(chosen) {
                let opened = launch(id, group, app.is_some(), terminal.as_deref()).await;
                result = result.and(opened);
            }
            result
        }
        .boxed_local()
    }

    fn open_terminal(&self, dir: &Location, command: &[OsString]) -> Result<(), CoreError> {
        let path = dir.local_path().ok_or(CoreError::Unsupported)?;
        let launcher = SubprocessLauncher::new(SubprocessFlags::NONE);
        launcher.set_cwd(path);
        let command: Vec<&OsStr> = command.iter().map(OsString::as_os_str).collect();
        // GIO reaps the child, so no zombie is left behind.
        launcher
            .spawn(&command)
            .map(drop)
            .map_err(|e| change_failed("open terminal", &e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{block_on, in_context};

    /// Held by the tests that run on the process-wide main context, which only one thread can
    /// use at a time.
    static DEFAULT_CONTEXT: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// The trash is served by the gvfs daemon, which schedules some of its work on the
    /// process-wide default main context, so this test (the only one that needs it) runs on that
    /// context instead of a private one. It needs gvfs and a session bus and skips itself
    /// when they are missing.
    #[test]
    fn the_trash_can_be_described_and_listed() {
        let _turn = DEFAULT_CONTEXT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let ctx = ::gio::glib::MainContext::default();
        let backend = GioBackend::new();
        let trash = Location::trash();
        let entry = match ctx.block_on(backend.stat(&trash)) {
            Ok(entry) => entry,
            Err(CoreError::Unsupported) => {
                eprintln!("skipped: browsing the trash needs gvfs and a session bus here");
                return;
            }
            Err(e) => panic!("stat of the trash root failed: {e}"),
        };
        assert_eq!(entry.location, trash);
        assert!(entry.is_dir_like());

        let mut stream = backend.list(&trash);
        ctx.block_on(async {
            while let Some(batch) = stream.next().await {
                let entries = batch.expect("listing the trash");
                assert!(
                    entries
                        .iter()
                        .all(|e| e.location.parent() == Some(trash.clone()))
                );
            }
        });
    }

    /// Needs gvfs and a session bus; skips itself otherwise.
    #[test]
    fn a_trashed_file_can_be_put_back_on_disk() {
        let _turn = DEFAULT_CONTEXT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let ctx = ::gio::glib::MainContext::default();
        let backend = GioBackend::new();
        // Not under /tmp: GIO has no trash for internal mounts such as tmpfs.
        let tmp = tempfile::tempdir_in(std::env::var_os("HOME").unwrap()).unwrap();
        ctx.block_on(async {
            if backend.stat(&Location::trash()).await.is_err() {
                eprintln!("skipped: no gvfs trash here");
                return;
            }
            let dir = Location::local(tmp.path());
            let name = format!("linder-test-{}", std::process::id());
            let item = dir.child(OsStr::new(&name));
            std::fs::write(tmp.path().join(&name), b"x").unwrap();
            backend.trash(&item).await.expect("trash");
            assert_eq!(backend.stat(&item).await, Err(CoreError::NotFound));
            let trashed = Location::trash().child(OsStr::new(&name));
            // gvfsd notices new trash items shortly after they appear.
            for _ in 0..50 {
                if backend.stat(&trashed).await.is_ok() {
                    break;
                }
                glib::timeout_future(Duration::from_millis(100)).await;
            }
            // A name that is taken again must not be overwritten.
            std::fs::write(tmp.path().join(&name), b"new").unwrap();
            assert_eq!(
                backend.restore(&trashed).await,
                Err(CoreError::AlreadyExists)
            );
            std::fs::remove_file(tmp.path().join(&name)).unwrap();
            assert_eq!(backend.restore(&trashed).await, Ok(item.clone()));
            assert_eq!(std::fs::read(tmp.path().join(&name)).unwrap(), b"x");
        });
    }

    #[test]
    fn exec_lines_get_the_file_in_the_right_place() {
        let path = std::path::Path::new("/d/a b.txt");
        let two = [path, std::path::Path::new("/d/c")];
        let run = |exec: &str| exec_commands(exec, &two).unwrap();
        assert_eq!(run("nvim %F"), [["nvim", "/d/a b.txt", "/d/c"]]);
        assert_eq!(run("view %f"), [["view", "/d/a b.txt"], ["view", "/d/c"]]);
        assert_eq!(
            exec_commands("\"my editor\" --title %c -x", &[path]).unwrap(),
            [["my editor", "--title", "-x", "/d/a b.txt"]]
        );
    }

    #[test]
    fn the_volume_list_starts_with_a_snapshot_and_unknown_volumes_are_not_found() {
        in_context(|| {
            let backend = GioBackend::new();
            let mut volumes = backend.watch_volumes();
            assert!(block_on(volumes.next()).is_some());
            assert_eq!(
                block_on(backend.eject("file:///definitely/not/mounted")),
                Err(CoreError::NotFound)
            );
        });
    }
}
