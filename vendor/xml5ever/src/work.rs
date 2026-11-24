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
//! One step is one element visited in a walk over the stack of open elements (the end tag
//! check and the pops after it), one namespace scope visited when a prefix is looked up, one
//! key compared in a namespace scope (one step per byte of the prefix compared, see
//! [`scope_cost`]), one attribute compared in the tokenizer's duplicate attribute check and
//! one attribute moved when a namespace declaration is put in front of the tag's attributes.
//! Work that is linear in the input (reading characters, emitting tokens) is not counted.
//!
//! The work of one walk is bounded by the length of the list it walks.
//! [`XmlTreeBuilder::open_elements_len`](crate::tree_builder::XmlTreeBuilder::open_elements_len)
//! and
//! [`XmlTreeBuilder::namespace_depth`](crate::tree_builder::XmlTreeBuilder::namespace_depth)
//! give these lengths, so a caller that stops feeding tokens once the stack is longer than a
//! limit, and that limits the attributes per tag, bounds the work of every single token.

use std::cell::Cell;

thread_local! {
    static STEPS: Cell<u64> = const { Cell::new(0) };
}

/// Adds `n` steps.
#[inline]
pub(crate) fn add(n: usize) {
    STEPS.with(|s| s.set(s.get().wrapping_add(n as u64)));
}

/// Keys a lookup or insert compares in a `BTreeMap` of `entries` keys, at most. The standard
/// map (B = 6 since Rust 1.0) searches each node from its first key, at most 11 keys per node,
/// and a tree of height h holds at least 2 * 6^(h - 1) - 1 keys, so `11 * h` bounds the keys
/// on the path; no key is compared twice, so `entries` bounds it too.
#[inline]
fn keys_compared(entries: usize) -> usize {
    let mut height = 1usize;
    let mut least = 11usize; // keys in a tree of height + 1: 2 * 6^height - 1
    while least <= entries {
        height += 1;
        least = least.saturating_mul(6).saturating_add(5);
    }
    entries.min(11usize.saturating_mul(height))
}

/// The steps of one lookup or insert of a prefix of `key_len` bytes in a namespace scope of
/// `entries` keys: one for the visit, and per key compared one step plus one per byte, since
/// two prefixes that are not the same atom are compared as strings (the comparison stops at
/// the end of the shorter one, so the looked-up prefix bounds it).
#[inline]
pub(crate) fn scope_cost(entries: usize, key_len: usize) -> usize {
    1usize.saturating_add(keys_compared(entries).saturating_mul(key_len.saturating_add(1)))
}

/// The steps counted on this thread so far. It only grows (wrapping at `u64::MAX`); a caller
/// reads it before and after the work it wants to measure.
pub fn work_steps() -> u64 {
    STEPS.with(Cell::get)
}
