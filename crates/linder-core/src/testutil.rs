// SPDX-License-Identifier: GPL-3.0-or-later
//! Helpers shared by this crate's tests.

use std::future::Future;
use std::time::Duration;

use futures::{Stream, StreamExt};

/// Runs `f` with a private glib main context as the thread default (no-op without the GIO
/// backend). GIO delivers async results and monitor events through the thread-default context
/// that was current when the operation started, so everything a test does must happen inside
/// one such context. Each call uses its own context so tests can run in parallel threads.
#[cfg(feature = "backend-gio")]
pub(crate) fn in_context<R>(f: impl FnOnce() -> R) -> R {
    let ctx = ::gio::glib::MainContext::new();
    ctx.with_thread_default(f)
        .expect("could not acquire a glib main context")
}

/// Runs `f` (the GIO backend is not compiled in, so no main context is needed).
#[cfg(not(feature = "backend-gio"))]
pub(crate) fn in_context<R>(f: impl FnOnce() -> R) -> R {
    f()
}

/// Runs a future to completion on the thread-default glib main context (see [`in_context`]),
/// or on a private one if the test made none: the process-wide context can only be used by one
/// test thread at a time.
#[cfg(feature = "backend-gio")]
pub(crate) fn block_on<F: Future>(future: F) -> F::Output {
    match ::gio::glib::MainContext::thread_default() {
        Some(context) => context.block_on(future),
        None => in_context(|| ::gio::glib::MainContext::ref_thread_default().block_on(future)),
    }
}

/// Runs a future to completion (no GIO backend compiled in).
#[cfg(not(feature = "backend-gio"))]
pub(crate) fn block_on<F: Future>(future: F) -> F::Output {
    futures::executor::block_on(future)
}

/// Waits for `duration` (a no-op without the GIO backend, whose fake needs no waiting).
#[cfg(feature = "backend-gio")]
pub(crate) async fn sleep(duration: Duration) {
    ::gio::glib::timeout_future(duration).await;
}

/// Waits for `duration` (a no-op without the GIO backend, whose fake needs no waiting).
#[cfg(not(feature = "backend-gio"))]
pub(crate) async fn sleep(_duration: Duration) {}

/// The next item of `stream`, or `None` if the stream ended or nothing arrived in time.
#[cfg(feature = "backend-gio")]
pub(crate) async fn next_with_timeout<S: Stream + Unpin>(
    stream: &mut S,
    timeout: Duration,
) -> Option<S::Item> {
    use futures::future::{Either, select};
    match select(stream.next(), ::gio::glib::timeout_future(timeout)).await {
        Either::Left((item, _)) => item,
        Either::Right(_) => None,
    }
}

/// The next item of `stream` if one is already queued (the fake backend delivers synchronously).
#[cfg(not(feature = "backend-gio"))]
pub(crate) async fn next_with_timeout<S: Stream + Unpin>(
    stream: &mut S,
    _timeout: Duration,
) -> Option<S::Item> {
    use futures::FutureExt;
    stream.next().now_or_never().flatten()
}
