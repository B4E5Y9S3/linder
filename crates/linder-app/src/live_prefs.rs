// SPDX-License-Identifier: GPL-3.0-or-later
//! The settings in use, kept up to date while the app runs (D-044): the file is watched, and
//! about 300 ms after it is saved it is read again, checked, and what changed is announced.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gtk4::gio::prelude::*;
use gtk4::{gio, glib};
use linder_core::prefs::{self, Changes};
use linder_core::{Issue, Prefs};

use crate::keymap;

/// Waits for an editor's burst of writes and renames to settle.
const SETTLE: Duration = Duration::from_millis(300);

type Listener = Rc<dyn Fn(&Prefs, Changes)>;
type IssueListener = Rc<dyn Fn(&[Issue])>;

struct Inner {
    path: PathBuf,
    current: RefCell<Prefs>,
    issues: RefCell<Vec<Issue>>,
    listeners: RefCell<Vec<Listener>>,
    issue_listeners: RefCell<Vec<IssueListener>>,
    pending: RefCell<Option<glib::SourceId>>,
    /// Keeps the file monitor alive.
    monitor: RefCell<Option<gio::FileMonitor>>,
    reloads: Cell<u32>,
}

/// The settings in use. Clones share the same state.
#[derive(Clone)]
pub struct LivePrefs(Rc<Inner>);

impl LivePrefs {
    /// Reads the settings file and starts watching it.
    pub fn start() -> Self {
        Self::start_at(prefs::default_path())
    }

    pub fn start_at(path: PathBuf) -> Self {
        let live = Self(Rc::new(Inner {
            path,
            current: RefCell::default(),
            issues: RefCell::default(),
            listeners: RefCell::default(),
            issue_listeners: RefCell::default(),
            pending: RefCell::default(),
            monitor: RefCell::default(),
            reloads: Cell::new(0),
        }));
        let loaded = live.read(None);
        *live.0.current.borrow_mut() = loaded.0;
        *live.0.issues.borrow_mut() = loaded.1;
        live.watch();
        live
    }

    /// The settings in use right now.
    pub fn get(&self) -> Prefs {
        self.0.current.borrow().clone()
    }

    /// What is wrong with the settings file right now.
    pub fn issues(&self) -> Vec<Issue> {
        self.0.issues.borrow().clone()
    }

    pub fn path(&self) -> &std::path::Path {
        &self.0.path
    }

    /// Calls `f` with the new settings and what changed, whenever a reload changed something.
    pub fn connect_changed(&self, f: impl Fn(&Prefs, Changes) + 'static) {
        self.0.listeners.borrow_mut().push(Rc::new(f));
    }

    /// Calls `f` after every read of the file with its problems (none if it is fine).
    pub fn connect_issues(&self, f: impl Fn(&[Issue]) + 'static) {
        self.0.issue_listeners.borrow_mut().push(Rc::new(f));
    }

    /// Reads and checks the file against `previous`, including the key names, which only
    /// the toolkit can check.
    fn read(&self, previous: Option<&Prefs>) -> (Prefs, Vec<Issue>) {
        let mut loaded = prefs::load(&self.0.path, previous);
        let unknown = keymap::unknown_keys(&loaded.prefs.keys);
        if !unknown.is_empty() {
            loaded.prefs.keys = previous.map(|p| p.keys.clone()).unwrap_or_default();
            loaded.issues.extend(unknown);
        }
        for issue in &loaded.issues {
            tracing::warn!(setting = %issue.path, "settings: {}", issue.message);
        }
        (loaded.prefs, loaded.issues)
    }

    fn watch(&self) {
        let Some(dir) = self.0.path.parent() else {
            return;
        };
        // The folder may not exist yet; without it there is nothing to watch.
        if std::fs::create_dir_all(dir).is_err() {
            return;
        }
        let monitor = match gio::File::for_path(dir)
            .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
        {
            Ok(monitor) => monitor,
            Err(e) => {
                tracing::warn!("settings cannot be watched for changes");
                tracing::debug!(error = %e, "settings monitor failure");
                return;
            }
        };
        let file_name = self.0.path.file_name().map(ToOwned::to_owned);
        let weak = Rc::downgrade(&self.0);
        monitor.connect_changed(move |_, file, other, _| {
            let is_ours = |f: &gio::File| {
                f.basename().as_deref() == file_name.as_deref().map(std::path::Path::new)
            };
            if !(is_ours(file) || other.is_some_and(is_ours)) {
                return;
            }
            let Some(inner) = weak.upgrade() else { return };
            let live = LivePrefs(inner);
            // Each event restarts the wait, so only the last of a burst reads the file.
            if let Some(old) = live.0.pending.borrow_mut().take() {
                old.remove();
            }
            let later = live.clone();
            let source = glib::timeout_add_local_once(SETTLE, move || {
                later.0.pending.borrow_mut().take();
                later.reload();
            });
            *live.0.pending.borrow_mut() = Some(source);
        });
        *self.0.monitor.borrow_mut() = Some(monitor);
    }

    /// Reads the file now and tells everyone what changed.
    pub fn reload(&self) {
        let previous = self.get();
        let (new, issues) = self.read(Some(&previous));
        self.0.reloads.set(self.0.reloads.get() + 1);
        let changes = prefs::diff(&previous, &new);
        *self.0.issues.borrow_mut() = issues.clone();
        *self.0.current.borrow_mut() = new.clone();
        crate::motion::follow(new.animations);
        tracing::info!(?changes, issues = issues.len(), "settings reloaded");
        let listeners: Vec<Listener> = self.0.listeners.borrow().clone();
        if changes.any() {
            for listener in listeners {
                listener(&new, changes);
            }
        }
        let listeners: Vec<IssueListener> = self.0.issue_listeners.borrow().clone();
        for listener in listeners {
            listener(&issues);
        }
    }
}
