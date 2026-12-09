// SPDX-License-Identifier: GPL-3.0-or-later
//! [`Location`]: the opaque identity of a file or directory.
//!
//! Linux file names are arbitrary bytes, not UTF-8, so a `Location` holds raw bytes and has a
//! separate lossy [`Location::display_name`] for showing to people. The UI treats a `Location`
//! as an opaque handle; only backends look inside it. In v1 only local paths exist (mounted
//! volumes are local paths); other schemes (trash, network) are added later without changing
//! callers.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// Where a [`Location`] lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Scheme {
    /// A path on a locally mounted filesystem.
    Local,
}

/// The identity of a file or directory. Cheap to clone; opaque to the UI.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Location {
    scheme: Scheme,
    path: PathBuf,
}

impl Location {
    /// A location on the local filesystem.
    pub fn local(path: impl Into<PathBuf>) -> Self {
        Self {
            scheme: Scheme::Local,
            path: path.into(),
        }
    }

    /// The scheme of this location.
    pub fn scheme(&self) -> Scheme {
        self.scheme
    }

    /// The location of the child called `name` (raw bytes, not necessarily UTF-8).
    pub fn child(&self, name: &OsStr) -> Location {
        Location {
            scheme: self.scheme,
            path: self.path.join(name),
        }
    }

    /// The containing directory, or `None` for a root.
    pub fn parent(&self) -> Option<Location> {
        self.path.parent().map(|p| Location {
            scheme: self.scheme,
            path: p.to_path_buf(),
        })
    }

    /// The last component as raw bytes, or `None` for a root.
    pub fn file_name(&self) -> Option<&OsStr> {
        self.path.file_name()
    }

    /// The local path, for backends. UI code must not use this.
    pub fn local_path(&self) -> Option<&Path> {
        match self.scheme {
            Scheme::Local => Some(&self.path),
        }
    }

    /// The raw bytes of the whole location, for hashing, logging at `trace` and comparisons.
    pub fn as_bytes(&self) -> &[u8] {
        self.path.as_os_str().as_bytes()
    }

    /// A human-readable name for the last component. Invalid UTF-8 is replaced lossily;
    /// a root is shown as `/`.
    pub fn display_name(&self) -> String {
        match self.path.file_name() {
            Some(name) => name.to_string_lossy().into_owned(),
            None => self.path.to_string_lossy().into_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn child_and_parent_round_trip() {
        let dir = Location::local("/home/u");
        let child = dir.child(OsStr::new("notes.txt"));
        assert_eq!(child.parent(), Some(dir));
        assert_eq!(child.file_name(), Some(OsStr::new("notes.txt")));
    }

    #[test]
    fn root_has_no_parent_and_displays_as_slash() {
        let root = Location::local("/");
        assert_eq!(root.parent(), None);
        assert_eq!(root.file_name(), None);
        assert_eq!(root.display_name(), "/");
    }

    #[test]
    fn invalid_utf8_names_survive_and_display_lossily() {
        let raw = OsStr::from_bytes(b"fo\xffo");
        let loc = Location::local("/tmp").child(raw);
        assert_eq!(loc.file_name(), Some(raw));
        assert!(loc.as_bytes().ends_with(b"fo\xffo"));
        assert!(loc.display_name().contains('\u{FFFD}'));
    }

    #[test]
    fn names_with_newlines_are_kept_verbatim() {
        let loc = Location::local("/tmp").child(OsStr::new("a\nb"));
        assert_eq!(loc.file_name(), Some(OsStr::new("a\nb")));
    }
}
