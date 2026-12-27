// SPDX-License-Identifier: GPL-3.0-or-later
//! A path as a person types it into the path bar, and Tab completion for it (D-058).

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use crate::clipboard::from_uri;

/// The absolute path meant by `text`: a full path, `~`, `$VARIABLE`, a `file://` link, or a path
/// relative to `base`. `None` for nothing, or an unknown variable.
pub fn resolve(text: &str, base: &Path, env: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let text = text.trim_start().trim_end_matches(['\n', '\r']);
    if text.is_empty() {
        return None;
    }
    if text.starts_with("file://") {
        return from_uri(text)?.local_path().map(Path::to_path_buf);
    }
    let mut path = PathBuf::new();
    for (index, part) in text.split('/').enumerate() {
        let variable = part
            .strip_prefix("${")
            .and_then(|p| p.strip_suffix('}'))
            .or_else(|| part.strip_prefix('$'))
            .filter(|name| !name.is_empty());
        if index == 0 && part.is_empty() {
            path.push("/");
        } else if index == 0 && part == "~" {
            path.push(env("HOME")?);
        } else if let Some(name) = variable {
            let value = env(name)?;
            // A value that is itself a full path replaces what is in front of it only at the
            // start; further on it would be a surprise.
            if index == 0 {
                path.push(value);
            } else {
                path.push(
                    Path::new(&value)
                        .strip_prefix("/")
                        .unwrap_or(Path::new(&value)),
                );
            }
        } else if !part.is_empty() {
            path.push(part);
        }
    }
    let mut full = PathBuf::new();
    for component in base.join(path).components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                full.pop();
            }
            other => full.push(other),
        }
    }
    Some(full)
}

/// Splits typed text into the folder part (with its `/`) and the name being typed.
pub fn split_name(text: &str) -> (&str, &str) {
    text.split_at(text.rfind('/').map_or(0, |at| at + 1))
}

/// What Tab makes of the name `typed`, given the folder's names and whether each is a folder:
/// the only match in full (folders with a `/`), or as far as all matches agree. `None` if
/// there is nothing to add. Hidden names only count once the dot is typed.
pub fn complete(typed: &str, names: &[(String, bool)]) -> Option<String> {
    let mut matches = names.iter().filter(|(name, _)| {
        name.starts_with(typed) && (!name.starts_with('.') || typed.starts_with('.'))
    });
    let (first, is_dir) = matches.next()?;
    let mut common = first.as_str();
    let mut only = true;
    for (name, _) in matches {
        only = false;
        let end = common
            .char_indices()
            .zip(name.chars())
            .find(|((_, a), b)| a != b)
            .map_or(common.len().min(name.len()), |((at, _), _)| at);
        common = &common[..end];
    }
    let completed = if only && *is_dir {
        format!("{common}/")
    } else {
        common.to_owned()
    };
    (completed != typed).then_some(completed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to(text: &str) -> Option<PathBuf> {
        resolve(text, Path::new("/base/dir"), |name| match name {
            "HOME" => Some("/home/u".into()),
            "X" => Some("/data/x".into()),
            _ => None,
        })
    }

    #[test]
    fn understands_the_ways_of_writing_a_path() {
        for (text, path) in [
            ("/etc/fstab", "/etc/fstab"),
            ("~", "/home/u"),
            ("~/a b/", "/home/u/a b"),
            ("$HOME/a", "/home/u/a"),
            ("${X}/y", "/data/x/y"),
            ("sub", "/base/dir/sub"),
            ("../other", "/base/other"),
            ("./s", "/base/dir/s"),
            ("file:///tmp/a%20b", "/tmp/a b"),
            ("  /tmp\n", "/tmp"),
            ("/a/~", "/a/~"),
            ("/..", "/"),
        ] {
            assert_eq!(to(text), Some(path.into()), "{text}");
        }
        for text in ["", "$NOPE/a", "file://host"] {
            assert_eq!(to(text), None, "{text}");
        }
    }

    #[test]
    fn tab_completes_as_far_as_the_names_agree() {
        let names = [
            ("Documents", true),
            ("Downloads", true),
            ("notes.txt", false),
            (".config", true),
        ]
        .map(|(n, d)| (n.to_owned(), d));
        assert_eq!(complete("D", &names).as_deref(), Some("Do"));
        assert_eq!(complete("Do", &names), None);
        assert_eq!(complete("Doc", &names).as_deref(), Some("Documents/"));
        assert_eq!(complete("n", &names).as_deref(), Some("notes.txt"));
        assert_eq!(complete("c", &names), None);
        assert_eq!(complete(".c", &names).as_deref(), Some(".config/"));
        assert_eq!(complete("", &names), None);
        assert_eq!(split_name("~/Do"), ("~/", "Do"));
        assert_eq!(split_name("Do"), ("", "Do"));
    }
}
