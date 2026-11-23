// Copyright 2014-2017 The html5ever Project Developers. See the
// COPYRIGHT file at the top-level directory of this distribution.
//
// Licensed under the Apache License, Version 2.0 <LICENSE-APACHE or
// http://www.apache.org/licenses/LICENSE-2.0> or the MIT license
// <LICENSE-MIT or http://opensource.org/licenses/MIT>, at your
// option. This file may not be copied, modified, or distributed
// except according to those terms.

//! A count of the work the parser does on this thread, for callers that cap the work spent
//! on untrusted input.
//!
//! One step is one element visited in a walk over the stack of open elements or the list of
//! active formatting elements (scope checks, pops, the foster parenting search, the adoption
//! agency, reconstruction, the Noah's Ark check and its attribute comparison), one element
//! moved when one of these lists is shifted, and one attribute compared in the tokenizer's
//! duplicate attribute check. Work that is linear in the input (reading characters,
//! emitting tokens) is not counted.

use std::cell::Cell;

thread_local! {
    static STEPS: Cell<u64> = const { Cell::new(0) };
}

/// Adds `n` steps.
#[inline]
pub(crate) fn add(n: usize) {
    STEPS.with(|s| s.set(s.get().wrapping_add(n as u64)));
}

/// Adds the elements moved when an entry at `at` is removed from or inserted into a list of
/// `len` entries.
#[inline]
pub(crate) fn shift(len: usize, at: usize) {
    add(len.saturating_sub(at));
}

/// The steps counted on this thread so far. It only grows (wrapping at `u64::MAX`); a caller
/// reads it before and after the work it wants to measure.
pub fn work_steps() -> u64 {
    STEPS.with(Cell::get)
}
