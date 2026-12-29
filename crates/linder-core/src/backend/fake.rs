// SPDX-License-Identifier: GPL-3.0-or-later
//! An in-memory backend for tests and for developing UI without touching a disk.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use futures::{FutureExt, StreamExt, stream};

use super::MountAsk;
use super::{
    AppChoice, Apps, ByteProgress, EjectFuture, EntryBatchStream, Lister, LocationFuture, Mutator,
    Progress, StatFuture, UnitFuture, Volume, VolumeStream, Volumes, WatchEvent, WatchStream,
    Watcher,
};
use crate::entry::{Entry, EntryKind, SymlinkInfo};
use crate::error::CoreError;
use crate::location::{Location, Scheme};

/// Entries are delivered in batches of this size, like a real backend would.
const BATCH_SIZE: usize = 100;
/// Longest symlink chain followed before giving up.
const MAX_SYMLINK_HOPS: usize = 16;

#[derive(Debug, Clone)]
enum Node {
    File { size: u64 },
    Dir { denied: bool },
    Symlink { target: PathBuf },
    Special,
}

type Nodes = BTreeMap<PathBuf, Node>;

#[derive(Debug)]
struct Watch {
    dir: PathBuf,
    sender: UnboundedSender<WatchEvent>,
}

#[derive(Debug)]
struct State {
    nodes: Nodes,
    watches: Vec<Watch>,
    /// Trashed items by name: where they came from and their subtree (relative paths).
    trash: BTreeMap<std::ffi::OsString, (PathBuf, Vec<(PathBuf, Node)>)>,
    volumes: Vec<Volume>,
    volume_watchers: Vec<UnboundedSender<Vec<Volume>>>,
    /// Folders that are the root of their own filesystem. Moves between filesystems fail.
    devices: Vec<PathBuf>,
    /// Copies of files stop half way, forever.
    stall_copies: bool,
}

/// An in-memory filesystem. Cloning gives another handle to the same tree. Changes made through
/// the `add_*`, `remove` and `rename` methods are reported to watchers.
#[derive(Debug, Clone)]
pub struct FakeBackend {
    state: Rc<RefCell<State>>,
}

impl Default for FakeBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeBackend {
    /// A tree containing only the root directory `/`.
    pub fn new() -> Self {
        let mut nodes = BTreeMap::new();
        nodes.insert(PathBuf::from("/"), Node::Dir { denied: false });
        Self {
            state: Rc::new(RefCell::new(State {
                nodes,
                watches: Vec::new(),
                trash: BTreeMap::new(),
                volumes: Vec::new(),
                volume_watchers: Vec::new(),
                devices: Vec::new(),
                stall_copies: false,
            })),
        }
    }

    /// Adds a directory (and any missing parents).
    pub fn add_dir(&self, path: impl AsRef<Path>) {
        self.insert(path.as_ref(), Node::Dir { denied: false });
    }

    /// Adds a regular file of the given size (and any missing parent directories).
    pub fn add_file(&self, path: impl AsRef<Path>, size: u64) {
        self.insert(path.as_ref(), Node::File { size });
    }

    /// Adds a symbolic link. `target` is stored verbatim and may be relative.
    pub fn add_symlink(&self, path: impl AsRef<Path>, target: impl AsRef<Path>) {
        self.insert(
            path.as_ref(),
            Node::Symlink {
                target: target.as_ref().to_path_buf(),
            },
        );
    }

    /// Adds a special file (FIFO, socket, device).
    pub fn add_special(&self, path: impl AsRef<Path>) {
        self.insert(path.as_ref(), Node::Special);
    }

    /// Makes `root` and everything below it a separate filesystem.
    pub fn add_device(&self, root: impl AsRef<Path>) {
        self.state
            .borrow_mut()
            .devices
            .push(root.as_ref().to_path_buf());
    }

    /// From now on a copy of a file creates the destination and then never finishes, as if
    /// the disk were very slow.
    pub fn stall_copies(&self) {
        self.state.borrow_mut().stall_copies = true;
    }

    /// Adds a mounted volume and tells everyone watching the volume list.
    pub fn add_volume(&self, volume: Volume) {
        let mut state = self.state.borrow_mut();
        state.volumes.retain(|v| v.id != volume.id);
        state.volumes.push(volume);
        publish_volumes(&mut state);
    }

    fn mount_volume(&self, id: &str) -> Result<Location, CoreError> {
        let mut state = self.state.borrow_mut();
        let volume = state
            .volumes
            .iter_mut()
            .find(|v| v.id == id)
            .ok_or(CoreError::NotFound)?;
        let location = volume
            .location
            .get_or_insert_with(|| Location::local(format!("/media/{id}")))
            .clone();
        publish_volumes(&mut state);
        Ok(location)
    }

