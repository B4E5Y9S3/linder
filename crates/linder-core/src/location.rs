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
    /// The user's trash. Items are named relative to the trash root.
    Trash,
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

    /// The root of the user's trash.
    pub fn trash() -> Self {
        Self {
            scheme: Scheme::Trash,
            path: PathBuf::from("/"),
        }
    }

    /// The scheme of this location.
    pub fn scheme(&self) -> Scheme {
        self.scheme
    }

    /// True when `ancestor` is this location or a folder above it.
    pub fn is_inside(&self, ancestor: &Location) -> bool {
        self.scheme == ancestor.scheme && self.path.starts_with(&ancestor.path)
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
            Scheme::Trash => None,
        }
    }

    /// The path inside the location's scheme (for the trash, the item's path relative to the
    /// trash root, starting with `/`). For backends; UI code must not use this.
    pub fn scheme_path(&self) -> &Path {
        &self.path
    }

    /// The raw bytes of the whole location, for hashing, logging at `trace` and comparisons.
    pub fn as_bytes(&self) -> &[u8] {
        self.path.as_os_str().as_bytes()
    }

    /// A human-readable name for the last component. Invalid UTF-8 is replaced lossily;
    /// a root is shown as `/`.
    pub fn display_name(&self) -> String {
        if let Some(name) = self.server_or_device_name() {
            return name;
        }
        match self.path.file_name() {
            Some(name) => name.to_string_lossy().into_owned(),
            None => self.path.to_string_lossy().into_owned(),
        }
    }

    /// Whether this is `other` or somewhere inside it.
    pub fn is_within(&self, other: &Self) -> bool {
        self.scheme == other.scheme && self.path.starts_with(&other.path)
    }

    /// A readable name for the folder where `gvfs` shows a server or a phone, which is called
    /// something like `sftp:host=nas,user=me`.
    pub fn server_or_device_name(&self) -> Option<String> {
        if self.path.parent()?.file_name()? != "gvfs" {
            return None;
        }
        let (kind, rest) = self.path.file_name()?.to_str()?.split_once(':')?;
        let value = |key: &str| {
            rest.split(',')
                .filter_map(|pair| pair.split_once('='))
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v.replace("%20", " "))
        };
        let host = value("host").or_else(|| value("server"))?;
        if matches!(kind, "mtp" | "gphoto2" | "afc") {
            return Some(host.replace('_', " "));
        }
        Some(match (value("share"), value("user")) {
            (Some(share), _) => format!("{share} on {host}"),
            (None, Some(user)) => format!("{user} on {host}"),
            (None, None) => host,
        })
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
    fn the_trash_is_not_a_local_path() {
        let trash = Location::trash();
        assert_eq!(trash.scheme(), Scheme::Trash);
        assert_eq!(trash.local_path(), None);
        assert_eq!(trash.parent(), None);
        let item = trash.child(OsStr::new("old.txt"));
        assert_eq!(item.parent(), Some(trash.clone()));
        assert_eq!(item.scheme_path(), Path::new("/old.txt"));
        assert_ne!(item, Location::local("/old.txt"));
    }

    #[test]
    fn names_with_newlines_are_kept_verbatim() {
        let loc = Location::local("/tmp").child(OsStr::new("a\nb"));
        assert_eq!(loc.file_name(), Some(OsStr::new("a\nb")));
    }

    #[test]
    fn servers_and_phones_have_readable_names() {
        for (folder, name) in [
            ("ftp:host=127.0.0.1,port=2121,user=me", "me on 127.0.0.1"),
            ("smb-share:server=nas,share=photos", "photos on nas"),
            ("sftp:host=box", "box"),
            ("mtp:host=Google_Pixel_7", "Google Pixel 7"),
        ] {
            let at = Location::local(format!("/run/user/1000/gvfs/{folder}"));
            assert_eq!(at.display_name(), name);
        }
        assert_eq!(Location::local("/home/a:host=b").display_name(), "a:host=b");
    }

    #[test]
    fn being_within_goes_by_whole_names() {
        let folder = Location::local("/a/b");
        assert!(Location::local("/a/b").is_within(&folder));
        assert!(Location::local("/a/b/c").is_within(&folder));
        for outside in ["/a", "/a/bc"] {
            assert!(!Location::local(outside).is_within(&folder));
        }
        assert!(!Location::trash().is_within(&Location::local("/")));
    }
}
