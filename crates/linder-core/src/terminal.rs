// SPDX-License-Identifier: GPL-3.0-or-later
//! Which terminal "Open in Terminal" starts (D-036).

use std::ffi::OsString;
use std::path::Path;

/// Tried in this order when no environment variable names a terminal.
const KNOWN: [&str; 7] = [
    "kitty",
    "foot",
    "alacritty",
    "wezterm",
    "konsole",
    "gnome-terminal",
    "xterm",
];

/// The command to run: `$LINDER_TERMINAL`, else `$TERMINAL`, else the first known terminal on
/// `$PATH`. A variable may carry arguments, separated by spaces. The terminal is started with
/// the folder as its working directory.
pub fn command(env: impl Fn(&str) -> Option<OsString>) -> Option<Vec<OsString>> {
    for variable in ["LINDER_TERMINAL", "TERMINAL"] {
        let words: Vec<OsString> = env(variable)
            .and_then(|v| v.into_string().ok())
            .map(|v| v.split_whitespace().map(OsString::from).collect())
            .unwrap_or_default();
        if !words.is_empty() {
            return Some(words);
        }
    }
    let path = env("PATH")?;
    let on_path =
        |name: &str| std::env::split_paths(&path).any(|d| Path::new(&d).join(name).is_file());
    KNOWN
        .iter()
        .find(|name| on_path(name))
        .map(|name| vec![OsString::from(name)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_variables_come_before_the_search() {
        let env = |name: &str| match name {
            "LINDER_TERMINAL" => Some(OsString::from("  ")),
            "TERMINAL" => Some(OsString::from("foot --server")),
            _ => None,
        };
        assert_eq!(command(env), Some(vec!["foot".into(), "--server".into()]));
    }

    #[test]
    fn known_terminals_are_found_on_the_path_in_order() {
        let tmp = tempfile::tempdir().unwrap();
        for name in ["xterm", "kitty"] {
            std::fs::write(tmp.path().join(name), "").unwrap();
        }
        let path = tmp.path().as_os_str().to_owned();
        let env = |name: &str| (name == "PATH").then(|| path.clone());
        assert_eq!(command(env), Some(vec!["kitty".into()]));
        assert_eq!(command(|_| None), None);
    }
}
