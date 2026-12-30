// SPDX-License-Identifier: GPL-3.0-or-later
//! Searching for files by name below a folder (D-066). No index: the folders are walked,
//! nearest first, and matches are handed over as they are found.

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};

use futures::StreamExt;

use crate::backend::Backend;
use crate::entry::{Entry, EntryKind};
use crate::location::Location;

/// A search stops after this many matches.
pub const LIMIT: usize = 2000;

/// The kinds of thing results can be narrowed to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Any,
    Folders,
    Images,
    Video,
    Audio,
    Documents,
}

/// What to look for.
#[derive(Debug, Clone)]
pub struct Query {
    /// Part of a name; case does not matter.
    pub text: String,
    pub kind: Kind,
    pub hidden: bool,
}

fn is_of_kind(entry: &Entry, kind: Kind) -> bool {
    let content = entry.content_type.as_deref().unwrap_or_default();
    match kind {
        Kind::Any => true,
        Kind::Folders => entry.is_dir_like(),
        _ if entry.is_dir_like() => false,
        Kind::Images => content.starts_with("image/"),
        Kind::Video => content.starts_with("video/"),
        Kind::Audio => content.starts_with("audio/"),
        Kind::Documents => {
            content.starts_with("text/")
                || content == "application/pdf"
                || content == "application/msword"
                || content == "application/rtf"
                || content.starts_with("application/vnd.oasis.opendocument")
                || content.starts_with("application/vnd.openxmlformats-officedocument")
                || content.starts_with("application/vnd.ms-")
        }
    }
}

/// The folders not to walk into from `root`, read from the text of `/proc/self/mounts`: other
/// drives, servers and the system's own trees. A search started inside one does search it.
pub fn skipped_mounts(mounts: &str, root: &Path) -> HashSet<PathBuf> {
    mounts
        .lines()
        .filter_map(|line| {
            let mut fields = line.split(' ').skip(1);
            let at = fields.next()?.replace("\\040", " ");
            let kind = fields.next()?;
            let at = PathBuf::from(at);
            let elsewhere = ["/run", "/media", "/mnt"].iter().any(|p| at.starts_with(p));
            let special = matches!(
                kind,
                "proc" | "sysfs" | "devtmpfs" | "devpts" | "cgroup2" | "nfs" | "nfs4" | "cifs"
            ) || kind.starts_with("fuse");
            (at != root && at.starts_with(root) && (elsewhere || special)).then_some(at)
        })
        .collect()
}

/// Walks `root`, calling `found` with the matches of each folder, until done, [`LIMIT`] is
/// reached, or the future is dropped. Links to folders are not followed. Folders that cannot
/// be read are passed over. Returns whether the limit cut it short.
pub async fn search(
    backend: &dyn Backend,
    root: Location,
    query: Query,
    skip: HashSet<PathBuf>,
    mut found: impl FnMut(Vec<Entry>),
) -> bool {
    let wanted = query.text.to_lowercase();
    let mut waiting = VecDeque::from([root]);
    let mut count = 0;
    while let Some(dir) = waiting.pop_front() {
        let mut batches = backend.list(&dir);
        while let Some(Ok(batch)) = batches.next().await {
            let mut matches = Vec::new();
            for entry in batch {
                if entry.hidden && !query.hidden {
                    continue;
                }
                let skipped = entry
                    .location
                    .local_path()
                    .is_some_and(|p| skip.contains(p));
                if entry.kind == EntryKind::Dir && !skipped {
                    waiting.push_back(entry.location.clone());
                }
                if entry.display_name.to_lowercase().contains(&wanted)
                    && is_of_kind(&entry, query.kind)
                {
                    matches.push(entry);
                }
            }
            matches.truncate(LIMIT - count);
            count += matches.len();
            if !matches.is_empty() {
                found(matches);
            }
            if count == LIMIT {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::backend::fake::FakeBackend;

    fn names(query: Query, skip: &[&str]) -> Vec<String> {
        let fake = FakeBackend::new();
        for dir in ["/r", "/r/Reports", "/r/.cache", "/r/other"] {
            fake.add_dir(dir);
        }
        for file in [
            "/r/Reports/report-1",
            "/r/.cache/report-2",
            "/r/other/report-3",
            "/r/REPORT-4",
        ] {
            fake.add_file(file, 1);
        }
        let mut all = Vec::new();
        let skip = skip.iter().map(PathBuf::from).collect();
        block_on(search(&fake, Location::local("/r"), query, skip, |batch| {
            all.extend(batch.into_iter().map(|e| e.display_name));
        }));
        all.sort();
        all
    }

    fn query(kind: Kind, hidden: bool) -> Query {
        Query {
            text: "report".into(),
            kind,
            hidden,
        }
    }

    #[test]
    fn finds_names_below_a_folder_whatever_their_case() {
        assert_eq!(
            names(query(Kind::Any, false), &[]),
            ["REPORT-4", "Reports", "report-1", "report-3"]
        );
        assert!(names(query(Kind::Any, true), &[]).contains(&"report-2".to_owned()));
        assert_eq!(names(query(Kind::Folders, false), &[]), ["Reports"]);
        assert!(!names(query(Kind::Any, false), &["/r/other"]).contains(&"report-3".to_owned()));
    }

    #[test]
    fn other_drives_are_left_out_unless_the_search_starts_there() {
        let mounts = "x / ext4 rw\np /proc proc rw\nh /home btrfs rw\n\
                      u /run/media/me/My\\040Stick vfat rw\nn /home/me/nas nfs4 rw\n";
        let skipped = |root: &str| skipped_mounts(mounts, Path::new(root));
        assert_eq!(
            skipped("/"),
            ["/proc", "/run/media/me/My Stick", "/home/me/nas"]
                .map(PathBuf::from)
                .into()
        );
        assert!(skipped("/run/media/me/My Stick").is_empty());
    }
}
