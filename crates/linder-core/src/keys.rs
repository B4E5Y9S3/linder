// SPDX-License-Identifier: GPL-3.0-or-later
//! Key bindings: the actions that can be bound, their defaults (D-015), and checking a
//! user's `[keys]` table (D-044). Turning a key press into an [`Accel`] is the toolkit's job.

use std::collections::BTreeMap;

use crate::prefs::Issue;

/// Something a key can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Action {
    ColumnNext,
    ColumnPrevious,
    Back,
    Forward,
    Open,
    Rename,
    Trash,
    DeletePermanently,
    NewFolder,
    Copy,
    Cut,
    Paste,
    Duplicate,
    ToggleHidden,
    ContextMenu,
    NewTab,
    CloseTab,
    NextTab,
    PreviousTab,
    /// Jump to the tab with this number, 1 to 9.
    GoToTab(u8),
    /// Move the focus between the sidebar and the folder columns.
    SwitchPane,
    /// Type a path in the path bar.
    EditLocation,
    /// Look at the selected files without opening them.
    QuickLook,
    /// Take the last file operation back.
    Undo,
    /// Do what was undone again.
    Redo,
    /// Look for files by name.
    Search,
}

impl Action {
    /// Every action, in the order conflicts are reported.
    pub const ALL: [Action; 34] = [
        Action::ColumnNext,
        Action::ColumnPrevious,
        Action::Back,
        Action::Forward,
        Action::Open,
        Action::Rename,
        Action::Trash,
        Action::DeletePermanently,
        Action::NewFolder,
        Action::Copy,
        Action::Cut,
        Action::Paste,
        Action::Duplicate,
        Action::ToggleHidden,
        Action::ContextMenu,
        Action::NewTab,
        Action::CloseTab,
        Action::NextTab,
        Action::PreviousTab,
        Action::GoToTab(1),
        Action::GoToTab(2),
        Action::GoToTab(3),
        Action::GoToTab(4),
        Action::GoToTab(5),
        Action::GoToTab(6),
        Action::GoToTab(7),
        Action::GoToTab(8),
        Action::GoToTab(9),
        Action::SwitchPane,
        Action::EditLocation,
        Action::QuickLook,
        Action::Undo,
        Action::Redo,
        Action::Search,
    ];

    /// The name used in `settings.toml`.
    pub fn name(self) -> &'static str {
        match self {
            Self::ColumnNext => "column_next",
            Self::ColumnPrevious => "column_previous",
            Self::Back => "back",
            Self::Forward => "forward",
            Self::Open => "open",
            Self::Rename => "rename",
            Self::Trash => "trash",
            Self::DeletePermanently => "delete_permanently",
            Self::NewFolder => "new_folder",
            Self::Copy => "copy",
            Self::Cut => "cut",
            Self::Paste => "paste",
            Self::Duplicate => "duplicate",
            Self::ToggleHidden => "toggle_hidden",
            Self::ContextMenu => "context_menu",
            Self::NewTab => "new_tab",
            Self::CloseTab => "close_tab",
            Self::NextTab => "next_tab",
            Self::PreviousTab => "previous_tab",
            Self::SwitchPane => "switch_pane",
            Self::EditLocation => "edit_location",
            Self::QuickLook => "quick_look",
            Self::Undo => "undo",
            Self::Redo => "redo",
            Self::Search => "search",
            Self::GoToTab(n) => {
                const NAMES: [&str; 9] = [
                    "tab_1", "tab_2", "tab_3", "tab_4", "tab_5", "tab_6", "tab_7", "tab_8", "tab_9",
                ];
                NAMES[usize::from(n.clamp(1, 9)) - 1]
            }
        }
    }

    /// Whether the window, not the folder view, carries this action out.
    pub fn is_window_level(self) -> bool {
        matches!(
            self,
            Self::NewTab
                | Self::CloseTab
                | Self::NextTab
                | Self::PreviousTab
                | Self::GoToTab(_)
                | Self::SwitchPane
                | Self::EditLocation
                | Self::Undo
                | Self::Redo
                | Self::Search
        )
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.name() == name)
    }

    /// The keys used when the user has not chosen any.
    pub fn defaults(self) -> &'static [&'static str] {
        match self {
            Self::ColumnNext => &["Right"],
            Self::ColumnPrevious => &["Left"],
            Self::Back => &["<Alt>Left"],
            Self::Forward => &["<Alt>Right"],
            Self::Open => &["Return"],
            Self::Rename => &["F2"],
            Self::Trash => &["Delete"],
            Self::DeletePermanently => &["<Shift>Delete"],
            Self::NewFolder => &["<Ctrl><Shift>n"],
            Self::Copy => &["<Ctrl>c"],
            Self::Cut => &["<Ctrl>x"],
            Self::Paste => &["<Ctrl>v"],
            Self::Duplicate => &["<Ctrl>d"],
            Self::ToggleHidden => &["<Ctrl>h"],
            Self::ContextMenu => &["Menu", "<Shift>F10"],
            Self::NewTab => &["<Ctrl>t"],
            Self::CloseTab => &["<Ctrl>w"],
            Self::NextTab => &["<Ctrl>Tab", "<Ctrl>Page_Down"],
            Self::PreviousTab => &["<Ctrl><Shift>Tab", "<Ctrl>Page_Up"],
            Self::SwitchPane => &["F6"],
            Self::EditLocation => &["<Ctrl>l"],
            Self::QuickLook => &["space"],
            Self::Undo => &["<Ctrl>z"],
            Self::Redo => &["<Ctrl><Shift>z"],
            Self::Search => &["<Ctrl>f"],
            Self::GoToTab(n) => {
                const KEYS: [&str; 9] = [
                    "<Alt>1", "<Alt>2", "<Alt>3", "<Alt>4", "<Alt>5", "<Alt>6", "<Alt>7", "<Alt>8",
                    "<Alt>9",
                ];
                std::slice::from_ref(&KEYS[usize::from(n.clamp(1, 9)) - 1])
            }
        }
    }
}

