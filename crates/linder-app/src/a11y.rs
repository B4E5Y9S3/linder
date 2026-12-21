// SPDX-License-Identifier: GPL-3.0-or-later
//! Names for screen readers. Icon-only buttons and the lists have no text of their own, and a
//! tooltip is not reliably announced, so each gets an explicit accessible label (D-048).

use gtk4::prelude::*;

/// Gives `widget` the accessible name `text`.
pub fn label(widget: &impl IsA<gtk4::Accessible>, text: &str) {
    widget.update_property(&[gtk4::accessible::Property::Label(text)]);
}