    /// Removes a volume by id and tells everyone watching the volume list.
    pub fn remove_volume(&self, id: &str) {
        let mut state = self.state.borrow_mut();
        state.volumes.retain(|v| v.id != id);
        publish_volumes(&mut state);
    }

    /// Makes an existing directory unreadable, so listing it fails with `PermissionDenied`.
    pub fn deny_read(&self, path: impl AsRef<Path>) {
        if let Some(Node::Dir { denied }) = self.state.borrow_mut().nodes.get_mut(path.as_ref()) {
            *denied = true;
        }
    }

    /// Removes an item and everything below it.
    pub fn remove(&self, path: impl AsRef<Path>) {
        let path = path.as_ref();
        let mut state = self.state.borrow_mut();
        let doomed: Vec<PathBuf> = state
            .nodes
            .keys()
            .filter(|p| p.starts_with(path))
            .cloned()
            .collect();
        for p in doomed {
            state.nodes.remove(&p);
        }
        notify(&mut state, path, WatchEvent::Removed(Location::local(path)));
    }

    /// Moves an item (and everything below it) to a new path.
    pub fn rename(&self, from: impl AsRef<Path>, to: impl AsRef<Path>) {
        let (from, to) = (from.as_ref(), to.as_ref());
        let mut state = self.state.borrow_mut();
        let moved: Vec<(PathBuf, Node)> = state
            .nodes
            .iter()
            .filter(|(p, _)| p.starts_with(from))
            .map(|(p, n)| (p.clone(), n.clone()))
            .collect();
        for (p, _) in &moved {
            state.nodes.remove(p);
        }
        for (p, node) in moved {
            let relative = p.strip_prefix(from).expect("filtered by prefix");
            state.nodes.insert(to.join(relative), node);
        }
        notify(&mut state, from, WatchEvent::Removed(Location::local(from)));
        notify(&mut state, to, WatchEvent::Changed(Location::local(to)));
    }

    fn insert(&self, path: &Path, node: Node) {
        let mut state = self.state.borrow_mut();
        for ancestor in path.ancestors().skip(1) {
            state
                .nodes
                .entry(ancestor.to_path_buf())
                .or_insert(Node::Dir { denied: false });
        }
        state.nodes.insert(path.to_path_buf(), node);
        notify(&mut state, path, WatchEvent::Changed(Location::local(path)));
    }
}

fn publish_volumes(state: &mut State) {
    let volumes = state.volumes.clone();
    state
        .volume_watchers
        .retain(|w| w.unbounded_send(volumes.clone()).is_ok());
}

/// Sends `event` to everyone watching the parent directory of `path`.
fn notify(state: &mut State, path: &Path, event: WatchEvent) {
    let Some(parent) = path.parent() else { return };
    state
        .watches
        .retain(|w| !w.sender.is_closed() || w.dir != parent);
    for watch in state.watches.iter().filter(|w| w.dir == parent) {
        let _ = watch.sender.unbounded_send(event.clone());
    }
}

/// Resolves `.` and `..` lexically.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Follows symlinks starting at `path`. Returns the final path and node, or `None` if the chain
/// ends at a missing node or is too long.
fn resolve(nodes: &Nodes, path: &Path) -> Option<(PathBuf, Node)> {
    let mut current = path.to_path_buf();
    for _ in 0..MAX_SYMLINK_HOPS {
        match nodes.get(&current)? {
            Node::Symlink { target } => {
                let base = current.parent().unwrap_or(Path::new("/"));
                current = normalize(&base.join(target));
            }
            node => return Some((current, node.clone())),
        }
    }
    None
}

/// Builds the entry for the node stored at `path`, to be known to callers as `location`.
fn entry_at(nodes: &Nodes, location: Location, path: &Path) -> Option<Entry> {
    let node = nodes.get(path)?;
    let resolved = resolve(nodes, path);
    let kind = match node {
        Node::File { .. } => EntryKind::File,
        Node::Dir { .. } => EntryKind::Dir,
        Node::Special => EntryKind::Special,
        Node::Symlink { target } => EntryKind::Symlink(SymlinkInfo {
            target: Some(target.clone()),
            broken: resolved.is_none(),
            points_to_dir: matches!(resolved, Some((_, Node::Dir { .. }))),
        }),
    };
    let hidden = location
        .file_name()
        .is_some_and(|n: &OsStr| n.as_encoded_bytes().starts_with(b"."));
    let mut entry = Entry::new(location, kind);
    entry.hidden = hidden;
    if let Node::File { size } = node {
        entry.size = Some(*size);
    }
    entry.identity = resolved.map(|(real, _)| format!("fake:{}", real.display()));
    Some(entry)
}

