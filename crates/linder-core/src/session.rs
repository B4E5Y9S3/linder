// SPDX-License-Identifier: GPL-3.0-or-later
//! Saving the tabs of a window and bringing them back (D-046).

use std::path::{Path, PathBuf};

use crate::location::{Location, Scheme};
use crate::navigation::Place;
use crate::state::{MAX_SESSION_TABS, SessionState, TabState};

/// A tab as the window knows it: where it is, and what is selected in its last column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabSnapshot {
    pub place: Place,
    pub selected: Option<Location>,
}

/// A tab to bring back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoredTab {
    pub place: Place,
    pub selected: Option<Location>,
}

fn local_string(location: &Location) -> Option<String> {
    (location.scheme() == Scheme::Local)
        .then(|| location.local_path()?.to_str().map(str::to_owned))
        .flatten()
}

/// The session for `tabs`, with `active` the index of the active one. Tabs that are not on
/// local disks (the trash, say) are left out. `None` if no tab is left.
pub fn capture(tabs: &[TabSnapshot], active: usize) -> Option<SessionState> {
    let mut saved = Vec::new();
    let mut saved_active = 0;
    for (index, tab) in tabs.iter().enumerate().take(MAX_SESSION_TABS) {
        let Some(root) = local_string(&tab.place.root) else {
            continue;
        };
        let path: Option<Vec<String>> = tab.place.path.iter().map(local_string).collect();
        let Some(path) = path else { continue };
        if index == active {
            saved_active = saved.len();
        }
        saved.push(TabState {
            root,
            path,
            selected: tab.selected.as_ref().and_then(local_string),
        });
    }
    (!saved.is_empty()).then_some(SessionState {
        tabs: saved,
        active: saved_active,
    })
}

/// The nearest folder at or above `path` that exists.
fn nearest_existing_dir(path: &Path) -> PathBuf {
    path.ancestors()
        .find(|p| p.is_dir())
        .unwrap_or_else(|| Path::new("/"))
        .to_path_buf()
}

/// The tabs to open and which one is active. A folder that is gone is replaced by the nearest
/// one above it that exists, and the folders opened after it are dropped.
pub fn restore(session: &SessionState) -> (Vec<RestoredTab>, usize) {
    let tabs = session
        .tabs
        .iter()
        .map(|tab| {
            let root = Path::new(&tab.root);
            if !root.is_dir() {
                return RestoredTab {
                    place: Place::new(Location::local(nearest_existing_dir(root))),
                    selected: None,
                };
            }
            let mut path = Vec::new();
            for folder in &tab.path {
                if !Path::new(folder).is_dir() {
                    break;
                }
                path.push(Location::local(folder));
            }
            let intact = path.len() == tab.path.len();
            let selected = tab
                .selected
                .as_deref()
                .filter(|s| intact && Path::new(s).symlink_metadata().is_ok())
                .map(Location::local);
            RestoredTab {
                place: Place {
                    root: Location::local(root),
                    path,
                },
                selected,
            }
        })
        .collect::<Vec<_>>();
    let active = session.active.min(tabs.len().saturating_sub(1));
    (tabs, active)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(root: &Path, path: &[&Path], selected: Option<&Path>) -> TabSnapshot {
        TabSnapshot {
            place: Place {
                root: Location::local(root),
                path: path.iter().map(Location::local).collect(),
            },
            selected: selected.map(Location::local),
        }
    }

    #[test]
    fn a_session_survives_a_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b) = (tmp.path().join("a"), tmp.path().join("a/b"));
        std::fs::create_dir_all(&b).unwrap();
        let file = b.join("f.txt");
        std::fs::write(&file, "x").unwrap();
        let tabs = [
            snapshot(&a, &[&b], Some(&file)),
            snapshot(tmp.path(), &[], None),
        ];
        let session = capture(&tabs, 1).unwrap();
        assert_eq!(session.active, 1);
        let (restored, active) = restore(&session);
        assert_eq!(active, 1);
        assert_eq!(restored[0].place, tabs[0].place);
        assert_eq!(restored[0].selected, tabs[0].selected);
        assert_eq!(restored[1].place, tabs[1].place);
    }

    #[test]
    fn missing_folders_fall_back_to_the_nearest_one_that_exists() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b, c) = (
            tmp.path().join("a"),
            tmp.path().join("a/b"),
            tmp.path().join("a/b/c"),
        );
        std::fs::create_dir_all(&c).unwrap();
        let file = c.join("f");
        std::fs::write(&file, "x").unwrap();
        let session = capture(&[snapshot(&a, &[&b, &c], Some(&file))], 0).unwrap();
        // The deepest folder is deleted: the columns before it stay, the selection goes.
        std::fs::remove_dir_all(&c).unwrap();
        let (tabs, _) = restore(&session);
        assert_eq!(tabs[0].place.path, [Location::local(&b)]);
        assert_eq!(tabs[0].selected, None);
        // The first folder is deleted too: its nearest existing ancestor is the only column.
        std::fs::remove_dir_all(&a).unwrap();
        let (tabs, _) = restore(&session);
        assert_eq!(tabs[0].place, Place::new(Location::local(tmp.path())));
    }

    #[test]
    fn tabs_off_the_local_disk_are_left_out_and_nothing_left_is_no_session() {
        let trash = TabSnapshot {
            place: Place::new(Location::trash()),
            selected: None,
        };
        assert_eq!(capture(std::slice::from_ref(&trash), 0), None);
        let tmp = tempfile::tempdir().unwrap();
        let tabs = [trash, snapshot(tmp.path(), &[], None)];
        let session = capture(&tabs, 1).unwrap();
        assert_eq!((session.tabs.len(), session.active), (1, 0));
    }
}
