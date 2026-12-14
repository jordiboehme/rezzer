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

/// The flat tree (DOM "flat tree"): the children a browser renders for each node, with the
/// slots of each host seen so far filled. A reader that goes down from a node takes its
/// children from [`Flat::children`] and meets a host before the slots of its shadow tree.
/// The walk, the formula reader and the readers of element text (descriptions, labels) all
/// read through it.
#[derive(Debug, Default)]
pub(crate) struct Flat {
    /// Each filled slot of the hosts met, with the light children it shows, until it is met.
    slotted: BTreeMap<NodeId, Vec<NodeId>>,
    /// Each host met, with its filled slots: those still in `slotted` at the host's end were
    /// never met (see [`Flat::left_at`]).
    hosts: BTreeMap<NodeId, Vec<NodeId>>,
    /// Kept for many readers ([`Flat::shared`]): each host is assigned once, a slot keeps its
    /// light children after it is read, and no `left` children are given.
    keep: bool,
}

/// The children of a node in the flat tree: those rendered, in order, and those not rendered
/// (a host's light children no slot takes, a filled slot's fallback).
pub(crate) struct Kids<'t> {
    pub(crate) shown: std::borrow::Cow<'t, [NodeId]>,
    pub(crate) left: std::borrow::Cow<'t, [NodeId]>,
}

impl Flat {
    /// The children of `n` in the flat tree. For a host: its shadow tree's children, and its
    /// light children no slot takes as left; the others wait for their slot. For a filled
    /// slot: its light children, and its fallback as left. Else its children. Nodes the depth
    /// cap lifted into a host are not light children (below the cap a host's shadow tree is
    /// already flat, see [`Tree::cap_depth`]).
    pub(crate) fn children<'t>(&mut self, tree: &'t Tree, n: NodeId) -> Kids<'t> {
        use std::borrow::Cow;
        if let Some(root) = tree.element(n).and_then(|e| e.shadow) {
            if self.keep && self.hosts.contains_key(&n) {
                work::add(1);
                return Kids {
                    shown: Cow::Borrowed(tree.children(root)),
                    left: Cow::Borrowed(&[]),
                };
            }
            let light: Vec<NodeId> = tree
                .children(n)
                .iter()
                .copied()
                .filter(|&c| tree.lifted_from(c).is_none())
                .collect();
            let assigned = assign(tree, &light, root);
            let taken: std::collections::BTreeSet<NodeId> =
                assigned.slots.values().flatten().copied().collect();
            let left: Vec<NodeId> = if self.keep {
                Vec::new()
            } else {
                tree.children(n)
                    .iter()
                    .copied()
                    .filter(|c| !taken.contains(c))
                    .collect()
            };
            self.hosts
                .insert(n, assigned.slots.keys().copied().collect());
            self.slotted.extend(assigned.slots);
            return Kids {
                shown: Cow::Borrowed(tree.children(root)),
                left: Cow::Owned(left),
            };
        }
        let light = if self.keep {
            self.slotted.get(&n).cloned()
        } else {
            self.slotted.remove(&n)
        };
        match light {
            Some(light) => Kids {
                shown: Cow::Owned(light),
                left: Cow::Borrowed(tree.children(n)),
            },
            None => Kids {
                shown: Cow::Borrowed(tree.children(n)),
                left: Cow::Borrowed(&[]),
            },
        }
    }

    /// A flat tree for the readers of many targets (descriptions, labels): each host is
    /// assigned once per read, however many targets its shadow tree holds, so the work of all
    /// targets together grows with their number, not with its square.
    pub(crate) fn shared() -> Flat {
        Flat {
            keep: true,
            ..Flat::default()
        }
    }

    /// Makes the flat tree ready to read `target` from: the hosts whose shadow trees hold it
    /// are met first, outermost first, so a slot inside `target` shows the light children
    /// assigned to it (also forwarded through nested hosts).
    pub(crate) fn prime(&mut self, tree: &Tree, target: NodeId) {
        for host in tree.hosts_of(target).into_iter().rev() {
            let _ = self.children(tree, host);
        }
    }

    /// Whether `n` is a slot that shows light children of a host met (its fallback is not
    /// shown).
    pub(crate) fn fills(&self, n: NodeId) -> bool {
        self.slotted.contains_key(&n)
    }

    /// At the end of a host: the light children of its slots that were never met (a slot
    /// inside content the reader does not enter), in document order.
    pub(crate) fn left_at(&mut self, host: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        for slot in self.hosts.remove(&host).unwrap_or_default() {
            work::add(1);
            if let Some(light) = self.slotted.remove(&slot) {
                out.extend(light);
            }
        }
        out.sort();
        out
    }
}

