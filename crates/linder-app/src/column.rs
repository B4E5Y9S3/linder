// SPDX-License-Identifier: GPL-3.0-or-later
//! One Miller column: a virtualized list of a directory's entries.

use gtk4::prelude::*;
use gtk4::{gio, pango};
use linder_core::{Entry, EntryKind, Listing, ListingChange};

use crate::entry_object::EntryObject;

/// A column showing one directory. Cloning gives another handle to the same widgets.
#[derive(Clone)]
pub struct Column {
    root: gtk4::Box,
    store: gio::ListStore,
    error: gtk4::Label,
}

impl Column {
    /// Creates an empty column.
    pub fn new() -> Self {
        let store = gio::ListStore::new::<EntryObject>();
        let selection = gtk4::SingleSelection::new(Some(store.clone()));

        let factory = gtk4::SignalListItemFactory::new();
        factory.connect_setup(|_, item| {
            let Some(item) = item.downcast_ref::<gtk4::ListItem>() else {
                return;
            };
            let icon = gtk4::Image::new();
            let label = gtk4::Label::builder()
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(pango::EllipsizeMode::End)
                .build();
            let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
            row.append(&icon);
            row.append(&label);
            item.set_child(Some(&row));
        });
        factory.connect_bind(|_, item| {
            let Some(item) = item.downcast_ref::<gtk4::ListItem>() else {
                return;
            };
            let Some(object) = item.item().and_downcast::<EntryObject>() else {
                return;
            };
            let Some(row) = item.child().and_downcast::<gtk4::Box>() else {
                return;
            };
            let icon = row.first_child().and_downcast::<gtk4::Image>();
            let label = icon
                .as_ref()
                .and_then(|i| i.next_sibling())
                .and_downcast::<gtk4::Label>();
            let entry = object.entry();
            if let Some(icon) = icon {
                icon.set_icon_name(Some(icon_name(&entry)));
            }
            if let Some(label) = label {
                label.set_text(&entry.display_name);
            }
        });

        let list = gtk4::ListView::new(Some(selection), Some(factory));
        let scrolled = gtk4::ScrolledWindow::builder()
            .child(&list)
            .vexpand(true)
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .build();

        let error = gtk4::Label::builder()
            .wrap(true)
            .xalign(0.0)
            .margin_start(12)
            .margin_end(12)
            .margin_top(8)
            .margin_bottom(8)
            .css_classes(["error"])
            .visible(false)
            .build();

        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        root.append(&error);
        root.append(&scrolled);
        Self { root, store, error }
    }

    /// The widget to put into a window.
    pub fn widget(&self) -> &gtk4::Box {
        &self.root
    }

    /// Mirrors listing changes into the list model.
    pub fn apply(&self, changes: Vec<ListingChange>, listing: &Listing) {
        for change in changes {
            match change {
                ListingChange::Reset => {
                    let objects: Vec<EntryObject> = listing
                        .snapshot()
                        .into_iter()
                        .map(EntryObject::new)
                        .collect();
                    self.store.remove_all();
                    self.store.extend_from_slice(&objects);
                }
                ListingChange::Insert { index, entry } => {
                    self.store.insert(index as u32, &EntryObject::new(entry));
                }
                _ => tracing::warn!("ignoring a listing change this version does not know"),
            }
        }
        tracing::debug!(items = self.store.n_items(), "column updated");
    }

    /// Shows a message above the list. Entries already shown stay visible.
    pub fn show_error(&self, message: &str) {
        self.error.set_text(message);
        self.error.set_visible(true);
    }
}

/// A themed icon name for an entry. Replaced by the bundled WhiteSur mapping in 0.0.3.
fn icon_name(entry: &Entry) -> &'static str {
    match &entry.kind {
        EntryKind::Dir => "folder",
        EntryKind::Symlink(link) if link.broken => "dialog-warning",
        EntryKind::Symlink(link) if link.points_to_dir => "folder",
        EntryKind::File | EntryKind::Symlink(_) | EntryKind::Special => "text-x-generic",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use linder_core::{Location, SymlinkInfo};

    fn entry(kind: EntryKind) -> Entry {
        Entry::new(Location::local("/x"), kind)
    }
    fn link(broken: bool, points_to_dir: bool) -> EntryKind {
        EntryKind::Symlink(SymlinkInfo {
            target: None,
            broken,
            points_to_dir,
        })
    }

    #[test]
    fn icons_follow_the_kind_of_entry() {
        assert_eq!(icon_name(&entry(EntryKind::Dir)), "folder");
        assert_eq!(icon_name(&entry(link(false, true))), "folder");
        assert_eq!(icon_name(&entry(link(true, false))), "dialog-warning");
        assert_eq!(icon_name(&entry(link(false, false))), "text-x-generic");
        assert_eq!(icon_name(&entry(EntryKind::File)), "text-x-generic");
        assert_eq!(icon_name(&entry(EntryKind::Special)), "text-x-generic");
    }
}
