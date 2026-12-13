// SPDX-License-Identifier: GPL-3.0-or-later
//! Finds and installs the bundled WhiteSur icon theme.

use std::path::{Path, PathBuf};

use gtk4::{IconTheme, Settings, gdk, gio};

/// Name of the bundled theme (also the name of its folder).
pub const THEME_NAME: &str = "WhiteSur-filemanager-icons";

/// Where the theme may be, best first: an explicit override, an installed copy next to the
/// binary's prefix, the system-wide location, and the source checkout the binary was built from.
fn candidates() -> Vec<PathBuf> {
    let mut found = Vec::new();
    if let Some(dir) = std::env::var_os("LINDER_ICON_DIR") {
        found.push(PathBuf::from(dir));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(prefix) = exe.parent().and_then(Path::parent)
    {
        found.push(prefix.join("share/linder/icons"));
    }
    found.push(PathBuf::from("/usr/share/linder/icons"));
    found.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/icons"));
    found
}

/// The first candidate folder that contains the theme.
fn pick_root(candidates: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    candidates
        .into_iter()
        .find(|dir| dir.join(THEME_NAME).join("index.theme").is_file())
}

/// A themed icon that tries each name in turn and uses the first the theme has.
pub fn themed(names: &[String]) -> gio::ThemedIcon {
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    gio::ThemedIcon::from_names(&names)
}

/// Makes GTK use the bundled theme for every icon in the app. If the theme cannot be found the
/// system icon theme stays in effect.
pub fn install(display: &gdk::Display) {
    let Some(root) = pick_root(candidates()) else {
        tracing::warn!("the bundled icon theme was not found; using the system icon theme");
        return;
    };
    IconTheme::for_display(display).add_search_path(&root);
    Settings::for_display(display).set_gtk_icon_theme_name(Some(THEME_NAME));
    tracing::info!("using the bundled icon theme");
    tracing::debug!(root = ?root, "icon theme location");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_folder_that_holds_the_theme_wins() {
        let empty = tempfile::tempdir().unwrap();
        let with_theme = tempfile::tempdir().unwrap();
        let theme = with_theme.path().join(THEME_NAME);
        std::fs::create_dir_all(&theme).unwrap();
        std::fs::write(theme.join("index.theme"), "[Icon Theme]\n").unwrap();

        let picked = pick_root([
            PathBuf::from("/definitely/not/here"),
            empty.path().to_path_buf(),
            with_theme.path().to_path_buf(),
        ]);
        assert_eq!(picked.as_deref(), Some(with_theme.path()));
        assert_eq!(pick_root([empty.path().to_path_buf()]), None);
    }

    #[test]
    fn the_source_checkout_contains_the_theme() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/icons");
        assert!(pick_root([root]).is_some());
    }
}
