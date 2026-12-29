// SPDX-License-Identifier: GPL-3.0-or-later
//! [`Listing`]: one directory's sorted, filtered view.
//!
//! The core owns all ordering and filtering rules (D-008). A `Listing` takes batches of entries
//! from a backend and emits ordered [`ListingChange`]s; the UI only mirrors those changes into
//! its list model. Defaults: natural, case-insensitive name order, folders first, hidden
//! entries not shown.
//!
//! A `Listing` is a cheap, clonable handle (single-threaded, like the glib main context that
//! drives it). No borrow is ever held across an `.await`.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::rc::Rc;

use futures::StreamExt;

use crate::backend::EntryBatchStream;
use crate::entry::Entry;
use crate::error::CoreError;
use crate::location::Location;

/// What a [`Listing`] is ordered by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortKey {
    /// Natural, case-insensitive name order.
    #[default]
    Name,
    /// The kind of file (its content type, else its extension), then the name.
    Kind,
    /// Last modification time, oldest first.
    Modified,
    /// Size, smallest first.
    Size,
}

/// How a [`Listing`] orders and filters entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListingConfig {
    /// Show entries marked hidden.
    pub show_hidden: bool,
    /// Sort directories (and symlinks to directories) before everything else.
    pub folders_first: bool,
    /// What to sort by.
    pub sort: SortKey,
    /// Reverse the order of `sort` (folders still come first if `folders_first`).
    pub descending: bool,
}

impl Default for ListingConfig {
    fn default() -> Self {
        Self {
            show_hidden: false,
            folders_first: true,
            sort: SortKey::Name,
            descending: false,
        }
    }
}

/// A change to the visible list. Apply changes in the order they are emitted.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ListingChange {
    /// The whole list changed (for example hidden files were toggled). Clear the mirror and
    /// reload it from [`Listing::snapshot`].
    Reset,
    /// `entry` now sits at `index`; later items shift down by one.
    Insert {
        /// Position in the visible list after earlier changes were applied.
        index: usize,
        /// The new entry.
        entry: Entry,
    },
    /// The entry at `index` was removed; later items shift up by one.
    Remove {
        /// Position of the removed entry.
        index: usize,
    },
    /// The entry at `index` changed in place (its position did not change).
    Update {
        /// Position of the entry.
        index: usize,
        /// The entry's new state.
        entry: Entry,
    },
}

/// A condition an entry must meet to be listed, besides not being hidden.
pub type EntryFilter = Rc<dyn Fn(&Entry) -> bool>;

#[derive(Clone)]
struct Filter(EntryFilter);

impl std::fmt::Debug for Filter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Filter")
    }
}

#[derive(Debug)]
struct Inner {
    filter: Option<Filter>,
    config: ListingConfig,
    /// Visible entries, sorted. Shared pointers keep merging large batches cheap: moving an
    /// entry around the vector moves 8 bytes, not the whole entry.
    visible: Vec<Rc<Entry>>,
    /// Hidden or filtered out entries (unsorted).
    held_back: Vec<Entry>,
}

impl Inner {
    fn shows(&self, entry: &Entry) -> bool {
        (self.config.show_hidden || !entry.hidden)
            && self.filter.as_ref().is_none_or(|f| (f.0)(entry))
    }

    /// Sorts everything out again after the filter or the hidden setting changed.
    fn repartition(&mut self) {
        let mut all = std::mem::take(&mut self.held_back);
        all.extend(
            std::mem::take(&mut self.visible)
                .into_iter()
                .map(Rc::unwrap_or_clone),
        );
        let (visible, held): (Vec<_>, Vec<_>) = all.into_iter().partition(|e| self.shows(e));
        self.visible = visible.into_iter().map(Rc::new).collect();
        self.held_back = held;
    }
}

/// A directory's sorted and filtered entries. See the module documentation.
#[derive(Debug, Clone)]
pub struct Listing(Rc<RefCell<Inner>>);

