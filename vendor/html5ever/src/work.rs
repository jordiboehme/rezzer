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
//! moved when one of these lists is shifted, one attribute compared in the tokenizer's
//! duplicate attribute check, and in the Noah's Ark check one step per attribute and per
//! name and value byte compared (see `compare_cost`). Work that is linear in the input
//! (reading characters, emitting tokens) is not counted.
//!
//! The work of one walk is bounded by the length of the list it walks.
//! [`TreeBuilder::open_elements_len`](crate::tree_builder::TreeBuilder::open_elements_len) and
//! [`TreeBuilder::active_formatting_len`](crate::tree_builder::TreeBuilder::active_formatting_len)
//! give these lengths, so a caller that stops feeding tokens once a list is longer than a
//! limit bounds the work of every single token by a constant.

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

/// The steps for one side of a comparison of two tags' attributes modulo order: the
/// attributes are cloned and sorted, then compared. One step per attribute and per byte of its
/// name and value, since the equality check reads them all when the tags are near equal. The
/// names in one tag are distinct, so the sort compares names only and never reaches a value;
/// it makes about log2(n) comparisons per attribute, so each attribute and each name byte is
/// counted that many times more. Bytes and not larger blocks are counted, so a step stays a
/// small constant amount of work however long the values are.
pub(crate) fn compare_cost(attrs: &[crate::interface::Attribute]) -> usize {
    let n = attrs.len();
    // ceil(log2(n + 1)): the comparisons of each attribute in a sort of n.
    let rounds = (usize::BITS - n.leading_zeros()) as usize;
    let names: usize = attrs.iter().map(|a| a.name.local.len()).sum();
    let values: usize = attrs.iter().map(|a| a.value.len()).sum();
    (n + names).saturating_mul(1 + rounds).saturating_add(values)
}

/// The steps counted on this thread so far. It only grows (wrapping at `u64::MAX`); a caller
/// reads it before and after the work it wants to measure.
pub fn work_steps() -> u64 {
    STEPS.with(Cell::get)
}
