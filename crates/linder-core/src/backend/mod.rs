// SPDX-License-Identifier: GPL-3.0-or-later
//! Backend traits and implementations.
//!
//! A backend turns the core's abstract questions ("list this directory", "tell me when it
//! changes") into real I/O. The rest of the code only ever sees these traits and the core's
//! own types. Every backend must pass the shared contract tests (`contract.rs`).

use std::ffi::{OsStr, OsString};
use std::rc::Rc;

use futures::future::LocalBoxFuture;
use futures::stream::LocalBoxStream;

use crate::entry::Entry;
use crate::error::CoreError;
use crate::location::Location;

pub mod fake;
#[cfg(feature = "backend-gio")]
pub mod gio;

#[cfg(test)]
mod contract;

/// A stream of entry batches. Each item is a batch of entries or the error that ended the
/// listing; after an error the stream ends. Batches arrive in no particular order and an empty
/// directory yields no batches at all. Dropping the stream cancels the listing.
pub type EntryBatchStream = LocalBoxStream<'static, Result<Vec<Entry>, CoreError>>;

/// The result of looking up a single entry.
pub type StatFuture = LocalBoxFuture<'static, Result<Entry, CoreError>>;

/// Lists directories and looks up single entries.
pub trait Lister {
    /// Starts listing `dir`. Nothing happens until the stream is polled.
    ///
    /// Symbolic links to directories are followed for `dir` itself, but entries that are
    /// symlinks are reported as [`EntryKind::Symlink`](crate::entry::EntryKind::Symlink).
    fn list(&self, dir: &Location) -> EntryBatchStream;

    /// Looks up one entry. Symlinks are described like they are in a listing: reported as
    /// `Symlink`, with the target's state in the symlink info and identity.
    fn stat(&self, location: &Location) -> StatFuture;
}

/// Something that happened to a direct child of a watched directory (or to the directory
/// itself).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum WatchEvent {
    /// The item was created, modified or moved in. Look it up with [`Lister::stat`] and
    /// insert or update it. May be delivered several times for one change.
    Changed(Location),
    /// The item was deleted or moved away.
    Removed(Location),
}

/// A stream of [`WatchEvent`]s. Ends with an error if watching stops working. Dropping the
/// stream stops watching.
pub type WatchStream = LocalBoxStream<'static, Result<WatchEvent, CoreError>>;

/// Reports changes in a directory.
pub trait Watcher {
    /// Starts watching `dir`. Watching begins when this is called (not when the stream is first
    /// polled), so events that happen while a listing is still loading are not lost.
    fn watch(&self, dir: &Location) -> WatchStream;
}

/// A mounted drive or similar, as the sidebar shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Volume {
    /// Opaque identifier, stable while the volume stays as it is. Pass it to [`Volumes::mount`]
    /// or [`Volumes::eject`].
    pub id: String,
    /// Name to show to people.
    pub name: String,
    /// The folder the volume is mounted at; `None` while it is not mounted.
    pub location: Option<Location>,
    /// A themed icon name for the kind of drive (for example `drive-removable-media-usb`).
    pub icon_name: String,
    /// Whether the volume can be unmounted or ejected.
    pub can_eject: bool,
}

/// A stream of the complete list of volumes: the current list first, then the new complete list
/// whenever something is mounted, unmounted or changed. Dropping it stops watching.
pub type VolumeStream = LocalBoxStream<'static, Vec<Volume>>;

/// The result of ejecting a volume.
pub type EjectFuture = LocalBoxFuture<'static, Result<(), CoreError>>;

/// How mounting asks for a passphrase or password.
#[cfg(feature = "backend-gio")]
pub type MountAsk = ::gio::MountOperation;

/// Without the GIO backend there is nothing that could ask.
#[cfg(not(feature = "backend-gio"))]
pub type MountAsk = std::convert::Infallible;

/// Mounted volumes.
pub trait Volumes {
    /// Watches the list of mounted volumes. Watching begins when this is called.
    fn watch_volumes(&self) -> VolumeStream;

