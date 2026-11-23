// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Counts of the work html5ever does outside the sink, measured where Rezzer can see it:
//! the attribute checks of the tokenizer (from the pre-scan), the handles of the tree
//! builder's lists (walked before each formatting tag) and the attribute bytes the sink
//! copies. Tests read them as a proxy for real work that does not depend on the clock.
//! Kept in debug builds only, like the work steps.

/// The counts on this thread so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Probe {
    /// Attribute name checks the tokenizer makes (one per earlier attribute of the tag).
    pub dup_checks: u64,
    /// Handles of html5ever's open-element stack and formatting list, walked before each
    /// formatting tag; an upper bound of the formatting list walks html5ever makes.
    pub list_handles: u64,
    /// Attribute bytes copied into the tree.
    pub attr_bytes: u64,
    /// Marker entries of html5ever's formatting list that its full-list walks may pass, as
    /// charged (the marker bound times the walks).
    pub markers: u64,
}

#[cfg(debug_assertions)]
thread_local! {
    static PROBE: std::cell::Cell<Probe> = const {
        std::cell::Cell::new(Probe { dup_checks: 0, list_handles: 0, attr_bytes: 0, markers: 0 })
    };
}

#[inline]
fn bump(f: impl FnOnce(&mut Probe)) {
    #[cfg(debug_assertions)]
    PROBE.with(|p| {
        let mut v = p.get();
        f(&mut v);
        p.set(v);
    });
    #[cfg(not(debug_assertions))]
    let _ = f;
}

pub(crate) fn dup_checks(n: u64) {
    bump(|p| p.dup_checks = p.dup_checks.saturating_add(n));
}

pub(crate) fn list_handles(n: u64) {
    bump(|p| p.list_handles = p.list_handles.saturating_add(n));
}

pub(crate) fn markers(n: u64) {
    bump(|p| p.markers = p.markers.saturating_add(n));
}

pub(crate) fn attr_bytes(n: u64) {
    bump(|p| p.attr_bytes = p.attr_bytes.saturating_add(n));
}

/// The counts on this thread so far; `None` in a release build. A test reads it before and
/// after a call.
pub fn probe() -> Option<Probe> {
    #[cfg(debug_assertions)]
    {
        Some(PROBE.with(std::cell::Cell::get))
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}
