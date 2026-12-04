// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The clock of the vision step: the wall clock, or a hand-moved one for tests.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// The time since the clock started. Clones share the clock.
#[derive(Debug, Clone)]
pub enum VisionClock {
    /// The wall clock, from this start.
    Real(Instant),
    /// A clock that moves only when a test moves it, in nanoseconds.
    Manual(Arc<AtomicU64>),
}

impl VisionClock {
    /// The wall clock, starting now.
    pub fn real() -> Self {
        VisionClock::Real(Instant::now())
    }

    /// A clock at zero and the handle that moves it.
    pub fn manual() -> (VisionClock, ManualHandle) {
        let nanos = Arc::new(AtomicU64::new(0));
        (VisionClock::Manual(nanos.clone()), ManualHandle(nanos))
    }

    /// The time since the start.
    pub fn now(&self) -> Duration {
        match self {
            VisionClock::Real(start) => start.elapsed(),
            VisionClock::Manual(nanos) => Duration::from_nanos(nanos.load(Ordering::SeqCst)),
        }
    }
}

/// Moves a manual [`VisionClock`].
#[derive(Debug, Clone)]
pub struct ManualHandle(Arc<AtomicU64>);

impl ManualHandle {
    /// Moves the clock forward by `d`.
    pub fn advance(&self, d: Duration) {
        let nanos = u64::try_from(d.as_nanos()).unwrap_or(u64::MAX);
        self.0.fetch_add(nanos, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_manual_clock_moves_only_when_moved() {
        let (clock, hand) = VisionClock::manual();
        assert_eq!(clock.now(), Duration::ZERO);
        hand.advance(Duration::from_secs(2));
        assert_eq!(clock.clone().now(), Duration::from_secs(2));
    }
}
