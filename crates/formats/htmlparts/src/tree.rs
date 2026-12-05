// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Rezzer's own HTML tree: an arena of nodes addressed by [`NodeId`]. It holds facts only
//! (names, attributes, text); comments are counted, not kept.

use crate::work;

/// HTML elements that stay inside a line of text; any other element breaks the line when
/// the depth cap flattens text around it.
const INLINE: [&str; 33] = [
    "a", "abbr", "b", "bdi", "bdo", "big", "cite", "code", "data", "dfn", "em", "font", "i", "kbd",
    "label", "mark", "nobr", "q", "rp", "rt", "ruby", "s", "samp", "small", "span", "strike",
    "strong", "sub", "sup", "time", "tt", "u", "var",
];

pub(crate) fn inline(e: &Element) -> bool {
    e.ns == Ns::Html && INLINE.contains(&e.local.as_str())
}

/// A node in a [`Tree`]: an index into its arena.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeId(pub u32);

/// The namespace of an element.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Ns {
    Html,
    Svg,
    MathMl,
    /// Any other namespace, as its URI.
    Other(String),
}

/// An element with its attributes in source order (`prefix:local` names for prefixed ones).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Element {
    pub ns: Ns,
    pub local: String,
    pub prefix: Option<String>,
    pub attrs: Vec<(String, String)>,
    /// The contents of a `template` element: a [`NodeKind::Document`] fragment whose parent
    /// is the template; not among the template's children.
    pub template: Option<NodeId>,
    /// A declarative shadow root attached to this host: a [`NodeKind::Document`] fragment
    /// whose parent is the host; not among the host's children.
    pub shadow: Option<NodeId>,
}

/// What a node is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeKind {
    /// The document, or a document fragment (template contents, a shadow root).
    Document,
    Doctype {
        name: String,
        public_id: String,
        system_id: String,
    },
    Element(Element),
    /// Text; adjacent text is joined into one node.
    Text(String),
    /// A processing instruction (XML parsing only); its content is not kept.
    ProcessingInstruction,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Node {
    pub(crate) kind: NodeKind,
    pub(crate) parent: Option<NodeId>,
    pub(crate) children: Vec<NodeId>,
}

/// The tree of one page. Node 0 is the document. The arena may hold nodes that are no longer
/// reachable from the document (moved out by the parser, or flattened by the depth cap);
/// walk from [`Tree::document`] to see the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tree {
    pub(crate) nodes: Vec<Node>,
}

impl Tree {
    pub(crate) fn new() -> Self {
        Self {
            nodes: vec![Node {
                kind: NodeKind::Document,
                parent: None,
                children: Vec::new(),
            }],
        }
    }

    /// The document node.
    pub fn document(&self) -> NodeId {
        NodeId(0)
    }

    /// What the node is.
    pub fn kind(&self, id: NodeId) -> &NodeKind {
        &self.node(id).kind
    }

    /// The children in document order (not template contents or a shadow root).
    pub fn children(&self, id: NodeId) -> &[NodeId] {
        &self.node(id).children
    }

