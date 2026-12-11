// SPDX-License-Identifier: GPL-3.0-or-later
//! Settings stored as TOML in the XDG config directory.
//!
//! Version 0.0.3 only stores the sidebar's pinned folders; the rest of the settings arrive in
//! 0.0.7. The file is tiny, so it is read once at startup and written when the user changes
//! something, with plain blocking I/O. A file that cannot be understood is moved aside
//! (`settings.toml.bad`) and defaults are used, so a typo never stops the app from starting
//! and never gets silently overwritten.
//!
//! Known limitation: keys this version does not know are dropped when the file is saved.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::location::Location;
use crate::paths;

/// Everything stored in `settings.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Sidebar preferences.
    pub sidebar: SidebarSettings,
}

/// Sidebar preferences.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SidebarSettings {
    /// Folders the user pinned, as absolute paths. Only paths that are valid UTF-8 can be
    /// pinned, because TOML strings are UTF-8.
    pub pins: Vec<String>,
}

impl Settings {
    /// Where the settings file lives.
    pub fn default_path() -> PathBuf {
        paths::config_dir().join("settings.toml")
    }

    /// Loads the settings from `path`. A missing file gives the defaults; an unreadable or
    /// malformed one is moved aside and gives the defaults.
    pub fn load_from(path: &Path) -> Settings {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Settings::default(),
            Err(e) => {
                tracing::warn!(kind = ?CoreError::from(e).kind(), "could not read the settings file");
                return Settings::default();
            }
        };
        match toml::from_str(&text) {
            Ok(settings) => settings,
            Err(e) => {
                let aside = path.with_extension("toml.bad");
                tracing::warn!(
                    "the settings file is malformed; moving it aside and using defaults"
                );
                tracing::debug!(error = %e, aside = ?aside, "settings parse failure");
                if let Err(e) = std::fs::rename(path, &aside) {
                    tracing::warn!(kind = ?CoreError::from(e).kind(), "could not move the malformed settings file aside");
                }
                Settings::default()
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
        let mut s = Settings::default();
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
        let mut s = Settings::default();
        assert!(!s.add_pin(&Location::trash()));
        let odd = Location::local("/tmp").child(std::ffi::OsStr::from_bytes(b"fo\xffo"));
        assert!(!s.add_pin(&odd));
        assert!(s.sidebar.pins.is_empty());
    }

    #[test]
    fn settings_round_trip_through_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/settings.toml");
        let mut s = Settings::default();
        s.add_pin(&loc("/a"));
        s.add_pin(&loc("/b c"));
        s.save_to(&path).unwrap();
        assert_eq!(Settings::load_from(&path), s);
        assert!(!path.with_extension("toml.tmp").exists());
    }

    #[test]
    fn a_missing_file_gives_the_defaults() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            Settings::load_from(&dir.path().join("none.toml")),
            Settings::default()
        );
    }

    #[test]
    fn a_malformed_file_is_moved_aside() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        std::fs::write(&path, "this is [not valid toml").unwrap();
        assert_eq!(Settings::load_from(&path), Settings::default());
        assert!(!path.exists());
        assert!(dir.path().join("settings.toml.bad").exists());
    }

    #[test]
    fn unknown_keys_and_missing_sections_are_tolerated() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        std::fs::write(
            &path,
            "future_option = true\n[sidebar]\npins = [\"/x\"]\nother = 1\n",
        )
        .unwrap();
        assert_eq!(
            Settings::load_from(&path).sidebar.pins,
            vec!["/x".to_string()]
        );
        std::fs::write(&path, "").unwrap();
        assert_eq!(Settings::load_from(&path), Settings::default());
    }
}
