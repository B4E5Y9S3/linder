// SPDX-License-Identifier: GPL-3.0-or-later
//! Turns key presses into [`Accel`]s, and checks that the key names in the settings exist.

use gtk4::gdk;
use linder_core::{Accel, Bindings, Issue};

/// The accelerator a key press means, for looking up in [`Bindings`].
pub fn accel_of(key: gdk::Key, state: gdk::ModifierType) -> Accel {
    let name = key
        .to_lower()
        .name()
        .map(|n| n.to_string())
        .unwrap_or_default();
    Accel {
        ctrl: state.contains(gdk::ModifierType::CONTROL_MASK),
        shift: state.contains(gdk::ModifierType::SHIFT_MASK),
        alt: state.contains(gdk::ModifierType::ALT_MASK),
        logo: state.intersects(gdk::ModifierType::SUPER_MASK | gdk::ModifierType::META_MASK),
        key: base_name(&name),
    }
}

/// The keypad's arrows, Enter and Delete are the same keys as the main ones to the bindings.
fn base_name(name: &str) -> String {
    // Shift+Tab is a key of its own to GDK.
    if name == "ISO_Left_Tab" {
        return "Tab".to_owned();
    }
    match name
        .strip_prefix("KP_")
        .or_else(|| name.strip_prefix("kp_"))
    {
        Some("Enter" | "enter") => "Return".to_owned(),
        Some(
            rest @ ("Delete" | "Left" | "Right" | "Up" | "Down" | "Home" | "End" | "Insert"
            | "delete" | "left" | "right" | "up" | "down" | "home" | "end" | "insert"),
        ) => rest.to_owned(),
        _ => name.to_owned(),
    }
}

/// Every key in `bindings` must be a key GDK knows. Returns what is not.
pub fn unknown_keys(bindings: &Bindings) -> Vec<Issue> {
    bindings
        .all_accels()
        .filter(|(_, accel)| gdk::Key::from_name(&accel.key).is_none())
        .map(|(action, accel)| {
            Issue::new(
                format!("keys.{}", action.name()),
                format!(
                    "“{}” is not a key name GTK knows (the key bindings were not changed)",
                    accel.key
                ),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presses_become_the_accelerators_the_settings_use() {
        let ctrl_shift = gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK;
        // Shift makes GDK report the capital letter; bindings are written in lower case.
        assert_eq!(
            accel_of(gdk::Key::N, ctrl_shift),
            linder_core::keys::parse_accel("<Ctrl><Shift>n").unwrap()
        );
        assert_eq!(
            accel_of(gdk::Key::KP_Enter, gdk::ModifierType::empty()),
            linder_core::keys::parse_accel("Return").unwrap()
        );
        assert_eq!(
            accel_of(gdk::Key::KP_Delete, gdk::ModifierType::SHIFT_MASK),
            linder_core::keys::parse_accel("<Shift>Delete").unwrap()
        );
        assert_eq!(
            accel_of(
                gdk::Key::ISO_Left_Tab,
                gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK
            ),
            linder_core::keys::parse_accel("<Ctrl><Shift>Tab").unwrap()
        );
        // Num Lock and Caps Lock are not modifiers we care about.
        assert_eq!(
            accel_of(gdk::Key::F2, gdk::ModifierType::LOCK_MASK),
            linder_core::keys::parse_accel("F2").unwrap()
        );
    }

    #[test]
    fn the_default_keys_are_all_known_to_gdk() {
        assert!(unknown_keys(&Bindings::default()).is_empty());
        let wrong = linder_core::keys::Bindings::build(
            &[("rename".to_owned(), vec!["NoSuchKey".to_owned()])]
                .into_iter()
                .collect(),
        )
        .unwrap();
        assert_eq!(unknown_keys(&wrong).len(), 1);
    }
}
