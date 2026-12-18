// SPDX-License-Identifier: GPL-3.0-or-later
//! The file list as other file managers put it on the clipboard (D-040).
//!
//! * `x-special/gnome-copied-files`: `copy` or `cut`, then one URI per line. Nautilus, Nemo,
//!   Thunar, Caja and PCManFM read and write it.
//! * `text/uri-list` with `application/x-kde-cutselection` (`1` for cut): Dolphin.

use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};

use crate::location::{Location, Scheme};

pub const GNOME_FORMAT: &str = "x-special/gnome-copied-files";
pub const URI_LIST_FORMAT: &str = "text/uri-list";
pub const KDE_CUT_FORMAT: &str = "application/x-kde-cutselection";

/// What is on the clipboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardFiles {
    /// The files are to be moved, not copied.
    pub cut: bool,
    pub items: Vec<Location>,
}

/// The contents of each clipboard format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Encoded {
    pub gnome: String,
    pub uri_list: String,
    pub kde_cut: String,
}

/// `file:///path` with everything but unreserved characters and `/` percent-encoded.
pub fn to_uri(location: &Location) -> Option<String> {
    if location.scheme() != Scheme::Local {
        return None;
    }
    let mut uri = String::from("file://");
    for &byte in location.local_path()?.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-_.~".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    Some(uri)
}

/// The location a `file://` URI names. Hosts other than empty or `localhost` are refused.
pub fn from_uri(uri: &str) -> Option<Location> {
    let rest = uri.trim().strip_prefix("file://")?;
    let path = rest.strip_prefix("localhost").unwrap_or(rest);
    if !path.starts_with('/') {
        return None;
    }
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(Location::local(OsString::from_vec(out)))
}

/// The text for each format. Items that are not local files are left out.
pub fn encode(files: &ClipboardFiles) -> Encoded {
    let uris: Vec<String> = files.items.iter().filter_map(to_uri).collect();
    let verb = if files.cut { "cut" } else { "copy" };
    Encoded {
        gnome: format!("{verb}\n{}", uris.join("\n")),
        uri_list: uris.iter().map(|u| format!("{u}\r\n")).collect(),
        kde_cut: if files.cut { "1" } else { "0" }.to_owned(),
    }
}

fn locations(lines: &str) -> Vec<Location> {
    lines
        .lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(from_uri)
        .collect()
}

/// Reads `x-special/gnome-copied-files`.
pub fn parse_gnome(text: &str) -> Option<ClipboardFiles> {
    let (verb, uris) = text.split_once('\n').unwrap_or((text, ""));
    let cut = match verb.trim() {
        "cut" => true,
        "copy" => false,
        _ => return None,
    };
    let items = locations(uris);
    (!items.is_empty()).then_some(ClipboardFiles { cut, items })
}

/// Reads `text/uri-list`, with the KDE cut marker if there was one.
pub fn parse_uri_list(text: &str, kde_cut: Option<&str>) -> Option<ClipboardFiles> {
    let items = locations(text);
    (!items.is_empty()).then(|| ClipboardFiles {
        cut: kde_cut.is_some_and(|v| v.trim() == "1"),
        items,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(cut: bool) -> ClipboardFiles {
        ClipboardFiles {
            cut,
            items: vec![
                Location::local("/home/u/a b.txt"),
                Location::local(OsString::from_vec(b"/x/\xff\xfe#%".to_vec())),
            ],
        }
    }

    #[test]
    fn uris_round_trip_including_odd_bytes() {
        for item in files(false).items {
            assert_eq!(from_uri(&to_uri(&item).unwrap()), Some(item));
        }
        assert_eq!(
            to_uri(&Location::local("/a b")).as_deref(),
            Some("file:///a%20b")
        );
        assert_eq!(from_uri("file://otherhost/a"), None);
        assert_eq!(from_uri("http://x/a"), None);
    }

    #[test]
    fn the_formats_carry_the_files_and_whether_they_are_cut() {
        let copied = encode(&files(false));
        assert!(copied.gnome.starts_with("copy\nfile:///home/u/a%20b.txt\n"));
        assert_eq!(copied.kde_cut, "0");
        let cut = encode(&files(true));
        assert!(cut.gnome.starts_with("cut\n"));
        assert_eq!(parse_gnome(&cut.gnome), Some(files(true)));
        assert_eq!(
            parse_uri_list(&cut.uri_list, Some(&cut.kde_cut)),
            Some(files(true))
        );
        assert_eq!(parse_uri_list(&copied.uri_list, None), Some(files(false)));
    }

    #[test]
    fn nonsense_is_not_files() {
        assert_eq!(parse_gnome("paste\nfile:///a"), None);
        assert_eq!(parse_gnome("copy\n"), None);
        assert_eq!(parse_uri_list("# comment\r\nhello\r\n", None), None);
    }
}
