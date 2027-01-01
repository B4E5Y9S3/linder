// SPDX-License-Identifier: GPL-3.0-or-later
//! What is on its way out: being moved to the Trash or deleted, in any window (D-067). It is
//! no longer listed, and nothing else may be done with it until that has ended.

use std::cell::RefCell;

use linder_core::{Location, Operation};

thread_local! {
    static LEAVING: RefCell<Vec<Location>> = RefCell::default();
}

pub fn add(items: &[Location]) {
    LEAVING.with_borrow_mut(|all| all.extend_from_slice(items));
}

pub fn remove(items: &[Location]) {
    LEAVING.with_borrow_mut(|all| {
        for item in items {
            if let Some(at) = all.iter().position(|l| l == item) {
                all.swap_remove(at);
            }
        }
    });
}

/// Whether this is going, itself or with a folder it is in.
pub fn covers(location: &Location) -> bool {
    LEAVING.with_borrow(|all| all.iter().any(|gone| location.is_within(gone)))
}

/// Whether an operation would get in the way: it works on something that is going, or on a
/// folder that holds some of it.
pub fn blocks(operation: &Operation) -> bool {
    let clashes = |at: &Location| {
        LEAVING.with_borrow(|all| {
            all.iter()
                .any(|gone| at.is_within(gone) || gone.is_within(at))
        })
    };
    match operation {
        Operation::Trash { items } | Operation::Delete { items } | Operation::Restore { items } => {
            items.iter().any(clashes)
        }
        Operation::Rename { item, .. } => clashes(item),
        // Putting something next to what is going is fine; inside it is not.
        Operation::NewFolder { parent, .. } => covers(parent),
        Operation::Transfer { items, .. } => {
            items.iter().any(|i| clashes(&i.src) || covers(&i.dest_dir))
        }
        Operation::EmptyTrash => LEAVING.with_borrow(|all| !all.is_empty()),
    }
}
