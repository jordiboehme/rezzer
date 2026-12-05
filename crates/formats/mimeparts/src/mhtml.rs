// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Finding the root page of an MHTML file and the parts its references name (RFC 2557).
//!
//! The index is built once, when the message is parsed, so a page with thousands of
//! references costs one hash lookup each, not a scan of the parts. Addresses are compared
//! as given: the caller resolves a reference against the page's base before it asks
//! (mimeparts does not depend on the HTML crates, and nothing here touches a file or the
//! network).

use std::collections::HashMap;

use crate::{Message, Part, cid};

/// The lookup tables of a message. Built from the parts at parse time; the parts of a
/// [`Message`] are public, so a caller may change them: a lookup then checks that the part
/// it finds still carries the key asked for, and finds nothing if not.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Index {
    /// Content-ID key (see `cid`) to the first part with it.
    by_cid: HashMap<Vec<u8>, usize>,
    /// Content-Location as written to the first part with it.
    by_location: HashMap<String, usize>,
    root: Option<usize>,
}

impl std::fmt::Debug for Index {
    // The maps are left out: their order is not stable, and they repeat the parts.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Index")
            .field("cids", &self.by_cid.len())
            .field("locations", &self.by_location.len())
            .field("root", &self.root)
            .finish()
    }
}

impl Index {
    /// Indexes `parts`. `start` and `root_type` are the `start` and `type` parameters of
    /// the top `multipart/related`, when given.
    pub(crate) fn build(parts: &[Part], start: Option<&str>, root_type: Option<&str>) -> Index {
        let mut index = Index::default();
        for (at, part) in parts.iter().enumerate() {
            if let Some(key) = part.content_id.as_deref().and_then(cid::id_key) {
                index.by_cid.entry(key).or_insert(at);
            }
            if let Some(location) = &part.content_location {
                crate::work::add(location.len() as u64 + 1);
                index.by_location.entry(location.clone()).or_insert(at);
            }
        }
        // RFC 2557 section 7: the root is the part `start` names, else the first part;
        // a saved page's first part is its HTML, so the first part of the root's type
        // (`type`, else text/html) is taken, which also skips a leading style sheet.
        let started = start
            .and_then(cid::id_key)
            .and_then(|key| index.by_cid.get(&key).copied());
        let wanted = root_type.map(str::to_ascii_lowercase);
        let of_type = |media: &str| {
            crate::work::add(parts.len() as u64);
            parts.iter().position(|p| p.media_type == media)
        };
        index.root = started
            .or_else(|| wanted.as_deref().and_then(of_type))
            .or_else(|| of_type("text/html"));
        index
    }
}

impl Message {
    /// The root page: the part the top multipart's `start` parameter names, else the first
    /// part of its `type` parameter's type, else the first `text/html` part.
    pub fn root_html(&self) -> Option<&Part> {
        self.index.root.and_then(|at| self.parts.get(at))
    }

    /// The first part with this Content-ID (given with or without angle brackets; the
    /// domain compares without case).
    pub fn by_content_id(&self, cid: &str) -> Option<&Part> {
        self.by_cid_key(&cid::id_key(cid)?)
    }

    /// The first part whose Content-Location is exactly `location`. The whole string is
    /// compared, so a fragment (`#top`) or a query that the part's address lacks makes it
    /// miss: the caller resolves a reference and strips its fragment before it asks.
    pub fn by_location(&self, location: &str) -> Option<&Part> {
        crate::work::add(location.len() as u64 + 1);
        let part = self.parts.get(*self.index.by_location.get(location)?)?;
        // A stale index (the public parts changed since parse) finds nothing rather
        // than the wrong part.
        (part.content_location.as_deref() == Some(location)).then_some(part)
    }

    /// The part the index holds for a Content-ID key, if it still carries that key.
    fn by_cid_key(&self, key: &[u8]) -> Option<&Part> {
        let part = self.parts.get(*self.index.by_cid.get(key)?)?;
        let current = part.content_id.as_deref().and_then(cid::id_key)?;
        (current == key).then_some(part)
    }

    /// The part a reference names: a `cid:` address (`written`, the address as the page
    /// wrote it) by its Content-ID, any other by `resolved`, the address resolved against
    /// the page's base. Cut parts are found too; their `bytes()` is `None`.
    pub fn lookup(&self, written: &str, resolved: &str) -> Option<&Part> {
        let trimmed = written.trim();
        let is_cid = trimmed
            .get(..4)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("cid:"));
        if is_cid {
            self.by_cid_key(&cid::reference_key(trimmed)?)
        } else {
            self.by_location(resolved)
        }
    }
}
