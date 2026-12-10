// SPDX-License-Identifier: GPL-3.0-or-later
//! [`Entry`]: one item in a directory listing.

use std::path::PathBuf;
use std::time::SystemTime;

use crate::location::Location;

/// What a symbolic link points at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymlinkInfo {
    /// The link's target exactly as stored in the link (may be relative), if known.
    pub target: Option<PathBuf>,
    /// The target does not exist.
    pub broken: bool,
    /// The target exists and is a directory.
    pub points_to_dir: bool,
}

/// The kind of an [`Entry`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryKind {
    /// A regular file.
    File,
    /// A directory.
    Dir,
    /// A symbolic link.
    Symlink(SymlinkInfo),
    /// A FIFO, socket, device node or anything else that is not a file or directory.
    /// Special files are never opened or read for previews.
    Special,
}

/// One item of a directory listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Identity of the item.
    pub location: Location,
    /// Name to show to people (UTF-8; invalid bytes replaced).
    pub display_name: String,
    /// What the item is.
    pub kind: EntryKind,
    /// Size in bytes, for items that are not directories.
    pub size: Option<u64>,
    /// Last modification time.
    pub modified: Option<SystemTime>,
    /// MIME type as detected by the backend.
    pub content_type: Option<String>,
    /// Hidden by convention (dotfiles and the like).
    pub hidden: bool,
    /// Opaque filesystem identity. Two entries with the same identity are the same file or
    /// directory even when reached through different paths or symlinks. Navigation uses it to
    /// refuse symlink cycles. `None` when the backend cannot tell.
    pub identity: Option<String>,
}

impl Entry {
    /// An entry with only the identity and kind set; the display name comes from the location.
    pub fn new(location: Location, kind: EntryKind) -> Self {
        let display_name = location.display_name();
        Self {
            location,
            display_name,
            kind,
            size: None,
            modified: None,
            content_type: None,
            hidden: false,
            identity: None,
        }
    }

    /// True for directories and for symlinks that point at a directory. Used for
    /// "folders first" ordering and for deciding whether Right-arrow can enter the item.
    pub fn is_dir_like(&self) -> bool {
        match &self.kind {
            EntryKind::Dir => true,
            EntryKind::Symlink(link) => link.points_to_dir,
            EntryKind::File | EntryKind::Special => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_name_comes_from_the_location() {
        let e = Entry::new(Location::local("/tmp/hello.txt"), EntryKind::File);
        assert_eq!(e.display_name, "hello.txt");
    }

    #[test]
    fn symlinks_to_directories_are_dir_like() {
        let link = |points_to_dir| {
            Entry::new(
                Location::local("/x"),
                EntryKind::Symlink(SymlinkInfo {
                    target: None,
                    broken: false,
                    points_to_dir,
                }),
            )
        };
        assert!(link(true).is_dir_like());
        assert!(!link(false).is_dir_like());
        assert!(Entry::new(Location::local("/d"), EntryKind::Dir).is_dir_like());
        assert!(!Entry::new(Location::local("/s"), EntryKind::Special).is_dir_like());
    }
}
