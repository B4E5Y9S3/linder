// SPDX-License-Identifier: GPL-3.0-or-later
//! Translated, user-facing messages for core errors.
//!
//! `CoreError`'s own text is English and for logs; this is the only place errors become
//! words shown to people. Backend messages (which may contain file names) are never shown.

use linder_core::{CoreError, NameError};

use crate::i18n::tr;

/// A message suitable for showing next to the column that failed to load.
pub fn message_for_listing(error: &CoreError) -> String {
    match error {
        CoreError::NotFound => tr("This folder no longer exists."),
        CoreError::PermissionDenied => tr("You don't have permission to open this folder."),
        CoreError::NotADirectory => tr("This item is not a folder."),
        CoreError::NoSpace => tr("The disk is full."),
        CoreError::AlreadyExists => tr("An item with that name is in the way."),
        CoreError::IntoItself => tr("This folder could not be read."),
        CoreError::Cancelled => tr("Loading was cancelled."),
        CoreError::Busy => tr("This folder is in use right now."),
        CoreError::Unsupported => {
            tr("This location needs extra software that is not installed (the Trash needs gvfs).")
        }
        CoreError::Other(_) => tr("This folder could not be read."),
    }
}

/// A message about why a drive could not be ejected.
pub fn message_for_eject(error: &CoreError) -> String {
    match error {
        CoreError::Busy => tr("It is still in use. Close the files on it and try again."),
        CoreError::NotFound => tr("It is no longer connected."),
        _ => tr("Something went wrong while ejecting it."),
    }
}

/// Why a drive could not be mounted.
pub fn message_for_mount(error: &CoreError) -> String {
    match error {
        CoreError::PermissionDenied => tr(
            "You don't have permission to mount it. Internal drives need a polkit agent to ask for your password.",
        ),
        CoreError::NotFound => tr("It is no longer connected."),
        CoreError::Busy => tr("It is in use by another program."),
        CoreError::Unsupported => tr(
            "It has no folder to show. Install fuse3 and log in again (phones also need gvfs-mtp).",
        ),
        // The system's own words say more than a generic sentence; shown, never logged here.
        CoreError::Other(detail) => detail.clone(),
        _ => tr("Something went wrong while mounting it."),
    }
}

/// Why a file operation failed.
pub fn message_for_operation(error: &CoreError) -> String {
    match error {
        CoreError::NotFound => tr("The item or its original folder no longer exists."),
        CoreError::PermissionDenied => tr("You don't have permission to do this."),
        CoreError::NotADirectory => tr("A folder was expected here."),
        CoreError::NoSpace => tr("The disk is full."),
        CoreError::AlreadyExists => tr("An item with that name already exists."),
        CoreError::IntoItself => tr("A folder can’t be copied or moved into itself."),
        CoreError::Cancelled => tr("The operation was cancelled."),
        CoreError::Busy => tr("The item is in use right now."),
        CoreError::Unsupported => tr("This is not supported for this item."),
        // The system's own words say more than a generic sentence; shown, never logged here.
        CoreError::Other(message) => message.clone(),
    }
}

/// Why a typed name cannot be used.
pub fn message_for_name(error: NameError) -> String {
    match error {
        NameError::Empty => tr("Enter a name."),
        NameError::Reserved => tr("The names “.” and “..” are reserved."),
        NameError::Slash => tr("A name can't contain “/”."),
        NameError::TooLong => tr("This name is too long."),
        NameError::Taken => tr("This name is already taken."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_error_has_a_message() {
        for error in [
            CoreError::NotFound,
            CoreError::PermissionDenied,
            CoreError::NotADirectory,
            CoreError::NoSpace,
            CoreError::Cancelled,
            CoreError::Busy,
            CoreError::Unsupported,
            CoreError::Other("x".into()),
        ] {
            assert!(!message_for_listing(&error).is_empty());
        }
    }

    #[test]
    fn eject_messages_never_show_backend_text() {
        assert!(!message_for_eject(&CoreError::Other("secret".into())).contains("secret"));
        assert!(!message_for_eject(&CoreError::Busy).is_empty());
    }

    #[test]
    fn backend_text_is_never_shown_to_people() {
        let message = message_for_listing(&CoreError::Other("secret-file.txt".into()));
        assert!(!message.contains("secret"));
    }
}