/// Element text as a reader of it takes it, white space folded and trimmed as
/// [`super::inline::collapse`] folds it: the words of two runs that an element breaking the
/// line ([`crate::tree::breaks_words`]) stood between are kept apart by a space, at every
/// depth. Stops taking text once it holds more than `max` bytes.
pub(crate) struct TextOut {
    out: String,
    /// White space came after the last character taken.
    space: bool,
    max: usize,
    over: bool,
}

impl TextOut {
    pub(crate) fn new(max: usize) -> TextOut {
        TextOut {
            out: String::new(),
            space: false,
            max,
            over: false,
        }
    }

    /// Adds text, white space folded.
    pub(crate) fn text(&mut self, t: &str) {
        for c in t.chars() {
            if self.over {
                return;
            }
            if super::inline::ws(c) {
                self.space = !self.out.is_empty();
                continue;
            }
            if self.space {
                self.out.push(' ');
                self.space = false;
            }
            self.out.push(c);
            self.over = self.out.len() > self.max;
        }
    }

    /// The words before and after this point are kept apart.
    pub(crate) fn split(&mut self) {
        self.space = !self.out.is_empty();
    }

    /// The text, or `None` when it went past `max` bytes.
    pub(crate) fn finish(self) -> Option<String> {
        (!self.over).then_some(self.out)
    }

    /// Takes the text `t` of the node `n`: below the depth cap the line break the cap put at
    /// its start is not its text (the reader keeps words apart where an element that breaks
    /// words ended, [`Tree::cap_breaks_words`], as at any depth).
    pub(crate) fn flat_node_text(&mut self, tree: &Tree, n: NodeId, t: &str) {
        let t = if tree.cap_newline(n) {
            t.strip_prefix('\n').unwrap_or(t)
        } else {
            t
        };
        self.text(t);
    }
}

/// The text of the subtree at `id` in the flat tree `flat` (a [`Flat::shared`] one, read from
/// the hosts around `id`, see [`Flat::prime`]), as a reader of element text takes it: text
/// nodes in render order, with what [`crate::tree::TextGuard`] skips left out, white space
/// folded, words kept apart at elements that break the line ([`TextOut`]). `None` when the
/// text holds more than `max` bytes: the read stops there. One step per node.
pub(crate) fn flat_text(tree: &Tree, id: NodeId, flat: &mut Flat, max: usize) -> Option<String> {
    flat.prime(tree, id);
    let mut out = TextOut::new(max);
    flat_text_into(
        tree,
        id,
        flat,
        &mut out,
        &mut crate::tree::TextGuard::default(),
    );
    out.finish()
}

/// [`flat_text`] with the slots of the hosts around `id` left empty: the text of `id`'s own
/// subtree. An `object` picture's fallback is its alt text this way; light children a slot in
/// that fallback takes are not rendered and are counted where the walk drains them.
pub(crate) fn own_flat_text(tree: &Tree, id: NodeId) -> String {
    let mut out = TextOut::new(usize::MAX);
    own_flat_text_into(tree, id, &mut out, &mut crate::tree::TextGuard::default());
    out.finish().unwrap_or_default()
}

/// [`own_flat_text`] into `out`, through `guard`.
pub(crate) fn own_flat_text_into(
    tree: &Tree,
    id: NodeId,
    out: &mut TextOut,
    guard: &mut crate::tree::TextGuard,
) {
    flat_text_into(tree, id, &mut Flat::default(), out, guard);
}

/// What [`flat_text_into`] meets next: a node, or the end of an element that keeps words
/// apart.
enum Visit {
    Node(NodeId),
    End,
}

fn flat_text_into(
    tree: &Tree,
    id: NodeId,
    flat: &mut Flat,
    out: &mut TextOut,
    guard: &mut crate::tree::TextGuard,
) {
    let mut stack = vec![Visit::Node(id)];
    while let Some(v) = stack.pop() {
        let n = match v {
            Visit::Node(n) => n,
            Visit::End => {
                out.split();
                continue;
            }
        };
        work::add(1);
        if out.over {
            break;
        }
        // Below the depth cap: an element that ended right before `n` in the page.
        if tree.cap_breaks_words(n) {
            out.split();
        }
        let breaks = n != id && tree.element(n).is_some_and(crate::tree::breaks_words);
        if breaks {
            out.split();
        }
        if guard.skip(tree, n) {
            continue;
        }
        match tree.kind(n) {
            NodeKind::Text(t) => out.flat_node_text(tree, n, t),
            _ => {
                if breaks {
                    stack.push(Visit::End);
                }
                stack.extend(
                    flat.children(tree, n)
                        .shown
                        .iter()
                        .rev()
                        .map(|&c| Visit::Node(c)),
                );
            }
        }
    }
}
