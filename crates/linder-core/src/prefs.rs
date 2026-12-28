// SPDX-License-Identifier: GPL-3.0-or-later
//! The settings the user writes by hand in `settings.toml` (D-043, D-044).
//!
//! Every value is checked on its own: one that is wrong gives that value's default and an
//! [`Issue`] saying so, and the rest of the file still applies. Nothing here ever writes the
//! file; Linder's own data lives in [`crate::state`].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use toml::{Table, Value};

use crate::keys::{Action, Bindings};
use crate::listing::{ListingConfig, SortKey};
use crate::paths;

/// Narrowest and widest a column may be made by the settings.
pub const COLUMN_WIDTH_RANGE: std::ops::RangeInclusive<i64> = 160..=600;
/// Used when the settings say nothing.
pub const DEFAULT_COLUMN_WIDTH: i32 = 240;

/// Something in the file that was ignored or replaced by a default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    /// Where, like `view.sort`.
    pub path: String,
    /// What happened, in English (these are for the person editing the file).
    pub message: String,
}

impl Issue {
    pub fn new(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            message: message.into(),
        }
    }
}

impl std::fmt::Display for Issue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.path, self.message)
    }
}

/// Where the icons come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IconTheme {
    /// The bundled WhiteSur icons.
    #[default]
    Bundled,
    /// Whatever the system uses.
    System,
}

/// `[view]`: how folders are shown by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewPrefs {
    pub sort: SortKey,
    pub sort_descending: bool,
    pub folders_first: bool,
    pub show_hidden: bool,
    pub column_width: i32,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            view: ViewPrefs::default(),
            icon_theme: IconTheme::default(),
            terminal: None,
            restore_session: true,
            animations: true,
            keys: Bindings::default(),
        }
    }
}

impl Default for ViewPrefs {
    fn default() -> Self {
        Self {
            sort: SortKey::Name,
            sort_descending: false,
            folders_first: true,
            show_hidden: false,
            column_width: DEFAULT_COLUMN_WIDTH,
        }
    }
}

impl ViewPrefs {
    /// The listing configuration these preferences mean.
    pub fn listing_config(&self) -> ListingConfig {
        ListingConfig {
            show_hidden: self.show_hidden,
            folders_first: self.folders_first,
            sort: self.sort,
            descending: self.sort_descending,
        }
    }
}

/// Everything in `settings.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prefs {
    pub view: ViewPrefs,
    pub icon_theme: IconTheme,
    /// The terminal command, if set (it may carry arguments).
    pub terminal: Option<String>,
    /// Bring the tabs back at the next start (D-046).
    pub restore_session: bool,
    /// Short fades and gliding columns (D-063). GTK's own setting can turn them off too.
    pub animations: bool,
    pub keys: Bindings,
}

/// The result of reading the settings.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Loaded {
    pub prefs: Prefs,
    /// What was ignored or replaced. Empty when the file is fine.
    pub issues: Vec<Issue>,
}

/// What differs between two sets of preferences, to apply only what changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Changes {
    pub view: bool,
    pub icon_theme: bool,
    pub terminal: bool,
    pub keys: bool,
}

impl Changes {
    pub fn any(self) -> bool {
        self.view || self.icon_theme || self.terminal || self.keys
    }
}

/// What changed from `old` to `new`.
pub fn diff(old: &Prefs, new: &Prefs) -> Changes {
    Changes {
        view: old.view != new.view,
        icon_theme: old.icon_theme != new.icon_theme,
        terminal: old.terminal != new.terminal,
        keys: old.keys != new.keys,
    }
}

/// Where the settings file is.
pub fn default_path() -> PathBuf {
    paths::config_dir().join("settings.toml")
}

/// Reads the settings file. A missing file means the defaults, without complaint.
///
/// If the file cannot be read or is not valid TOML, `previous` (the settings in use) stays in
/// effect when there is one, because an editor may have saved half a file; at startup there is
/// none, and the defaults are used.
pub fn load(path: &Path, previous: Option<&Prefs>) -> Loaded {
    let keep = |issue: Issue| Loaded {
        prefs: previous.cloned().unwrap_or_default(),
        issues: vec![issue],
    };
    match std::fs::read_to_string(path) {
        Ok(text) => parse(&text, previous),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Loaded::default(),
        Err(e) => {
            tracing::debug!(error = %e, "settings read failure");
            keep(Issue::new("settings.toml", "the file could not be read"))
        }
    }
}

