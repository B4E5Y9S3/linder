// SPDX-License-Identifier: GPL-3.0-or-later
//! What Linder remembers for itself, as TOML in the XDG state directory (D-043).
//!
//! This is separate from `settings.toml`, which the user edits and Linder never writes. The
//! file is tiny, so it is read once at startup and written when something changes that is
//! worth keeping (a pin) or when a window closes (its size), with plain blocking I/O. A file
//! that cannot be understood is moved aside (`state.toml.bad`) and defaults are used, so it
//! never stops the app from starting and is never silently overwritten.
//!
//! Known limitation: keys this version does not know are dropped when the file is saved.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::location::Location;
use crate::paths;

/// Everything stored in `state.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// The sidebar.
    pub sidebar: SidebarState,
    /// How big the window was when it was closed.
    pub window: Option<WindowState>,
    /// The tabs of the last window that was closed (D-046).
    pub session: Option<SessionState>,
    /// Server addresses connected to, the latest first; never with a password.
    pub recent_servers: Vec<String>,
}

/// Most tabs a saved session keeps.
pub const MAX_SESSION_TABS: usize = 50;

/// The tabs a window had.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionState {
    pub tabs: Vec<TabState>,
    /// Which tab was active.
    pub active: usize,
}

/// One tab: the folders of its columns (the first one, then the folders opened after it) and
/// the selected file of the last column, if any.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TabState {
    pub root: String,
    pub path: Vec<String>,
    pub selected: Option<String>,
}

/// The size of the window, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowState {
    pub width: i32,
    pub height: i32,
    pub maximized: bool,
}

impl SessionState {
    /// Drops what cannot be trusted: relative paths, too many tabs, an active tab that does
    /// not exist. `None` if nothing is left.
    fn sanitized(mut self) -> Option<SessionState> {
        let absolute = |p: &str| p.starts_with('/');
        self.tabs
            .retain(|t| absolute(&t.root) && t.path.iter().all(|p| absolute(p)));
        self.tabs.truncate(MAX_SESSION_TABS);
        for tab in &mut self.tabs {
            tab.selected = tab.selected.take().filter(|p| absolute(p));
        }
        if self.tabs.is_empty() {
            return None;
        }
        self.active = self.active.min(self.tabs.len() - 1);
        Some(self)
    }
}

/// What the sidebar remembers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SidebarState {
    /// Folders the user pinned, as absolute paths. Only paths that are valid UTF-8 can be
    /// pinned, because TOML strings are UTF-8.
    pub pins: Vec<String>,
}

impl State {
    /// Where the state file lives.
    pub fn default_path() -> PathBuf {
        paths::state_dir().join("state.toml")
    }

    /// Loads the state from `path`. If there is no such file yet, the folders pinned in the
    /// old `settings.toml` at `legacy` are taken over once (and saved), and that file is
    /// left as it was.
    pub fn load(path: &Path, legacy: &Path) -> State {
        if path.exists() {
            return State::load_from(path);
        }
        let mut state = State::default();
        if let Ok(text) = std::fs::read_to_string(legacy)
            && let Ok(old) = text.parse::<toml::Table>()
            && let Some(pins) = old
                .get("sidebar")
                .and_then(|s| s.get("pins"))
                .and_then(|p| p.as_array())
        {
            state.sidebar.pins = pins
                .iter()
                .filter_map(|p| p.as_str().map(str::to_owned))
                .collect();
            if !state.sidebar.pins.is_empty() {
                let _ = state.save_to(path);
            }
        }
        state
    }

