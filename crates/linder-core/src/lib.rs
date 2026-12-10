// SPDX-License-Identifier: GPL-3.0-or-later
//! Toolkit-free core of the Linder file manager.
//!
//! This crate knows nothing about widgets. See `docs/architecture.md`.

#![forbid(unsafe_code)]

pub mod backend;
pub mod entry;
pub mod error;
pub mod listing;
pub mod location;
pub mod navigation;
pub mod paths;
pub mod telemetry;
pub mod typeahead;

#[cfg(test)]
mod testutil;

pub use entry::{Entry, EntryKind, SymlinkInfo};
pub use error::{CoreError, ErrorKind};
pub use listing::{Listing, ListingChange, ListingConfig};
pub use location::{Location, Scheme};
pub use navigation::{NavChange, NavColumn, Navigation};
pub use typeahead::TypeAhead;

/// Reverse-DNS application ID. Names the `.desktop` file, the icon and the XDG directories.
pub const APP_ID: &str = "io.github.B4E5Y9S3.Linder";
