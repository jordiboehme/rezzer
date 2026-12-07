// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The ids of a page, read once and shared by everything that looks an element up by its id
//! (`aria-labelledby` of landmarks, `aria-describedby` of tables, `a name`).

use std::collections::BTreeMap;

use crate::tree::{NodeId, NodeKind, Tree};
use crate::work;

/// The first element with each non-empty id, in document order, and the bytes of the page's
/// text.
pub(crate) struct PageIds {
    ids: BTreeMap<String, NodeId>,
    text_bytes: usize,
}

impl PageIds {
    /// Reads the whole tree once.
    pub(crate) fn new(tree: &Tree) -> PageIds {
        let mut ids = BTreeMap::new();
        let mut text_bytes = 0usize;
        let mut stack = vec![tree.document()];
        while let Some(n) = stack.pop() {
            work::add(1);
            match tree.kind(n) {
                NodeKind::Text(t) => text_bytes = text_bytes.saturating_add(t.len()),
                NodeKind::Element(_) => {
                    if let Some(v) = tree.attr(n, "id").filter(|v| !v.is_empty()) {
                        ids.entry(v.to_owned()).or_insert(n);
                    }
                }
                _ => {}
            }
            stack.extend(tree.children(n).iter().rev().copied());
        }
        PageIds { ids, text_bytes }
    }

    /// The first element with this id.
    pub(crate) fn get(&self, id: &str) -> Option<NodeId> {
        self.ids.get(id).copied()
    }

    /// The bytes of all text nodes of the page.
    pub(crate) fn text_bytes(&self) -> usize {
        self.text_bytes
    }
}