    /// Mounts a volume that is not mounted and gives its folder. `ask` is how a passphrase or
    /// password is asked for; with `None`, a volume that needs one fails.
    fn mount(&self, id: &str, ask: Option<MountAsk>) -> LocationFuture;

    /// Connects to a server (`sftp://host/path`) and gives the folder it appears as.
    fn connect(&self, address: &str, ask: Option<MountAsk>) -> LocationFuture;

    /// Unmounts a volume, and ejects the device if it can be ejected.
    fn eject(&self, id: &str) -> EjectFuture;
}

/// The result of a change that yields the item's new location.
pub type LocationFuture = LocalBoxFuture<'static, Result<Location, CoreError>>;

/// The result of a change with nothing to return.
pub type UnitFuture = LocalBoxFuture<'static, Result<(), CoreError>>;

/// Called with the number of bytes written since the last call.
pub type ByteProgress = Rc<dyn Fn(u64)>;

/// Called with the running count of items removed by [`Mutator::delete`].
pub type Progress = Rc<dyn Fn(u64)>;

/// Changes files. No method ever overwrites an existing item. Dropping a future cancels the
/// work that has not happened yet.
pub trait Mutator {
    /// Creates the folder `name` inside `parent`.
    fn make_dir(&self, parent: &Location, name: &OsStr) -> LocationFuture;

    /// Renames an item within its folder.
    fn rename(&self, item: &Location, name: &OsStr) -> LocationFuture;

    /// Moves an item to the trash. Fails with `Unsupported` where there is no trash.
    fn trash(&self, item: &Location) -> UnitFuture;

    /// Removes an item for good, including a folder's contents. Links are removed, never
    /// followed.
    fn delete(&self, item: &Location, progress: Progress) -> UnitFuture;

    /// Copies one file or link to `dst`, or creates the folder `dst` if `src` is a folder
    /// (without its contents). Links are copied as links. With `overwrite` an existing file or
    /// link is replaced, otherwise `AlreadyExists` is returned. Permissions and times are kept.
    /// Special files fail with `Unsupported`.
    fn copy_item(
        &self,
        src: &Location,
        dst: &Location,
        overwrite: bool,
        bytes: ByteProgress,
    ) -> UnitFuture;

    /// Moves an item in one step. Fails with `Unsupported` when that is not possible, for
    /// example between filesystems; nothing has changed then. An existing folder at `dst` is
    /// never replaced or merged.
    fn move_item(&self, src: &Location, dst: &Location, overwrite: bool) -> UnitFuture;

    /// Gives the folder `dst` the permissions and times of `src`, once its contents are in.
    fn copy_folder_attributes(&self, src: &Location, dst: &Location) -> UnitFuture;

    /// The item in the top level of the trash that was at `original`, the latest if several.
    fn find_trashed(&self, original: &Location) -> LocationFuture;

    /// Puts an item from the top level of the trash back where it came from and returns that
    /// location.
    fn restore(&self, item: &Location) -> LocationFuture;
}

/// An installed application that can open a kind of file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppChoice {
    /// Opaque identifier to pass to [`Apps::open`].
    pub id: String,
    /// Name to show to people.
    pub name: String,
}

/// Other programs.
pub trait Apps {
    /// The applications registered for a content type, the default first.
    fn apps_for(&self, content_type: &str) -> Vec<AppChoice>;

    /// Every installed application that can be given a file, sorted by name.
    fn all_apps(&self) -> Vec<AppChoice>;

    /// Opens a file with the given application, or with the default one. Fails with
    /// `Unsupported` when no application can open it. Applications that run in a terminal
    /// are started inside `terminal` (see [`crate::terminal::command`]).
    fn open(
        &self,
        items: &[Location],
        app: Option<&str>,
        terminal: Option<&[OsString]>,
    ) -> UnitFuture;

    /// Starts `command` (program first) with `dir` as its working directory.
    fn open_terminal(&self, dir: &Location, command: &[OsString]) -> Result<(), CoreError>;
}

/// Everything the UI needs from a backend.
pub trait Backend: Lister + Watcher + Volumes + Mutator + Apps {}

impl<T: Lister + Watcher + Volumes + Mutator + Apps + ?Sized> Backend for T {}