    /// The parent; for template contents the template, for a shadow root its host.
    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.node(id).parent
    }

    /// The element, if the node is one.
    pub fn element(&self, id: NodeId) -> Option<&Element> {
        match &self.node(id).kind {
            NodeKind::Element(e) => Some(e),
            _ => None,
        }
    }

    /// The value of the first attribute with this exact name.
    pub fn attr(&self, id: NodeId, name: &str) -> Option<&str> {
        self.element(id)?
            .attrs
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    /// The number of nodes in the arena, the document included.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Always false: the document is a node.
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub(crate) fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id.0 as usize]
    }

    pub(crate) fn node_mut(&mut self, id: NodeId) -> &mut Node {
        &mut self.nodes[id.0 as usize]
    }

    /// Adds a detached node. The caller checks the node cap first, which keeps the count far
    /// below `u32::MAX`.
    pub(crate) fn push(&mut self, kind: NodeKind) -> NodeId {
        let id = NodeId(u32::try_from(self.nodes.len()).unwrap_or(u32::MAX));
        self.nodes.push(Node {
            kind,
            parent: None,
            children: Vec::new(),
        });
        id
    }

    /// Holds the depth cap: no node reachable from the document is deeper than `max_depth`
    /// (at least 1). Content below that becomes children of the deepest allowed element (its
    /// ancestor at `max_depth - 1`) in document order, each without children. Text runs that
    /// become neighbours join, with a line break where a line-breaking element stood between
    /// them. The children of a shadow root below the cap join the flat list where its host
    /// is (shadow content first, then the light children); template contents below the cap
    /// are dropped (inert, never shown). Runs once after the build, because html5ever moves whole
    /// subtrees (misnested formatting, foster parenting), so a check on each append cannot
    /// hold the bound. Returns the deepest depth the page asked for when it was over the cap.
    /// Work: one step per node visited; each node is visited once.
    pub(crate) fn cap_depth(&mut self, max_depth: u32) -> Option<u64> {
        let max = max_depth.max(1);
        let mut deepest = None;
        let mut stack = vec![(self.document(), 0u32)];
        while let Some((id, depth)) = stack.pop() {
            work::add(1);
            if depth + 1 < max {
                let node = self.node(id);
                let fragments = match &node.kind {
                    NodeKind::Element(e) => [e.shadow, e.template],
                    _ => [None, None],
                };
                for f in fragments.into_iter().flatten() {
                    stack.push((f, depth + 1));
                }
                for &c in node.children.iter().rev() {
                    stack.push((c, depth + 1));
                }
            } else {
                deepest = deepest.max(self.flatten(id, depth));
            }
        }
        deepest.map(u64::from)
    }

    /// Makes every node below `parent` (at `depth`, one above the cap) a child of it, in
    /// document order. Returns the deepest depth found below the cap.
    fn flatten(&mut self, parent: NodeId, depth: u32) -> Option<u32> {
        let mut deepest = None;
        let leaf = depth + 1;
        // The parent's own fragments sit at the cap. Template contents are inert: dropped. A
        // shadow root is shown content: its children join the flat list first.
        let (template, shadow) = match self.element(parent) {
            Some(e) => (e.template, e.shadow),
            None => (None, None),
        };
        // An empty shadow root at the cap is within it and stays.
        let shadow = shadow.filter(|&r| !self.node(r).children.is_empty());
        if shadow.is_some()
            && let Some(e) = self.element_mut(parent)
        {
            e.shadow = None;
        }
        if let Some(t) = template.filter(|&t| !self.node(t).children.is_empty()) {
            deepest = deepest.max(self.drop_below(t, leaf));
        }
        let mut stack: Vec<(NodeId, u32)> = Vec::new();
        let old = std::mem::take(&mut self.node_mut(parent).children);
        stack.extend(old.iter().rev().map(|&c| (c, leaf)));
        if let Some(root) = shadow {
            deepest = deepest.max(Some(leaf + 1));
            self.node_mut(root).parent = None;
            let kids = std::mem::take(&mut self.node_mut(root).children);
            stack.extend(kids.iter().rev().map(|&c| (c, leaf)));
        }
        let mut out: Vec<NodeId> = Vec::with_capacity(old.len());
        // The elements above the current node inside the flattened part, and whether an
        // element that breaks a line (not inline) was left since the last node emitted.
        let mut path: Vec<NodeId> = Vec::new();
        let mut line_break = false;
        while let Some((id, d)) = stack.pop() {
            work::add(1);
            if d > leaf {
                deepest = deepest.max(Some(d));
            }
            let keep = (d - leaf) as usize;
            while path.len() > keep {
                if let Some(left) = path.pop() {
                    line_break |= !self.element(left).is_some_and(inline);
                }
            }
            let kids = std::mem::take(&mut self.node_mut(id).children);
            let (template, shadow) = match self.element_mut(id) {
                Some(e) => (e.template.take(), e.shadow.take()),
                None => (None, None),
            };
            if let Some(t) = template {
                deepest = deepest.max(Some(d + 1)).max(self.drop_below(t, d + 1));
            }
            // Light children after the shadow content, all one level down.
            stack.extend(kids.iter().rev().map(|&k| (k, d + 1)));
            if let Some(root) = shadow {
                deepest = deepest.max(Some(d + 1));
                self.node_mut(root).parent = None;
                let inner = std::mem::take(&mut self.node_mut(root).children);
                stack.extend(inner.iter().rev().map(|&k| (k, d + 1)));
            }
            let joins = matches!(self.node(id).kind, NodeKind::Text(_))
                && out
                    .last()
                    .is_some_and(|&l| matches!(self.node(l).kind, NodeKind::Text(_)));
            if let (true, Some(&last)) = (joins, out.last()) {
                // Two runs of text that an element used to separate: a line-breaking element
                // keeps them apart with a line break, so `<div>Name</div>Smith` never reads
                // as one word.
                let text = match &mut self.node_mut(id).kind {
                    NodeKind::Text(t) => std::mem::take(t),
                    _ => String::new(),
                };
                if let NodeKind::Text(prev) = &mut self.node_mut(last).kind {
                    if line_break {
                        prev.push('\n');
                    }
                    prev.push_str(&text);
                }
                self.node_mut(id).parent = None;
            } else {
                self.node_mut(id).parent = Some(parent);
                out.push(id);
            }
            line_break = false;
            if self.element(id).is_some() {
                path.push(id);
            }
        }
        self.node_mut(parent).children = out;
        deepest
    }

    /// Detaches everything below `id` (at `depth`) and returns the deepest depth it held.
    fn drop_below(&mut self, id: NodeId, depth: u32) -> Option<u32> {
        let mut deepest = None;
        let mut stack = vec![(id, depth)];
        while let Some((n, d)) = stack.pop() {
            work::add(1);
            deepest = deepest.max(Some(d));
            let kids = std::mem::take(&mut self.node_mut(n).children);
            stack.extend(kids.iter().map(|&k| (k, d + 1)));
            if let Some(e) = self.element_mut(n) {
                let fragments = [e.template.take(), e.shadow.take()];
                stack.extend(fragments.into_iter().flatten().map(|f| (f, d + 1)));
            }
        }
        deepest
    }

    pub(crate) fn element_mut(&mut self, id: NodeId) -> Option<&mut Element> {
        match &mut self.node_mut(id).kind {
            NodeKind::Element(e) => Some(e),
            _ => None,
        }
    }
}
