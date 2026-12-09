// SPDX-License-Identifier: GPL-3.0-or-later
//! XDG base-directory helpers (config, state, logs).
//!
//! Pure `std`: no glib. Relative values in `XDG_*` variables are ignored, as the XDG
//! base-directory specification requires.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::APP_ID;

/// The user's home directory (`$HOME`), falling back to `/` if unset or relative.
pub fn home_dir() -> PathBuf {
    home_from(&|k| std::env::var_os(k))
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
    fn home_falls_back_to_root_when_unset_or_relative() {
        assert_eq!(home_from(&env_of(&[])), PathBuf::from("/"));
        assert_eq!(home_from(&env_of(&[("HOME", "rel")])), PathBuf::from("/"));
    }
}