impl Listing {
    /// An empty listing.
    pub fn new(config: ListingConfig) -> Self {
        Self(Rc::new(RefCell::new(Inner {
            filter: None,
            config,
            visible: Vec::new(),
            held_back: Vec::new(),
        })))
    }

    /// Number of visible entries.
    /// Whether this and `other` are the same list, not merely equal ones.
    pub fn same_as(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    pub fn len(&self) -> usize {
        self.0.borrow().visible.len()
    }

    /// True when no entries are visible.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Number of hidden entries currently held back.
    pub fn hidden_count(&self) -> usize {
        self.0.borrow().held_back.len()
    }

    /// The visible entry at `index`.
    pub fn get(&self, index: usize) -> Option<Entry> {
        self.0.borrow().visible.get(index).map(|e| (**e).clone())
    }

    /// A copy of all visible entries in order.
    pub fn snapshot(&self) -> Vec<Entry> {
        self.0
            .borrow()
            .visible
            .iter()
            .map(|e| (**e).clone())
            .collect()
    }

    /// Whether an item other than `except`, hidden or not, has this name.
    pub fn contains_name(&self, name: &str, except: &Location) -> bool {
        let inner = self.0.borrow();
        inner
            .visible
            .iter()
            .map(|e| &**e)
            .chain(&inner.held_back)
            .any(|e| e.display_name == name && &e.location != except)
    }

    /// Whether hidden entries are shown.
    pub fn show_hidden(&self) -> bool {
        self.0.borrow().config.show_hidden
    }

    /// Shows or hides hidden entries. Returns `[Reset]` if the visible list changed.
    pub fn set_show_hidden(&self, show: bool) -> Vec<ListingChange> {
        let config = ListingConfig {
            show_hidden: show,
            ..self.config()
        };
        self.set_config(config)
    }

    /// How the listing is ordered and filtered right now.
    pub fn config(&self) -> ListingConfig {
        self.0.borrow().config
    }

    /// Changes the order or the filter. Returns `[Reset]` if anything changed.
    pub fn set_config(&self, new: ListingConfig) -> Vec<ListingChange> {
        let mut inner = self.0.borrow_mut();
        let old = inner.config;
        if old == new {
            return Vec::new();
        }
        inner.config = new;
        let config = new;
        if new.show_hidden != old.show_hidden {
            inner.repartition();
        }
        inner.visible.sort_by(|a, b| compare(&config, a, b));
        vec![ListingChange::Reset]
    }

    /// Lists only the entries that `filter` accepts, or all again with `None`.
    pub fn set_filter(&self, filter: Option<EntryFilter>) -> Vec<ListingChange> {
        let mut inner = self.0.borrow_mut();
        inner.filter = filter.map(Filter);
        inner.repartition();
        let config = inner.config;
        inner.visible.sort_by(|a, b| compare(&config, a, b));
        vec![ListingChange::Reset]
    }

    /// Adds a batch of entries and returns the resulting changes, in order.
    ///
    /// Entries are merged in one pass, so loading a huge directory in batches stays fast.
    /// Entries must not be added twice; duplicate detection is the backend's job.
    pub fn insert_batch(&self, batch: Vec<Entry>) -> Vec<ListingChange> {
        let mut inner = self.0.borrow_mut();
        let config = inner.config;

        let (mut shown, held): (Vec<_>, Vec<_>) = batch.into_iter().partition(|e| inner.shows(e));
        inner.held_back.extend(held);
        if shown.is_empty() {
            return Vec::new();
        }
        shown.sort_by(|a, b| compare(&config, a, b));

        let old = std::mem::take(&mut inner.visible);
        let positions: Vec<usize> = shown
            .iter()
            .map(|entry| old.partition_point(|o| compare(&config, o, entry) == Ordering::Less))
            .collect();
        let mut merged = Vec::with_capacity(old.len() + shown.len());
        let mut changes = Vec::with_capacity(shown.len());
        let mut old_iter = old.into_iter();
        let mut consumed = 0;
        for (i, (entry, position)) in shown.into_iter().zip(positions).enumerate() {
            merged.extend(old_iter.by_ref().take(position - consumed));
            consumed = position;
            // Earlier items of this sorted batch all sit before `entry`, so each one pushes
            // the insertion point down by one.
            changes.push(ListingChange::Insert {
                index: position + i,
                entry: entry.clone(),
            });
            merged.push(Rc::new(entry));
        }
        merged.extend(old_iter);
        inner.visible = merged;
        changes
    }

    /// Removes everything. Returns `[Reset]` if anything was visible.
    pub fn clear(&self) -> Vec<ListingChange> {
        let mut inner = self.0.borrow_mut();
        let had_visible = !inner.visible.is_empty();
        inner.visible.clear();
        inner.held_back.clear();
        if had_visible {
            vec![ListingChange::Reset]
        } else {
            Vec::new()
        }
    }

    /// Removes the entry with this location, if present.
    pub fn remove(&self, location: &Location) -> Vec<ListingChange> {
        let mut inner = self.0.borrow_mut();
        if let Some(index) = inner.visible.iter().position(|e| &e.location == location) {
            inner.visible.remove(index);
            return vec![ListingChange::Remove { index }];
        }
        inner.held_back.retain(|e| &e.location != location);
        Vec::new()
    }

    /// Inserts `entry`, or replaces the existing entry with the same location, moving it if
    /// its sort position changed. Unchanged entries produce no changes.
    pub fn upsert(&self, entry: Entry) -> Vec<ListingChange> {
        let mut inner = self.0.borrow_mut();
        let config = inner.config;
        let shown = inner.shows(&entry);
        let visible_at = inner
            .visible
            .iter()
            .position(|e| e.location == entry.location);
        let held_at = match visible_at {
            Some(_) => None,
            None => inner
                .held_back
                .iter()
                .position(|e| e.location == entry.location),
        };

        if let Some(index) = held_at {
            inner.held_back.swap_remove(index);
        }
        match (visible_at, shown) {
            (Some(index), true) => {
                if *inner.visible[index] == entry {
                    return Vec::new();
                }
                inner.visible.remove(index);
                let position = inner
                    .visible
                    .partition_point(|o| compare(&config, o, &entry) == Ordering::Less);
                inner.visible.insert(position, Rc::new(entry.clone()));
                if position == index {
                    vec![ListingChange::Update { index, entry }]
                } else {
                    vec![
                        ListingChange::Remove { index },
                        ListingChange::Insert {
                            index: position,
                            entry,
                        },
                    ]
                }
            }
            (Some(index), false) => {
                inner.visible.remove(index);
                inner.held_back.push(entry);
                vec![ListingChange::Remove { index }]
            }
            (None, true) => {
                let index = inner
                    .visible
                    .partition_point(|o| compare(&config, o, &entry) == Ordering::Less);
                inner.visible.insert(index, Rc::new(entry.clone()));
                vec![ListingChange::Insert { index, entry }]
            }
            (None, false) => {
                inner.held_back.push(entry);
                Vec::new()
            }
        }
    }

    /// The index of the first visible entry whose name starts with `prefix` (ignoring case),
    /// searching from `from` to the end and then wrapping around to the start.
    pub fn find_prefix(&self, prefix: &str, from: usize) -> Option<usize> {
        let inner = self.0.borrow();
        let prefix = prefix.to_lowercase();
        let len = inner.visible.len();
        (0..len)
            .map(|offset| (from.min(len) + offset) % len.max(1))
            .find(|&i| {
                inner.visible[i]
                    .display_name
                    .to_lowercase()
                    .starts_with(&prefix)
            })
    }

    /// Feeds a backend stream into the listing, calling `on_changes` after each batch.
    ///
    /// Returns when the stream ends, or with the error that ended it. Dropping the returned
    /// future cancels the listing.
    pub async fn populate(
        &self,
        mut stream: EntryBatchStream,
        mut on_changes: impl FnMut(Vec<ListingChange>),
    ) -> Result<(), CoreError> {
        while let Some(batch) = stream.next().await {
            let changes = self.insert_batch(batch?);
            if !changes.is_empty() {
                on_changes(changes);
            }
        }
        Ok(())
    }
}

/// The total order used by every listing.
fn compare(config: &ListingConfig, a: &Entry, b: &Entry) -> Ordering {
    if config.folders_first {
        match (a.is_dir_like(), b.is_dir_like()) {
            (true, false) => return Ordering::Less,
            (false, true) => return Ordering::Greater,
            _ => {}
        }
    }
    let by_name = || natural_cmp(&a.display_name, &b.display_name);
    let primary = match config.sort {
        SortKey::Name => by_name(),
        SortKey::Kind => kind_key(a).cmp(&kind_key(b)),
        SortKey::Modified => a.modified.cmp(&b.modified),
        SortKey::Size => a.size.unwrap_or(0).cmp(&b.size.unwrap_or(0)),
    };
    let primary = if config.descending {
        primary.reverse()
    } else {
        primary
    };
    primary
        .then_with(by_name)
        .then_with(|| a.location.cmp(&b.location))
}

/// What "kind" sorts by: the content type, or the lowercase extension if there is none.
fn kind_key(entry: &Entry) -> String {
    if let Some(kind) = &entry.content_type {
        return kind.clone();
    }
    entry
        .display_name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_lowercase())
        .unwrap_or_default()
}

