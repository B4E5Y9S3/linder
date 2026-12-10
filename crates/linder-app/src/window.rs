// SPDX-License-Identifier: GPL-3.0-or-later
//! The main window.

use std::rc::Rc;

use gtk4::glib;
use gtk4::prelude::*;
use linder_core::backend::Backend;
use linder_core::{Location, paths};

use crate::columns_view::ColumnsView;
use crate::i18n::tr;

/// Builds and presents a window showing the home directory.
pub fn present(app: &gtk4::Application, backend: Rc<dyn Backend>) {
    let view = ColumnsView::new(backend, Location::local(paths::home_dir()));
    let window = gtk4::ApplicationWindow::builder()
        .application(app)
        .title(tr("Linder"))
        .default_width(1000)
        .default_height(640)
        .child(view.widget())
        .build();

    // The window owns the view: the closure lives as long as the window does.
    let keep_alive = view.clone();
    window.connect_close_request(move |_| {
        let _ = &keep_alive;
        glib::Propagation::Proceed
    });

    window.present();
    view.focus_first();
    tracing::info!("window presented");
}
