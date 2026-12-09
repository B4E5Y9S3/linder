// SPDX-License-Identifier: GPL-3.0-or-later
//! An in-memory backend for tests and for developing UI without touching a disk.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use futures::StreamExt;
use futures::stream;

use super::{EntryBatchStream, Lister};
use crate::entry::{Entry, EntryKind, SymlinkInfo};
use crate::error::CoreError;
use crate::location::Location;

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

/// An in-memory filesystem. Cloning gives another handle to the same tree.
#[derive(Debug, Clone)]
pub struct FakeBackend {
    nodes: Rc<RefCell<BTreeMap<PathBuf, Node>>>,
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
            nodes: Rc::new(RefCell::new(nodes)),
        }
    }

    /// Adds a directory (and any missing parents).
    pub fn add_dir(&self, path: impl AsRef<Path>) {
        let path = path.as_ref();
        self.ensure_parents(path);
        self.nodes
            .borrow_mut()
            .insert(path.to_path_buf(), Node::Dir { denied: false });
    }

    /// Adds a regular file of the given size (and any missing parent directories).
    pub fn add_file(&self, path: impl AsRef<Path>, size: u64) {
        let path = path.as_ref();
        self.ensure_parents(path);
        self.nodes
            .borrow_mut()
            .insert(path.to_path_buf(), Node::File { size });
    }

    /// Adds a symbolic link. `target` is stored verbatim and may be relative.
    pub fn add_symlink(&self, path: impl AsRef<Path>, target: impl AsRef<Path>) {
        let path = path.as_ref();
        self.ensure_parents(path);
        self.nodes.borrow_mut().insert(
            path.to_path_buf(),
            Node::Symlink {
                target: target.as_ref().to_path_buf(),
            },
        );
    }

    /// Adds a special file (FIFO, socket, device).
    pub fn add_special(&self, path: impl AsRef<Path>) {
        let path = path.as_ref();
        self.ensure_parents(path);
        self.nodes
            .borrow_mut()
            .insert(path.to_path_buf(), Node::Special);
    }

    /// Makes an existing directory unreadable, so listing it fails with `PermissionDenied`.
    pub fn deny_read(&self, path: impl AsRef<Path>) {
        if let Some(Node::Dir { denied }) = self.nodes.borrow_mut().get_mut(path.as_ref()) {
            *denied = true;
        }
    }

    fn ensure_parents(&self, path: &Path) {
        let mut nodes = self.nodes.borrow_mut();
        for ancestor in path.ancestors().skip(1) {
            nodes
                .entry(ancestor.to_path_buf())
                .or_insert(Node::Dir { denied: false });
        }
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
fn resolve(nodes: &BTreeMap<PathBuf, Node>, path: &Path) -> Option<(PathBuf, Node)> {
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

fn entry_for(nodes: &BTreeMap<PathBuf, Node>, dir: &Location, name: &OsStr, path: &Path) -> Entry {
    let location = dir.child(name);
    let node = nodes.get(path).expect("child comes from the same map");
    let kind = match node {
        Node::File { .. } => EntryKind::File,
        Node::Dir { .. } => EntryKind::Dir,
        Node::Special => EntryKind::Special,
        Node::Symlink { target } => {
            let resolved = resolve(nodes, path);
            EntryKind::Symlink(SymlinkInfo {
                target: Some(target.clone()),
                broken: resolved.is_none(),
                points_to_dir: matches!(resolved, Some((_, Node::Dir { .. }))),
            })
        }
    };
    let mut entry = Entry::new(location, kind);
    entry.hidden = name.as_encoded_bytes().starts_with(b".");
    if let Node::File { size } = node {
        entry.size = Some(*size);
    }
    entry
}

impl Lister for FakeBackend {
    fn list(&self, dir: &Location) -> EntryBatchStream {
        let result = self.list_all(dir);
        match result {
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
}

impl FakeBackend {
    fn list_all(&self, dir: &Location) -> Result<Vec<Entry>, CoreError> {
        let nodes = self.nodes.borrow();
        let requested = dir.local_path().ok_or(CoreError::NotFound)?;
        let (resolved, node) = resolve(&nodes, requested).ok_or(CoreError::NotFound)?;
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
                Some(entry_for(&nodes, dir, name, p))
            })
            .collect();
        Ok(entries)
    }
}
