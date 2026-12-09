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
    /// The device is out of space.
    #[error("no space left on device")]
    NoSpace,
    /// The operation was cancelled.
    #[error("operation cancelled")]
    Cancelled,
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
    /// See [`CoreError::NoSpace`].
    NoSpace,
    /// See [`CoreError::Cancelled`].
    Cancelled,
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
            Self::Cancelled => ErrorKind::Cancelled,
            Self::Other(_) => ErrorKind::Other,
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
