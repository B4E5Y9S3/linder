// SPDX-License-Identifier: GPL-3.0-or-later
//! How Quick Look shows a file (D-061), and reading the start of a text file for it.

use std::io::Read;
use std::path::Path;

use crate::entry::{Entry, EntryKind};

/// The ways of showing something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Image,
    Pdf,
    /// Audio or video.
    Media,
    /// Anything else that may turn out to be text.
    Text,
    /// Icon and facts only: folders and special files, whose content is never read.
    Details,
}

/// How to try to show `entry`.
pub fn view_of(entry: &Entry) -> View {
    let readable = match &entry.kind {
        EntryKind::File => true,
        EntryKind::Symlink(link) => !link.points_to_dir,
        EntryKind::Dir | EntryKind::Special => false,
    };
    if !readable {
        return View::Details;
    }
    match entry.content_type.as_deref().unwrap_or_default() {
        "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "image/bmp"
        | "image/x-ms-bmp" => View::Image,
        "application/pdf" => View::Pdf,
        kind if kind.starts_with("audio/") || kind.starts_with("video/") => View::Media,
        _ => View::Text,
    }
}

/// The first `limit` bytes of a regular file as text, and whether there is more. `None` if it
/// is not text.
pub fn read_text(path: &Path, limit: usize) -> Option<(String, bool)> {
    // Asked before opening: opening a FIFO would wait for a writer.
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    let more = bytes.len() > limit;
    bytes.truncate(limit);
    if bytes.contains(&0) {
        return None;
    }
    let text = match String::from_utf8(bytes) {
        Ok(text) => text,
        // The cut may have split the last character; anything else is not UTF-8 text.
        Err(error) if more && error.utf8_error().error_len().is_none() => {
            let good = error.utf8_error().valid_up_to();
            String::from_utf8_lossy(&error.into_bytes()[..good]).into_owned()
        }
        Err(_) => return None,
    };
    Some((text, more))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::location::Location;

    #[test]
    fn picks_a_view_by_type_and_never_reads_folders() {
        let entry = |kind, content: &str| {
            let mut entry = Entry::new(Location::local("/x"), kind);
            entry.content_type = Some(content.into());
            entry
        };
        for (content, view) in [
            ("image/jpeg", View::Image),
            ("application/pdf", View::Pdf),
            ("video/mp4", View::Media),
            ("audio/flac", View::Media),
            ("text/x-rust", View::Text),
            ("application/toml", View::Text),
        ] {
            assert_eq!(view_of(&entry(EntryKind::File, content)), view);
        }
        assert_eq!(view_of(&entry(EntryKind::Dir, "text/plain")), View::Details);
        assert_eq!(view_of(&entry(EntryKind::Special, "")), View::Details);
    }

    #[test]
    fn reads_text_and_refuses_the_rest() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("f");
        std::fs::write(&file, "héllo").unwrap();
        assert_eq!(read_text(&file, 100), Some(("héllo".into(), false)));
        // Cut inside the é.
        assert_eq!(read_text(&file, 2), Some(("h".into(), true)));
        for binary in [&b"a\0b"[..], &b"a\xffb"[..]] {
            std::fs::write(&file, binary).unwrap();
            assert_eq!(read_text(&file, 100), None);
        }
        assert_eq!(read_text(tmp.path(), 100), None);
    }
}
