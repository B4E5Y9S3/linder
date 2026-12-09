// SPDX-License-Identifier: GPL-3.0-or-later
//! Backend traits and implementations.
//!
//! A backend turns the core's abstract questions ("list this directory") into real I/O. The rest
//! of the code only ever sees these traits and the core's own types. Every backend must pass the
//! shared contract tests (`contract.rs`).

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

/// Lists the entries of a directory.
pub trait Lister {
    /// Starts listing `dir`. Nothing happens until the stream is polled.
    ///
    /// Symbolic links to directories are followed for `dir` itself, but entries that are
    /// symlinks are reported as [`EntryKind::Symlink`](crate::entry::EntryKind::Symlink).
    fn list(&self, dir: &Location) -> EntryBatchStream;
}
