// SPDX-License-Identifier: GPL-3.0-or-later
//! Which tab goes where: the index arithmetic behind opening, closing and switching tabs,
//! kept apart from the toolkit so it can be tested.

/// Where a new tab goes: right after the active one, or first if there are none.
pub fn insert_position(active: Option<usize>, len: usize) -> usize {
    active.map_or(0, |active| (active + 1).min(len))
}

/// The active tab once `closed` is gone, or `None` if that was the last tab. Closing a tab
/// before the active one keeps the same tab active; closing the active one moves to the tab
/// that was after it, or the one before if it was the last.
pub fn active_after_close(len: usize, closed: usize, active: usize) -> Option<usize> {
    let left = len.checked_sub(1).filter(|&left| left > 0)?;
    Some(if closed < active {
        active - 1
    } else if closed == active {
        active.min(left - 1)
    } else {
        active
    })
}

/// The tab `steps` away from `active`, wrapping around at either end.
pub fn step(active: usize, len: usize, steps: isize) -> usize {
    if len == 0 {
        return 0;
    }
    (active as isize + steps).rem_euclid(len as isize) as usize
}

/// The index of tab number `n` (counting from 1), if there is one.
pub fn nth(n: u8, len: usize) -> Option<usize> {
    let index = usize::from(n).checked_sub(1)?;
    (index < len).then_some(index)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_tab_goes_after_the_active_one() {
        assert_eq!(insert_position(None, 0), 0);
        assert_eq!(insert_position(Some(0), 3), 1);
        assert_eq!(insert_position(Some(2), 3), 3);
    }

    #[test]
    fn closing_keeps_a_sensible_tab_active() {
        // Tabs A B C D, with the active one marked by its index.
        assert_eq!(active_after_close(4, 0, 2), Some(1), "before: same tab");
        assert_eq!(active_after_close(4, 3, 2), Some(2), "after: untouched");
        assert_eq!(active_after_close(4, 2, 2), Some(2), "active: the next one");
        assert_eq!(
            active_after_close(4, 3, 3),
            Some(2),
            "last active: the one before"
        );
        assert_eq!(active_after_close(1, 0, 0), None, "the only tab");
        assert_eq!(active_after_close(2, 0, 0), Some(0));
    }

    #[test]
    fn stepping_wraps_and_numbers_count_from_one() {
        assert_eq!(step(0, 3, -1), 2);
        assert_eq!(step(2, 3, 1), 0);
        assert_eq!(step(1, 3, 1), 2);
        assert_eq!(step(0, 0, 1), 0);
        assert_eq!(nth(1, 3), Some(0));
        assert_eq!(nth(3, 3), Some(2));
        assert_eq!(nth(4, 3), None);
        assert_eq!(nth(0, 3), None);
    }
}
