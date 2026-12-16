// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Counts of work that tests read as a proxy for real work, without the clock: the attribute
//! bytes the sink copies (debug builds only, like the work steps) and html5ever's own work
//! counter (every build).

/// The counts on this thread so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Probe {
    /// Attribute bytes copied into the tree.
    pub attr_bytes: u64,
}

#[cfg(debug_assertions)]
thread_local! {
    static PROBE: std::cell::Cell<Probe> = const { std::cell::Cell::new(Probe { attr_bytes: 0 }) };
}

pub(crate) fn attr_bytes(n: u64) {
    #[cfg(debug_assertions)]
    PROBE.with(|p| {
        let mut v = p.get();
        v.attr_bytes = v.attr_bytes.saturating_add(n);
        p.set(v);
    });
    #[cfg(not(debug_assertions))]
    let _ = n;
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

/// html5ever's work counter on this thread (elements visited in walks over its stack of open
/// elements and its list of active formatting elements, entries moved in them, attributes
/// compared). It only grows; a test reads it before and after a call. Counted in every build.
pub fn parser_steps() -> u64 {
    html5ever::work_steps()
}

/// xml5ever's work counter on this thread (namespace scopes visited and keys and prefix bytes
/// compared in them, elements visited in the end tag's walk, attributes compared and moved in
/// the tokenizer). It only grows; a test reads it before and after a call. Counted in every
/// build.
pub fn xml_parser_steps() -> u64 {
    xml5ever::work_steps()
}