    /// Loads the settings from `path`. A missing file gives the defaults; an unreadable or
    /// malformed one is moved aside and gives the defaults.
    pub fn load_from(path: &Path) -> State {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return State::default(),
            Err(e) => {
                tracing::warn!(kind = ?CoreError::from(e).kind(), "could not read the state file");
                return State::default();
            }
        };
        match toml::from_str::<State>(&text) {
            Ok(mut state) => {
                // A nonsense size is forgotten rather than trusted.
                state.session = state.session.take().and_then(SessionState::sanitized);
                state.window = state.window.filter(|w| {
                    (200..=20_000).contains(&w.width) && (200..=20_000).contains(&w.height)
                });
                state
            }
            Err(e) => {
                let aside = path.with_extension("toml.bad");
                tracing::warn!("the state file is malformed; moving it aside and using defaults");
                tracing::debug!(error = %e, aside = ?aside, "state parse failure");
                if let Err(e) = std::fs::rename(path, &aside) {
                    tracing::warn!(kind = ?CoreError::from(e).kind(), "could not move the malformed state file aside");
                }
                State::default()
            }
        }
    }

    /// Writes the settings to `path`, creating the directory if needed. The file is replaced
    /// atomically, so a crash cannot leave half a file behind.
    pub fn save_to(&self, path: &Path) -> Result<(), CoreError> {
        let text = toml::to_string_pretty(self).map_err(|e| CoreError::Other(e.to_string()))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let temp = path.with_extension("toml.tmp");
        std::fs::write(&temp, text)?;
        std::fs::rename(&temp, path)?;
        Ok(())
    }

    /// The pinned folders as locations.
    pub fn pinned_locations(&self) -> Vec<Location> {
        self.sidebar.pins.iter().map(Location::local).collect()
    }

    /// Whether `location` is pinned.
    pub fn is_pinned(&self, location: &Location) -> bool {
        pin_string(location).is_some_and(|pin| self.sidebar.pins.contains(&pin))
    }

    /// Pins a folder. Returns false if it was already pinned or cannot be stored (not a local
    /// path, or not valid UTF-8).
    pub fn add_pin(&mut self, location: &Location) -> bool {
        match pin_string(location) {
            Some(pin) if !self.sidebar.pins.contains(&pin) => {
                self.sidebar.pins.push(pin);
                true
            }
            _ => false,
        }
    }

    /// Follows a renamed or moved folder: pins at `old`, or below it, now point at `new`. Returns
    /// whether any pin changed.
    pub fn replace_pins(&mut self, old: &Location, new: &Location) -> bool {
        let (Some(old), Some(new)) = (pin_string(old), pin_string(new)) else {
            return false;
        };
        let mut changed = false;
        for pin in &mut self.sidebar.pins {
            let rest = if *pin == old {
                Some("")
            } else {
                pin.strip_prefix(&format!("{old}/"))
                    .map(|_| &pin[old.len()..])
            };
            if let Some(rest) = rest {
                *pin = format!("{new}{rest}");
                changed = true;
            }
        }
        changed
    }

    /// Unpins a folder. Returns whether it was pinned.
    pub fn remove_pin(&mut self, location: &Location) -> bool {
        let Some(pin) = pin_string(location) else {
            return false;
        };
        let before = self.sidebar.pins.len();
        self.sidebar.pins.retain(|p| *p != pin);
        self.sidebar.pins.len() != before
    }
}