/// A key with modifiers, like `<Ctrl><Shift>n`.
#[derive(Debug, Clone)]
pub struct Accel {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    /// The Super (logo) key.
    pub logo: bool,
    /// The key as written, in GDK's spelling (`Delete`, `F2`, `n`).
    pub key: String,
}

impl Accel {
    /// Compared without regard to case, so `<ctrl>N` and `<Ctrl>n` are the same key.
    fn identity(&self) -> (bool, bool, bool, bool, String) {
        (
            self.ctrl,
            self.shift,
            self.alt,
            self.logo,
            self.key.to_lowercase(),
        )
    }

    /// The lowercase name of the key, for matching.
    pub fn key_lower(&self) -> String {
        self.key.to_lowercase()
    }
}

impl PartialEq for Accel {
    fn eq(&self, other: &Self) -> bool {
        self.identity() == other.identity()
    }
}

impl Eq for Accel {}

impl std::fmt::Display for Accel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (on, name) in [
            (self.ctrl, "<Ctrl>"),
            (self.shift, "<Shift>"),
            (self.alt, "<Alt>"),
            (self.logo, "<Super>"),
        ] {
            if on {
                f.write_str(name)?;
            }
        }
        f.write_str(&self.key)
    }
}

/// Reads `<Ctrl><Shift>n` and the like. Modifier names are not case sensitive.
pub fn parse_accel(text: &str) -> Result<Accel, String> {
    let mut rest = text.trim();
    let mut accel = Accel {
        ctrl: false,
        shift: false,
        alt: false,
        logo: false,
        key: String::new(),
    };
    while let Some(after) = rest.strip_prefix('<') {
        let Some((name, tail)) = after.split_once('>') else {
            return Err("a “<” without a closing “>”".to_owned());
        };
        match name.to_lowercase().as_str() {
            "ctrl" | "control" | "primary" => accel.ctrl = true,
            "shift" => accel.shift = true,
            "alt" => accel.alt = true,
            "super" | "meta" | "mod4" => accel.logo = true,
            other => return Err(format!("unknown modifier “{other}”")),
        }
        rest = tail;
    }
    if rest.is_empty() {
        return Err("no key after the modifiers".to_owned());
    }
    if rest.contains(['<', '>', ' ']) {
        return Err(format!("“{rest}” is not a key name"));
    }
    accel.key = rest.to_owned();
    Ok(accel)
}

/// Which key does what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bindings {
    bindings: Vec<(Action, Vec<Accel>)>,
}

impl Default for Bindings {
    fn default() -> Self {
        let bindings = Action::ALL
            .into_iter()
            .map(|action| {
                let keys = action
                    .defaults()
                    .iter()
                    .map(|k| parse_accel(k).expect("default keys are valid"))
                    .collect();
                (action, keys)
            })
            .collect();
        Self { bindings }
    }
}

impl Bindings {
    /// The action bound to `accel`, if any.
    pub fn action_for(&self, accel: &Accel) -> Option<Action> {
        self.bindings
            .iter()
            .find(|(_, keys)| keys.contains(accel))
            .map(|(action, _)| *action)
    }

