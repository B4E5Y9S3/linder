// SPDX-License-Identifier: GPL-3.0-or-later
//! What to call a content type and which icon to draw for it.

/// Themed icon names for a file with this content type, most specific first, following the
/// freedesktop icon naming convention (`image/png` -> `image-png`, then `image-x-generic`).
/// The last name is always a generic file icon.
pub fn icon_names(content_type: Option<&str>) -> Vec<String> {
    let mut names = Vec::new();
    if let Some(content_type) = content_type {
        let content_type = content_type.split(';').next().unwrap_or("").trim();
        if let Some((major, minor)) = content_type.split_once('/')
            && !major.is_empty()
            && !minor.is_empty()
        {
            names.push(format!("{major}-{}", minor.replace('/', "-")));
            names.push(format!("{major}-x-generic"));
        }
    }
    names.push("text-x-generic".to_owned());
    names.dedup();
    names
}

/// A human-readable, translated description of a content type ("PNG image"), if the system
/// knows one.
#[cfg(feature = "backend-gio")]
pub fn description(content_type: &str) -> Option<String> {
    let description = ::gio::content_type_get_description(content_type);
    (!description.is_empty()).then(|| description.to_string())
}

/// A human-readable description of a content type (unavailable without the GIO backend).
#[cfg(not(feature = "backend-gio"))]
pub fn description(_content_type: &str) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_names_go_from_specific_to_generic() {
        assert_eq!(
            icon_names(Some("image/png")),
            ["image-png", "image-x-generic", "text-x-generic"]
        );
        assert_eq!(
            icon_names(Some("text/plain")),
            ["text-plain", "text-x-generic"]
        );
        assert_eq!(icon_names(None), ["text-x-generic"]);
        assert_eq!(icon_names(Some("")), ["text-x-generic"]);
        assert_eq!(
            icon_names(Some("application/pdf; charset=binary")),
            ["application-pdf", "application-x-generic", "text-x-generic"]
        );
    }
}
