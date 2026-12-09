// SPDX-License-Identifier: GPL-3.0-or-later
//! The main window. In 0.0.1 it holds a single column showing the home directory.

use std::rc::Rc;

use gtk4::glib;
use gtk4::prelude::*;
use linder_core::backend::Lister;
use linder_core::{Listing, ListingConfig, Location, paths};

use crate::column::Column;
use crate::errors::message_for_listing;
use crate::i18n::tr;

/// Builds and presents a window.
pub fn present(app: &gtk4::Application, backend: Rc<dyn Lister>) {
    let column = Column::new();
    let window = gtk4::ApplicationWindow::builder()
        .application(app)
        .title(tr("Linder"))
        .default_width(900)
        .default_height(600)
        .child(column.widget())
        .build();
    window.present();
    tracing::info!("window presented");

    load_directory(
        &column,
        backend.as_ref(),
        Location::local(paths::home_dir()),
    );
}

/// Lists `dir` into `column` on the glib main context.
fn load_directory(column: &Column, backend: &dyn Lister, dir: Location) {
    let column = column.clone();
    let stream = backend.list(&dir);
    glib::spawn_future_local(async move {
        let listing = Listing::new(ListingConfig::default());
        let result = listing
            .populate(stream, |changes| column.apply(changes, &listing))
            .await;
        if let Err(error) = result {
            column.show_error(&message_for_listing(&error));
        }
    });
}
