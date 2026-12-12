// SPDX-License-Identifier: GPL-3.0-or-later
//! Loads the application stylesheet.

use gtk4::{
    CssProvider, STYLE_PROVIDER_PRIORITY_APPLICATION, gdk, style_context_add_provider_for_display,
};

const CSS: &str = include_str!("style.css");

/// Applies the stylesheet to every window of the app.
pub fn install(display: &gdk::Display) {
    let provider = CssProvider::new();
    provider.load_from_string(CSS);
    style_context_add_provider_for_display(display, &provider, STYLE_PROVIDER_PRIORITY_APPLICATION);
}
