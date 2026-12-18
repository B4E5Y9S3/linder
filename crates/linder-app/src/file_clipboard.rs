// SPDX-License-Identifier: GPL-3.0-or-later
//! The system clipboard, as a list of files others can paste (D-040).

use gtk4::prelude::*;
use gtk4::{gdk, glib};
use linder_core::clipboard::{self, ClipboardFiles, GNOME_FORMAT, KDE_CUT_FORMAT, URI_LIST_FORMAT};

#[derive(Clone)]
pub struct FileClipboard {
    clipboard: gdk::Clipboard,
}

impl FileClipboard {
    pub fn new(clipboard: gdk::Clipboard) -> Self {
        Self { clipboard }
    }

    /// Offers the files in the formats of all the major file managers.
    pub fn set(&self, files: &ClipboardFiles) {
        let text = clipboard::encode(files);
        let providers: Vec<gdk::ContentProvider> = [
            (GNOME_FORMAT, text.gnome),
            (URI_LIST_FORMAT, text.uri_list),
            (KDE_CUT_FORMAT, text.kde_cut),
        ]
        .into_iter()
        .map(|(format, text)| {
            gdk::ContentProvider::for_bytes(format, &glib::Bytes::from_owned(text.into_bytes()))
        })
        .collect();
        if self
            .clipboard
            .set_content(Some(&gdk::ContentProvider::new_union(&providers)))
            .is_err()
        {
            tracing::warn!("the clipboard could not be set");
        }
    }

    /// Empties the clipboard, after a cut has been pasted.
    pub fn clear(&self) {
        let _ = self.clipboard.set_content(None::<&gdk::ContentProvider>);
    }

    /// Whether there is something to paste. Cheap enough for building a menu.
    pub fn has_files(&self) -> bool {
        let formats = self.clipboard.formats();
        formats.contain_mime_type(GNOME_FORMAT) || formats.contain_mime_type(URI_LIST_FORMAT)
    }

    pub async fn read(&self) -> Option<ClipboardFiles> {
        let formats = self.clipboard.formats();
        if formats.contain_mime_type(GNOME_FORMAT) {
            return clipboard::parse_gnome(&self.read_text(GNOME_FORMAT).await?);
        }
        if formats.contain_mime_type(URI_LIST_FORMAT) {
            let list = self.read_text(URI_LIST_FORMAT).await?;
            let cut = if formats.contain_mime_type(KDE_CUT_FORMAT) {
                self.read_text(KDE_CUT_FORMAT).await
            } else {
                None
            };
            return clipboard::parse_uri_list(&list, cut.as_deref());
        }
        None
    }

    async fn read_text(&self, format: &str) -> Option<String> {
        let (stream, _) = self
            .clipboard
            .read_future(&[format], glib::Priority::DEFAULT)
            .await
            .ok()?;
        let mut data = Vec::new();
        loop {
            let chunk = stream
                .read_bytes_future(64 * 1024, glib::Priority::DEFAULT)
                .await
                .ok()?;
            if chunk.is_empty() {
                return String::from_utf8(data).ok();
            }
            data.extend_from_slice(&chunk);
        }
    }
}
