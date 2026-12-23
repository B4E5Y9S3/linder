// SPDX-License-Identifier: GPL-3.0-or-later
//! What a drop means (D-053): move or copy, and whether it would do anything at all.

use std::os::unix::fs::MetadataExt;

use crate::location::Location;
use crate::transfer::Mode;

/// What the two ends of a drag say about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Intent {
    /// The source lets the files be copied.
    pub copy_offered: bool,
    /// The source lets the files be moved.
    pub move_offered: bool,
    /// Ctrl is held: copy.
    pub ctrl: bool,
    /// Shift is held: move.
    pub shift: bool,
}

/// Move or copy. A held key wins if the source allows it; otherwise files move within a drive
/// and are copied to another one. `None` if the source allows neither.
pub fn choose_mode(intent: Intent, same_device: bool) -> Option<Mode> {
    let preferred = if intent.ctrl {
        Mode::Copy
    } else if intent.shift || same_device {
        Mode::Move
    } else {
        Mode::Copy
    };
    match (intent.copy_offered, intent.move_offered) {
        (false, false) => None,
        (true, false) => Some(Mode::Copy),
        (false, true) => Some(Mode::Move),
        (true, true) => Some(preferred),
    }
}

/// Whether every source is on the same filesystem as `dest`. Unknown counts as different, so
/// that the safer choice (copying) is made.
pub fn same_device(sources: &[Location], dest: &Location) -> bool {
    let device = |location: &Location| {
        location
            .local_path()
            .and_then(|path| path.symlink_metadata().ok())
            .map(|meta| meta.dev())
    };
    let Some(there) = device(dest) else {
        return false;
    };
    sources.iter().all(|s| device(s) == Some(there))
}

/// False for drops that must not or need not happen: a folder onto itself or into its own
/// subfolder, and moving files into the folder they are already in.
pub fn is_useful(sources: &[Location], dest: &Location, mode: Mode) -> bool {
    !sources.is_empty()
        && !sources.iter().any(|s| dest.is_inside(s))
        && !(mode == Mode::Move && sources.iter().all(|s| s.parent().as_ref() == Some(dest)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn both() -> Intent {
        Intent {
            copy_offered: true,
            move_offered: true,
            ..Intent::default()
        }
    }

    #[test]
    fn files_move_on_one_drive_and_copy_across_unless_a_key_says_otherwise() {
        assert_eq!(choose_mode(both(), true), Some(Mode::Move));
        assert_eq!(choose_mode(both(), false), Some(Mode::Copy));
        let ctrl = Intent {
            ctrl: true,
            ..both()
        };
        assert_eq!(choose_mode(ctrl, true), Some(Mode::Copy));
        let shift = Intent {
            shift: true,
            ..both()
        };
        assert_eq!(choose_mode(shift, false), Some(Mode::Move));
    }

    #[test]
    fn a_source_that_only_allows_one_gets_that_one() {
        let copy_only = Intent {
            copy_offered: true,
            shift: true,
            ..Intent::default()
        };
        assert_eq!(choose_mode(copy_only, true), Some(Mode::Copy));
        assert_eq!(choose_mode(Intent::default(), true), None);
    }

    #[test]
    fn pointless_and_impossible_drops_are_refused() {
        let at = Location::local;
        assert!(!is_useful(&[], &at("/d"), Mode::Copy));
        assert!(!is_useful(&[at("/a")], &at("/a"), Mode::Copy));
        assert!(!is_useful(&[at("/a")], &at("/a/b"), Mode::Move));
        assert!(!is_useful(&[at("/d/f")], &at("/d"), Mode::Move));
        // A copy into the same folder makes a duplicate, which is something.
        assert!(is_useful(&[at("/d/f")], &at("/d"), Mode::Copy));
        assert!(is_useful(&[at("/d/f")], &at("/e"), Mode::Move));
    }

    #[test]
    fn drives_are_compared() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("f");
        std::fs::write(&file, "x").unwrap();
        let dest = Location::local(tmp.path());
        assert!(same_device(&[Location::local(&file)], &dest));
        assert!(!same_device(&[Location::local("/nonexistent/x")], &dest));
        // /proc is a filesystem of its own.
        assert!(!same_device(&[Location::local("/proc/version")], &dest));
    }
}
