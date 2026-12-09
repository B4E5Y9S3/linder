// SPDX-License-Identifier: GPL-3.0-or-later
//! Helpers shared by this crate's tests.

use std::future::Future;

/// Runs a future to completion.
///
/// With the GIO backend enabled this spins a private glib main context, because GIO delivers
/// async results through the main context. Each call uses its own context so tests can run in
/// parallel threads.
#[cfg(feature = "backend-gio")]
pub(crate) fn block_on<F: Future>(future: F) -> F::Output {
    let ctx = ::gio::glib::MainContext::new();
    ctx.with_thread_default(|| ctx.block_on(future))
        .expect("could not acquire a glib main context")
}

/// Runs a future to completion (no GIO backend compiled in).
#[cfg(not(feature = "backend-gio"))]
pub(crate) fn block_on<F: Future>(future: F) -> F::Output {
    futures::executor::block_on(future)
}