/// Checks the text of a settings file. See [`load`] for what `previous` means.
pub fn parse(text: &str, previous: Option<&Prefs>) -> Loaded {
    let table: Table = match text.parse() {
        Ok(table) => table,
        Err(e) => {
            let at = e
                .span()
                .map(|s| text[..s.start.min(text.len())].matches('\n').count() + 1);
            let line = at.map_or(String::new(), |l| format!(" (line {l})"));
            let what = if previous.is_some() {
                "the settings in use stay"
            } else {
                "the defaults are used"
            };
            return Loaded {
                prefs: previous.cloned().unwrap_or_default(),
                issues: vec![Issue::new(
                    "settings.toml",
                    format!("this is not valid TOML{line}; {what}"),
                )],
            };
        }
    };
    let mut issues = Vec::new();
    let mut prefs = Prefs::default();

    for (name, value) in &table {
        match name.as_str() {
            "view" => read_view(value, &mut prefs.view, &mut issues),
            "appearance" => read_appearance(value, &mut prefs, &mut issues),
            "terminal" => read_terminal(value, &mut prefs, &mut issues),
            "session" => read_session(value, &mut prefs, &mut issues),
            "keys" => read_keys(value, &mut prefs, previous, &mut issues),
            // Older versions kept the pinned folders here; they live in the state file now.
            "sidebar" => {}
            other => issues.push(Issue::new(other, "unknown section (ignored)")),
        }
    }
    // A rejected `[keys]` leaves what was in use.
    Loaded { prefs, issues }
}

/// The entries of a table section, or an issue if it is something else.
fn section<'a>(name: &str, value: &'a Value, issues: &mut Vec<Issue>) -> Option<&'a Table> {
    match value {
        Value::Table(table) => Some(table),
        _ => {
            issues.push(Issue::new(name, "this should be a [section] (ignored)"));
            None
        }
    }
}

fn read_view(value: &Value, view: &mut ViewPrefs, issues: &mut Vec<Issue>) {
    let Some(table) = section("view", value, issues) else {
        return;
    };
    for (key, value) in table {
        let path = format!("view.{key}");
        match key.as_str() {
            "sort" => match value.as_str() {
                Some("name") => view.sort = SortKey::Name,
                Some("kind") => view.sort = SortKey::Kind,
                Some("modified") => view.sort = SortKey::Modified,
                Some("size") => view.sort = SortKey::Size,
                _ => issues.push(Issue::new(
                    path,
                    "use \"name\", \"kind\", \"modified\" or \"size\" (default: \"name\")",
                )),
            },
            "sort_descending" => flag(value, &mut view.sort_descending, path, issues),
            "folders_first" => flag(value, &mut view.folders_first, path, issues),
            "show_hidden" => flag(value, &mut view.show_hidden, path, issues),
            "column_width" => match value
                .as_integer()
                .filter(|w| COLUMN_WIDTH_RANGE.contains(w))
            {
                Some(width) => view.column_width = width as i32,
                None => issues.push(Issue::new(
                    path,
                    format!(
                        "use a whole number from {} to {} (default: {DEFAULT_COLUMN_WIDTH})",
                        COLUMN_WIDTH_RANGE.start(),
                        COLUMN_WIDTH_RANGE.end()
                    ),
                )),
            },
            _ => issues.push(Issue::new(path, "unknown setting (ignored)")),
        }
    }
}

fn flag(value: &Value, slot: &mut bool, path: String, issues: &mut Vec<Issue>) {
    match value.as_bool() {
        Some(on) => *slot = on,
        None => issues.push(Issue::new(path, "use true or false (the default is used)")),
    }
}

fn read_appearance(value: &Value, prefs: &mut Prefs, issues: &mut Vec<Issue>) {
    let Some(table) = section("appearance", value, issues) else {
        return;
    };
    for (key, value) in table {
        let path = format!("appearance.{key}");
        match (key.as_str(), value.as_str()) {
            ("animations", _) => flag(value, &mut prefs.animations, path, issues),
            ("icon_theme", Some("bundled")) => prefs.icon_theme = IconTheme::Bundled,
            ("icon_theme", Some("system")) => prefs.icon_theme = IconTheme::System,
            ("icon_theme", _) => issues.push(Issue::new(
                path,
                "use \"bundled\" or \"system\" (default: \"bundled\")",
            )),
            _ => issues.push(Issue::new(path, "unknown setting (ignored)")),
        }
    }
}

fn read_terminal(value: &Value, prefs: &mut Prefs, issues: &mut Vec<Issue>) {
    let Some(table) = section("terminal", value, issues) else {
        return;
    };
    for (key, value) in table {
        let path = format!("terminal.{key}");
        if key != "command" {
            issues.push(Issue::new(path, "unknown setting (ignored)"));
            continue;
        }
        match value.as_str().map(str::trim) {
            Some("") => {}
            Some(command) if command.len() <= 300 => prefs.terminal = Some(command.to_owned()),
            _ => issues.push(Issue::new(
                path,
                "use a command such as \"kitty\" (the terminal is looked for instead)",
            )),
        }
    }
}

