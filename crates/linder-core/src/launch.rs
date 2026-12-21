// SPDX-License-Identifier: GPL-3.0-or-later
//! What `linder PATH...` asks for: a tab per path (D-047).

use std::path::{Path, PathBuf};

/// A tab to open because of an argument on the command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchTab {
    /// The folder the tab shows.
    pub dir: PathBuf,
    /// A file to select in it: set when the argument was a file.
    pub select: Option<PathBuf>,
}

/// The tabs for these paths. A folder opens as itself, a file opens its folder with the file
/// selected, and a path that does not exist is skipped (the second value says how many were).
pub fn tabs_for(paths: &[PathBuf]) -> (Vec<LaunchTab>, usize) {
    let mut tabs = Vec::new();
    let mut skipped = 0;
    for path in paths {
        if path.is_dir() {
            tabs.push(LaunchTab {
                dir: path.clone(),
                select: None,
            });
        } else if path.symlink_metadata().is_ok()
            && let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty())
        {
            tabs.push(LaunchTab {
                dir: parent.to_path_buf(),
                select: Some(path.clone()),
            });
        } else {
            skipped += 1;
        }
    }
    (tabs, skipped)
}

/// Makes a path from a command-line argument, the way the shell would have: `file://` URIs
/// are decoded, everything else is taken as it is. Only local paths can be opened, so other
/// URI schemes give `None`.
pub fn path_from_argument(argument: &str) -> Option<PathBuf> {
    if argument.contains("://") {
        return crate::clipboard::from_uri(argument)?
            .local_path()
            .map(Path::to_path_buf);
    }
    Some(PathBuf::from(argument))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_open_as_themselves_and_files_open_their_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("d");
        std::fs::create_dir(&folder).unwrap();
        let file = folder.join("f.txt");
        std::fs::write(&file, "x").unwrap();
        let missing = tmp.path().join("nope");
        let (tabs, skipped) = tabs_for(&[folder.clone(), file.clone(), missing]);
        assert_eq!(skipped, 1);
        assert_eq!(
            tabs,
            [
                LaunchTab {
                    dir: folder.clone(),
                    select: None
                },
                LaunchTab {
                    dir: folder,
                    select: Some(file)
                },
            ]
        );
    }

    #[test]
    fn arguments_may_be_paths_or_file_uris() {
        assert_eq!(path_from_argument("/a b"), Some(PathBuf::from("/a b")));
        assert_eq!(
            path_from_argument("file:///a%20b/c"),
            Some(PathBuf::from("/a b/c"))
        );
        assert_eq!(path_from_argument("sftp://host/x"), None);
        assert_eq!(
            path_from_argument("relative/dir"),
            Some(PathBuf::from("relative/dir"))
        );
    }
}
