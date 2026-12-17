// SPDX-License-Identifier: GPL-3.0-or-later
//! Backend contract tests: the executable definition of what a `Lister` must do.
//!
//! Every backend is run through the same suite against a [`World`], an abstraction over
//! "a place with files in it" (a real temp directory for GIO, an in-memory tree for the fake).
//! Adding a backend means implementing `World` for it and calling [`run_all`].

use std::collections::HashSet;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::StreamExt;

use super::fake::FakeBackend;
use super::{EntryBatchStream, Lister, Mutator, WatchEvent, WatchStream, Watcher};
use crate::entry::{Entry, EntryKind};
use crate::error::CoreError;
use crate::location::Location;
use crate::testutil::{block_on, in_context, next_with_timeout, sleep};

/// A place with files in it, plus the backend that can list it.
trait World {
    fn lister(&self) -> Box<dyn Lister>;
    fn watcher(&self) -> Box<dyn Watcher>;
    fn mutator(&self) -> Box<dyn Mutator>;
    fn root(&self) -> Location;
    fn add_dir(&mut self, rel: &Path);
    fn add_file(&mut self, rel: &Path, size: u64);
    fn add_symlink(&mut self, rel: &Path, target: &Path);
    fn remove(&mut self, rel: &Path);
    fn rename(&mut self, from: &Path, to: &Path);
    /// Returns false when the world cannot create a FIFO.
    fn add_fifo(&mut self, rel: &Path) -> bool;
    /// Makes a directory unreadable. Returns false when that cannot be simulated
    /// (for example when running as root).
    fn deny_read(&mut self, rel: &Path) -> bool;
}

// ---------------------------------------------------------------------------------------------
// Worlds
// ---------------------------------------------------------------------------------------------

struct FakeWorld {
    backend: FakeBackend,
}

impl FakeWorld {
    fn new() -> Self {
        Self {
            backend: FakeBackend::new(),
        }
    }
    fn path(&self, rel: &Path) -> PathBuf {
        Path::new("/world").join(rel)
    }
}

impl World for FakeWorld {
    fn lister(&self) -> Box<dyn Lister> {
        Box::new(self.backend.clone())
    }
    fn watcher(&self) -> Box<dyn Watcher> {
        Box::new(self.backend.clone())
    }
    fn mutator(&self) -> Box<dyn Mutator> {
        Box::new(self.backend.clone())
    }
    fn root(&self) -> Location {
        self.backend.add_dir("/world");
        Location::local("/world")
    }
    fn add_dir(&mut self, rel: &Path) {
        self.backend.add_dir(self.path(rel));
    }
    fn add_file(&mut self, rel: &Path, size: u64) {
        self.backend.add_file(self.path(rel), size);
    }
    fn add_symlink(&mut self, rel: &Path, target: &Path) {
        self.backend.add_symlink(self.path(rel), target);
    }
    fn remove(&mut self, rel: &Path) {
        self.backend.remove(self.path(rel));
    }
    fn rename(&mut self, from: &Path, to: &Path) {
        self.backend.rename(self.path(from), self.path(to));
    }
    fn add_fifo(&mut self, rel: &Path) -> bool {
        self.backend.add_special(self.path(rel));
        true
    }
    fn deny_read(&mut self, rel: &Path) -> bool {
        self.backend.deny_read(self.path(rel));
        true
    }
}

#[cfg(feature = "backend-gio")]
struct DiskWorld {
    tmp: tempfile::TempDir,
    denied: Vec<PathBuf>,
}

#[cfg(feature = "backend-gio")]
impl DiskWorld {
    fn new() -> Self {
        Self {
            tmp: tempfile::tempdir().expect("create temp dir"),
            denied: Vec::new(),
        }
    }
    fn path(&self, rel: &Path) -> PathBuf {
        self.tmp.path().join(rel)
    }
}

#[cfg(feature = "backend-gio")]
impl Drop for DiskWorld {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        for path in &self.denied {
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755));
        }
    }
}

