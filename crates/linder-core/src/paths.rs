// SPDX-License-Identifier: GPL-3.0-or-later
//! XDG base-directory helpers (config, state, logs).
//!
//! Pure `std`: no glib. Relative values in `XDG_*` variables are ignored, as the XDG
//! base-directory specification requires.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::APP_ID;
use crate::location::Location;

/// The user's home directory (`$HOME`), falling back to `/` if unset or relative.
pub fn home_dir() -> PathBuf {
    home_from(&|k| std::env::var_os(k))
}

/// The user's cache directory, `$XDG_CACHE_HOME` (shared with other programs; not the app's own
/// subfolder, because the thumbnail cache is shared between file managers).
pub fn cache_home() -> PathBuf {
    let env = |k: &str| std::env::var_os(k);
    match env("XDG_CACHE_HOME") {
        Some(v) if Path::new(&v).is_absolute() => PathBuf::from(v),
        _ => home_from(&env).join(".cache"),
    }
}

/// `$XDG_DATA_HOME`, where the user's own services and applications are registered.
pub fn data_home() -> PathBuf {
    let env = |k: &str| std::env::var_os(k);
    match env("XDG_DATA_HOME") {
        Some(v) if Path::new(&v).is_absolute() => PathBuf::from(v),
        _ => home_from(&env).join(".local/share"),
    }
}

/// `$XDG_CONFIG_HOME` itself, for the configuration of other components.
pub fn config_home() -> PathBuf {
    let env = |k: &str| std::env::var_os(k);
    match env("XDG_CONFIG_HOME") {
        Some(v) if Path::new(&v).is_absolute() => PathBuf::from(v),
        _ => home_from(&env).join(".config"),
    }
}

/// Directory for settings: `$XDG_CONFIG_HOME/<app-id>/`.
pub fn config_dir() -> PathBuf {
    app_dir(&|k| std::env::var_os(k), "XDG_CONFIG_HOME", ".config")
}

/// Directory for state (per-folder view state, window state): `$XDG_STATE_HOME/<app-id>/`.
pub fn state_dir() -> PathBuf {
    app_dir(&|k| std::env::var_os(k), "XDG_STATE_HOME", ".local/state")
}

/// Directory for log files: `$XDG_STATE_HOME/<app-id>/logs/`.
pub fn logs_dir() -> PathBuf {
    state_dir().join("logs")
}

/// The standard folders the sidebar offers under Favorites.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FavoriteKind {
    /// The home folder.
    Home,
    /// The desktop folder.
    Desktop,
    /// The documents folder.
    Documents,
    /// The downloads folder.
    Downloads,
    /// The pictures folder.
    Pictures,
    /// The music folder.
    Music,
    /// The videos folder.
    Videos,
}

/// A standard folder and where it is on this system. The folder may not exist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Favorite {
    /// Which standard folder this is.
    pub kind: FavoriteKind,
    /// Its location.
    pub location: Location,
}

/// The standard folders for this user: home plus the entries of `user-dirs.dirs`
/// (falling back to the usual English names). Folders that the user disabled by pointing them
/// at the home folder are left out. Existence is not checked here.
pub fn favorites() -> Vec<Favorite> {
    let env = |k: &str| std::env::var_os(k);
    let user_dirs = std::fs::read_to_string(app_free_config_dir(&env).join("user-dirs.dirs")).ok();
    favorites_from(&env, user_dirs.as_deref())
}

/// `$XDG_CONFIG_HOME` (not the app's subfolder), where `user-dirs.dirs` lives.
fn app_free_config_dir(env: Env<'_>) -> PathBuf {
    match env("XDG_CONFIG_HOME") {
        Some(v) if Path::new(&v).is_absolute() => PathBuf::from(v),
        _ => home_from(env).join(".config"),
    }
}

fn favorites_from(env: Env<'_>, user_dirs: Option<&str>) -> Vec<Favorite> {
    let home = home_from(env);
    let configured = |key: &str, default: &str| -> PathBuf {
        user_dirs
            .and_then(|text| user_dir_entry(text, key, &home))
            .unwrap_or_else(|| home.join(default))
    };
    let mut out = vec![Favorite {
        kind: FavoriteKind::Home,
        location: Location::local(&home),
    }];
    for (kind, key, default) in [
        (FavoriteKind::Desktop, "XDG_DESKTOP_DIR", "Desktop"),
        (FavoriteKind::Documents, "XDG_DOCUMENTS_DIR", "Documents"),
        (FavoriteKind::Downloads, "XDG_DOWNLOAD_DIR", "Downloads"),
        (FavoriteKind::Pictures, "XDG_PICTURES_DIR", "Pictures"),
        (FavoriteKind::Music, "XDG_MUSIC_DIR", "Music"),
        (FavoriteKind::Videos, "XDG_VIDEOS_DIR", "Videos"),
    ] {
        let path = configured(key, default);
        // The spec disables a folder by pointing it at $HOME.
        if path != home {
            out.push(Favorite {
                kind,
                location: Location::local(path),
            });
        }
    }
    out
}