impl Lister for FakeBackend {
    fn list(&self, dir: &Location) -> EntryBatchStream {
        match self.list_all(dir) {
            Err(e) => stream::iter([Err(e)]).boxed_local(),
            Ok(entries) => {
                let batches: Vec<_> = entries
                    .chunks(BATCH_SIZE)
                    .map(|chunk| Ok(chunk.to_vec()))
                    .collect();
                stream::iter(batches).boxed_local()
            }
        }
    }

    fn stat(&self, location: &Location) -> StatFuture {
        if location.scheme() == Scheme::Trash {
            let result = self
                .trash_entries()
                .into_iter()
                .find(|e| &e.location == location)
                .ok_or(CoreError::NotFound);
            return async move { result }.boxed_local();
        }
        let result = (|| {
            let path = location.local_path().ok_or(CoreError::NotFound)?;
            let state = self.state.borrow();
            entry_at(&state.nodes, location.clone(), path).ok_or(CoreError::NotFound)
        })();
        async move { result }.boxed_local()
    }
}

impl FakeBackend {
    fn list_all(&self, dir: &Location) -> Result<Vec<Entry>, CoreError> {
        if dir == &Location::trash() {
            return Ok(self.trash_entries());
        }
        let state = self.state.borrow();
        let nodes = &state.nodes;
        let requested = dir.local_path().ok_or(CoreError::NotFound)?;
        let (resolved, node) = resolve(nodes, requested).ok_or(CoreError::NotFound)?;
        match node {
            Node::Dir { denied: true } => return Err(CoreError::PermissionDenied),
            Node::Dir { denied: false } => {}
            _ => return Err(CoreError::NotADirectory),
        }
        let entries = nodes
            .keys()
            .filter(|p| p.parent() == Some(resolved.as_path()))
            .filter_map(|p| {
                let name = p.file_name()?;
                entry_at(nodes, dir.child(name), p)
            })
            .collect();
        Ok(entries)
    }
}

impl Watcher for FakeBackend {
    fn watch(&self, dir: &Location) -> WatchStream {
        let Some(path) = dir.local_path() else {
            return stream::iter([Err(CoreError::NotFound)]).boxed_local();
        };
        let (sender, receiver): (_, UnboundedReceiver<WatchEvent>) = unbounded();
        self.state.borrow_mut().watches.push(Watch {
            dir: path.to_path_buf(),
            sender,
        });
        receiver.map(Ok).boxed_local()
    }
}

impl Volumes for FakeBackend {
    fn watch_volumes(&self) -> VolumeStream {
        let (sender, receiver) = unbounded();
        let mut state = self.state.borrow_mut();
        let _ = sender.unbounded_send(state.volumes.clone());
        state.volume_watchers.push(sender);
        receiver.boxed_local()
    }

    fn mount(&self, id: &str, _ask: Option<MountAsk>) -> LocationFuture {
        let mounted = self.mount_volume(id);
        async move { mounted }.boxed_local()
    }

    fn connect(&self, address: &str, _ask: Option<MountAsk>) -> LocationFuture {
        let name = address.split_once("://").map_or(address, |(_, rest)| rest);
        let at = Location::local(format!("/net/{}", name.replace('/', "-")));
        async move { Ok(at) }.boxed_local()
    }

    fn eject(&self, id: &str) -> EjectFuture {
        let known = self.state.borrow().volumes.iter().any(|v| v.id == id);
        if known {
            self.remove_volume(id);
        }
        let result = if known {
            Ok(())
        } else {
            Err(CoreError::NotFound)
        };
        async move { result }.boxed_local()
    }
}

fn done<T: 'static>(
    result: Result<T, CoreError>,
) -> futures::future::LocalBoxFuture<'static, Result<T, CoreError>> {
    async move { result }.boxed_local()
}

impl FakeBackend {
    fn trash_entries(&self) -> Vec<Entry> {
        let state = self.state.borrow();
        state
            .trash
            .iter()
            .map(|(name, (_, nodes))| {
                let kind = match nodes.first() {
                    Some((_, Node::Dir { .. })) => EntryKind::Dir,
                    _ => EntryKind::File,
                };
                Entry::new(Location::trash().child(name), kind)
            })
            .collect()
    }

