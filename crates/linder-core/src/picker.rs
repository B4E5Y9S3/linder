// SPDX-License-Identifier: GPL-3.0-or-later
//! The rules of the file picker that other programs ask for (D-057): what may be chosen for a
//! request, which files its type filter shows, and the line in the portal configuration that
//! selects Linder.

use std::ffi::OsString;
use std::io;
use std::path::Path;

use crate::entry::Entry;
use crate::location::{Location, Scheme};
use crate::ops::validate_name;

/// What a program asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// Existing files, or folders if `directory`.
    Open { multiple: bool, directory: bool },
    /// A place for one new file, with a suggested name.
    Save { name: String },
    /// A folder to put these files into.
    SaveFiles { names: Vec<OsString> },
}

/// Why the current choice cannot be accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    NothingChosen,
    OnlyOne,
    BadName,
    NotHere,
}

/// The locations to answer with, given the selected entries, the folder being shown and the
/// text of the name field.
pub fn choose(
    kind: &Kind,
    selected: &[Entry],
    folder: &Location,
    name: &str,
) -> Result<Vec<Location>, Refusal> {
    let here = || match folder.scheme() {
        Scheme::Trash => Err(Refusal::NotHere),
        _ => Ok(folder),
    };
    match kind {
        Kind::Save { .. } => {
            validate_name(name, |_| false).map_err(|_| Refusal::BadName)?;
            Ok(vec![here()?.child(name.as_ref())])
        }
        Kind::SaveFiles { names } => {
            let folder = here()?;
            Ok(names.iter().map(|n| folder.child(n)).collect())
        }
        Kind::Open {
            multiple,
            directory,
        } => {
            here()?;
            if *directory && selected.is_empty() {
                return Ok(vec![folder.clone()]);
            }
            if selected.is_empty() || selected.iter().any(|e| e.is_dir_like() != *directory) {
                return Err(Refusal::NothingChosen);
            }
            if !multiple && selected.len() > 1 {
                return Err(Refusal::OnlyOne);
            }
            Ok(selected.iter().map(|e| e.location.clone()).collect())
        }
    }
}

/// One rule of a type filter, numbered as the portal does (0 is a pattern, 1 a MIME type).
pub type Rule = (u32, String);

/// Whether the file passes a type filter. Folders always do, so that one can get around.
pub fn passes(rules: &[Rule], entry: &Entry) -> bool {
    entry.is_dir_like()
        || rules.iter().any(|(kind, text)| match kind {
            0 => glob(
                &text.chars().collect::<Vec<_>>(),
                &entry.display_name.chars().collect::<Vec<_>>(),
            ),
            1 => entry.content_type.as_deref().is_some_and(|have| {
                text == "*/*"
                    || text == have
                    || text
                        .strip_suffix('*')
                        .is_some_and(|group| group.ends_with('/') && have.starts_with(group))
            }),
            _ => false,
        })
}

/// Shell-style matching with `*`, `?` and `[...]` (programs write `*.[pP][nN][gG]`).
fn glob(pattern: &[char], name: &[char]) -> bool {
    let (mut p, mut n) = (0, 0);
    // Where to go back to when what follows the last `*` does not match.
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        if pattern.get(p) == Some(&'*') {
            star = Some((p + 1, n));
            p += 1;
        } else if let Some(next) = one(pattern, p, name[n]) {
            p = next;
            n += 1;
        } else if let Some((after, from)) = star {
            p = after;
            n = from + 1;
            star = Some((after, from + 1));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|c| *c == '*')
}

/// Matches `c` against the single item at `pattern[p]`; gives the position after it.
fn one(pattern: &[char], p: usize, c: char) -> Option<usize> {
    match *pattern.get(p)? {
        '?' => Some(p + 1),
        '[' => {
            let end = p + 2 + pattern.get(p + 2..)?.iter().position(|x| *x == ']')?;
            let mut set = &pattern[p + 1..end];
            let negated = matches!(set.first(), Some('!' | '^'));
            if negated {
                set = &set[1..];
            }
            let mut found = false;
            while let [first, rest @ ..] = set {
                match rest {
                    ['-', last, tail @ ..] => {
                        found |= (*first..=*last).contains(&c);
                        set = tail;
                    }
                    _ => {
                        found |= *first == c;
                        set = rest;
                    }
                }
            }
            (found != negated).then_some(end + 1)
        }
        literal => (literal == c).then_some(p + 1),
    }
}

const KEY: &str = "org.freedesktop.impl.portal.FileChooser";

/// The portal configuration `conf` with the file chooser set to Linder, or with that choice
/// taken out. Everything else is kept.
pub fn configure(conf: &str, use_linder: bool) -> String {
    let mut lines: Vec<String> = conf
        .lines()
        .filter(|l| l.split('=').next().map(str::trim) != Some(KEY))
        .map(str::to_owned)
        .collect();
    if use_linder {
        let line = format!("{KEY}=linder");
        match lines.iter().position(|l| l.trim() == "[preferred]") {
            Some(at) => lines.insert(at + 1, line),
            None => lines.extend(["[preferred]".to_owned(), line]),
        }
    }
    lines.iter().map(|l| format!("{l}\n")).collect()
}

