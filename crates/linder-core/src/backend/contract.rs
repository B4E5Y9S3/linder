// SPDX-License-Identifier: GPL-3.0-or-later
//! Backend contract tests: the executable definition of what a `Lister` must do.
//!
//! Every backend is run through the same suite against a [`World`], an abstraction over
//! "a place with files in it" (a real temp directory for GIO, an in-memory tree for the fake).
//! Adding a backend means implementing `World` for it and calling [`run_all`].

use std::collections::BTreeMap;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use futures::{FutureExt, StreamExt};

use super::fake::FakeBackend;
use super::{Backend, EntryBatchStream, Lister, Mutator, WatchEvent, WatchStream, Watcher};
use crate::entry::{Entry, EntryKind};
use crate::error::CoreError;
use crate::location::Location;
use crate::ops::{Hooks, Jobs, Operation, Outcome};
use crate::testutil::{block_on, in_context, next_with_timeout, sleep};
use crate::transfer::{Choice, Decision, Failure, Item, Mode, Resolver};

/// A place with files in it, plus the backend that can list it.
trait World {
    fn lister(&self) -> Box<dyn Lister>;
    fn watcher(&self) -> Box<dyn Watcher>;
    fn mutator(&self) -> Box<dyn Mutator>;
    fn backend(&self) -> Rc<dyn Backend>;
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
    fn backend(&self) -> Rc<dyn Backend> {
        Rc::new(self.backend.clone())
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
    fn backend(&self) -> Rc<dyn Backend> {
        Rc::new(super::gio::GioBackend::new())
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

// ---------------------------------------------------------------------------------------------
// Copy and move
// ---------------------------------------------------------------------------------------------

/// Everything below `dir`, by relative path: `dir`, `file:SIZE` or `link:TARGET`.
fn snapshot(lister: &dyn Lister, dir: &Location) -> BTreeMap<String, String> {
    fn walk(lister: &dyn Lister, dir: &Location, prefix: &str, out: &mut BTreeMap<String, String>) {
        let mut batches = lister.list(dir);
        while let Some(batch) = block_on(batches.next()) {
            for entry in batch.expect("list") {
                let path = format!("{prefix}{}", entry.display_name);
                match &entry.kind {
                    EntryKind::Dir => {
                        out.insert(path.clone(), "dir".into());
                        walk(lister, &entry.location, &format!("{path}/"), out);
                    }
                    EntryKind::Symlink(info) => {
                        let target = info.target.as_ref().expect("target").display();
                        out.insert(path, format!("link:{target}"));
                    }
                    _ => {
                        out.insert(path, format!("file:{}", entry.size.unwrap_or(0)));
                    }
                }
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(lister, dir, "", &mut out);
    out
}

fn run_transfer(
    world: &dyn World,
    mode: Mode,
    items: Vec<Item>,
    resolver: Option<Resolver>,
) -> Result<Outcome, CoreError> {
    let hooks = Hooks {
        resolver,
        ..Hooks::default()
    };
    let (_, job) =
        Jobs::default().start_with(world.backend(), Operation::Transfer { mode, items }, hooks);
    block_on(job)
}

fn always(choice: Choice) -> Resolver {
    Rc::new(move |_| {
        std::future::ready(Decision {
            choice,
            apply_to_all: false,
        })
        .boxed_local()
    })
}

fn into(world: &dyn World, names: &[&str], dest: &str) -> Vec<Item> {
    let root = world.root();
    names
        .iter()
        .map(|n| Item {
            src: root.child(OsStr::new(n)),
            dest_dir: root.child(OsStr::new(dest)),
        })
        .collect()
}

fn transfers(world: &mut dyn World) {
    world.add_file(Path::new("src/a/x"), 10);
    world.add_file(Path::new("src/a/y"), 20);
    world.add_file(Path::new("src/a/sub/z"), 5);
    world.add_symlink(Path::new("src/a/sub/link"), Path::new("../x"));
    world.add_file(Path::new("src/odd name é 'q'"), 7);
    world.add_dir(Path::new("dst"));
    let lister = world.lister();
    let root = world.root();
    let at = |rel: &str| root.child(OsStr::new(rel));

    // Copy a tree: links stay links, nothing is lost, the source stays.
    let before = snapshot(&*lister, &at("src"));
    let items = [("src/a", "dst"), ("src/odd name é 'q'", "dst")]
        .map(|(src, dest)| Item {
            src: at(src),
            dest_dir: at(dest),
        })
        .to_vec();
    assert_eq!(
        run_transfer(world, Mode::Copy, items.clone(), None),
        Ok(Outcome::Done)
    );
    let copied = snapshot(&*lister, &at("dst"));
    assert_eq!(copied["a/sub/link"], "link:../x");
    assert_eq!(copied["a/y"], "file:20");
    assert_eq!(copied["odd name é 'q'"], "file:7");
    assert_eq!(snapshot(&*lister, &at("src")), before);

    // The same again: skipping changes nothing, keeping both adds copies, folders merge.
    assert_eq!(
        run_transfer(world, Mode::Copy, items.clone(), None),
        Ok(Outcome::Done)
    );
    assert_eq!(snapshot(&*lister, &at("dst")), copied);
    run_transfer(
        world,
        Mode::Copy,
        items.clone(),
        Some(always(Choice::KeepBoth)),
    )
    .unwrap();
    let both = snapshot(&*lister, &at("dst"));
    assert_eq!(both["a/x copy"], "file:10");
    assert_eq!(both["odd name é 'q' copy"], "file:7");
    assert!(!both.contains_key("a copy"));

    // Replace takes the new contents; a folder is not replaced by a file.
    world.add_file(Path::new("src/a/x"), 99);
    run_transfer(
        world,
        Mode::Copy,
        items.clone(),
        Some(always(Choice::Replace)),
    )
    .unwrap();
    assert_eq!(snapshot(&*lister, &at("dst"))["a/x"], "file:99");

    // Cancelling in the dialog stops the job.
    assert_eq!(
        run_transfer(world, Mode::Copy, items, Some(always(Choice::Cancel))),
        Err(CoreError::Cancelled)
    );

    // Copying into the folder it is in makes `copy`, `copy 2`.
    let same = |name: &str| Item {
        src: at(name),
        dest_dir: at("dst"),
    };
    run_transfer(world, Mode::Copy, vec![same("dst/a")], None).unwrap();
    run_transfer(world, Mode::Copy, vec![same("dst/a")], None).unwrap();
    let names = snapshot(&*lister, &at("dst"));
    assert!(names.contains_key("a copy") && names.contains_key("a copy 2"));

    // A folder cannot go into itself.
    let bad = Item {
        src: at("src/a"),
        dest_dir: at("src/a/sub"),
    };
    assert_eq!(
        run_transfer(world, Mode::Copy, vec![bad], None),
        Err(CoreError::IntoItself)
    );

    // Move: gone from the source, there at the destination. Skipped items stay behind.
    world.add_dir(Path::new("moved"));
    let source = snapshot(&*lister, &at("src/a"));
    run_transfer(world, Mode::Move, into(world, &["src/a"], "moved"), None).unwrap();
    assert!(!snapshot(&*lister, &at("src")).contains_key("a"));
    assert_eq!(snapshot(&*lister, &at("moved/a")).len(), source.len());
    world.add_file(Path::new("src/keep/f"), 1);
    world.add_file(Path::new("moved/keep/f"), 2);
    world.add_file(Path::new("src/keep/g"), 1);
    run_transfer(
        world,
        Mode::Move,
        into(world, &["src/keep"], "moved"),
        Some(always(Choice::Skip)),
    )
    .unwrap();
    assert_eq!(
        snapshot(&*lister, &at("src/keep"))
            .keys()
            .collect::<Vec<_>>(),
        ["f"]
    );
    assert_eq!(snapshot(&*lister, &at("moved/keep"))["g"], "file:1");
    assert_eq!(snapshot(&*lister, &at("moved/keep"))["f"], "file:2");

    // Moving where the item already is does nothing.
    let before = snapshot(&*lister, &root);
    run_transfer(world, Mode::Move, vec![same("dst/a")], None).unwrap();
    assert_eq!(snapshot(&*lister, &root), before);

    // A missing source is reported, and the others still go through.
    world.add_dir(Path::new("fine"));
    let items = vec![
        Item {
            src: at("src/missing"),
            dest_dir: at("fine"),
        },
        Item {
            src: at("src/odd name é 'q'"),
            dest_dir: at("fine"),
        },
    ];
    let Ok(Outcome::Incomplete(failures)) = run_transfer(world, Mode::Copy, items, None) else {
        panic!("expected an incomplete job");
    };
    assert_eq!(failures.len(), 1);
    assert_eq!(
        failures[0],
        Failure {
            item: at("src/missing"),
            dest_dir: Some(at("fine")),
            error: CoreError::NotFound
        }
    );
    assert!(snapshot(&*lister, &at("fine")).contains_key("odd name é 'q'"));
}

#[test]
fn the_fake_backend_copies_and_moves() {
    transfers(&mut FakeWorld::new());
}

#[cfg(feature = "backend-gio")]
#[test]
fn the_gio_backend_copies_and_moves() {
    in_context(|| transfers(&mut DiskWorld::new()));
}

#[test]
fn moving_between_filesystems_copies_then_deletes() {
    let fake = FakeBackend::new();
    fake.add_device("/usb");
    fake.add_file("/home/d/a", 4);
    fake.add_file("/home/d/b", 6);
    fake.add_dir("/usb");
    let items = ["/home/d/a", "/home/d"]
        .map(|src| Item {
            src: Location::local(src),
            dest_dir: Location::local("/usb"),
        })
        .to_vec();
    let (_, job) = Jobs::default().start(
        Rc::new(fake.clone()),
        Operation::Transfer {
            mode: Mode::Move,
            items,
        },
    );
    assert_eq!(block_on(job), Ok(Outcome::Done));
    let tree = snapshot(&fake, &Location::local("/usb"));
    assert_eq!(tree["d/b"], "file:6");
    assert!(snapshot(&fake, &Location::local("/home")).is_empty());
}

#[test]
fn cancelling_a_copy_removes_the_half_written_file() {
    let fake = FakeBackend::new();
    fake.add_file("/s/big", 1 << 20);
    fake.add_dir("/d");
    fake.stall_copies();
    let items = vec![Item {
        src: Location::local("/s/big"),
        dest_dir: Location::local("/d"),
    }];
    let jobs = Jobs::default();
    let (id, job) = jobs.start(
        Rc::new(fake.clone()),
        Operation::Transfer {
            mode: Mode::Copy,
            items,
        },
    );
    let result = block_on(async {
        futures::join!(job, async {
            sleep(Duration::from_millis(20)).await;
            assert!(fake.stat(&Location::local("/d/big")).await.is_ok());
            jobs.cancel(id);
        })
        .0
    });
    assert_eq!(result, Err(CoreError::Cancelled));
    assert_eq!(
        block_on(fake.stat(&Location::local("/d/big"))),
        Err(CoreError::NotFound)
    );
    assert!(block_on(fake.stat(&Location::local("/s/big"))).is_ok());
}

/// A real copy of a large sparse file, cancelled while it runs.
#[cfg(feature = "backend-gio")]
#[test]
fn cancelling_a_real_copy_leaves_nothing_behind() {
    in_context(|| {
        let world = DiskWorld::new();
        let big = world.path(Path::new("big"));
        let file = std::fs::File::create(&big).unwrap();
        file.set_len(2 << 30).unwrap();
        std::fs::create_dir(world.path(Path::new("out"))).unwrap();
        let items = vec![Item {
            src: world.root().child(OsStr::new("big")),
            dest_dir: world.root().child(OsStr::new("out")),
        }];
        let jobs = Jobs::default();
        let (id, job) = jobs.start(
            world.backend(),
            Operation::Transfer {
                mode: Mode::Copy,
                items,
            },
        );
        let result = block_on(async {
            futures::join!(job, async {
                sleep(Duration::from_millis(15)).await;
                jobs.cancel(id);
            })
            .0
        });
        eprintln!("cancel test result: {result:?}");
        // It may have been quick enough to finish; if not, nothing may be left.
        if result == Err(CoreError::Cancelled) {
            assert!(!world.path(Path::new("out/big")).exists());
        }
        assert!(big.exists());
    });
}

/// A broken link where the copy should go is something in the way, not nothing.
#[cfg(feature = "backend-gio")]
#[test]
fn a_broken_link_at_the_destination_is_a_conflict() {
    in_context(|| {
        for (choice, expect) in [(Choice::Skip, "link:missing"), (Choice::Replace, "file:5")] {
            let mut world = DiskWorld::new();
            world.add_file(Path::new("src/f"), 5);
            world.add_dir(Path::new("dst"));
            world.add_symlink(Path::new("dst/f"), Path::new("missing"));
            let root = world.root();
            let items = vec![Item {
                src: root.child(OsStr::new("src/f")),
                dest_dir: root.child(OsStr::new("dst")),
            }];
            assert_eq!(
                run_transfer(&world, Mode::Copy, items, Some(always(choice))),
                Ok(Outcome::Done)
            );
            let tree = snapshot(&*world.lister(), &root.child(OsStr::new("dst")));
            assert_eq!(tree["f"], expect, "{choice:?}");
        }
        // Keeping both leaves the link and adds a copy.
        let mut world = DiskWorld::new();
        world.add_file(Path::new("src/f"), 5);
        world.add_dir(Path::new("dst"));
        world.add_symlink(Path::new("dst/f"), Path::new("missing"));
        let root = world.root();
        let items = vec![Item {
            src: root.child(OsStr::new("src/f")),
            dest_dir: root.child(OsStr::new("dst")),
        }];
        run_transfer(&world, Mode::Copy, items, Some(always(Choice::KeepBoth))).unwrap();
        let tree = snapshot(&*world.lister(), &root.child(OsStr::new("dst")));
        assert_eq!(
            (tree["f"].as_str(), tree["f copy"].as_str()),
            ("link:missing", "file:5")
        );
    });
}
