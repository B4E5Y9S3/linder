// SPDX-License-Identifier: GPL-3.0-or-later
//! Toolkit-free core of the Linder file manager.
//!
//! This crate knows nothing about widgets. See `docs/architecture.md`.

#![forbid(unsafe_code)]

pub mod paths;
pub mod telemetry;

/// Reverse-DNS application ID. Names the `.desktop` file, the icon and the XDG directories.
pub const APP_ID: &str = "io.github.B4E5Y9S3.Linder";
