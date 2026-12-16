// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! How far a run is. The engine writes into a [`ProgressCell`]; a caller on another thread (the
//! CLI's progress line, the MCP `job` tool) reads snapshots of it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::state::Summary;

/// What [`Progress::done`] and [`Progress::total`] count.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgressUnit {
    /// Source units (files and archive members). What a folder run counts.
    #[default]
    Items,
    /// Bytes of one large source.
    Bytes,
    /// Pages of one large document.
    Pages,
}

impl ProgressUnit {
    fn word(self) -> &'static str {
        match self {
            ProgressUnit::Items => "items",
            ProgressUnit::Bytes => "bytes",
            ProgressUnit::Pages => "pages",
        }
    }
}

/// How far a run is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Progress {
    /// The step the run is in: `planning`, `hashing` (a ZIP archive, once the run has passed
    /// its refusals), `walking`, `reading`, `writing overviews` or `done`.
    /// A stopped or failed run stays in the step it was in: the end is told by
    /// [`ProgressCell::finished`] and the run's status, not by this phase.
    pub phase: String,
    /// The units handled so far (read, unchanged or not read).
    pub done: u64,
    /// The units of the run, once the walk has counted them.
    pub total: Option<u64>,
    /// What `done` and `total` count.
    pub unit: ProgressUnit,
    /// Units read in this run.
    pub read: u64,
    /// Units left as they were: unchanged since the last run, among them the members of an
    /// unchanged archive.
    pub unchanged: u64,
    /// Not-read lines so far: units not read and the losses the walk found (an entry it could
    /// not open, a hidden file). The losses are no units, so with them this can be more than
    /// `done - read - unchanged`.
    pub not_read: u64,
    /// Seconds left, only once [`eta`] has enough to go on.
    pub eta_seconds: Option<u64>,
}

/// A [`Progress`] shared between the run and its watchers.
#[derive(Debug, Default)]
pub struct ProgressCell {
    inner: Mutex<Progress>,
    /// When the units to read began, and how many there are; the ETA's clock and size.
    reading: Mutex<Option<(Instant, u64)>>,
    finished: AtomicBool,
}

impl ProgressCell {
    /// A cell with an empty progress.
    pub fn new() -> ProgressCell {
        ProgressCell::default()
    }

    /// Changes the progress in place.
    pub fn update(&self, f: impl FnOnce(&mut Progress)) {
        // A watcher that panicked while holding the lock leaves a whole value behind: every
        // change is one call of `f`.
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        f(&mut guard);
    }