/// Turns the choice on or off in the user's configuration file `user`. A user file replaces the
/// system's, so a new one starts as a copy of `system`, and one that ends up equal to it again
/// is removed.
pub fn configure_file(user: &Path, system: &str, use_linder: bool) -> io::Result<()> {
    let current = match std::fs::read_to_string(user) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if !use_linder {
                return Ok(());
            }
            system.to_owned()
        }
        Err(error) => return Err(error),
    };
    let new = configure(&current, use_linder);
    if !use_linder && new == configure(system, false) {
        return std::fs::remove_file(user);
    }
    if let Some(dir) = user.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(user, new)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::EntryKind;

    fn file(path: &str) -> Entry {
        Entry::new(Location::local(path), EntryKind::File)
    }

    fn dir(path: &str) -> Entry {
        Entry::new(Location::local(path), EntryKind::Dir)
    }

    fn open(multiple: bool, directory: bool) -> Kind {
        Kind::Open {
            multiple,
            directory,
        }
    }

    #[test]
    fn opening_takes_what_was_asked_for() {
        let here = Location::local("/h");
        let two = [file("/h/a"), file("/h/b")];
        assert_eq!(
            choose(&open(true, false), &two, &here, "").unwrap().len(),
            2
        );
        assert_eq!(
            choose(&open(false, false), &two, &here, ""),
            Err(Refusal::OnlyOne)
        );
        for nothing in [&[][..], &[dir("/h/d")]] {
            assert_eq!(
                choose(&open(false, false), nothing, &here, ""),
                Err(Refusal::NothingChosen)
            );
        }
        assert_eq!(
            choose(&open(false, true), &[], &here, ""),
            Ok(vec![here.clone()])
        );
        assert_eq!(
            choose(&open(false, true), &[dir("/h/d")], &here, ""),
            Ok(vec![Location::local("/h/d")])
        );
    }

    #[test]
    fn saving_needs_a_good_name_and_a_real_folder() {
        let here = Location::local("/h");
        let save = Kind::Save { name: "x".into() };
        assert_eq!(
            choose(&save, &[], &here, "new.txt"),
            Ok(vec![Location::local("/h/new.txt")])
        );
        for bad in ["", "a/b", ".."] {
            assert_eq!(choose(&save, &[], &here, bad), Err(Refusal::BadName));
        }
        assert_eq!(
            choose(&save, &[], &Location::trash(), "a"),
            Err(Refusal::NotHere)
        );
        let many = Kind::SaveFiles {
            names: vec!["1".into(), "2".into()],
        };
        assert_eq!(
            choose(&many, &[], &here, ""),
            Ok(vec![Location::local("/h/1"), Location::local("/h/2")])
        );
    }

    #[test]
    fn filters_match_patterns_and_mime_types_but_never_hide_folders() {
        let mut photo = file("/Photo.PNG");
        photo.content_type = Some("image/png".into());
        let yes = [
            (0, "*.[pP][nN][gG]"),
            (0, "Ph?to*"),
            (1, "image/*"),
            (1, "image/png"),
        ];
        for (kind, text) in yes {
            assert!(passes(&[(kind, text.into())], &photo), "{text}");
        }
        for (kind, text) in [(0, "*.png"), (0, "*.[!P]NG"), (1, "text/*")] {
            assert!(!passes(&[(kind, text.into())], &photo), "{text}");
        }
        assert!(passes(&[(0, "*.png".into())], &dir("/d")));
    }

    #[test]
    fn a_user_file_is_made_only_as_long_as_it_is_needed() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("p/portals.conf");
        let system = "[preferred]\ndefault=hyprland;gtk\n";
        configure_file(&file, system, false).unwrap();
        assert!(!file.exists());
        configure_file(&file, system, true).unwrap();
        assert!(std::fs::read_to_string(&file).unwrap().contains("=linder"));
        configure_file(&file, system, false).unwrap();
        assert!(!file.exists());
        std::fs::write(&file, "[preferred]\ndefault=gtk\n").unwrap();
        configure_file(&file, system, true).unwrap();
        configure_file(&file, system, false).unwrap();
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "[preferred]\ndefault=gtk\n"
        );
    }

    #[test]
    fn the_configuration_keeps_what_it_had() {
        let system = "[preferred]\ndefault=hyprland;gtk\n";
        let chosen = configure(system, true);
        assert_eq!(
            chosen,
            "[preferred]\norg.freedesktop.impl.portal.FileChooser=linder\ndefault=hyprland;gtk\n"
        );
        assert_eq!(configure(&chosen, true), chosen);
        assert_eq!(configure(&chosen, false), system);
    }
}