#[cfg(feature = "backend-gio")]
impl World for DiskWorld {
    fn lister(&self) -> Box<dyn Lister> {
        Box::new(super::gio::GioBackend::new())
    }
    fn watcher(&self) -> Box<dyn Watcher> {
        Box::new(super::gio::GioBackend::new())
    }
    fn mutator(&self) -> Box<dyn Mutator> {
        Box::new(super::gio::GioBackend::new())
    }
    fn root(&self) -> Location {
        Location::local(self.tmp.path())
    }
    fn add_dir(&mut self, rel: &Path) {
        std::fs::create_dir_all(self.path(rel)).expect("create dir");
    }
    fn add_file(&mut self, rel: &Path, size: u64) {
        let path = self.path(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create parents");
        std::fs::write(path, vec![0u8; size as usize]).expect("write file");
    }
    fn add_symlink(&mut self, rel: &Path, target: &Path) {
        let path = self.path(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create parents");
        std::os::unix::fs::symlink(target, path).expect("create symlink");
    }
    fn remove(&mut self, rel: &Path) {
        let path = self.path(rel);
        if path.is_dir() {
            std::fs::remove_dir_all(path).expect("remove dir");
        } else {
            std::fs::remove_file(path).expect("remove file");
        }
    }
    fn rename(&mut self, from: &Path, to: &Path) {
        std::fs::rename(self.path(from), self.path(to)).expect("rename");
    }
    fn add_fifo(&mut self, rel: &Path) -> bool {
        std::process::Command::new("mkfifo")
            .arg(self.path(rel))
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
    fn deny_read(&mut self, rel: &Path) -> bool {
        use std::os::unix::fs::PermissionsExt;
        let path = self.path(rel);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        self.denied.push(path.clone());
        // Root (and some CI containers) can read anything, which makes the case untestable.
        std::fs::read_dir(&path).is_err()
    }
}

// ---------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------

fn collect(lister: &dyn Lister, dir: &Location) -> (Result<Vec<Entry>, CoreError>, usize) {
    block_on(async {
        let mut stream = lister.list(dir);
        let mut all = Vec::new();
        let mut batches = 0;
        while let Some(batch) = stream.next().await {
            match batch {
                Ok(entries) => {
                    batches += 1;
                    all.extend(entries);
                }
                Err(e) => return (Err(e), batches),
            }
        }
        (Ok(all), batches)
    })
}

fn list_ok(world: &dyn World, rel: &str) -> Vec<Entry> {
    let dir = world.root().child(OsStr::new(rel));
    let dir = if rel.is_empty() { world.root() } else { dir };
    collect(world.lister().as_ref(), &dir)
        .0
        .expect("listing should succeed")
}

fn find<'a>(entries: &'a [Entry], name: &str) -> &'a Entry {
    entries
        .iter()
        .find(|e| e.location.file_name() == Some(OsStr::new(name)))
        .unwrap_or_else(|| panic!("entry {name:?} not listed"))
}

// ---------------------------------------------------------------------------------------------
// The contract
// ---------------------------------------------------------------------------------------------

fn lists_files_and_directories_with_their_kinds(w: &mut dyn World) {
    w.add_dir(Path::new("sub"));
    w.add_file(Path::new("note.txt"), 5);
    w.add_file(Path::new(".dotfile"), 0);
    let entries = list_ok(w, "");
    assert_eq!(entries.len(), 3);

    let sub = find(&entries, "sub");
    assert_eq!(sub.kind, EntryKind::Dir);
    assert_eq!(sub.size, None);
    assert!(!sub.hidden);

    let note = find(&entries, "note.txt");
    assert_eq!(note.kind, EntryKind::File);
    assert_eq!(note.size, Some(5));
    assert_eq!(note.display_name, "note.txt");

    assert!(find(&entries, ".dotfile").hidden);
}

fn entries_are_children_of_the_listed_directory(w: &mut dyn World) {
    w.add_file(Path::new("a"), 1);
    w.add_file(Path::new("b"), 1);
    let root = w.root();
    for entry in list_ok(w, "") {
        assert_eq!(entry.location.parent(), Some(root.clone()));
    }
}

fn an_empty_directory_lists_nothing(w: &mut dyn World) {
    w.add_dir(Path::new("empty"));
    let (result, batches) = collect(w.lister().as_ref(), &w.root().child(OsStr::new("empty")));
    assert_eq!(result, Ok(Vec::new()));
    assert_eq!(batches, 0, "an empty directory yields no batches");
}

fn a_missing_directory_is_not_found(w: &mut dyn World) {
    let dir = w.root().child(OsStr::new("does-not-exist"));
    assert_eq!(
        collect(w.lister().as_ref(), &dir).0,
        Err(CoreError::NotFound)
    );
}

fn a_file_is_not_a_directory(w: &mut dyn World) {
    w.add_file(Path::new("plain"), 1);
    let dir = w.root().child(OsStr::new("plain"));
    assert_eq!(
        collect(w.lister().as_ref(), &dir).0,
        Err(CoreError::NotADirectory)
    );
}

fn an_unreadable_directory_is_permission_denied(w: &mut dyn World) {
    w.add_dir(Path::new("locked"));
    if !w.deny_read(Path::new("locked")) {
        eprintln!("skipped: cannot make a directory unreadable here (running as root?)");
        return;
    }
    let dir = w.root().child(OsStr::new("locked"));
    assert_eq!(
        collect(w.lister().as_ref(), &dir).0,
        Err(CoreError::PermissionDenied)
    );
}

fn odd_file_names_are_listed_intact(w: &mut dyn World) {
    let names: Vec<&[u8]> = vec![
        b"with space",
        b"new\nline",
        b"fo\xffo",
        b"-leading-dash",
        "żółć.txt".as_bytes(),
        b"tab\there",
    ];
    for name in &names {
        w.add_file(Path::new(OsStr::from_bytes(name)), 1);
    }
    let entries = list_ok(w, "");
    assert_eq!(entries.len(), names.len());
    for name in names {
        let found = entries
            .iter()
            .find(|e| e.location.file_name().map(OsStr::as_bytes) == Some(name))
            .unwrap_or_else(|| panic!("name {name:?} not listed byte-for-byte"));
        assert!(
            !found.display_name.is_empty(),
            "every entry needs a display name"
        );
    }
}

fn symlinks_report_what_they_point_at(w: &mut dyn World) {
    w.add_dir(Path::new("d"));
    w.add_file(Path::new("d/inner"), 1);
    w.add_file(Path::new("f"), 3);
    w.add_symlink(Path::new("to_dir"), Path::new("d"));
    w.add_symlink(Path::new("to_file"), Path::new("f"));
    w.add_symlink(Path::new("broken"), Path::new("missing"));

    let entries = list_ok(w, "");
    let link = |name: &str| match &find(&entries, name).kind {
        EntryKind::Symlink(info) => info.clone(),
        other => panic!("{name} should be a symlink, got {other:?}"),
    };

    let to_dir = link("to_dir");
    assert!(to_dir.points_to_dir && !to_dir.broken);
    assert_eq!(to_dir.target, Some(PathBuf::from("d")));

    let to_file = link("to_file");
    assert!(!to_file.points_to_dir && !to_file.broken);

    let broken = link("broken");
    assert!(broken.broken && !broken.points_to_dir);
    assert_eq!(broken.target, Some(PathBuf::from("missing")));

    // Listing a symlink that points at a directory lists the directory.
    let through = list_ok(w, "to_dir");
    assert_eq!(through.len(), 1);
    assert_eq!(through[0].display_name, "inner");
}

fn a_fifo_is_a_special_entry(w: &mut dyn World) {
    if !w.add_fifo(Path::new("pipe")) {
        eprintln!("skipped: cannot create a FIFO here");
        return;
    }
    let entries = list_ok(w, "");
    assert_eq!(find(&entries, "pipe").kind, EntryKind::Special);
}

fn large_directories_arrive_complete_and_in_batches(w: &mut dyn World) {
    for i in 0..1000 {
        w.add_file(Path::new(&format!("file-{i:04}")), 0);
    }
    let (result, batches) = collect(w.lister().as_ref(), &w.root());
    let entries = result.expect("listing should succeed");
    assert_eq!(entries.len(), 1000);
    let unique: HashSet<_> = entries.iter().map(|e| e.location.clone()).collect();
    assert_eq!(unique.len(), 1000, "no entry may be delivered twice");
    assert!(batches >= 2, "1000 entries should not arrive as one batch");
}

fn dropping_the_stream_early_is_harmless(w: &mut dyn World) {
    for i in 0..300 {
        w.add_file(Path::new(&format!("f{i}")), 0);
    }
    let lister = w.lister();
    let root = w.root();
    block_on(async {
        let mut stream: EntryBatchStream = lister.list(&root);
        let first = stream.next().await;
        assert!(matches!(first, Some(Ok(_))));
        drop(stream);
    });
}

fn stat_describes_single_entries(w: &mut dyn World) {
    w.add_dir(Path::new("d"));
    w.add_file(Path::new("f"), 3);
    w.add_symlink(Path::new("to_dir"), Path::new("d"));
    w.add_symlink(Path::new("broken"), Path::new("missing"));
    let lister = w.lister();
    let root = w.root();
    let stat = |rel: &str| {
        let location = if rel.is_empty() {
            root.clone()
        } else {
            root.child(OsStr::new(rel))
        };
        let result = block_on(lister.stat(&location));
        (location, result)
    };

    let (location, file) = stat("f");
    let file = file.expect("stat of a file");
    assert_eq!(file.location, location);
    assert_eq!(file.kind, EntryKind::File);
    assert_eq!(file.size, Some(3));

    let (_, dir) = stat("d");
    assert_eq!(dir.expect("stat of a directory").kind, EntryKind::Dir);

    let (_, top) = stat("");
    let top = top.expect("stat of the listed root");
    assert_eq!(top.kind, EntryKind::Dir);
    assert_eq!(top.location, root);

    let (_, link) = stat("to_dir");
    assert!(matches!(
        link.expect("stat of a link").kind,
        EntryKind::Symlink(info) if info.points_to_dir && !info.broken
    ));
    let (_, broken) = stat("broken");
    assert!(matches!(
        broken.expect("stat of a broken link").kind,
        EntryKind::Symlink(info) if info.broken
    ));

    assert_eq!(stat("missing").1, Err(CoreError::NotFound));
}

fn identities_match_across_links_and_listings(w: &mut dyn World) {
    w.add_dir(Path::new("d"));
    w.add_dir(Path::new("e"));
    w.add_symlink(Path::new("to_d"), Path::new("d"));
    let entries = list_ok(w, "");
    let id = |name: &str| {
        find(&entries, name)
            .identity
            .clone()
            .unwrap_or_else(|| panic!("{name} should have an identity"))
    };
    assert_eq!(id("d"), id("to_d"), "a link shares its target's identity");
    assert_ne!(id("d"), id("e"), "different directories differ");

    let statted = block_on(w.lister().stat(&find(&entries, "d").location)).expect("stat");
    assert_eq!(statted.identity, Some(id("d")), "stat agrees with listing");
}

fn expect_event(events: &mut WatchStream, wanted: WatchEvent) {
    block_on(async {
        loop {
            match next_with_timeout(events, Duration::from_secs(5)).await {
                Some(Ok(event)) if event == wanted => return,
                Some(Ok(_)) => continue,
                Some(Err(e)) => panic!("watch failed while waiting for {wanted:?}: {e}"),
                None => panic!("timed out waiting for {wanted:?}"),
            }
        }
    });
}

fn watching_reports_created_removed_and_renamed_items(w: &mut dyn World) {
    w.add_file(Path::new("existing"), 1);
    let root = w.root();
    let mut events = w.watcher().watch(&root);
    block_on(sleep(Duration::from_millis(300)));
    let child = |name: &str| root.child(OsStr::new(name));

    w.add_file(Path::new("new"), 1);
    expect_event(&mut events, WatchEvent::Changed(child("new")));

    w.remove(Path::new("new"));
    expect_event(&mut events, WatchEvent::Removed(child("new")));

    w.add_file(Path::new("old"), 1);
    expect_event(&mut events, WatchEvent::Changed(child("old")));
    w.rename(Path::new("old"), Path::new("renamed"));
    expect_event(&mut events, WatchEvent::Removed(child("old")));
    expect_event(&mut events, WatchEvent::Changed(child("renamed")));
}

fn dropping_a_watch_is_harmless(w: &mut dyn World) {
    let root = w.root();
    let events = w.watcher().watch(&root);
    drop(events);
    w.add_file(Path::new("after-drop"), 1);
    block_on(sleep(Duration::from_millis(100)));
}

type Case = (&'static str, fn(&mut dyn World));

const CASES: &[Case] = &[
    (
        "lists_files_and_directories_with_their_kinds",
        lists_files_and_directories_with_their_kinds,
    ),
    (
        "entries_are_children_of_the_listed_directory",
        entries_are_children_of_the_listed_directory,
    ),
    (
        "an_empty_directory_lists_nothing",
        an_empty_directory_lists_nothing,
    ),
    (
        "a_missing_directory_is_not_found",
        a_missing_directory_is_not_found,
    ),
    ("a_file_is_not_a_directory", a_file_is_not_a_directory),
    (
        "an_unreadable_directory_is_permission_denied",
        an_unreadable_directory_is_permission_denied,
    ),
    (
        "odd_file_names_are_listed_intact",
        odd_file_names_are_listed_intact,
    ),
    (
        "symlinks_report_what_they_point_at",
        symlinks_report_what_they_point_at,
    ),
    ("a_fifo_is_a_special_entry", a_fifo_is_a_special_entry),
    (
        "large_directories_arrive_complete_and_in_batches",
        large_directories_arrive_complete_and_in_batches,
    ),
    (
        "dropping_the_stream_early_is_harmless",
        dropping_the_stream_early_is_harmless,
    ),
    (
        "stat_describes_single_entries",
        stat_describes_single_entries,
    ),
    (
        "identities_match_across_links_and_listings",
        identities_match_across_links_and_listings,
    ),
    (
        "watching_reports_created_removed_and_renamed_items",
        watching_reports_created_removed_and_renamed_items,
    ),
    ("dropping_a_watch_is_harmless", dropping_a_watch_is_harmless),
];

/// Runs every case against a fresh world and reports all failures with the case name.
fn run_all(make: impl Fn() -> Box<dyn World>) {
    let mut failed = Vec::new();
    for (name, case) in CASES {
        let mut world = make();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            in_context(|| case(world.as_mut()))
        }));
        if result.is_err() {
            failed.push(*name);
        }
    }
    assert!(failed.is_empty(), "contract cases failed: {failed:?}");
}

