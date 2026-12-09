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

/// How a [`Listing`] orders and filters entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListingConfig {
    /// Show entries marked hidden.
    pub show_hidden: bool,
    /// Sort directories (and symlinks to directories) before everything else.
    pub folders_first: bool,
}

impl Default for ListingConfig {
    fn default() -> Self {
        Self {
            show_hidden: false,
            folders_first: true,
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
}

#[derive(Debug)]
struct Inner {
    config: ListingConfig,
    /// Visible entries, sorted.
    visible: Vec<Entry>,
    /// Hidden entries held back while `show_hidden` is false (unsorted).
    held_back: Vec<Entry>,
}

/// A directory's sorted and filtered entries. See the module documentation.
#[derive(Debug, Clone)]
pub struct Listing(Rc<RefCell<Inner>>);

impl Listing {
    /// An empty listing.
    pub fn new(config: ListingConfig) -> Self {
        Self(Rc::new(RefCell::new(Inner {
            config,
            visible: Vec::new(),
            held_back: Vec::new(),
        })))
    }

    /// Number of visible entries.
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
        self.0.borrow().visible.get(index).cloned()
    }

    /// A copy of all visible entries in order.
    pub fn snapshot(&self) -> Vec<Entry> {
        self.0.borrow().visible.clone()
    }

    /// Whether hidden entries are shown.
    pub fn show_hidden(&self) -> bool {
        self.0.borrow().config.show_hidden
    }

    /// Shows or hides hidden entries. Returns `[Reset]` if the visible list changed.
    pub fn set_show_hidden(&self, show: bool) -> Vec<ListingChange> {
        let mut inner = self.0.borrow_mut();
        if inner.config.show_hidden == show {
            return Vec::new();
        }
        inner.config.show_hidden = show;
        let config = inner.config;
        if show {
            let held = std::mem::take(&mut inner.held_back);
            inner.visible.extend(held);
            inner.visible.sort_by(|a, b| compare(&config, a, b));
        } else {
            let all = std::mem::take(&mut inner.visible);
            let (visible, held): (Vec<_>, Vec<_>) = all.into_iter().partition(|e| !e.hidden);
            inner.visible = visible;
            inner.held_back = held;
        }
        vec![ListingChange::Reset]
    }

    /// Adds a batch of entries and returns the resulting changes, in order.
    ///
    /// Entries are merged in one pass, so loading a huge directory in batches stays fast.
    /// Entries must not be added twice; duplicate detection is the backend's job.
    pub fn insert_batch(&self, batch: Vec<Entry>) -> Vec<ListingChange> {
        let mut inner = self.0.borrow_mut();
        let config = inner.config;

        let (mut shown, held): (Vec<_>, Vec<_>) = batch
            .into_iter()
            .partition(|e| config.show_hidden || !e.hidden);
        inner.held_back.extend(held);
        if shown.is_empty() {
            return Vec::new();
        }
        shown.sort_by(|a, b| compare(&config, a, b));

        let old = std::mem::take(&mut inner.visible);
        let mut merged = Vec::with_capacity(old.len() + shown.len());
        let mut changes = Vec::with_capacity(shown.len());
        let mut old_iter = old.iter();
        let mut consumed = 0;
        for (i, entry) in shown.into_iter().enumerate() {
            let position = old.partition_point(|o| compare(&config, o, &entry) == Ordering::Less);
            while consumed < position {
                merged.extend(old_iter.next().cloned());
                consumed += 1;
            }
            // Earlier items of this sorted batch all sit before `entry`, so each one pushes
            // the insertion point down by one.
            changes.push(ListingChange::Insert {
                index: position + i,
                entry: entry.clone(),
            });
            merged.push(entry);
        }
        merged.extend(old_iter.cloned());
        inner.visible = merged;
        changes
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
    natural_cmp(&a.display_name, &b.display_name).then_with(|| a.location.cmp(&b.location))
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
    fn names(listing: &Listing) -> Vec<String> {
        listing
            .snapshot()
            .into_iter()
            .map(|e| e.display_name)
            .collect()
    }

    /// Replays changes onto a plain vector, the way a UI list model would.
    fn apply(mirror: &mut Vec<Entry>, changes: Vec<ListingChange>, listing: &Listing) {
        for change in changes {
            match change {
                ListingChange::Reset => *mirror = listing.snapshot(),
                ListingChange::Insert { index, entry } => mirror.insert(index, entry),
            }
        }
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
}
