// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Size, depth, element and time limits that every reader enforces, plus panic containment.

mod alloc;
pub use alloc::{Allocator, moved_bytes};

use std::fmt;
use std::panic::{AssertUnwindSafe, UnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * MIB;

/// The longest declared MIME type kept, in bytes. RFC 6838 limits the type and the subtype
/// to 127 characters each; the rest of the 256 leaves room for a charset and a boundary. A
/// longer value is not a real type and is dropped, so a header of megabytes never reaches
/// the source, the cache key or the output.
pub const MAX_MIME_BYTES: usize = 256;

/// Configurable limits. Missing fields in a config file fall back to the defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    pub max_file_bytes: u64,
    /// The largest file sent inline (a `data:` URI over MCP), at most `max_file_bytes`. A
    /// file by path is bound by `max_file_bytes` only. See [`check_inline_bytes`].
    pub max_inline_bytes: u64,
    pub max_unpacked_bytes: u64,
    pub max_ratio: u32,
    pub max_depth: u32,
    /// In config files this is a whole number of seconds; sub-second parts are dropped on
    /// serialization. It bounds reading inside the readers and the enrich checks, not
    /// opening, hashing, rendering or serialization.
    #[serde(with = "duration_secs")]
    pub max_time: Duration,
    /// Memory cap, enforced where memory is countable. Readers bound the memory of the
    /// document they build through [`Limits::max_elements`].
    pub max_memory_bytes: u64,
    pub page_tokens: usize,
    /// The largest part in tokens when Rezzer writes files: a larger document is written as
    /// a main document plus parts. 0 writes one file. See [`check_part_size`].
    pub part_size: usize,
    /// Model elements (blocks, inlines, table cells) one read may build. This is how readers
    /// bound the memory of the document model; on a hit the reader stops with a `Limit` loss.
    pub max_elements: u64,
    /// Bytes of one text run (a paragraph, a cell, a line). The element budget counts
    /// model elements, not their size, so one huge paragraph or cell needs its own bound.
    /// See [`Budget::charge_text`].
    pub max_text_bytes: u64,
    /// The bytes Rezzer reads and unpacks from one container on disk (a ZIP, a mailbox). It
    /// is not a memory bound, since members are read one at a time, so it is no share of
    /// anything in memory. For a ZIP archive the total is planned from the sizes its directory
    /// declares, in archive order, so the same archive is cut the same way on every run; the
    /// members past it are not read, and each member is held to its declared size. The default, 1 TiB, is 25 times the 40 GB mailbox of the spec, and
    /// a container above it is far more likely damaged or hostile than real.
    pub max_container_bytes: u64,
    /// The entries of one container or one folder walk. For archives inside an archive it also
    /// bounds, together for one outermost archive, the journal lines they give (units, folder
    /// levels and not-read lines, the nested archives' own levels included): an archive that is
    /// skipped as unchanged can only be counted again by its lines. The walk list and the central
    /// directory are held in memory at about 200 bytes per entry, so 200 MB at the default of
    /// 1 000 000, ten times the 100 000 files a run is sized for.
    pub max_container_entries: u64,
    /// The folder levels a walk goes down. Each level holds one open folder handle while it is
    /// walked, and output paths stay far below `PATH_MAX`. Real trees seldom pass 20.
    pub max_walk_depth: u32,
    /// The archives inside archives that are opened (a ZIP in a ZIP in a ZIP at the default of
    /// 3), because each nested archive is held in memory.
    pub max_container_depth: u32,
    /// The bytes of one archive that is nested in another. With depth 3 the default of
    /// 512 MiB holds at most 1.5 GiB on the one walker thread, under the 2 GB memory
    /// orientation.
    pub max_nested_container_bytes: u64,
    /// The HTML bytes of one page, MHTML root part or mail HTML part, checked before parsing.
    /// Over the limit the markup is not parsed and the read says so. The default is 128 MiB
    /// because SingleFile pages carry every picture as `data:` text. A user may lower it.
    pub max_markup_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_file_bytes: 2 * GIB,
            max_inline_bytes: DEFAULT_INLINE_BYTES,
            max_unpacked_bytes: 4 * GIB,
            max_ratio: 100,
            max_depth: 256,
            max_time: Duration::from_secs(120),
            max_memory_bytes: 2 * GIB,
            page_tokens: 20_000,
            part_size: DEFAULT_PART_SIZE,
            max_elements: 2_000_000,
            max_text_bytes: 256 * MIB,
            max_container_bytes: 1024 * GIB,
            max_container_entries: 1_000_000,
            max_walk_depth: 64,
            max_container_depth: 3,
            max_nested_container_bytes: 512 * MIB,
            max_markup_bytes: 128 * MIB,
        }
    }
}