    /// The local path of an existing item.
    fn existing(&self, item: &Location) -> Result<PathBuf, CoreError> {
        let path = item.local_path().ok_or(CoreError::Unsupported)?;
        if self.state.borrow().nodes.contains_key(path) {
            Ok(path.to_path_buf())
        } else {
            Err(CoreError::NotFound)
        }
    }

    /// The path of a new child `name` of `parent`, which must not be taken.
    fn free(&self, parent: &Location, name: &OsStr) -> Result<PathBuf, CoreError> {
        let path = self.existing(parent)?.join(name);
        if self.state.borrow().nodes.contains_key(&path) {
            Err(CoreError::AlreadyExists)
        } else {
            Ok(path)
        }
    }
}

impl Mutator for FakeBackend {
    fn make_dir(&self, parent: &Location, name: &OsStr) -> LocationFuture {
        done(self.free(parent, name).map(|path| {
            self.add_dir(&path);
            Location::local(path)
        }))
    }

    fn rename(&self, item: &Location, name: &OsStr) -> LocationFuture {
        done((|| {
            let from = self.existing(item)?;
            let parent = item.parent().ok_or(CoreError::Unsupported)?;
            let to = self.free(&parent, name)?;
            FakeBackend::rename(self, &from, &to);
            Ok(Location::local(to))
        })())
    }

    fn find_trashed(&self, original: &Location) -> LocationFuture {
        let found = original.local_path().and_then(|original| {
            self.state
                .borrow()
                .trash
                .iter()
                .filter(|(_, (from, _))| from == original)
                .map(|(name, _)| name.clone())
                .max_by_key(|name| (name.len(), name.clone()))
        });
        let found = found
            .map(|name| Location::trash().child(&name))
            .ok_or(CoreError::NotFound);
        async move { found }.boxed_local()
    }

    fn trash(&self, item: &Location) -> UnitFuture {
        done(self.existing(item).map(|path| {
            let nodes = self
                .state
                .borrow()
                .nodes
                .iter()
                .filter(|(p, _)| p.starts_with(&path))
                .map(|(p, n)| {
                    let relative = p.strip_prefix(&path).expect("filtered by prefix");
                    (relative.to_path_buf(), n.clone())
                })
                .collect();
            let base = path.file_name().unwrap_or_default().to_owned();
            let mut name = base.clone();
            let mut state = self.state.borrow_mut();
            for n in 2.. {
                if !state.trash.contains_key(&name) {
                    break;
                }
                name = base.clone();
                name.push(format!(".{n}"));
            }
            state.trash.insert(name, (path.clone(), nodes));
            drop(state);
            self.remove(&path);
        }))
    }

    fn delete(&self, item: &Location, progress: Progress) -> UnitFuture {
        let result = if item.scheme() == Scheme::Trash {
            item.file_name()
                .and_then(|name| self.state.borrow_mut().trash.remove(name))
                .map(|_| ())
                .ok_or(CoreError::NotFound)
        } else {
            self.existing(item).map(|path| self.remove(path))
        };
        if result.is_ok() {
            progress(1);
        }
        done(result)
    }

    fn copy_item(
        &self,
        src: &Location,
        dst: &Location,
        overwrite: bool,
        bytes: ByteProgress,
    ) -> UnitFuture {
        let outcome = (|| {
            let from = self.existing(src)?;
            let to = dst
                .local_path()
                .ok_or(CoreError::Unsupported)?
                .to_path_buf();
            let mut state = self.state.borrow_mut();
            let node = state.nodes.get(&from).cloned().ok_or(CoreError::NotFound)?;
            if !to.parent().is_some_and(|p| state.nodes.contains_key(p)) {
                return Err(CoreError::NotFound);
            }
            match state.nodes.get(&to) {
                Some(Node::Dir { .. }) => return Err(CoreError::AlreadyExists),
                Some(_) if !overwrite => return Err(CoreError::AlreadyExists),
                _ => {}
            }
            let copy = match node {
                Node::Special => return Err(CoreError::Unsupported),
                Node::Dir { .. } => Node::Dir { denied: false },
                other => other,
            };
            let size = match &copy {
                Node::File { size } => *size,
                _ => 0,
            };
            state.nodes.insert(to.clone(), copy);
            notify(&mut state, &to, WatchEvent::Changed(dst.clone()));
            Ok((size, state.stall_copies && size > 0))
        })();
        async move {
            let (size, stall) = outcome?;
            if stall {
                futures::future::pending::<()>().await;
            }
            bytes(size);
            Ok(())
        }
        .boxed_local()
    }

