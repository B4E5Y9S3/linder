// SPDX-License-Identifier: GPL-3.0-or-later
//! The app's blocking-work pool: a few worker threads fed from one queue.
//!
//! Image decoding must not run on the UI thread, and a fast scroll through many files must not
//! start dozens of decoders at once, so the number of workers is small and fixed. Jobs that were
//! cancelled while queued are skipped by `linder_core::run_blocking`.

use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use linder_core::BlockingPool;

type Job = Box<dyn FnOnce() + Send + 'static>;

/// A fixed-size thread pool. Dropping it lets the workers finish and exit.
pub struct ThreadPool {
    sender: Option<Sender<Job>>,
    workers: Vec<JoinHandle<()>>,
}

impl ThreadPool {
    /// Starts `threads` workers (at least one).
    pub fn new(threads: usize) -> Self {
        let (sender, receiver) = channel::<Job>();
        let receiver = Arc::new(Mutex::new(receiver));
        let workers = (0..threads.max(1))
            .map(|index| {
                let receiver = receiver.clone();
                std::thread::Builder::new()
                    .name(format!("linder-worker-{index}"))
                    .spawn(move || {
                        loop {
                            // Hold the lock only while waiting for the next job.
                            let job = receiver.lock().map(|queue| queue.recv());
                            match job {
                                Ok(Ok(job)) => job(),
                                _ => break,
                            }
                        }
                    })
                    .expect("could not start a worker thread")
            })
            .collect();
        Self {
            sender: Some(sender),
            workers,
        }
    }
}

impl BlockingPool for ThreadPool {
    fn spawn(&self, job: Job) {
        if let Some(sender) = &self.sender {
            let _ = sender.send(job);
        }
    }
}

impl Drop for ThreadPool {
    fn drop(&mut self) {
        // Closing the queue makes idle workers exit; busy ones finish their job first.
        self.sender.take();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    #[test]
    fn every_job_runs() {
        let pool = ThreadPool::new(2);
        let done = Arc::new(AtomicUsize::new(0));
        for _ in 0..20 {
            let done = done.clone();
            pool.spawn(Box::new(move || {
                done.fetch_add(1, Ordering::SeqCst);
            }));
        }
        drop(pool); // waits for the workers
        assert_eq!(done.load(Ordering::SeqCst), 20);
    }

    #[test]
    fn no_more_jobs_run_at_once_than_there_are_workers() {
        let pool = ThreadPool::new(2);
        let running = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        for _ in 0..8 {
            let (running, peak) = (running.clone(), peak.clone());
            pool.spawn(Box::new(move || {
                let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(20));
                running.fetch_sub(1, Ordering::SeqCst);
            }));
        }
        drop(pool);
        assert!(peak.load(Ordering::SeqCst) <= 2);
        assert!(peak.load(Ordering::SeqCst) >= 1);
    }
}