#[test]
fn fake_backend_passes_the_lister_contract() {
    run_all(|| Box::new(FakeWorld::new()));
}

#[cfg(feature = "backend-gio")]
#[test]
fn gio_backend_passes_the_lister_contract() {
    run_all(|| Box::new(DiskWorld::new()));
}

/// New folder, rename and delete, including the cases that must refuse.
fn mutations(world: &mut dyn World) {
    let root = world.root();
    let change = world.mutator();
    let child = |name: &str| root.child(OsStr::new(name));
    let lister = world.lister();
    let exists = |location: &Location| block_on(lister.stat(location)).is_ok();

    let dir = block_on(change.make_dir(&root, OsStr::new("new"))).expect("make_dir");
    assert!(exists(&dir));
    assert_eq!(
        block_on(change.make_dir(&root, OsStr::new("new"))),
        Err(CoreError::AlreadyExists)
    );

    world.add_file(Path::new("a"), 1);
    world.add_file(Path::new("b"), 2);
    assert_eq!(
        block_on(change.rename(&child("a"), OsStr::new("b"))),
        Err(CoreError::AlreadyExists)
    );
    let renamed = block_on(change.rename(&child("a"), OsStr::new("c"))).expect("rename");
    assert!(exists(&renamed) && !exists(&child("a")));
    assert_eq!(
        block_on(change.rename(&child("a"), OsStr::new("d"))),
        Err(CoreError::NotFound)
    );

    // A link inside a deleted folder is removed; what it points at is not.
    world.add_file(Path::new("new/deeper/file"), 1);
    world.add_symlink(Path::new("new/link"), &Path::new("..").join("b"));
    block_on(change.delete(&dir, std::rc::Rc::new(|_| {}))).expect("delete");
    assert!(!exists(&dir));
    assert!(exists(&child("b")));
}

#[test]
fn the_fake_backend_changes_files() {
    mutations(&mut FakeWorld::new());
}

#[cfg(feature = "backend-gio")]
#[test]
fn the_gio_backend_changes_files() {
    in_context(|| mutations(&mut DiskWorld::new()));
}

#[test]
fn the_fake_trash_takes_and_returns_items() {
    let fake = FakeBackend::new();
    fake.add_file("/w/dir/file", 3);
    let dir = Location::local("/w/dir");
    let trashed = Location::trash().child(OsStr::new("dir"));
    block_on(fake.trash(&dir)).unwrap();
    assert_eq!(block_on(fake.stat(&dir)), Err(CoreError::NotFound));
    assert!(block_on(fake.stat(&trashed)).unwrap().is_dir_like());
    fake.add_dir("/w/dir");
    assert_eq!(
        block_on(fake.restore(&trashed)),
        Err(CoreError::AlreadyExists)
    );
    fake.remove("/w/dir");
    assert_eq!(block_on(fake.restore(&trashed)), Ok(dir));
    assert!(block_on(fake.stat(&Location::local("/w/dir/file"))).is_ok());
}
