/*
 * SPDX-FileCopyrightText: 2026 Rezzer contributors
 *
 * SPDX-License-Identifier: Apache-2.0 OR MIT
 */

//! A count of the bytes read by boundary searches, for tests of the work
//! bounds. Time depends on the machine; this count is the same everywhere
//! for the same input.

use std::cell::Cell;

thread_local! {
    static STEPS: Cell<u64> = const { Cell::new(0) };
}

/// Counts `n` bytes read by a boundary search on this thread.
#[inline]
pub(crate) fn add(n: usize) {
    STEPS.with(|steps| steps.set(steps.get().saturating_add(n as u64)));
}

/// The bytes read by boundary searches on this thread so far: the delimiter
/// line scans, the searches for a delimiter in the middle of a line and the
/// searches for a boundary anywhere. The count only grows; a caller reads it
/// before and after a parse.
pub fn work_steps() -> u64 {
    STEPS.with(Cell::get)
}
