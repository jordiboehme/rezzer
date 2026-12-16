// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The worker pool of a run: scoped std threads that take jobs from one bounded channel and
//! give results back on another. The calling thread makes every job and handles every result,
//! so the journal, the counts and the folders made in the run stay on one thread.

use std::sync::mpsc::{TrySendError, channel, sync_channel};
use std::sync::{Mutex, PoisonError};

/// The calling thread's side of a pool run.
pub(crate) trait Feed {
    /// What a worker is given.
    type Job: Send;
    /// What a worker gives back.
    type Done: Send;
    /// The next job, or `None` when there is nothing more to give (or the run stops).
    fn next(&mut self) -> Option<Self::Job>;
    /// Handles one result.
    fn take(&mut self, done: Self::Done);
}

/// The number of workers a run uses when the caller names none: one fewer than the threads
/// the machine offers, so the caller's own thread (the journal, the progress) keeps one, and
/// at least one.
pub fn default_workers() -> usize {
    std::thread::available_parallelism()
        .map_or(1, |n| n.get().saturating_sub(1))
        .max(1)
}

/// Runs the jobs `feed` gives on `workers` threads (at least one) with `work`, and hands every
/// result to `feed` on the calling thread. At most `workers` jobs wait in the queue, so a run
/// of 100,000 units holds only a few open handles. Ends when `feed` gives no more jobs and
/// every job given has its result. `work` must not panic (the engine guards its own work); a
/// worker that panics anyway ends, its job has no result, and the panic is raised again here
/// once every other worker is done.
pub(crate) fn run<F: Feed>(
    workers: usize,
    feed: &mut F,
    work: &(dyn Fn(F::Job) -> F::Done + Sync),
) {
    let workers = workers.max(1);
    let (job_tx, job_rx) = sync_channel::<F::Job>(workers);
    let job_rx = Mutex::new(job_rx);
    let (done_tx, done_rx) = channel::<F::Done>();
    std::thread::scope(|scope| {
        for _ in 0..workers {
            let done_tx = done_tx.clone();
            let job_rx = &job_rx;
            scope.spawn(move || {
                loop {
                    // The lock is held only while waiting for a job, never while working.
                    let job = job_rx.lock().unwrap_or_else(PoisonError::into_inner).recv();
                    let Ok(job) = job else {
                        break;
                    };
                    if done_tx.send(work(job)).is_err() {
                        break;
                    }
                }
            });
        }
        // Only the workers hold a sender now: when they are all gone, the results end.
        drop(done_tx);
        let mut waiting: Option<F::Job> = None;
        loop {
            while let Ok(done) = done_rx.try_recv() {
                feed.take(done);
            }
            let job = match waiting.take() {
                Some(job) => job,
                None => match feed.next() {
                    Some(job) => job,
                    None => break,
                },
            };
            match job_tx.try_send(job) {
                Ok(()) => {}
                Err(TrySendError::Full(job)) => {
                    // Every queue place is taken: a result comes before a place is free.
                    waiting = Some(job);
                    match done_rx.recv() {
                        Ok(done) => feed.take(done),
                        Err(_) => break,
                    }
                }
                Err(TrySendError::Disconnected(_)) => break,
            }
        }
        drop(job_tx);
        for done in done_rx {
            feed.take(done);
        }
    });
}