fn read_session(value: &Value, prefs: &mut Prefs, issues: &mut Vec<Issue>) {
    let Some(table) = section("session", value, issues) else {
        return;
    };
    for (key, value) in table {
        let path = format!("session.{key}");
        match (key.as_str(), value.as_bool()) {
            ("restore", Some(on)) => prefs.restore_session = on,
            ("restore", None) => issues.push(Issue::new(path, "use true or false (default: true)")),
            _ => issues.push(Issue::new(path, "unknown setting (ignored)")),
        }
    }
}

fn read_keys(value: &Value, prefs: &mut Prefs, previous: Option<&Prefs>, issues: &mut Vec<Issue>) {
    let Some(table) = section("keys", value, issues) else {
        return;
    };
    let mut raw = BTreeMap::new();
    let mut problems = Vec::new();
    for (name, value) in table {
        let texts: Option<Vec<String>> = match value {
            Value::String(one) => Some(vec![one.clone()]),
            Value::Array(items) => items
                .iter()
                .map(|v| v.as_str().map(str::to_owned))
                .collect(),
            _ => None,
        };
        match texts {
            Some(texts) => {
                raw.insert(name.clone(), texts);
            }
            None => problems.push(Issue::new(
                format!("keys.{name}"),
                "use a key like \"F2\" or a list of keys (the key bindings were not changed)",
            )),
        }
    }
    let built = if problems.is_empty() {
        Bindings::build(&raw)
    } else {
        Err(problems)
    };
    match built {
        Ok(bindings) => prefs.keys = bindings,
        Err(found) => {
            // One consistent set: the one in use, or the defaults at startup.
            prefs.keys = previous.map(|p| p.keys.clone()).unwrap_or_default();
            issues.extend(found);
        }
    }
}