    /// A copy of the progress now.
    pub fn snapshot(&self) -> Progress {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// True once the run has stored its final status and will not change the progress again.
    /// The run sets it as its last step on every path: done, stopped and failed. A watcher
    /// reads this first and then takes one more [`snapshot`](ProgressCell::snapshot): that
    /// snapshot holds the final counts. A snapshot taken before this can miss the last update.
    pub fn finished(&self) -> bool {
        self.finished.load(Ordering::SeqCst)
    }

    /// Starts a run: an empty progress in `phase`, the clock of the ETA at zero.
    pub(crate) fn begin(&self, phase: &str) {
        self.finished.store(false, Ordering::SeqCst);
        *self.reading.lock().unwrap_or_else(PoisonError::into_inner) = None;
        self.update(|p| {
            *p = Progress {
                phase: phase.to_string(),
                ..Progress::default()
            };
        });
    }

    /// Handles `by` more units and takes the counts from `s`, the one place that counts them.
    pub(crate) fn advance(&self, by: u64, s: &Summary) {
        let reading = *self.reading.lock().unwrap_or_else(PoisonError::into_inner);
        self.update(|p| {
            p.done += by;
            p.read = s.read;
            p.unchanged = s.unchanged;
            p.not_read = s.not_read;
            // The rate is that of the units read, not of the unchanged ones that finish at
            // once; the units left are all those not handled yet.
            p.eta_seconds = match (p.total, reading) {
                (Some(total), Some((since, to_read))) => eta_reading(
                    s.read,
                    to_read,
                    total.saturating_sub(p.done),
                    since.elapsed(),
                ),
                _ => None,
            };
        });
    }

    /// The units to read are known (the unchanged and settled ones are counted): the ETA's
    /// rate starts here.
    pub(crate) fn start_reading(&self, to_read: u64) {
        *self.reading.lock().unwrap_or_else(PoisonError::into_inner) =
            Some((Instant::now(), to_read));
    }

    /// Marks the run as over. Only the run calls this, as its last step.
    pub(crate) fn finish(&self) {
        self.finished.store(true, Ordering::SeqCst);
    }
}

/// An ETA is shown only once this share of the work is done: before it the speed is a guess.
/// `done * ETA_MIN_SHARE >= total` is 5 percent.
const ETA_MIN_SHARE: u64 = 20;

/// ... and once the run has worked this long, so a burst of fast units at the start does not
/// promise a time the rest will not keep.
const ETA_MIN_ELAPSED: Duration = Duration::from_secs(30);

/// Seconds left at the speed so far, only once 5 percent of the work is done and the run has
/// worked for 30 seconds.
pub fn eta(done: u64, total: u64, elapsed: Duration) -> Option<u64> {
    if done == 0 || total == 0 || done.saturating_mul(ETA_MIN_SHARE) < total {
        return None;
    }
    if elapsed < ETA_MIN_ELAPSED {
        return None;
    }
    let left = u128::from(total.saturating_sub(done));
    let seconds = elapsed.as_millis() * left / (u128::from(done) * 1000);
    Some(u64::try_from(seconds).unwrap_or(u64::MAX))
}

/// Seconds left when `read` of `to_read` units that need reading are read in `elapsed`, and
/// `left` units are still to come. The unchanged and settled units of a re-run finish at once
/// and are no measure of the speed of the rest, so the rate and the 5 percent gate count only
/// the units that need reading. The 30 s gate is the same as [`eta`]'s.
pub fn eta_reading(read: u64, to_read: u64, left: u64, elapsed: Duration) -> Option<u64> {
    if read == 0 || to_read == 0 || read.saturating_mul(ETA_MIN_SHARE) < to_read {
        return None;
    }
    if elapsed < ETA_MIN_ELAPSED {
        return None;
    }
    let seconds = elapsed.as_millis() * u128::from(left) / (u128::from(read) * 1000);
    Some(u64::try_from(seconds).unwrap_or(u64::MAX))
}

/// The least time between two lines on a terminal (four a second at most).
const TERMINAL_EVERY: Duration = Duration::from_millis(250);

/// The least time between two lines when stderr is no terminal (a log, a pipe).
const PLAIN_EVERY: Duration = Duration::from_secs(10);

/// Decides when a progress line is shown. The caller gives the time, so nothing here reads a
/// clock.
#[derive(Debug)]
pub struct ProgressLine {
    every: Duration,
    last: Option<Duration>,
}

impl ProgressLine {
    /// A line for a terminal (`true`) or for a log.
    pub fn new(terminal: bool) -> ProgressLine {
        ProgressLine {
            every: if terminal {
                TERMINAL_EVERY
            } else {
                PLAIN_EVERY
            },
            last: None,
        }
    }

    /// The line for `p` when one is due at `now` (the time since the run began), else `None`.
    /// The first offer always gives a line.
    pub fn offer(&mut self, now: Duration, p: &Progress) -> Option<String> {
        if let Some(last) = self.last
            && now.saturating_sub(last) < self.every
        {
            return None;
        }
        self.last = Some(now);
        Some(line(p))
    }
}

/// `reading: 3 of 5 items, 2 unchanged, 0 not read, about 2 min left`.
fn line(p: &Progress) -> String {
    let unit = p.unit.word();
    let mut s = match p.total {
        Some(total) => format!("{}: {} of {total} {unit}", p.phase, p.done),
        None => format!("{}: {} {unit}", p.phase, p.done),
    };
    s.push_str(&format!(
        ", {} unchanged, {} not read",
        p.unchanged, p.not_read
    ));
    if let Some(seconds) = p.eta_seconds {
        s.push_str(&format!(", about {} left", span(seconds)));
    }
    s
}

/// A time span in plain words, rounded: `40 s`, `2 min`, `1 h 5 min`.
fn span(seconds: u64) -> String {
    if seconds < 60 {
        format!("{seconds} s")
    } else if seconds < 3600 {
        format!("{} min", (seconds + 30) / 60)
    } else {
        let minutes = (seconds + 30) / 60;
        format!("{} h {} min", minutes / 60, minutes % 60)
    }
}

/// The summary a finished run prints on stdout. The mails, attachments and copies follow only
/// when the run folder holds mail, so a run without mail keeps its line.
pub fn summary_line(run: &str, s: &Summary) -> String {
    let mut line = format!(
        "converted {run}: {} read, {} unchanged, {} removed, {} not read",
        s.read, s.unchanged, s.removed, s.not_read
    );
    if s.mails > 0 || s.attachments > 0 || s.copies > 0 {
        line.push_str(&format!(
            "; {}, {}, {}",
            counted(s.mails, "mail", "mails"),
            counted(s.attachments, "attachment", "attachments"),
            counted(s.copies, "copy", "copies")
        ));
    }
    line
}

/// `n` with the noun in the number it needs: `1 copy`, `0 copies`.
fn counted(n: u64, one: &str, more: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { more })
}
