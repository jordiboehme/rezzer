// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! How far a run is. The engine writes into a [`ProgressCell`]; a caller on another thread (the
//! CLI's progress line, the MCP `job` tool) reads snapshots of it.

use std::sync::{Mutex, PoisonError};

/// How far a run is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Progress {
    /// The step the run is in: `plan`, `walk`, `read` or `done`.
    pub phase: String,
    /// The units handled so far (read, unchanged or not read).
    pub done: u64,
    /// The units of the run, once the walk has counted them.
    pub total: Option<u64>,
}

/// A [`Progress`] shared between the run and its watchers.
#[derive(Debug, Default)]
pub struct ProgressCell {
    inner: Mutex<Progress>,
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
}