/// A settings file with every option written out and commented, which is also what "Settings
/// File…" creates. With the `#` of the assignments removed it means the defaults.
pub fn template() -> String {
    let d = ViewPrefs::default();
    let mut text = String::from(
        "# Linder settings.\n\
         # Edit and save: changes apply at once. Remove the leading # to change a value.\n\
         # A value that is wrong is ignored (its default is used) and the app tells you.\n\n\
         [view]\n",
    );
    text.push_str(&format!(
        "# sort = \"name\"            # name, kind, modified or size\n\
         # sort_descending = {}\n\
         # folders_first = {}\n\
         # show_hidden = {}\n\
         # column_width = {}         # {} to {}\n\n",
        d.sort_descending,
        d.folders_first,
        d.show_hidden,
        d.column_width,
        COLUMN_WIDTH_RANGE.start(),
        COLUMN_WIDTH_RANGE.end()
    ));
    text.push_str(
        "[appearance]\n# icon_theme = \"bundled\"    # bundled (WhiteSur) or system\n\
         # animations = true           # fades and gliding columns\n\n\
         [terminal]\n# command = \"kitty\"          # used by Open in Terminal; arguments are allowed\n\n\
         [session]\n# restore = true            # bring the tabs back at the next start\n\n\
         [keys]\n# Each action takes a key or a list of keys, like \"<Ctrl>r\" or [\"F2\", \"<Ctrl>r\"].\n\
         # Up, Down and type-ahead are not configurable. Wrong or clashing keys leave the bindings as they were.\n",
    );
    for action in Action::ALL {
        let keys: Vec<String> = action
            .defaults()
            .iter()
            .map(|k| format!("\"{k}\""))
            .collect();
        let value = if keys.len() == 1 {
            keys[0].clone()
        } else {
            format!("[{}]", keys.join(", "))
        };
        text.push_str(&format!("# {} = {value}\n", action.name()));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issues_of(text: &str) -> Vec<String> {
        parse(text, None)
            .issues
            .into_iter()
            .map(|i| i.path)
            .collect()
    }

    #[test]
    fn an_empty_or_missing_file_means_the_defaults() {
        assert_eq!(parse("", None), Loaded::default());
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(
            load(&tmp.path().join("settings.toml"), None),
            Loaded::default()
        );
    }

    #[test]
    fn good_values_are_applied() {
        let loaded = parse(
            "[view]\nsort = \"size\"\nsort_descending = true\nfolders_first = false\n\
             show_hidden = true\ncolumn_width = 300\n[appearance]\nicon_theme = \"system\"\n\
             [terminal]\ncommand = \" foot --server \"\n[keys]\nrename = \"<Ctrl>r\"\n",
            None,
        );
        assert!(loaded.issues.is_empty(), "{:?}", loaded.issues);
        let p = loaded.prefs;
        assert_eq!(p.view.sort, SortKey::Size);
        assert!(p.view.sort_descending && !p.view.folders_first && p.view.show_hidden);
        assert_eq!(p.view.column_width, 300);
        assert_eq!(p.icon_theme, IconTheme::System);
        assert_eq!(p.terminal.as_deref(), Some("foot --server"));
        assert_eq!(p.keys.keys(Action::Rename).len(), 1);
    }

    #[test]
    fn each_wrong_value_falls_back_alone() {
        let text = "[view]\nsort = \"colour\"\nshow_hidden = \"yes\"\ncolumn_width = 5000\n\
                    folders_first = false\n[appearance]\nicon_theme = 3\n";
        let loaded = parse(text, None);
        assert_eq!(
            issues_of(text),
            [
                "appearance.icon_theme",
                "view.column_width",
                "view.show_hidden",
                "view.sort"
            ]
        );
        // The one good value still applies; every wrong one is at its default.
        assert!(!loaded.prefs.view.folders_first);
        assert_eq!(loaded.prefs.view.sort, SortKey::Name);
        assert!(!loaded.prefs.view.show_hidden);
        assert_eq!(loaded.prefs.view.column_width, DEFAULT_COLUMN_WIDTH);
        assert_eq!(loaded.prefs.icon_theme, IconTheme::Bundled);
    }

    #[test]
    fn unknown_names_are_reported_and_ignored() {
        let text = "[view]\nshow_hiden = true\n[mystery]\nx = 1\n[sidebar]\npins = []\n";
        assert_eq!(issues_of(text), ["mystery", "view.show_hiden"]);
        assert_eq!(parse(text, None).prefs, Prefs::default());
        assert_eq!(issues_of("view = 3\nkeys = \"F2\"\n"), ["keys", "view"]);
    }

    #[test]
    fn a_syntax_error_keeps_what_is_in_use_and_defaults_at_startup() {
        let in_use = parse("[view]\nsort = \"size\"\n", None).prefs;
        let broken = "[view\nsort = ";
        let startup = parse(broken, None);
        assert_eq!(startup.prefs, Prefs::default());
        assert_eq!(startup.issues.len(), 1);
        assert!(
            startup.issues[0].message.contains("line 1"),
            "{:?}",
            startup.issues
        );
        let reload = parse(broken, Some(&in_use));
        assert_eq!(reload.prefs, in_use);
        assert!(reload.issues[0].message.contains("stay"));
    }

    #[test]
    fn a_bad_keys_section_changes_no_bindings() {
        let in_use = parse("[keys]\nrename = \"F3\"\n", None).prefs;
        let text = "[keys]\nrename = \"F4\"\ncopy = \"<Ctrl>x\"\n";
        let reload = parse(text, Some(&in_use));
        assert_eq!(reload.prefs.keys, in_use.keys);
        assert!(reload.issues.iter().any(|i| i.path == "keys.cut"));
        assert_eq!(parse(text, None).prefs.keys, Bindings::default());
    }

    #[test]
    fn changes_are_found_per_group() {
        let old = Prefs::default();
        let mut new = old.clone();
        assert!(!diff(&old, &new).any());
        new.view.show_hidden = true;
        new.terminal = Some("foot".into());
        let changes = diff(&old, &new);
        assert!(changes.view && changes.terminal && !changes.icon_theme && !changes.keys);
    }

    #[test]
    fn the_template_means_the_defaults_and_each_line_is_valid_when_uncommented() {
        let template = template();
        assert_eq!(parse(&template, None), Loaded::default());
        let uncommented: String = template
            .lines()
            .map(|line| match line.strip_prefix("# ") {
                Some(rest) if rest.contains(" = ") => format!("{rest}\n"),
                _ => format!("{line}\n"),
            })
            .collect();
        let loaded = parse(&uncommented, None);
        assert!(loaded.issues.is_empty(), "{:?}", loaded.issues);
        // The example command is the only line whose value is not the default.
        assert_eq!(
            loaded.prefs,
            Prefs {
                terminal: Some("kitty".into()),
                ..Prefs::default()
            }
        );
    }

    #[test]
    fn animations_are_on_unless_switched_off() {
        assert!(parse("", None).prefs.animations);
        assert!(
            !parse("[appearance]\nanimations = false\n", None)
                .prefs
                .animations
        );
        assert_eq!(
            issues_of("[appearance]\nanimations = 2\n"),
            ["appearance.animations"]
        );
    }
}
