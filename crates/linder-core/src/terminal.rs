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

/// The command to run: `$LINDER_TERMINAL`, else the `configured` one (from the settings), else
/// `$TERMINAL`, else the first known terminal on `$PATH`. A variable may carry arguments, separated by spaces. The terminal is started with
/// the folder as its working directory.
pub fn command(
    env: impl Fn(&str) -> Option<OsString>,
    configured: Option<&str>,
) -> Option<Vec<OsString>> {
    let words = |text: Option<String>| -> Vec<OsString> {
        text.map(|v| v.split_whitespace().map(OsString::from).collect())
            .unwrap_or_default()
    };
    let from_env = |name: &str| words(env(name).and_then(|v| v.into_string().ok()));
    for found in [
        from_env("LINDER_TERMINAL"),
        words(configured.map(str::to_owned)),
        from_env("TERMINAL"),
    ] {
        if !found.is_empty() {
            return Some(found);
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

/// The command that runs `program` inside the terminal `command`. Terminals disagree on how
/// the program is introduced; unknown ones get the widespread `-e`.
pub fn run_in(command: &[OsString], program: Vec<OsString>) -> Vec<OsString> {
    let name = command
        .first()
        .and_then(|first| Path::new(first).file_name())
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let separator: &[&str] = match name {
        "kitty" | "foot" => &[],
        "wezterm" => &["start", "--"],
        "gnome-terminal" => &["--"],
        _ => &["-e"],
    };
    let mut full = command.to_vec();
    full.extend(separator.iter().map(OsString::from));
    full.extend(program);
    full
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
        assert_eq!(
            command(env, None),
            Some(vec!["foot".into(), "--server".into()])
        );
        // The setting comes before $TERMINAL but after $LINDER_TERMINAL.
        assert_eq!(command(env, Some("wezterm")), Some(vec!["wezterm".into()]));
        let only_setting = |_: &str| None;
        assert_eq!(
            command(only_setting, Some("kitty -1")),
            Some(vec!["kitty".into(), "-1".into()])
        );
    }

    #[test]
    fn programs_are_introduced_the_way_each_terminal_expects() {
        let run = |terminal: &str| run_in(&[terminal.into()], vec!["nvim".into(), "a b".into()]);
        assert_eq!(run("/usr/bin/kitty"), ["/usr/bin/kitty", "nvim", "a b"]);
        assert_eq!(run("alacritty"), ["alacritty", "-e", "nvim", "a b"]);
        assert_eq!(run("wezterm"), ["wezterm", "start", "--", "nvim", "a b"]);
    }

    #[test]
    fn known_terminals_are_found_on_the_path_in_order() {
        let tmp = tempfile::tempdir().unwrap();
        for name in ["xterm", "kitty"] {
            std::fs::write(tmp.path().join(name), "").unwrap();
        }
        let path = tmp.path().as_os_str().to_owned();
        let env = |name: &str| (name == "PATH").then(|| path.clone());
        assert_eq!(command(env, None), Some(vec!["kitty".into()]));
        assert_eq!(command(|_| None, None), None);
    }
}