    /// The keys of an action.
    pub fn keys(&self, action: Action) -> &[Accel] {
        self.bindings
            .iter()
            .find(|(a, _)| *a == action)
            .map_or(&[], |(_, keys)| keys)
    }

    /// Every accelerator in use, for checking that the toolkit knows each key name.
    pub fn all_accels(&self) -> impl Iterator<Item = (Action, &Accel)> {
        self.bindings
            .iter()
            .flat_map(|(action, keys)| keys.iter().map(move |k| (*action, k)))
    }

    /// Checks a `[keys]` table against the defaults. Any problem (an unknown action, a key
    /// that cannot be read, two actions on one key) rejects the whole table, so what is in
    /// use is always one consistent set: the issues say what was wrong (D-044).
    pub fn build(table: &BTreeMap<String, Vec<String>>) -> Result<Bindings, Vec<Issue>> {
        let mut issues = Vec::new();
        let mut bindings = Bindings::default();
        for (name, texts) in table {
            let Some(action) = Action::from_name(name) else {
                issues.push(Issue::new(
                    format!("keys.{name}"),
                    "there is no such action (the key bindings were not changed)",
                ));
                continue;
            };
            let mut keys = Vec::new();
            for text in texts {
                match parse_accel(text) {
                    Ok(key) => keys.push(key),
                    Err(why) => issues.push(Issue::new(
                        format!("keys.{name}"),
                        format!("“{text}” is not a key: {why} (the key bindings were not changed)"),
                    )),
                }
            }
            if let Some(slot) = bindings.bindings.iter_mut().find(|(a, _)| *a == action) {
                slot.1 = keys;
            }
        }
        // A key may belong to one action only.
        let mut seen: Vec<(&Accel, Action)> = Vec::new();
        for (action, accel) in bindings.all_accels() {
            match seen.iter().find(|(k, _)| *k == accel) {
                Some((_, first)) if *first != action => issues.push(Issue::new(
                    format!("keys.{}", action.name()),
                    format!(
                        "{accel} is already used by {} (the key bindings were not changed)",
                        first.name()
                    ),
                )),
                Some(_) => {}
                None => seen.push((accel, action)),
            }
        }
        if issues.is_empty() {
            Ok(bindings)
        } else {
            Err(issues)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(entries: &[(&str, &[&str])]) -> BTreeMap<String, Vec<String>> {
        entries
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.iter().map(|s| (*s).to_owned()).collect()))
            .collect()
    }

    #[test]
    fn accelerators_are_read_and_compared_without_case() {
        let key = parse_accel("<Ctrl><Shift>N").unwrap();
        assert!(key.ctrl && key.shift && !key.alt);
        assert_eq!(key, parse_accel("<shift><control>n").unwrap());
        assert_eq!(key.to_string(), "<Ctrl><Shift>N");
        assert!(parse_accel("<Ctrl>").is_err());
        assert!(parse_accel("<Hyper>x").is_err());
        assert!(parse_accel("<Ctrl x").is_err());
        assert!(parse_accel("a b").is_err());
    }

    #[test]
    fn the_defaults_have_no_conflicts_and_every_action_has_keys() {
        assert_eq!(Bindings::build(&BTreeMap::new()), Ok(Bindings::default()));
        let defaults = Bindings::default();
        for action in Action::ALL {
            assert!(!defaults.keys(action).is_empty(), "{action:?}");
            assert_eq!(Action::from_name(action.name()), Some(action));
        }
    }

    #[test]
    fn a_rebinding_replaces_the_default_keys() {
        let bindings = Bindings::build(&table(&[("rename", &["<Ctrl>r", "F3"])])).unwrap();
        let find = |text| bindings.action_for(&parse_accel(text).unwrap());
        assert_eq!(find("<Ctrl>r"), Some(Action::Rename));
        assert_eq!(find("F3"), Some(Action::Rename));
        assert_eq!(find("F2"), None);
        // An empty list removes the keys.
        let none = Bindings::build(&table(&[("rename", &[])])).unwrap();
        assert!(none.keys(Action::Rename).is_empty());
    }

    #[test]
    fn mistakes_reject_the_whole_table_and_are_named() {
        for (entries, path) in [
            (table(&[("rname", &["F2"])]), "keys.rname"),
            (table(&[("rename", &["<Hyper>x"])]), "keys.rename"),
            // `copy` taking Ctrl+X, which `cut` has.
            (table(&[("copy", &["<Ctrl>x"])]), "keys.cut"),
        ] {
            let issues = Bindings::build(&entries).unwrap_err();
            assert!(issues.iter().any(|i| i.path == path), "{issues:?}");
        }
    }
}
