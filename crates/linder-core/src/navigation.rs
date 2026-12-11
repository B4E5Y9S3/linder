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

/// Where the user is: the first column's folder and the chain of folders opened after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// The folder shown by the first column.
    pub root: Location,
    /// The folders shown by the following columns, each inside the previous one.
    pub path: Vec<Location>,
}

impl Place {
    /// A place with only a first column.
    pub fn new(root: Location) -> Self {
        Self {
            root,
            path: Vec::new(),
        }
    }

    /// The deepest folder, which is what the window title and path bar show.
    pub fn current_dir(&self) -> &Location {
        self.path.last().unwrap_or(&self.root)
    }

    /// Every column's folder, first column first.
    pub fn dirs(&self) -> impl Iterator<Item = &Location> {
        std::iter::once(&self.root).chain(self.path.iter())
    }

    /// The same place seen from a folder above the first column: `ancestor` becomes the first
    /// column and the folders between it and the old first column become columns of their
    /// own. `None` if `ancestor` is not a proper ancestor of the first column.
    pub fn reroot(&self, ancestor: &Location) -> Option<Place> {
        let mut between = Vec::new();
        let mut current = self.root.clone();
        loop {
            let parent = current.parent()?;
            between.push(current);
            if &parent == ancestor {
                break;
            }
            current = parent;
        }
        between.reverse();
        between.extend(self.path.iter().cloned());
        Some(Place {
            root: ancestor.clone(),
            path: between,
        })
    }
}

/// Back/forward history of [`Place`]s.
#[derive(Debug, Default)]
pub struct History {
    entries: Vec<Place>,
    cursor: usize,
}

/// Most places remembered.
const HISTORY_LIMIT: usize = 100;

impl History {
    /// An empty history.
    pub fn new() -> Self {
        Self::default()
    }

    /// The place the history is currently at.
    pub fn current(&self) -> Option<&Place> {
        self.entries.get(self.cursor)
    }

    /// Records a newly visited place. Repeating the current place does nothing; visiting
    /// something new drops everything that was "forward".
    pub fn record(&mut self, place: Place) {
        if self.current() == Some(&place) {
            return;
        }
        if !self.entries.is_empty() {
            self.entries.truncate(self.cursor + 1);
        }
        self.entries.push(place);
        if self.entries.len() > HISTORY_LIMIT {
            self.entries.remove(0);
        }
        self.cursor = self.entries.len() - 1;
    }

    /// Whether there is an earlier place.
    pub fn can_go_back(&self) -> bool {
        self.cursor > 0
    }

    /// Whether there is a later place.
    pub fn can_go_forward(&self) -> bool {
        self.cursor + 1 < self.entries.len()
    }

    /// Steps back and returns the place to show.
    pub fn back(&mut self) -> Option<&Place> {
        if !self.can_go_back() {
            return None;
        }
        self.cursor -= 1;
        self.current()
    }

    /// Steps forward and returns the place to show.
    pub fn forward(&mut self) -> Option<&Place> {
        if !self.can_go_forward() {
            return None;
        }
        self.cursor += 1;
        self.current()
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

    /// A stack showing `place`: one column per folder, each with the next folder selected.
    /// Identities are unknown until [`set_identity`](Self::set_identity) fills them in.
    pub fn from_place(place: &Place) -> Self {
        let dirs: Vec<&Location> = place.dirs().collect();
        let columns = dirs
            .iter()
            .enumerate()
            .map(|(i, dir)| NavColumn {
                dir: (*dir).clone(),
                identity: None,
                selected: dirs.get(i + 1).map(|next| (*next).clone()),
                refused: false,
            })
            .collect();
        Self { columns }
    }

    /// Where the stack currently is.
    pub fn place(&self) -> Place {
        Place {
            root: self.columns[0].dir.clone(),
            path: self.columns[1..].iter().map(|c| c.dir.clone()).collect(),
        }
    }

    /// The index of the column showing `dir`.
    pub fn column_of(&self, dir: &Location) -> Option<usize> {
        self.columns.iter().position(|c| &c.dir == dir)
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

    fn dir(path: &str) -> Location {
        Location::local(path)
    }

    #[test]
    fn a_place_describes_the_column_stack_and_can_rebuild_it() {
        let mut n = nav();
        n.select(0, Some(&folder("/r/a", Some("a"))));
        n.select(1, Some(&folder("/r/a/b", Some("b"))));
        let place = n.place();
        assert_eq!(place.root, dir("/r"));
        assert_eq!(place.path, vec![dir("/r/a"), dir("/r/a/b")]);
        assert_eq!(place.current_dir(), &dir("/r/a/b"));

        let rebuilt = Navigation::from_place(&place);
        assert_eq!(rebuilt.column_count(), 3);
        assert_eq!(rebuilt.column(0).unwrap().selected(), Some(&dir("/r/a")));
        assert_eq!(rebuilt.column(1).unwrap().selected(), Some(&dir("/r/a/b")));
        assert_eq!(rebuilt.column(2).unwrap().selected(), None);
        assert_eq!(rebuilt.place(), place);
        assert_eq!(rebuilt.column_of(&dir("/r/a/b")), Some(2));
        assert_eq!(rebuilt.column_of(&dir("/elsewhere")), None);
    }

    #[test]
    fn reroot_adds_the_folders_between_the_ancestor_and_the_old_root() {
        let place = Place {
            root: dir("/a/b/c"),
            path: vec![dir("/a/b/c/d")],
        };
        let up = place.reroot(&dir("/a")).unwrap();
        assert_eq!(up.root, dir("/a"));
        assert_eq!(up.path, vec![dir("/a/b"), dir("/a/b/c"), dir("/a/b/c/d")]);
        assert_eq!(up.current_dir(), place.current_dir());
        assert_eq!(place.reroot(&dir("/a/b")).unwrap().path.len(), 2);
    }

    #[test]
    fn reroot_refuses_folders_that_are_not_ancestors() {
        let place = Place::new(dir("/a/b"));
        assert_eq!(place.reroot(&dir("/a/b")), None, "not a *proper* ancestor");
        assert_eq!(place.reroot(&dir("/x")), None);
        assert_eq!(place.reroot(&dir("/a/b/c")), None);
    }

    #[test]
    fn history_goes_back_and_forward_and_forgets_the_future() {
        let mut h = History::new();
        assert!(!h.can_go_back() && !h.can_go_forward());
        h.record(Place::new(dir("/a")));
        h.record(Place::new(dir("/b")));
        h.record(Place::new(dir("/c")));
        assert!(h.can_go_back() && !h.can_go_forward());

        assert_eq!(h.back().unwrap().root, dir("/b"));
        assert_eq!(h.back().unwrap().root, dir("/a"));
        assert!(h.back().is_none());
        assert_eq!(h.forward().unwrap().root, dir("/b"));

        h.record(Place::new(dir("/x")));
        assert!(
            !h.can_go_forward(),
            "recording a new place drops the forward entries"
        );
        assert_eq!(h.back().unwrap().root, dir("/b"));
    }

    #[test]
    fn recording_the_current_place_again_changes_nothing() {
        let mut h = History::new();
        h.record(Place::new(dir("/a")));
        h.record(Place::new(dir("/a")));
        assert!(!h.can_go_back());
    }

    #[test]
    fn history_keeps_only_the_most_recent_places() {
        let mut h = History::new();
        for i in 0..250 {
            h.record(Place::new(dir(&format!("/d{i}"))));
        }
        let mut steps = 0;
        while h.back().is_some() {
            steps += 1;
        }
        assert_eq!(steps, HISTORY_LIMIT - 1);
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
