// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Declarative shadow roots (spec 13.5): which `slot` takes which light child of a host.
//!
//! A browser renders a host's shadow tree in place of its children; each `slot` element of
//! that tree shows the light children assigned to it (an element whose `slot` attribute names
//! the slot's `name`; every other element and every text, white space too, goes to the first
//! slot with no name: DOM "find slottables"), else its own children (its fallback). Light
//! children no slot takes are not rendered. The hidden check, the walk and the depth cap
//! ([`crate::Tree`]'s flattening) all assign through [`assign`], so a light child is read at
//! the slot the hidden check decided for it.

use std::collections::BTreeMap;

use crate::tree::Element;
use crate::{NodeId, NodeKind, Ns, Tree, work};

use super::listed::{CustomName, custom_name};

/// The HTML elements that may take a shadow root besides custom elements (DOM "valid shadow
/// host name").
const SHADOW_HOSTS: [&str; 18] = [
    "article",
    "aside",
    "blockquote",
    "body",
    "div",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "main",
    "nav",
    "p",
    "section",
    "span",
];

/// The light children of one host, by where they go.
#[derive(Debug, Default)]
pub(crate) struct Assigned {
    /// Each slot that takes at least one light child, with them in document order.
    pub(crate) slots: BTreeMap<NodeId, Vec<NodeId>>,
    /// Light children no slot takes, in document order.
    pub(crate) unassigned: Vec<NodeId>,
}

/// True when the element can take a shadow root (DOM "attach a shadow root"): an HTML element
/// with a valid custom element name or one of [`SHADOW_HOSTS`]. On any
/// other element a declarative shadow root does not attach, and its `template` stays an
/// ordinary inert template.
pub(crate) fn can_host(e: &Element) -> bool {
    e.ns == Ns::Html
        && (SHADOW_HOSTS.contains(&e.local.as_str()) || custom_name(&e.local) == CustomName::Valid)
}

/// The `slot` a light child asks for: an element's `slot` attribute, else the unnamed slot.
fn slot_name(tree: &Tree, id: NodeId) -> &str {
    match tree.kind(id) {
        NodeKind::Element(_) => tree.attr(id, "slot").unwrap_or(""),
        _ => "",
    }
}

/// True for an HTML `slot` element.
pub(crate) fn is_slot(tree: &Tree, id: NodeId) -> bool {
    tree.element(id)
        .is_some_and(|e| e.ns == Ns::Html && e.local == "slot")
}

/// The `slot` elements of the shadow tree at `root` by name, the first of each name in tree
/// order. Nested shadow roots and template contents are other trees and are not entered; a
/// node the depth cap lifted out of another shadow tree into this one is not of this tree
/// either. One step per node.
pub(crate) fn slots(tree: &Tree, root: NodeId) -> BTreeMap<&str, NodeId> {
    let mut found = BTreeMap::new();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        work::add(1);
        if tree.lifted_scope(n).is_some_and(|r| r != root) {
            continue;
        }
        if is_slot(tree, n) {
            found.entry(tree.attr(n, "name").unwrap_or("")).or_insert(n);
        }
        stack.extend(tree.children(n).iter().rev());
    }
    found
}

/// Assigns `light`, the light children of a host whose shadow root is `root`, to the slots of
/// that shadow tree. One step per node of the shadow tree and per light child.
pub(crate) fn assign(tree: &Tree, light: &[NodeId], root: NodeId) -> Assigned {
    let by_name = slots(tree, root);
    let mut out = Assigned::default();
    for &c in light {
        work::add(1);
        match by_name.get(slot_name(tree, c)) {
            Some(&s) => out.slots.entry(s).or_default().push(c),
            None => out.unassigned.push(c),
        }
    }
    out
}