/// The string a pin is stored as, if the location can be pinned.
pub fn pin_string(location: &Location) -> Option<String> {
    location.local_path()?.to_str().map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loc(path: &str) -> Location {
        Location::local(path)
    }

    #[test]
    fn pins_are_added_once_and_removed() {
        let mut s = State::default();
        assert!(s.add_pin(&loc("/home/u/Projects")));
        assert!(!s.add_pin(&loc("/home/u/Projects")));
        assert!(s.is_pinned(&loc("/home/u/Projects")));
        assert_eq!(s.pinned_locations(), vec![loc("/home/u/Projects")]);
        assert!(s.remove_pin(&loc("/home/u/Projects")));
        assert!(!s.remove_pin(&loc("/home/u/Projects")));
        assert!(!s.is_pinned(&loc("/home/u/Projects")));
    }

    #[test]
    fn only_local_utf8_locations_can_be_pinned() {
        use std::os::unix::ffi::OsStrExt;
        let mut s = State::default();
        assert!(!s.add_pin(&Location::trash()));
        let odd = Location::local("/tmp").child(std::ffi::OsStr::from_bytes(b"fo\xffo"));
        assert!(!s.add_pin(&odd));
        assert!(s.sidebar.pins.is_empty());
    }

    #[test]
    fn state_round_trip_through_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/state.toml");
        let mut s = State::default();
        s.add_pin(&loc("/a"));
        s.add_pin(&loc("/b c"));
        s.save_to(&path).unwrap();
        assert_eq!(State::load_from(&path), s);
        assert!(!path.with_extension("toml.tmp").exists());
    }

    #[test]
    fn a_missing_file_gives_the_defaults() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            State::load_from(&dir.path().join("none.toml")),
            State::default()
        );
    }

    #[test]
    fn a_malformed_file_is_moved_aside() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.toml");
        std::fs::write(&path, "this is [not valid toml").unwrap();
        assert_eq!(State::load_from(&path), State::default());
        assert!(!path.exists());
        assert!(dir.path().join("state.toml.bad").exists());
    }

    #[test]
    fn pins_follow_a_renamed_folder_and_the_folders_below_it() {
        let mut state = State::default();
        for p in ["/a/old", "/a/old/sub", "/a/older", "/b"] {
            assert!(state.add_pin(&Location::local(p)));
        }
        assert!(state.replace_pins(&Location::local("/a/old"), &Location::local("/a/new")));
        assert_eq!(
            state.sidebar.pins,
            ["/a/new", "/a/new/sub", "/a/older", "/b"]
        );
        assert!(!state.replace_pins(&Location::local("/nothing"), &Location::local("/x")));
    }

    #[test]
    fn a_session_is_kept_and_untrustworthy_parts_are_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.toml");
        let tab = |root: &str| TabState {
            root: root.into(),
            path: vec![format!("{root}/x")],
            selected: Some(format!("{root}/x/f")),
        };
        let s = State {
            session: Some(SessionState {
                tabs: vec![tab("/a"), tab("/b")],
                active: 1,
            }),
            ..State::default()
        };
        s.save_to(&path).unwrap();
        assert_eq!(State::load_from(&path), s);
        // Relative paths are dropped, the active tab is kept in range, and nothing left means no session.
        std::fs::write(
            &path,
            "[session]\nactive = 9\n[[session.tabs]]\nroot = \"/a\"\n[[session.tabs]]\nroot = \"rel\"\n",
        )
        .unwrap();
        let loaded = State::load_from(&path).session.unwrap();
        assert_eq!((loaded.tabs.len(), loaded.active), (1, 0));
        std::fs::write(&path, "[[session.tabs]]\nroot = \"nope\"\n").unwrap();
        assert_eq!(State::load_from(&path).session, None);
    }

    #[test]
    fn the_window_size_is_kept_and_nonsense_is_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.toml");
        let s = State {
            window: Some(WindowState {
                width: 1200,
                height: 800,
                maximized: true,
            }),
            ..State::default()
        };
        s.save_to(&path).unwrap();
        assert_eq!(State::load_from(&path), s);
        std::fs::write(
            &path,
            "[window]\nwidth = -4\nheight = 800\nmaximized = false\n",
        )
        .unwrap();
        assert_eq!(State::load_from(&path).window, None);
    }

    #[test]
    fn pins_from_the_old_settings_file_are_copied_once() {
        let dir = tempfile::tempdir().unwrap();
        let (state, legacy) = (
            dir.path().join("state.toml"),
            dir.path().join("settings.toml"),
        );
        let old = "[view]\nsort = \"size\"\n[sidebar]\npins = [\"/a\", \"/b\"]\n";
        std::fs::write(&legacy, old).unwrap();
        assert_eq!(State::load(&state, &legacy).sidebar.pins, ["/a", "/b"]);
        // The old file is untouched, and the new one now exists and wins.
        assert_eq!(std::fs::read_to_string(&legacy).unwrap(), old);
        std::fs::write(&legacy, "[sidebar]\npins = [\"/other\"]\n").unwrap();
        assert_eq!(State::load(&state, &legacy).sidebar.pins, ["/a", "/b"]);
    }

    #[test]
    fn unknown_keys_and_missing_sections_are_tolerated() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.toml");
        std::fs::write(
            &path,
            "future_option = true\n[sidebar]\npins = [\"/x\"]\nother = 1\n",
        )
        .unwrap();
        assert_eq!(State::load_from(&path).sidebar.pins, vec!["/x".to_string()]);
        std::fs::write(&path, "").unwrap();
        assert_eq!(State::load_from(&path), State::default());
    }
}