impl Limits {
    /// The largest inline file that is read: `max_inline_bytes`, but never more than
    /// `max_file_bytes`.
    pub fn inline_bytes(&self) -> u64 {
        self.max_inline_bytes.min(self.max_file_bytes)
    }
}

/// The default [`Limits::max_inline_bytes`]: 32 MiB.
pub const DEFAULT_INLINE_BYTES: u64 = 32 * MIB;

/// The largest [`Limits::max_inline_bytes`]. One inline message may take six times as many
/// bytes as its file, and the server holds the whole message.
pub const MAX_INLINE_BYTES: u64 = GIB;

/// Checks an inline file size limit: at least 1 byte and at most [`MAX_INLINE_BYTES`].
pub fn check_inline_bytes(n: u64) -> Result<(), String> {
    if (1..=MAX_INLINE_BYTES).contains(&n) {
        Ok(())
    } else {
        Err(format!(
            "max_inline_bytes must be between 1 and {MAX_INLINE_BYTES}"
        ))
    }
}

/// The default [`Limits::part_size`]: Crystalline's budget for a source engram.
pub const DEFAULT_PART_SIZE: usize = 10_000;

/// The smallest [`Limits::part_size`] other than 0.
pub const MIN_PART_SIZE: usize = 2_500;

/// Checks a part size: 0 (one file) or at least [`MIN_PART_SIZE`].
pub fn check_part_size(n: usize) -> Result<(), String> {
    if n == 0 || n >= MIN_PART_SIZE {
        Ok(())
    } else {
        Err(format!("part_size must be 0 or at least {MIN_PART_SIZE}"))
    }
}

mod duration_secs {
    use std::time::Duration;

    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(d: &Duration, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u64(d.as_secs())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Duration, D::Error> {
        u64::deserialize(d).map(Duration::from_secs)
    }
}

/// A limit that was exceeded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LimitHit {
    pub limit: &'static str,
    pub value: u64,
    pub max: u64,
    /// Unit of `value` and `max`: "bytes", "levels", "ms" or "count".
    pub unit: &'static str,
}

impl fmt::Display for LimitHit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} limit reached ({} {unit} > {} {unit})",
            self.limit,
            self.value,
            self.max,
            unit = self.unit
        )
    }
}

impl std::error::Error for LimitHit {}

/// A cancel flag shared between the one who may cancel (a server, a signal handler) and a
/// [`Budget`]. Clones share the flag. Someone who sleeps until something else happens can ask
/// to be woken by a cancel too ([`CancelToken::on_cancel`]).
#[derive(Clone, Default)]
pub struct CancelToken(Arc<CancelInner>);

type Wake = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct CancelInner {
    flag: AtomicBool,
    /// Questions answered "not cancelled" before the token cancels itself: see
    /// [`CancelToken::after`]. `None` for a token only [`CancelToken::cancel`] cancels.
    left: Option<AtomicU64>,
    next: AtomicU64,
    wakers: std::sync::Mutex<Vec<(u64, Wake)>>,
}

impl CancelInner {
    fn wakers(&self) -> std::sync::MutexGuard<'_, Vec<(u64, Wake)>> {
        self.wakers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl fmt::Debug for CancelToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The flag itself: asking `is_cancelled` would count a question of an `after` token.
        f.debug_tuple("CancelToken")
            .field(&self.0.flag.load(Ordering::Relaxed))
            .finish()
    }
}

