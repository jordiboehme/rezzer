// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A stop hook for long model calls: the caller says when a read must end early.

use std::fmt;
use std::sync::Arc;

/// Why a call was asked to stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    /// The caller cancelled the job.
    Cancelled,
    /// The time limit of the job ran out.
    Deadline,
}

/// A check the engine runs between steps of a long call. It must be cheap: the engine calls it
/// once per generated token.
#[derive(Clone)]
pub struct StopHook(Arc<dyn Fn() -> Option<StopReason> + Send + Sync>);

impl StopHook {
    /// A hook from a closure that returns the reason to stop, or `None` to go on.
    pub fn new(f: impl Fn() -> Option<StopReason> + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }

    /// A hook that never stops.
    pub fn never() -> Self {
        Self::new(|| None)
    }

    /// Asks the hook whether the call must stop.
    pub fn check(&self) -> Option<StopReason> {
        (self.0)()
    }
}

impl fmt::Debug for StopHook {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StopHook(..)")
    }
}
