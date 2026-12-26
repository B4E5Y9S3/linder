// SPDX-License-Identifier: GPL-3.0-or-later
//! "Show in folder" for other programs (`org.freedesktop.FileManager1`): what a request opens,
//! and the per-user service file that gives Linder priority over other file managers (D-055).

use std::io;
use std::path::{Path, PathBuf};

use crate::launch::{self, LaunchTab};

/// The bus name, which is also the interface.
pub const BUS_NAME: &str = "org.freedesktop.FileManager1";

/// Tabs for `ShowFolders`: each folder opens as itself.
pub fn folder_tabs(uris: &[String]) -> Vec<LaunchTab> {
    launch::tabs_for(&local_paths(uris)).0
}

/// Tabs for `ShowItems` and `ShowItemProperties`: one per folder that holds some of the items,
/// with the first of them selected. A folder that is asked for is selected, not entered.
pub fn item_tabs(uris: &[String]) -> Vec<LaunchTab> {
    let mut tabs: Vec<LaunchTab> = Vec::new();
    for path in local_paths(uris) {
        if path.symlink_metadata().is_err() {
            continue;
        }
        let tab = match path.parent() {
            Some(parent) => LaunchTab {
                dir: parent.to_path_buf(),
                select: Some(path),
            },
            // `/` is in no folder.
            None => LaunchTab {
                dir: path,
                select: None,
            },
        };
        if tabs.iter().all(|t| t.dir != tab.dir) {
            tabs.push(tab);
        }
    }
    tabs
}

/// The absolute local paths among `uris`. Anything else means nothing to another program.
fn local_paths(uris: &[String]) -> Vec<PathBuf> {
    uris.iter()
        .filter_map(|uri| launch::path_from_argument(uri))
        .filter(|path| path.is_absolute())
        .collect()
}

/// Where the user's own service file goes, below `$XDG_DATA_HOME`.
pub fn user_service_path(data_home: &Path) -> PathBuf {
    data_home
        .join("dbus-1/services")
        .join(format!("{}.FileManager1.service", crate::APP_ID))
}

/// Makes `program` the one the bus starts for this user.
pub fn take_priority(data_home: &Path, program: &Path) -> io::Result<PathBuf> {
    // The bus reads Exec like a shell does.
    let mut quoted = String::from('"');
    for c in program.to_str().ok_or(io::ErrorKind::InvalidInput)?.chars() {
        if matches!(c, '"' | '\\' | '$' | '`') {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    quoted.push('"');
    let file = user_service_path(data_home);
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(
        &file,
        format!("[D-BUS Service]\nName={BUS_NAME}\nExec={quoted} --gapplication-service\n"),
    )?;
    Ok(file)
}

/// Undoes [`take_priority`]. `false` if there was nothing to undo.
pub fn give_up_priority(data_home: &Path) -> io::Result<bool> {
    match std::fs::remove_file(user_service_path(data_home)) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uri(path: &Path) -> String {
        format!("file://{}", path.display())
    }

    fn tab(dir: &Path, select: Option<&Path>) -> LaunchTab {
        LaunchTab {
            dir: dir.to_path_buf(),
            select: select.map(Path::to_path_buf),
        }
    }

    #[test]
    fn items_are_selected_in_the_folder_that_holds_them() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b) = (tmp.path().join("a"), tmp.path().join("b"));
        for dir in [&a, &b, &a.join("sub")] {
            std::fs::create_dir(dir).unwrap();
        }
        for file in [a.join("1"), a.join("2"), b.join("3")] {
            std::fs::write(file, "").unwrap();
        }
        let asked = [a.join("1"), a.join("2"), b.join("3")].map(|p| uri(&p));
        assert_eq!(
            item_tabs(&asked),
            [tab(&a, Some(&a.join("1"))), tab(&b, Some(&b.join("3")))]
        );
        assert_eq!(
            item_tabs(&[uri(&a.join("sub"))]),
            [tab(&a, Some(&a.join("sub")))]
        );
    }

    #[test]
    fn folders_open_as_themselves() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(folder_tabs(&[uri(tmp.path())]), [tab(tmp.path(), None)]);
    }

    #[test]
    fn what_cannot_be_shown_opens_nothing() {
        let asked = ["sftp://host/x", "relative", "file:///no/such/thing", ""].map(String::from);
        assert_eq!(item_tabs(&asked), []);
        assert_eq!(folder_tabs(&asked), []);
    }

    #[test]
    fn priority_can_be_taken_and_given_back() {
        let tmp = tempfile::tempdir().unwrap();
        let file = take_priority(tmp.path(), Path::new("/opt/my apps/linder")).unwrap();
        assert_eq!(file, user_service_path(tmp.path()));
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "[D-BUS Service]\nName=org.freedesktop.FileManager1\n\
             Exec=\"/opt/my apps/linder\" --gapplication-service\n"
        );
        assert!(give_up_priority(tmp.path()).unwrap());
        assert!(!file.exists());
        assert!(!give_up_priority(tmp.path()).unwrap());
    }
}
