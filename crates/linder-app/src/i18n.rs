// SPDX-License-Identifier: GPL-3.0-or-later
//! Translations via gettext. Every user-facing string goes through [`tr`].
//!
//! Only English exists for now; the scaffolding is here so strings are wrapped from the first
//! commit. Extract strings with the command in `po/README.md`.

use std::path::PathBuf;

use gettextrs::{LocaleCategory, bind_textdomain_codeset, bindtextdomain, setlocale, textdomain};

/// gettext text domain.
pub const DOMAIN: &str = "linder";

const DEFAULT_LOCALEDIR: &str = "/usr/share/locale";

/// Sets the process locale from the environment.
///
/// Must be the very first thing `main` does, before any thread is spawned: `setlocale` is not
/// thread-safe, which is why `gettext-rs` marks it `unsafe`.
pub fn init_locale() {
    // SAFETY: called once at the start of `main`, before the logging worker thread or GTK
    // start any other thread, so nothing can observe the locale changing concurrently.
    unsafe {
        setlocale(LocaleCategory::LcAll, "");
    }
}

/// Binds and selects the text domain. Call once at startup, after logging is set up.
///
/// The directory holding compiled catalogs can be overridden with `LINDER_LOCALEDIR`
/// (useful when running from a source checkout).
pub fn init() {
    let dir = std::env::var_os("LINDER_LOCALEDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_LOCALEDIR));
    if let Err(e) = bindtextdomain(DOMAIN, dir) {
        tracing::warn!(error = %e, "could not bind the text domain");
    }
    if let Err(e) = bind_textdomain_codeset(DOMAIN, "UTF-8") {
        tracing::warn!(error = %e, "could not set the text domain codeset");
    }
    if let Err(e) = textdomain(DOMAIN) {
        tracing::warn!(error = %e, "could not select the text domain");
    }
}

/// Translates a message. Returns the message itself when no translation exists.
///
/// `xgettext` finds these calls with `--keyword=tr`.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "first used by the window in feat/app-first-column"
    )
)]
pub fn tr(msgid: &str) -> String {
    gettextrs::dgettext(DOMAIN, msgid)
}

#[cfg(test)]
mod tests {
    use super::tr;

    #[test]
    fn untranslated_message_comes_back_unchanged() {
        assert_eq!(tr("Hello, Linder"), "Hello, Linder");
    }
}