/// Reads `key="$HOME/Something"` from the text of `user-dirs.dirs`.
fn user_dir_entry(text: &str, key: &str, home: &Path) -> Option<PathBuf> {
    let line = text.lines().map(str::trim).find(|l| {
        l.strip_prefix(key)
            .is_some_and(|rest| rest.starts_with('='))
    })?;
    let value = line[key.len() + 1..].trim().trim_matches('"');
    let path = match value.strip_prefix("$HOME") {
        Some(rest) => PathBuf::from(format!("{}{}", home.display(), rest)),
        None => PathBuf::from(value),
    };
    path.is_absolute()
        .then(|| PathBuf::from(path.to_string_lossy().trim_end_matches('/')))
}

type Env<'a> = &'a dyn Fn(&str) -> Option<OsString>;

fn home_from(env: Env<'_>) -> PathBuf {
    match env("HOME") {
        Some(h) if Path::new(&h).is_absolute() => PathBuf::from(h),
        _ => PathBuf::from("/"),
    }
}

fn app_dir(env: Env<'_>, var: &str, fallback: &str) -> PathBuf {
    let base = match env(var) {
        Some(v) if Path::new(&v).is_absolute() => PathBuf::from(v),
        _ => home_from(env).join(fallback),
    };
    base.join(APP_ID)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_of<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |k| {
            pairs
                .iter()
                .find(|(key, _)| *key == k)
                .map(|(_, v)| OsString::from(v))
        }
    }

    #[test]
    fn uses_xdg_variable_when_absolute() {
        let env = env_of(&[("HOME", "/home/u"), ("XDG_STATE_HOME", "/data/state")]);
        assert_eq!(
            app_dir(&env, "XDG_STATE_HOME", ".local/state"),
            PathBuf::from("/data/state").join(APP_ID)
        );
    }

    #[test]
    fn ignores_relative_xdg_variable() {
        let env = env_of(&[("HOME", "/home/u"), ("XDG_STATE_HOME", "relative/dir")]);
        assert_eq!(
            app_dir(&env, "XDG_STATE_HOME", ".local/state"),
            PathBuf::from("/home/u/.local/state").join(APP_ID)
        );
    }

    #[test]
    fn falls_back_to_home() {
        let env = env_of(&[("HOME", "/home/u")]);
        assert_eq!(
            app_dir(&env, "XDG_CONFIG_HOME", ".config"),
            PathBuf::from("/home/u/.config").join(APP_ID)
        );
    }

    #[test]
    fn favorites_use_user_dirs_and_skip_disabled_folders() {
        let env = env_of(&[("HOME", "/home/u")]);
        let file = "# comment\nXDG_DESKTOP_DIR=\"$HOME/Skrivbord\"\nXDG_DOWNLOAD_DIR=\"$HOME/\"\n\
                    XDG_MUSIC_DIR=\"/mnt/music\"\n";
        let favorites = favorites_from(&env, Some(file));
        let find = |kind| {
            favorites
                .iter()
                .find(|f| f.kind == kind)
                .map(|f| f.location.clone())
        };
        assert_eq!(find(FavoriteKind::Home), Some(Location::local("/home/u")));
        assert_eq!(
            find(FavoriteKind::Desktop),
            Some(Location::local("/home/u/Skrivbord"))
        );
        assert_eq!(
            find(FavoriteKind::Downloads),
            None,
            "pointing at $HOME disables it"
        );
        assert_eq!(
            find(FavoriteKind::Music),
            Some(Location::local("/mnt/music"))
        );
        assert_eq!(
            find(FavoriteKind::Documents),
            Some(Location::local("/home/u/Documents"))
        );
    }

    #[test]
    fn favorites_default_to_the_usual_names_without_a_user_dirs_file() {
        let favorites = favorites_from(&env_of(&[("HOME", "/home/u")]), None);
        assert_eq!(favorites.len(), 7);
        assert_eq!(favorites[6].location, Location::local("/home/u/Videos"));
    }

    #[test]
    fn home_falls_back_to_root_when_unset_or_relative() {
        assert_eq!(home_from(&env_of(&[])), PathBuf::from("/"));
        assert_eq!(home_from(&env_of(&[("HOME", "rel")])), PathBuf::from("/"));
    }
}