impl CancelToken {
    /// A token that answers the first `questions` calls of [`CancelToken::is_cancelled`]
    /// with false and then cancels itself, so a test can place a cancel at a fixed point of
    /// the work, the way [`Clock::steps`] places a time limit. For tests only: hidden from the
    /// documentation, as no reader or caller needs it.
    #[doc(hidden)]
    pub fn after(questions: u64) -> CancelToken {
        CancelToken(Arc::new(CancelInner {
            left: Some(AtomicU64::new(questions)),
            ..CancelInner::default()
        }))
    }

    /// Sets the flag, then runs every waker that is registered.
    pub fn cancel(&self) {
        self.0.flag.store(true, Ordering::Relaxed);
        // The wakers run outside the lock, so one may register or drop another.
        let wakers: Vec<Wake> = self.0.wakers().iter().map(|(_, w)| w.clone()).collect();
        for wake in wakers {
            wake();
        }
    }

    pub fn is_cancelled(&self) -> bool {
        if let Some(left) = &self.0.left
            && left
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
                .is_err()
            && !self.0.flag.load(Ordering::Relaxed)
        {
            self.cancel();
        }
        self.0.flag.load(Ordering::Relaxed)
    }

    /// Runs `wake` at each later [`CancelToken::cancel`], until the returned guard is dropped.
    /// It does not run for a cancel that came before: check [`CancelToken::is_cancelled`]
    /// after this call.
    pub fn on_cancel(&self, wake: impl Fn() + Send + Sync + 'static) -> CancelWaker {
        let id = self.0.next.fetch_add(1, Ordering::Relaxed);
        self.0.wakers().push((id, Arc::new(wake)));
        CancelWaker {
            token: self.clone(),
            id,
        }
    }
}

/// Keeps a waker of [`CancelToken::on_cancel`] registered; dropping it removes the waker.
#[must_use = "the waker is removed when this guard is dropped"]
pub struct CancelWaker {
    token: CancelToken,
    id: u64,
}

impl Drop for CancelWaker {
    fn drop(&mut self) {
        self.token.0.wakers().retain(|(id, _)| *id != self.id);
    }
}

/// The clock a [`Budget`] measures its time with. Clones share the clock.
#[derive(Debug, Clone, Default)]
pub enum Clock {
    /// The wall clock.
    #[default]
    Real,
    /// A counted clock for tests: see [`Clock::steps`].
    Steps(Arc<StepClock>),
}

/// A clock that moves by one step at each reading, so a time limit depends on the work done,
/// not on the machine's load.
#[derive(Debug)]
pub struct StepClock {
    step: Duration,
    reads: AtomicU64,
}

impl Clock {
    /// A clock that moves by `step` at each reading: each [`Budget::elapsed`] and
    /// [`Budget::check_time`] is one reading and gives `step` times the readings so far.
    /// Any `elapsed` call is a reading too, also one a reader makes for its own use (a share
    /// of the time limit): a reader that adds such calls changes the counts tests measured.
    /// Readings are counted per clock, not per budget, so one such clock is meant for one
    /// read.
    pub fn steps(step: Duration) -> Clock {
        Clock::Steps(Arc::new(StepClock {
            step,
            reads: AtomicU64::new(0),
        }))
    }

    /// The readings of a step clock so far; 0 for the wall clock, which does not count.
    pub fn reads(&self) -> u64 {
        match self {
            Clock::Real => 0,
            Clock::Steps(s) => s.reads.load(Ordering::Relaxed),
        }
    }

    /// The time since `start`: on the wall clock, or one reading of a step clock.
    pub fn since(&self, start: Instant) -> Duration {
        match self {
            Clock::Real => start.elapsed(),
            Clock::Steps(s) => {
                let reads = s.reads.fetch_add(1, Ordering::Relaxed).saturating_add(1);
                u32::try_from(reads)
                    .ok()
                    .and_then(|n| s.step.checked_mul(n))
                    .unwrap_or(Duration::MAX)
            }
        }
    }
}

