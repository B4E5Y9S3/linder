// SPDX-License-Identifier: GPL-3.0-or-later
//! Backend traits and implementations.
//!
//! A backend turns the core's abstract questions ("list this directory", "tell me when it
//! changes") into real I/O. The rest of the code only ever sees these traits and the core's
//! own types. Every backend must pass the shared contract tests (`contract.rs`).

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
    /// Opaque identifier, stable while the volume stays mounted. Pass it to [`Volumes::eject`].
    pub id: String,
    /// Name to show to people.
    pub name: String,
    /// The folder the volume is mounted at.
    pub location: Location,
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

/// Mounted volumes.
pub trait Volumes {
    /// Watches the list of mounted volumes. Watching begins when this is called.
    fn watch_volumes(&self) -> VolumeStream;

    /// Unmounts a volume, and ejects the device if it can be ejected.
    fn eject(&self, id: &str) -> EjectFuture;
}

/// Everything the UI needs from a backend.
pub trait Backend: Lister + Watcher + Volumes {}

impl<T: Lister + Watcher + Volumes + ?Sized> Backend for T {}
