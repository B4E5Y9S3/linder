// SPDX-License-Identifier: GPL-3.0-or-later
//! Toolkit-free core of the Linder file manager.
//!
//! This crate knows nothing about widgets. See `docs/architecture.md`.

#![forbid(unsafe_code)]

pub mod backend;
pub mod clipboard;
pub mod dnd;
pub mod entry;
pub mod error;
pub mod filemanager;
pub mod keys;
pub mod launch;
pub mod listing;
pub mod location;
pub mod mime;
pub mod navigation;
pub mod open;
pub mod ops;
pub mod paths;
pub mod picker;
pub mod pool;
pub mod prefs;
pub mod preview;
pub mod quicklook;
pub mod search;
pub mod server;
pub mod session;
pub mod state;
pub mod tabs;
pub mod telemetry;
pub mod terminal;
pub mod thumbs;
pub mod transfer;
pub mod typeahead;
pub mod typed_path;
pub mod undo;

#[cfg(test)]
mod testutil;

pub use entry::{Entry, EntryKind, SymlinkInfo};
pub use error::{CoreError, ErrorKind};
pub use keys::{Accel, Action, Bindings};
pub use listing::{Listing, ListingChange, ListingConfig, SortKey};
pub use location::{Location, Scheme};
pub use navigation::{History, NavChange, NavColumn, Navigation, Place};
pub use ops::{Hooks, Jobs, NameError, Operation, Outcome, validate_name};
pub use pool::{BlockingPool, CancelToken, run_blocking};
pub use prefs::{IconTheme, Issue, Prefs};
pub use preview::{
    ImagePreview, Metadata, PreviewContext, PreviewImage, PreviewProvider, PreviewRegistry,
    PreviewSkip,
};
pub use state::State;
pub use thumbs::ThumbCache;
pub use typeahead::TypeAhead;

/// Reverse-DNS application ID. Names the `.desktop` file, the icon and the XDG directories.
pub const APP_ID: &str = "io.github.B4E5Y9S3.Linder";
