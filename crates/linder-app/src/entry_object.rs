// SPDX-License-Identifier: GPL-3.0-or-later
//! [`EntryObject`]: a thin GObject wrapper so a core [`Entry`] can live in a GTK list model.

use std::cell::RefCell;

use gtk4::glib;
use gtk4::subclass::prelude::*;
use linder_core::Entry;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct EntryObject {
        pub entry: RefCell<Option<Entry>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for EntryObject {
        const NAME: &'static str = "LinderEntryObject";
        type Type = super::EntryObject;
    }

    impl ObjectImpl for EntryObject {}
}

glib::wrapper! {
    /// Holds one [`Entry`]. Contains no GIO types: it only carries core data to the widgets.
    pub struct EntryObject(ObjectSubclass<imp::EntryObject>);
}

impl EntryObject {
    /// Wraps `entry`.
    pub fn new(entry: Entry) -> Self {
        let object: Self = glib::Object::new();
        object.imp().entry.replace(Some(entry));
        object
    }

    /// A copy of the wrapped entry.
    pub fn entry(&self) -> Entry {
        self.imp()
            .entry
            .borrow()
            .clone()
            .expect("an EntryObject is always created with an entry")
    }
}
