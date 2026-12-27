// SPDX-License-Identifier: GPL-3.0-or-later
//! Opening several files at once (D-059): which application gets which files, and which
//! applications can be offered for all of them.

use crate::backend::AppChoice;

/// Puts together the files that go to the same application, in the order first seen. Files
/// with no application stay apart, so that each is reported on its own.
pub fn by_app<T>(files: Vec<(Option<String>, T)>) -> Vec<(Option<String>, Vec<T>)> {
    let mut groups: Vec<(Option<String>, Vec<T>)> = Vec::new();
    for (app, file) in files {
        match groups.iter_mut().find(|g| app.is_some() && g.0 == app) {
            Some(group) => group.1.push(file),
            None => groups.push((app, vec![file])),
        }
    }
    groups
}

/// The applications that are in every list, in the order of the first one.
pub fn common_apps(lists: Vec<Vec<AppChoice>>) -> Vec<AppChoice> {
    let mut lists = lists.into_iter();
    let mut common = lists.next().unwrap_or_default();
    for list in lists {
        common.retain(|app| list.iter().any(|other| other.id == app.id));
    }
    common
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_application_gets_its_files_together() {
        let app = |a: &str| Some(a.to_owned());
        let files = vec![
            (app("image"), 1),
            (app("video"), 2),
            (app("image"), 3),
            (None, 4),
            (None, 5),
        ];
        assert_eq!(
            by_app(files),
            [
                (app("image"), vec![1, 3]),
                (app("video"), vec![2]),
                (None, vec![4]),
                (None, vec![5]),
            ]
        );
    }

    #[test]
    fn only_applications_for_every_type_are_offered() {
        let apps = |ids: &[&str]| {
            ids.iter()
                .map(|id| AppChoice {
                    id: (*id).to_owned(),
                    name: (*id).to_owned(),
                })
                .collect::<Vec<_>>()
        };
        let lists = vec![apps(&["a", "b", "c"]), apps(&["c", "a"])];
        assert_eq!(common_apps(lists), apps(&["a", "c"]));
        assert_eq!(common_apps(Vec::new()), []);
    }
}
