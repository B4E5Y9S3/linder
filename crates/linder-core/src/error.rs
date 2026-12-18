// SPDX-License-Identifier: GPL-3.0-or-later
//! The core's error type.
//!
//! Backends map their native errors (`gio::Error`, `io::Error`, ...) into [`CoreError`] at the
//! boundary, so nothing above the backend ever matches on a backend-specific error.
//!
//! The `Display` text is English and meant for logs. The app maps [`ErrorKind`] to translated
//! messages. [`CoreError::Other`] carries a backend message that may contain file names, so it
//! must not be logged above `debug` level.

use thiserror::Error;

/// Errors produced by the core.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CoreError {
    /// The file or directory does not exist.
    #[error("not found")]
    NotFound,
    /// The user may not access the file or directory.
    #[error("permission denied")]
    PermissionDenied,
    /// A directory was expected but something else was found.
    #[error("not a directory")]
    NotADirectory,
    /// A folder cannot be copied or moved into itself.
    #[error("into itself")]
    IntoItself,
    /// Something with that name is already there.
    #[error("already exists")]
    AlreadyExists,
    /// The device is out of space.
    #[error("no space left on device")]
    NoSpace,
    /// The operation was cancelled.
    #[error("operation cancelled")]
    Cancelled,
    /// This kind of location needs software that is not available (for example the trash
    /// needs the gvfs daemon).
    #[error("not supported on this system")]
    Unsupported,
    /// The resource is in use (for example a drive that cannot be unmounted right now).
    #[error("resource busy")]
    Busy,
    /// Anything else. The message comes from the backend and may contain file names.
    #[error("{0}")]
    Other(String),
}

/// A fieldless classification of [`CoreError`], safe to log at any level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// See [`CoreError::NotFound`].
    NotFound,
    /// See [`CoreError::PermissionDenied`].
    PermissionDenied,
    /// See [`CoreError::NotADirectory`].
    NotADirectory,
    /// See [`CoreError::IntoItself`].
    IntoItself,
    /// See [`CoreError::AlreadyExists`].
    AlreadyExists,
    /// See [`CoreError::NoSpace`].
    NoSpace,
    /// See [`CoreError::Cancelled`].
    Cancelled,
    /// See [`CoreError::Busy`].
    Busy,
    /// See [`CoreError::Unsupported`].
    Unsupported,
    /// See [`CoreError::Other`].
    Other,
}

impl CoreError {
    /// The error's classification, which never contains file names.
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::NotFound => ErrorKind::NotFound,
            Self::PermissionDenied => ErrorKind::PermissionDenied,
            Self::NotADirectory => ErrorKind::NotADirectory,
            Self::NoSpace => ErrorKind::NoSpace,
            Self::AlreadyExists => ErrorKind::AlreadyExists,
            Self::IntoItself => ErrorKind::IntoItself,
            Self::Cancelled => ErrorKind::Cancelled,
            Self::Busy => ErrorKind::Busy,
            Self::Unsupported => ErrorKind::Unsupported,
            Self::Other(_) => ErrorKind::Other,
        }
    }
}

impl From<std::io::Error> for CoreError {
    fn from(e: std::io::Error) -> Self {
        use std::io::ErrorKind as Io;
        match e.kind() {
            Io::NotFound => Self::NotFound,
            Io::PermissionDenied => Self::PermissionDenied,
            Io::NotADirectory => Self::NotADirectory,
            Io::AlreadyExists => Self::AlreadyExists,
            Io::StorageFull => Self::NoSpace,
            _ => Self::Other(e.to_string()),
        }
    }
}

/// Result alias using [`CoreError`].
pub type Result<T> = std::result::Result<T, CoreError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_never_exposes_the_message() {
        let err = CoreError::Other("secret-file-name.txt".into());
        assert_eq!(err.kind(), ErrorKind::Other);
        assert_eq!(format!("{:?}", err.kind()), "Other");
    }

    #[test]
    fn kinds_match_variants() {
        assert_eq!(CoreError::NotFound.kind(), ErrorKind::NotFound);
        assert_eq!(CoreError::Cancelled.kind(), ErrorKind::Cancelled);
    }
}