/// Case-insensitive "natural" comparison: digit runs compare by numeric value, so `file2`
/// sorts before `file10`.
///
/// This is not locale-aware collation (accents and non-Latin scripts sort by code point after
/// lowercasing); a locale-aware order is a later improvement.
pub(crate) fn natural_cmp(a: &str, b: &str) -> Ordering {
    let mut a = a.chars().peekable();
    let mut b = b.chars().peekable();
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let run_a = take_digits(&mut a);
                let run_b = take_digits(&mut b);
                let (ta, tb) = (run_a.trim_start_matches('0'), run_b.trim_start_matches('0'));
                let ord = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(x), Some(y)) => {
                let ord = x.to_lowercase().cmp(y.to_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
                a.next();
                b.next();
            }
        }
    }
}

fn take_digits(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut run = String::new();
    while let Some(&c) = chars.peek() {
        if !c.is_ascii_digit() {
            break;
        }
        run.push(c);
        chars.next();
    }
    run
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::EntryKind;
    use crate::location::Location;

    fn entry(name: &str, kind: EntryKind, hidden: bool) -> Entry {
        let mut e = Entry::new(Location::local("/d").child(name.as_ref()), kind);
        e.hidden = hidden;
        e
    }
    fn file(name: &str) -> Entry {
        entry(name, EntryKind::File, name.starts_with('.'))
    }
    fn dir(name: &str) -> Entry {
        entry(name, EntryKind::Dir, name.starts_with('.'))
    }
    /// Replays changes onto a plain vector, the way a UI list model would.
    fn apply(mirror: &mut Vec<Entry>, changes: Vec<ListingChange>, listing: &Listing) {
        for change in changes {
            match change {
                ListingChange::Reset => *mirror = listing.snapshot(),
                ListingChange::Insert { index, entry } => mirror.insert(index, entry),
                ListingChange::Remove { index } => {
                    mirror.remove(index);
                }
                ListingChange::Update { index, entry } => mirror[index] = entry,
            }
        }
    }

    fn sized(name: &str, size: u64, secs: u64, kind: &str) -> Entry {
        let mut entry = Entry::new(Location::local(format!("/d/{name}")), EntryKind::File);
        entry.size = Some(size);
        entry.modified = Some(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs));
        entry.content_type = Some(kind.to_owned());
        entry
    }

    fn names(listing: &Listing) -> Vec<String> {
        listing
            .snapshot()
            .into_iter()
            .map(|e| e.display_name)
            .collect()
    }

    #[test]
    fn every_sort_key_orders_in_both_directions_and_folders_stay_first() {
        let listing = Listing::new(ListingConfig::default());
        listing.insert_batch(vec![
            sized("b.txt", 30, 300, "text/plain"),
            sized("a.png", 10, 100, "image/png"),
            sized("c.pdf", 20, 200, "application/pdf"),
            Entry::new(Location::local("/d/dir"), EntryKind::Dir),
        ]);
        let config = |sort, descending| ListingConfig {
            sort,
            descending,
            ..ListingConfig::default()
        };
        let cases = [
            (SortKey::Name, false, ["dir", "a.png", "b.txt", "c.pdf"]),
            (SortKey::Name, true, ["dir", "c.pdf", "b.txt", "a.png"]),
            (SortKey::Size, false, ["dir", "a.png", "c.pdf", "b.txt"]),
            (SortKey::Size, true, ["dir", "b.txt", "c.pdf", "a.png"]),
            (SortKey::Modified, false, ["dir", "a.png", "c.pdf", "b.txt"]),
            (SortKey::Modified, true, ["dir", "b.txt", "c.pdf", "a.png"]),
            (SortKey::Kind, false, ["dir", "c.pdf", "a.png", "b.txt"]),
            (SortKey::Kind, true, ["dir", "b.txt", "a.png", "c.pdf"]),
        ];
        for (sort, descending, expected) in cases {
            let new = config(sort, descending);
            let changed = new != listing.config();
            assert_eq!(listing.set_config(new).is_empty(), !changed);
            assert_eq!(
                names(&listing),
                expected,
                "{sort:?} descending={descending}"
            );
        }
        // Unchanged settings change nothing; new files land in the right place.
        assert!(listing.set_config(config(SortKey::Kind, true)).is_empty());
        listing.insert_batch(vec![sized("d.zzz", 5, 50, "text/zzz")]);
        assert_eq!(names(&listing), ["dir", "d.zzz", "b.txt", "a.png", "c.pdf"]);
    }

    #[test]
    fn natural_order_compares_numbers_by_value_and_ignores_case() {
        assert_eq!(natural_cmp("file2", "file10"), Ordering::Less);
        assert_eq!(natural_cmp("File", "file"), Ordering::Equal);
        assert_eq!(natural_cmp("a", "B"), Ordering::Less);
        assert_eq!(natural_cmp("img007", "img7"), Ordering::Equal);
        assert_eq!(natural_cmp("a", "a1"), Ordering::Less);
    }

    #[test]
    fn folders_come_first_then_natural_name_order() {
        let listing = Listing::new(ListingConfig::default());
        listing.insert_batch(vec![
            file("b10"),
            file("b2"),
            dir("Zeta"),
            dir("alpha"),
            file("A"),
        ]);
        assert_eq!(names(&listing), ["alpha", "Zeta", "A", "b2", "b10"]);
    }

    #[test]
    fn folders_first_can_be_turned_off() {
        let listing = Listing::new(ListingConfig {
            folders_first: false,
            ..ListingConfig::default()
        });
        listing.insert_batch(vec![dir("b"), file("a")]);
        assert_eq!(names(&listing), ["a", "b"]);
    }

    #[test]
    fn symlink_to_a_directory_counts_as_a_folder() {
        use crate::entry::SymlinkInfo;
        let link = entry(
            "link",
            EntryKind::Symlink(SymlinkInfo {
                target: None,
                broken: false,
                points_to_dir: true,
            }),
            false,
        );
        let listing = Listing::new(ListingConfig::default());
        listing.insert_batch(vec![file("a"), link]);
        assert_eq!(names(&listing), ["link", "a"]);
    }

    #[test]
    fn hidden_entries_are_held_back_until_shown() {
        let listing = Listing::new(ListingConfig::default());
        listing.insert_batch(vec![file(".rc"), file("a"), dir(".git"), dir("src")]);
        assert_eq!(names(&listing), ["src", "a"]);
        assert_eq!(listing.hidden_count(), 2);

        assert_eq!(listing.set_show_hidden(true), vec![ListingChange::Reset]);
        assert_eq!(names(&listing), [".git", "src", ".rc", "a"]);
        assert_eq!(listing.hidden_count(), 0);

        assert_eq!(listing.set_show_hidden(true), Vec::new());
        listing.set_show_hidden(false);
        assert_eq!(names(&listing), ["src", "a"]);
        assert_eq!(listing.hidden_count(), 2);
    }

    #[test]
    fn replaying_changes_reproduces_the_listing_for_any_batching() {
        let all: Vec<Entry> = (0..40)
            .map(|i| {
                if i % 7 == 0 {
                    dir(&format!("dir{}", (i * 13) % 40))
                } else {
                    file(&format!("file{}", (i * 29) % 40))
                }
            })
            .collect();
        for batch_size in [1, 3, 8, 40] {
            let listing = Listing::new(ListingConfig::default());
            let mut mirror = Vec::new();
            for chunk in all.chunks(batch_size) {
                let changes = listing.insert_batch(chunk.to_vec());
                apply(&mut mirror, changes, &listing);
                assert_eq!(mirror, listing.snapshot(), "batch size {batch_size}");
            }
            assert_eq!(mirror.len(), all.len());
        }
    }

    #[test]
    fn empty_batch_and_all_hidden_batch_emit_nothing() {
        let listing = Listing::new(ListingConfig::default());
        assert!(listing.insert_batch(Vec::new()).is_empty());
        assert!(
            listing
                .insert_batch(vec![file(".a"), file(".b")])
                .is_empty()
        );
        assert!(listing.is_empty());
    }

    #[test]
    fn populate_reports_errors_but_keeps_earlier_entries() {
        use futures::stream;
        let listing = Listing::new(ListingConfig::default());
        let s: EntryBatchStream = Box::pin(stream::iter(vec![
            Ok(vec![file("a")]),
            Err(CoreError::PermissionDenied),
        ]));
        let mut seen = 0;
        let result = futures::executor::block_on(listing.populate(s, |c| seen += c.len()));
        assert_eq!(result, Err(CoreError::PermissionDenied));
        assert_eq!(seen, 1);
        assert_eq!(listing.len(), 1);
    }

    #[test]
    fn remove_drops_visible_and_held_back_entries() {
        let listing = Listing::new(ListingConfig::default());
        listing.insert_batch(vec![file("a"), file("b"), file(".h")]);
        assert_eq!(
            listing.remove(&file("a").location),
            vec![ListingChange::Remove { index: 0 }]
        );
        assert_eq!(names(&listing), ["b"]);
        assert!(listing.remove(&file(".h").location).is_empty());
        assert_eq!(listing.hidden_count(), 0);
        assert!(listing.remove(&file("nope").location).is_empty());
    }

    #[test]
    fn upsert_inserts_updates_moves_and_ignores_unchanged() {
        let listing = Listing::new(ListingConfig::default());
        listing.insert_batch(vec![file("a"), file("c")]);

        // New entry lands in sorted position.
        let changes = listing.upsert(file("b"));
        assert!(matches!(
            changes.as_slice(),
            [ListingChange::Insert { index: 1, .. }]
        ));

        // Same entry again: nothing to do.
        assert!(listing.upsert(file("b")).is_empty());

        // Same position, different content: an in-place update.
        let mut bigger = file("b");
        bigger.size = Some(9);
        let changes = listing.upsert(bigger);
        assert!(matches!(
            changes.as_slice(),
            [ListingChange::Update { index: 1, .. }]
        ));

        // A file turning into a folder moves it to the front.
        let changes = listing.upsert(dir("b"));
        assert!(matches!(
            changes.as_slice(),
            [
                ListingChange::Remove { index: 1 },
                ListingChange::Insert { index: 0, .. }
            ]
        ));
        assert_eq!(names(&listing), ["b", "a", "c"]);
    }

    #[test]
    fn upsert_respects_the_hidden_filter() {
        let listing = Listing::new(ListingConfig::default());
        assert!(listing.upsert(file(".h")).is_empty());
        assert_eq!(listing.hidden_count(), 1);
        listing.upsert(file("a"));

        // A visible entry that becomes hidden disappears from the list.
        let mut hidden_a = file("a");
        hidden_a.hidden = true;
        assert_eq!(
            listing.upsert(hidden_a),
            vec![ListingChange::Remove { index: 0 }]
        );
        assert_eq!(listing.hidden_count(), 2);

        // A hidden entry that stops being hidden appears.
        let mut shown = file(".h");
        shown.hidden = false;
        assert_eq!(listing.upsert(shown).len(), 1);
        assert_eq!(names(&listing), [".h"]);
    }

    #[test]
    fn clear_resets_once() {
        let listing = Listing::new(ListingConfig::default());
        assert!(listing.clear().is_empty());
        listing.insert_batch(vec![file("a"), file(".h")]);
        assert_eq!(listing.clear(), vec![ListingChange::Reset]);
        assert!(listing.is_empty());
        assert_eq!(listing.hidden_count(), 0);
    }

    #[test]
    fn find_prefix_ignores_case_and_wraps() {
        let listing = Listing::new(ListingConfig::default());
        listing.insert_batch(vec![
            file("Alpha"),
            file("beta"),
            file("Bravo"),
            file("delta"),
        ]);
        assert_eq!(listing.find_prefix("b", 0), Some(1));
        assert_eq!(listing.find_prefix("BR", 0), Some(2));
        assert_eq!(
            listing.find_prefix("b", 2),
            Some(2),
            "search starts at `from`"
        );
        assert_eq!(listing.find_prefix("a", 3), Some(0), "wraps around");
        assert_eq!(listing.find_prefix("zzz", 0), None);
        assert_eq!(
            Listing::new(ListingConfig::default()).find_prefix("a", 0),
            None
        );
    }

    #[test]
    fn any_mix_of_operations_replays_correctly() {
        // Deterministic pseudo-random operations; after every step the mirror (built only from
        // the emitted changes) must equal the listing.
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut next = move |bound: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % bound
        };
        let listing = Listing::new(ListingConfig::default());
        let mut mirror: Vec<Entry> = Vec::new();
        for step in 0..800 {
            let name = format!("n{}", next(40));
            let changes = match next(6) {
                0 => listing.remove(&file(&name).location),
                1 => {
                    let show = !listing.show_hidden();
                    listing.set_show_hidden(show)
                }
                _ => {
                    let entry = match next(3) {
                        0 => dir(&name),
                        1 => file(&format!(".{name}")),
                        _ => file(&name),
                    };
                    listing.upsert(entry)
                }
            };
            apply(&mut mirror, changes, &listing);
            assert_eq!(mirror, listing.snapshot(), "diverged at step {step}");
        }
    }
}