/// Running counters for one conversion. Shareable between threads.
#[derive(Debug)]
pub struct Budget {
    limits: Limits,
    clock: Clock,
    start: Instant,
    unpacked: AtomicU64,
    depth: AtomicU32,
    elements: AtomicU64,
    cancelled: CancelToken,
    /// Set once a time stop cut the work short. It stays set.
    time_stopped: AtomicBool,
    /// Nanoseconds of the time limit kept back (see [`Budget::keep_time`]).
    kept_time: AtomicU64,
}

impl Budget {
    pub fn new(limits: Limits) -> Budget {
        Budget::with_cancel(limits, CancelToken::default())
    }

    /// A budget that is cancelled when `cancel` is: [`Budget::check_time`] then fails with
    /// the limit `cancelled`, so the reader stops at its next check.
    pub fn with_cancel(limits: Limits, cancel: CancelToken) -> Budget {
        Budget::with_clock(limits, cancel, Clock::Real)
    }

    /// A budget like [`Budget::with_cancel`] that measures its time with `clock`.
    pub fn with_clock(limits: Limits, cancel: CancelToken, clock: Clock) -> Budget {
        Budget {
            limits,
            clock,
            start: Instant::now(),
            unpacked: AtomicU64::new(0),
            depth: AtomicU32::new(0),
            elements: AtomicU64::new(0),
            cancelled: cancel,
            time_stopped: AtomicBool::new(false),
            kept_time: AtomicU64::new(0),
        }
    }

    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    /// The time since the budget was made, on its [`Clock`].
    pub fn elapsed(&self) -> Duration {
        self.clock.since(self.start)
    }

    /// Fails when the time limit is over or the budget was cancelled. A failure counts as a
    /// time stop (see [`Budget::time_stopped`]). Values in the error are milliseconds.
    pub fn check_time(&self) -> Result<(), LimitHit> {
        let elapsed = self.elapsed();
        let limit = if self.is_cancelled() {
            "cancelled"
        } else if elapsed > self.limits.max_time {
            "time"
        } else {
            return Ok(());
        };
        self.note_time_stop();
        Err(LimitHit {
            limit,
            value: millis(elapsed),
            max: millis(self.limits.max_time),
            unit: "ms",
        })
    }

    /// Keeps `reserve` of the time limit back for work that must still run after the step
    /// at hand: a cheap way to write what that step does not finish. Until it is set again,
    /// [`Budget::check_time_ahead`] fails that much before the limit. [`Budget::check_time`]
    /// does not change.
    pub fn keep_time(&self, reserve: Duration) {
        let nanos = u64::try_from(reserve.as_nanos()).unwrap_or(u64::MAX);
        self.kept_time.store(nanos, Ordering::Relaxed);
    }

    /// The time kept back with [`Budget::keep_time`].
    pub fn kept_time(&self) -> Duration {
        Duration::from_nanos(self.kept_time.load(Ordering::Relaxed))
    }

    /// [`Budget::check_time`] for a step that must leave the time kept back
    /// ([`Budget::keep_time`]) to what follows it: fails when the budget was cancelled, the
    /// time limit is over, or less than the time kept back is left of it. One reading of the
    /// clock. In the error, `max` is the limit less the time kept back.
    pub fn check_time_ahead(&self) -> Result<(), LimitHit> {
        let elapsed = self.elapsed();
        let max = self.limits.max_time.saturating_sub(self.kept_time());
        let limit = if self.is_cancelled() {
            "cancelled"
        } else if elapsed > max {
            "time"
        } else {
            return Ok(());
        };
        self.note_time_stop();
        Err(LimitHit {
            limit,
            value: millis(elapsed),
            max: millis(max),
            unit: "ms",
        })
    }

    /// Records that a stop which depends on time cut the work short: a reader's own share of
    /// the time limit, a timeout of one call, or the limit itself. Such a result depends on
    /// the machine's load, so it must not be cached.
    pub fn note_time_stop(&self) {
        self.time_stopped.store(true, Ordering::Relaxed);
    }

