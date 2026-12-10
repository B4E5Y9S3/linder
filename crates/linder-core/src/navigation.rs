// SPDX-License-Identifier: GPL-3.0-or-later
//! [`Navigation`]: the Miller-column state machine.
//!
//! A stack of columns, each showing one directory, with at most one selected item per column.
//! Selecting a folder in column N discards every column to its right and opens that folder in a
//! new column N+1; selecting a file or clearing the selection only discards. Pure Rust, no
//! toolkit: the UI feeds selections in and applies the returned [`NavChange`]s to its widgets.
//!
//! Symlink cycles are refused by comparing [`Entry::identity`] with the identities of the
//! columns already open, so `home/loop -> home` cannot be opened a second time.

use crate::entry::Entry;
use crate::location::Location;

/// One column of the stack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavColumn {
    dir: Location,
    identity: Option<String>,
    selected: Option<Location>,
    /// The current selection was refused as a cycle; do not report it again.
    refused: bool,
}

impl NavColumn {
    /// The directory this column shows.
    pub fn dir(&self) -> &Location {
        &self.dir
    }

    /// The directory's filesystem identity, if known.
    pub fn identity(&self) -> Option<&str> {
        self.identity.as_deref()
    }

    /// The selected item of this column, if any.
    pub fn selected(&self) -> Option<&Location> {
        self.selected.as_ref()
    }
}

/// A change the UI must apply. Apply in the order returned.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum NavChange {
    /// Remove every column beyond the first `keep`.
    Truncate {
        /// Number of columns that remain.
        keep: usize,
    },
    /// Append a column at `index` showing `dir`.
    Push {
        /// Index the new column gets.
        index: usize,
        /// The directory to show.
        dir: Location,
    },
    /// The folder was not opened because it is (a link to) a folder that is already open.
    CycleRefused {
        /// The folder that was refused.
        location: Location,
    },
}

/// The column stack. Always holds at least the root column.
#[derive(Debug, Clone)]
pub struct Navigation {
    columns: Vec<NavColumn>,
}

impl Navigation {
    /// A stack with only the root column. `identity` is the root directory's identity, which
    /// may be filled in later with [`set_identity`](Self::set_identity).
    pub fn new(root: Location, identity: Option<String>) -> Self {
        Self {
            columns: vec![NavColumn {
                dir: root,
                identity,
                selected: None,
                refused: false,
            }],
        }
    }

    /// Number of columns (at least one).
    pub fn column_count(&self) -> usize {
        self.columns.len()
    }

    /// The column at `index`.
    pub fn column(&self, index: usize) -> Option<&NavColumn> {
        self.columns.get(index)
    }

    /// Records the identity of the directory shown by a column.
    pub fn set_identity(&mut self, index: usize, identity: Option<String>) {
        if let Some(column) = self.columns.get_mut(index) {
            column.identity = identity;
        }
    }

    /// Records that `entry` is now selected in `column` (or that the selection was cleared) and
    /// returns what the UI must do. Selecting the folder that is already open to the right is
    /// a no-op, so repeated selection signals are harmless.
    pub fn select(&mut self, column: usize, entry: Option<&Entry>) -> Vec<NavChange> {
        if column >= self.columns.len() {
            return Vec::new();
        }
        let mut changes = Vec::new();

        let Some(entry) = entry else {
            self.columns[column].selected = None;
            self.columns[column].refused = false;
            self.truncate_after(column, &mut changes);
            return changes;
        };

        if self.columns[column].refused
            && self.columns[column].selected.as_ref() == Some(&entry.location)
        {
            return changes;
        }
        self.columns[column].refused = false;
        self.columns[column].selected = Some(entry.location.clone());
        let opens_folder = entry.is_dir_like();

        if opens_folder
            && self
                .columns
                .get(column + 1)
                .is_some_and(|next| next.dir == entry.location)
        {
            return changes;
        }

        self.truncate_after(column, &mut changes);
        if !opens_folder {
            return changes;
        }

        if let Some(id) = entry.identity.as_deref()
            && self.columns[..=column]
                .iter()
                .any(|open| open.identity.as_deref() == Some(id))
        {
            self.columns[column].refused = true;
            changes.push(NavChange::CycleRefused {
                location: entry.location.clone(),
            });
            return changes;
        }

        self.columns.push(NavColumn {
            dir: entry.location.clone(),
            identity: entry.identity.clone(),
            selected: None,
            refused: false,
        });
        changes.push(NavChange::Push {
            index: column + 1,
            dir: entry.location.clone(),
        });
        changes
    }

