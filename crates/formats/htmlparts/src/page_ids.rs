// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The ids of a page, read once and shared by everything that looks an element up by its id
//! (`aria-labelledby` of landmarks, `aria-describedby` of tables, `a name`).

use std::collections::BTreeMap;

use crate::tree::{NodeId, NodeKind, Tree};
use crate::work;

/// The first element with each non-empty id in each tree (the document and each shadow
/// root: an id is looked up in the tree of the element that names it, DOM "root"), and the
/// bytes of the page's text, the text of shadow trees included.
pub(crate) struct PageIds {
    ids: BTreeMap<(Option<NodeId>, String), NodeId>,
    text_bytes: usize,
}

impl PageIds {
    /// Reads the whole tree once, shadow trees included.
    pub(crate) fn new(tree: &Tree) -> PageIds {
        let mut ids = BTreeMap::new();
        let mut text_bytes = 0usize;
        // Each node with the shadow root of its tree (`None`: the document).
        let mut stack: Vec<(NodeId, Option<NodeId>)> = vec![(tree.document(), None)];
        while let Some((n, scope)) = stack.pop() {
            work::add(1);
            // Below the depth cap a node lifted out of a shadow tree is still of that tree.
            let scope = tree.lifted_scope(n).or(scope);
            match tree.kind(n) {
                NodeKind::Text(t) => text_bytes = text_bytes.saturating_add(t.len()),
                NodeKind::Element(e) => {
                    if let Some(v) = tree.attr(n, "id").filter(|v| !v.is_empty()) {
                        ids.entry((scope, v.to_owned())).or_insert(n);
                    }
                    if let Some(root) = e.shadow {
                        stack.push((root, Some(root)));
                    }
                }
                _ => {}
            }
            stack.extend(tree.children(n).iter().rev().map(|&c| (c, scope)));
        }
        PageIds { ids, text_bytes }
    }

    /// The first element with this id in the tree whose root is `root` (`None`: the
    /// document, see [`Tree::tree_root`]).
    pub(crate) fn get(&self, root: Option<NodeId>, id: &str) -> Option<NodeId> {
        self.ids.get(&(root, id.to_owned())).copied()
    }

    /// The bytes of all text nodes of the page, shadow trees included.
    pub(crate) fn text_bytes(&self) -> usize {
        self.text_bytes
    }
}
