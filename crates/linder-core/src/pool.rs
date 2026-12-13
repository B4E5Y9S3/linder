// SPDX-License-Identifier: GPL-3.0-or-later
//! Running blocking work (image decoding, mostly) without the core spawning threads itself.
//!
//! The app implements [`BlockingPool`] (a small bounded thread pool) and hands it to the core.
//! [`run_blocking`] turns a closure into a future that can be dropped to cancel: a job that has
//! not started yet is skipped, and a running job can notice through its [`CancelToken`].

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use futures::channel::oneshot;

use crate::error::CoreError;

/// Somewhere to run blocking closures. Implementations bound how many run at once.
pub trait BlockingPool {
    /// Runs `job` on another thread, eventually.
    fn spawn(&self, job: Box<dyn FnOnce() + Send + 'static>);
}

/// Tells a blocking job that nobody wants its result any more.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    /// A token that has not been cancelled.
    pub fn new() -> Self {
        Self::default()
    }

    /// Cancels the token.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    /// Whether the result is no longer wanted.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// Cancels its token when dropped.
struct CancelOnDrop(CancelToken);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// Runs `job` on `pool` and waits for its result. Dropping the returned future cancels the job's
/// token; if the job had not started it never runs. Returns [`CoreError::Cancelled`] if the job
/// was skipped or the pool went away.
pub async fn run_blocking<T, F>(pool: &dyn BlockingPool, job: F) -> Result<T, CoreError>
where
    T: Send + 'static,
    F: FnOnce(&CancelToken) -> T + Send + 'static,
{
    let token = CancelToken::new();
    let _cancel_when_dropped = CancelOnDrop(token.clone());
    let (sender, receiver) = oneshot::channel();
    let job_token = token.clone();
    pool.spawn(Box::new(move || {
        if job_token.is_cancelled() {
            return;
        }
        let value = job(&job_token);
        let _ = sender.send(value);
    }));
    receiver.await.map_err(|_| CoreError::Cancelled)
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// Runs every job on a fresh thread.
    pub struct ThreadPerJob;

    impl BlockingPool for ThreadPerJob {
        fn spawn(&self, job: Box<dyn FnOnce() + Send + 'static>) {
            std::thread::spawn(job);
        }
    }

    /// Collects jobs without running them, so a test decides when (and whether) they run.
    #[derive(Default)]
    pub struct Manual(pub std::sync::Mutex<Vec<Box<dyn FnOnce() + Send + 'static>>>);

    impl BlockingPool for Manual {
        fn spawn(&self, job: Box<dyn FnOnce() + Send + 'static>) {
            self.0.lock().unwrap().push(job);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{Manual, ThreadPerJob};
    use super::*;

    #[test]
    fn a_job_runs_and_returns_its_value() {
        let value = futures::executor::block_on(run_blocking(&ThreadPerJob, |_| 40 + 2));
        assert_eq!(value, Ok(42));
    }

    #[test]
    fn dropping_the_future_before_the_job_starts_skips_the_job() {
        let pool = Manual::default();
        let ran = Arc::new(AtomicBool::new(false));
        let flag = ran.clone();
        let mut future = Box::pin(run_blocking(&pool, move |_| {
            flag.store(true, Ordering::Relaxed);
        }));
        // Poll once so the job is queued, then give up on it.
        assert!(futures::FutureExt::now_or_never(&mut future).is_none());
        drop(future);
        for job in pool.0.lock().unwrap().drain(..) {
            job();
        }
        assert!(!ran.load(Ordering::Relaxed));
    }

    #[test]
    fn a_running_job_sees_the_cancellation() {
        let pool = Manual::default();
        let started = Arc::new(AtomicBool::new(false));
        let seen = Arc::new(AtomicBool::new(false));
        let (started_flag, seen_flag) = (started.clone(), seen.clone());
        let mut future = Box::pin(run_blocking(&pool, move |token| {
            started_flag.store(true, Ordering::Relaxed);
            // Wait (briefly) until the consumer gives up.
            for _ in 0..400 {
                if token.is_cancelled() {
                    seen_flag.store(true, Ordering::Relaxed);
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }));
        assert!(futures::FutureExt::now_or_never(&mut future).is_none());
        let job = pool.0.lock().unwrap().pop().unwrap();
        let worker = std::thread::spawn(job);
        // Only give up once the job is really running, otherwise it would be skipped instead.
        while !started.load(Ordering::Relaxed) {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        drop(future);
        worker.join().unwrap();
        assert!(seen.load(Ordering::Relaxed));
    }
}