#[cfg(test)]
mod timing {
    use super::*;
    use crate::entry::EntryKind;
    use crate::location::Location;

    #[test]
    #[ignore = "timing probe, run with --ignored --nocapture"]
    fn insert_50k_in_batches() {
        let dir = Location::local("/d");
        let entries: Vec<Entry> = (0..50_000)
            .map(|i| {
                let name = format!("file-{}", (i * 7919) % 50_000);
                Entry::new(dir.child(name.as_ref()), EntryKind::File)
            })
            .collect();
        let listing = Listing::new(ListingConfig::default());
        let start = std::time::Instant::now();
        for chunk in entries.chunks(128) {
            listing.insert_batch(chunk.to_vec());
        }
        eprintln!("50k entries in batches of 128: {:?}", start.elapsed());
        assert_eq!(listing.len(), 50_000);
    }

    #[test]
    fn a_filter_hides_entries_and_gives_them_back() {
        use crate::entry::EntryKind;
        let file = |p: &str| Entry::new(Location::local(p), EntryKind::File);
        let listing = Listing::new(ListingConfig::default());
        listing.set_filter(Some(Rc::new(|e: &Entry| e.display_name != "b")));
        listing.insert_batch(vec![file("/a"), file("/b")]);
        listing.upsert(file("/c"));
        assert_eq!(listing.len(), 2);
        listing.set_filter(None);
        assert_eq!(listing.len(), 3);
    }
}