    fn move_item(&self, src: &Location, dst: &Location, overwrite: bool) -> UnitFuture {
        done((|| {
            let from = self.existing(src)?;
            let to = dst
                .local_path()
                .ok_or(CoreError::Unsupported)?
                .to_path_buf();
            let state = self.state.borrow();
            let device = |path: &Path| {
                state
                    .devices
                    .iter()
                    .filter(|root| path.starts_with(root))
                    .max_by_key(|root| root.components().count())
                    .cloned()
            };
            if device(&from) != device(&to) {
                return Err(CoreError::Unsupported);
            }
            if !to.parent().is_some_and(|p| state.nodes.contains_key(p)) {
                return Err(CoreError::NotFound);
            }
            let taken = state.nodes.get(&to).cloned();
            drop(state);
            match taken {
                Some(Node::Dir { .. }) => return Err(CoreError::Unsupported),
                Some(_) if !overwrite => return Err(CoreError::AlreadyExists),
                Some(_) => self.remove(&to),
                None => {}
            }
            FakeBackend::rename(self, &from, &to);
            Ok(())
        })())
    }

    fn copy_folder_attributes(&self, _src: &Location, _dst: &Location) -> UnitFuture {
        done(Ok(()))
    }

    fn restore(&self, item: &Location) -> LocationFuture {
        done((|| {
            let name = item.file_name().ok_or(CoreError::NotFound)?;
            let mut state = self.state.borrow_mut();
            let (original, nodes) = state.trash.get(name).cloned().ok_or(CoreError::NotFound)?;
            if state.nodes.contains_key(&original) {
                return Err(CoreError::AlreadyExists);
            }
            if !original
                .parent()
                .is_some_and(|p| state.nodes.contains_key(p))
            {
                return Err(CoreError::NotFound);
            }
            state.trash.remove(name);
            for (relative, node) in nodes {
                let path = if relative.as_os_str().is_empty() {
                    original.clone()
                } else {
                    original.join(relative)
                };
                state.nodes.insert(path, node);
            }
            let location = Location::local(&original);
            notify(&mut state, &original, WatchEvent::Changed(location.clone()));
            Ok(location)
        })())
    }
}

/// The fake has no applications and starts no programs.
impl Apps for FakeBackend {
    fn apps_for(&self, _content_type: &str) -> Vec<AppChoice> {
        Vec::new()
    }

    fn all_apps(&self) -> Vec<AppChoice> {
        Vec::new()
    }

    fn open(
        &self,
        items: &[Location],
        _app: Option<&str>,
        _terminal: Option<&[std::ffi::OsString]>,
    ) -> UnitFuture {
        let found = items
            .iter()
            .try_for_each(|item| self.existing(item).map(drop));
        done(found.and(Err(CoreError::Unsupported)))
    }

    fn open_terminal(
        &self,
        _dir: &Location,
        _command: &[std::ffi::OsString],
    ) -> Result<(), CoreError> {
        Err(CoreError::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usb(id: &str) -> Volume {
        Volume {
            id: id.into(),
            name: format!("Drive {id}"),
            location: Some(Location::local(format!("/run/media/u/{id}"))),
            icon_name: "drive-removable-media-usb".into(),
            can_eject: true,
        }
    }

    #[test]
    fn volume_watchers_get_the_current_list_then_every_change() {
        let backend = FakeBackend::new();
        backend.add_volume(usb("a"));
        let mut stream = backend.watch_volumes();
        let next = |s: &mut VolumeStream| crate::testutil::block_on(s.next()).unwrap();
        assert_eq!(next(&mut stream), vec![usb("a")]);
        backend.add_volume(usb("b"));
        assert_eq!(next(&mut stream).len(), 2);
        crate::testutil::block_on(backend.eject("a")).unwrap();
        assert_eq!(next(&mut stream), vec![usb("b")]);
    }

    #[test]
    fn ejecting_an_unknown_volume_is_not_found() {
        let backend = FakeBackend::new();
        assert_eq!(
            crate::testutil::block_on(backend.eject("nope")),
            Err(CoreError::NotFound)
        );
    }

    #[test]
    fn mounting_gives_the_folder_and_lists_it() {
        use futures::StreamExt;
        use futures::executor::block_on;
        let fake = FakeBackend::new();
        fake.add_volume(Volume {
            location: None,
            ..usb("phone")
        });
        let at = block_on(fake.mount("phone", None)).unwrap();
        let listed = block_on(fake.watch_volumes().next()).unwrap();
        assert_eq!(listed[0].location, Some(at));
        assert_eq!(block_on(fake.mount("gone", None)), Err(CoreError::NotFound));
    }
}