    fn truncate_after(&mut self, column: usize, changes: &mut Vec<NavChange>) {
        if self.columns.len() > column + 1 {
            self.columns.truncate(column + 1);
            changes.push(NavChange::Truncate { keep: column + 1 });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::{EntryKind, SymlinkInfo};

    fn folder(path: &str, identity: Option<&str>) -> Entry {
        let mut e = Entry::new(Location::local(path), EntryKind::Dir);
        e.identity = identity.map(str::to_owned);
        e
    }
    fn file(path: &str) -> Entry {
        Entry::new(Location::local(path), EntryKind::File)
    }
    fn nav() -> Navigation {
        Navigation::new(Location::local("/r"), Some("root".into()))
    }

    #[test]
    fn selecting_a_folder_opens_a_column() {
        let mut n = nav();
        let changes = n.select(0, Some(&folder("/r/a", Some("a"))));
        assert_eq!(
            changes,
            vec![NavChange::Push {
                index: 1,
                dir: Location::local("/r/a")
            }]
        );
        assert_eq!(n.column_count(), 2);
        assert_eq!(
            n.column(0).unwrap().selected(),
            Some(&Location::local("/r/a"))
        );
    }

    #[test]
    fn selecting_the_open_folder_again_changes_nothing() {
        let mut n = nav();
        n.select(0, Some(&folder("/r/a", Some("a"))));
        assert!(n.select(0, Some(&folder("/r/a", Some("a")))).is_empty());
        assert_eq!(n.column_count(), 2);
    }

    #[test]
    fn selecting_another_folder_replaces_deeper_columns() {
        let mut n = nav();
        n.select(0, Some(&folder("/r/a", Some("a"))));
        n.select(1, Some(&folder("/r/a/x", Some("x"))));
        assert_eq!(n.column_count(), 3);

        let changes = n.select(0, Some(&folder("/r/b", Some("b"))));
        assert_eq!(
            changes,
            vec![
                NavChange::Truncate { keep: 1 },
                NavChange::Push {
                    index: 1,
                    dir: Location::local("/r/b")
                }
            ]
        );
        assert_eq!(n.column_count(), 2);
    }

    #[test]
    fn selecting_a_file_only_discards() {
        let mut n = nav();
        n.select(0, Some(&folder("/r/a", Some("a"))));
        let changes = n.select(0, Some(&file("/r/f")));
        assert_eq!(changes, vec![NavChange::Truncate { keep: 1 }]);
        assert_eq!(n.select(0, Some(&file("/r/g"))), Vec::new());
    }

    #[test]
    fn clearing_the_selection_discards_deeper_columns() {
        let mut n = nav();
        n.select(0, Some(&folder("/r/a", Some("a"))));
        assert_eq!(n.select(0, None), vec![NavChange::Truncate { keep: 1 }]);
        assert_eq!(n.column(0).unwrap().selected(), None);
    }

    #[test]
    fn symlink_cycles_are_refused_by_identity() {
        let mut n = nav();
        // `/r/loop` links back to the root directory, whose identity is "root".
        let looping = folder("/r/loop", Some("root"));
        assert_eq!(
            n.select(0, Some(&looping)),
            vec![NavChange::CycleRefused {
                location: Location::local("/r/loop")
            }]
        );
        assert_eq!(n.column_count(), 1);
    }

    #[test]
    fn a_refused_selection_is_reported_only_once() {
        let mut n = nav();
        let looping = folder("/r/loop", Some("root"));
        assert_eq!(n.select(0, Some(&looping)).len(), 1);
        assert!(n.select(0, Some(&looping)).is_empty());
        // Selecting something else and coming back reports it again.
        n.select(0, Some(&file("/r/f")));
        assert_eq!(n.select(0, Some(&looping)).len(), 1);
    }

    #[test]
    fn cycles_back_to_any_ancestor_are_refused() {
        let mut n = nav();
        n.select(0, Some(&folder("/r/a", Some("a"))));
        n.select(1, Some(&folder("/r/a/b", Some("b"))));
        let back_to_a = folder("/r/a/b/up", Some("a"));
        assert!(matches!(
            n.select(2, Some(&back_to_a)).as_slice(),
            [NavChange::CycleRefused { .. }]
        ));
        assert_eq!(n.column_count(), 3);
    }

    #[test]
    fn unknown_identities_are_never_refused() {
        let mut n = Navigation::new(Location::local("/r"), None);
        assert!(!n.select(0, Some(&folder("/r/a", None))).is_empty());
        assert_eq!(n.column_count(), 2);
    }

    #[test]
    fn a_late_root_identity_still_catches_cycles() {
        let mut n = Navigation::new(Location::local("/r"), None);
        n.set_identity(0, Some("root".into()));
        assert!(matches!(
            n.select(0, Some(&folder("/r/loop", Some("root"))))
                .as_slice(),
            [NavChange::CycleRefused { .. }]
        ));
    }

    #[test]
    fn symlinks_to_folders_open_like_folders() {
        let mut n = nav();
        let mut link = Entry::new(
            Location::local("/r/link"),
            EntryKind::Symlink(SymlinkInfo {
                target: None,
                broken: false,
                points_to_dir: true,
            }),
        );
        link.identity = Some("target".into());
        assert_eq!(n.select(0, Some(&link)).len(), 1);
        assert_eq!(n.column_count(), 2);
    }

    #[test]
    fn broken_symlinks_do_not_open() {
        let mut n = nav();
        let link = Entry::new(
            Location::local("/r/broken"),
            EntryKind::Symlink(SymlinkInfo {
                target: None,
                broken: true,
                points_to_dir: false,
            }),
        );
        assert!(n.select(0, Some(&link)).is_empty());
        assert_eq!(n.column_count(), 1);
    }

    #[test]
    fn out_of_range_selections_are_ignored() {
        let mut n = nav();
        assert!(n.select(5, Some(&folder("/r/a", None))).is_empty());
        assert_eq!(n.column_count(), 1);
    }

    #[test]
    fn deep_browsing_keeps_one_column_per_level() {
        let mut n = nav();
        let mut path = String::from("/r");
        for depth in 0..8 {
            path.push_str(&format!("/d{depth}"));
            n.select(depth, Some(&folder(&path, Some(&path))));
        }
        assert_eq!(n.column_count(), 9);
    }
}