    /// Whether a time stop cut the work short: a failed [`Budget::check_time`] or a
    /// [`Budget::note_time_stop`]. It stays true once set.
    pub fn time_stopped(&self) -> bool {
        self.time_stopped.load(Ordering::Relaxed)
    }

    /// The unpacked bytes still allowed before [`Budget::add_unpacked`] fails.
    pub fn unpacked_left(&self) -> u64 {
        self.limits
            .max_unpacked_bytes
            .saturating_sub(self.unpacked.load(Ordering::Relaxed))
    }

    /// Adds `n` unpacked bytes to the running total and checks the limit.
    pub fn add_unpacked(&self, n: u64) -> Result<(), LimitHit> {
        let previous = self
            .unpacked
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |t| {
                Some(t.saturating_add(n))
            })
            .unwrap_or(u64::MAX);
        let total = previous.saturating_add(n);
        if total > self.limits.max_unpacked_bytes {
            return Err(LimitHit {
                limit: "unpacked",
                value: total,
                max: self.limits.max_unpacked_bytes,
                unit: "bytes",
            });
        }
        Ok(())
    }

    /// Adds `n` model elements (blocks, inlines, cells) to the running count and checks
    /// [`Limits::max_elements`]. Once over the limit every later call fails too.
    pub fn add_elements(&self, n: u64) -> Result<(), LimitHit> {
        let previous = self
            .elements
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |t| {
                Some(t.saturating_add(n))
            })
            .unwrap_or(u64::MAX);
        let total = previous.saturating_add(n);
        if total > self.limits.max_elements {
            return Err(LimitHit {
                limit: "elements",
                value: total,
                max: self.limits.max_elements,
                unit: "count",
            });
        }
        Ok(())
    }

    /// Gives back `n` model elements counted before, for elements the caller dropped again.
    /// Once the count was over [`Limits::max_elements`] it stays there, so the limit stays
    /// hit. The count never goes below zero.
    pub fn release_elements(&self, n: u64) {
        let max = self.limits.max_elements;
        let _ = self
            .elements
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |t| {
                (t <= max).then(|| t.saturating_sub(n))
            });
    }

    /// Checks the size of one text run (a paragraph, a cell, a line) against
    /// [`Limits::max_text_bytes`]. Call it before the text is copied or built, with the size
    /// the run would have. Runs are checked one by one; nothing is added up.
    pub fn charge_text(&self, bytes: usize) -> Result<(), LimitHit> {
        let value = u64::try_from(bytes).unwrap_or(u64::MAX);
        if value > self.limits.max_text_bytes {
            return Err(LimitHit {
                limit: "text",
                value,
                max: self.limits.max_text_bytes,
                unit: "bytes",
            });
        }
        Ok(())
    }

    /// The model elements counted so far.
    pub fn elements(&self) -> u64 {
        self.elements.load(Ordering::Relaxed)
    }

    /// Enters one nesting level. The level is left when the guard is dropped.
    pub fn enter(&self) -> Result<DepthGuard<'_>, LimitHit> {
        let depth = self.depth.fetch_add(1, Ordering::Relaxed).saturating_add(1);
        if depth > self.limits.max_depth {
            self.depth.fetch_sub(1, Ordering::Relaxed);
            return Err(LimitHit {
                limit: "depth",
                value: u64::from(depth),
                max: u64::from(self.limits.max_depth),
                unit: "levels",
            });
        }
        Ok(DepthGuard { budget: self })
    }

    pub fn cancel(&self) {
        self.cancelled.cancel();
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.is_cancelled()
    }
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// Decrements the depth counter on drop.
#[derive(Debug)]
pub struct DepthGuard<'a> {
    budget: &'a Budget,
}

impl Drop for DepthGuard<'_> {
    fn drop(&mut self) {
        self.budget.depth.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Runs `f` and turns a panic into an error message.
pub fn contain<T>(f: impl FnOnce() -> T + UnwindSafe) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(f)).map_err(|payload| {
        if let Some(s) = payload.downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = payload.downcast_ref::<String>() {
            s.clone()
        } else {
            "panic with a non-text payload".to_string()
        }
    })
}
