// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Rezzer's own HTML tree: an arena of nodes addressed by [`NodeId`]. It holds facts only
//! (names, attributes, text); comments are counted, not kept.

use std::collections::{BTreeMap, BTreeSet};

use crate::work;

/// HTML elements that stay inside a line of text; any other element breaks the line when
/// the depth cap flattens text around it. `br` is here too: the walk reads it as the line
/// break it is, as above the cap.
const INLINE: [&str; 45] = [
    "a", "abbr", "acronym", "b", "bdi", "bdo", "big", "blink", "br", "cite", "code", "data", "del",
    "dfn", "em", "font", "i", "ins", "kbd", "label", "mark", "marquee", "meter", "nobr", "output",
    "progress", "q", "rb", "rp", "rt", "rtc", "ruby", "s", "samp", "small", "span", "strike",
    "strong", "sub", "sup", "time", "tt", "u", "var", "wbr",
];

/// True for an HTML element that stays inside a line: those of [`INLINE`], `slot` (it makes
/// no box of its own: what it shows stands in its place) and custom elements (a name with a
/// hyphen, which a browser lays out inline, as the walk reads it).
pub(crate) fn inline(e: &Element) -> bool {
    e.ns == Ns::Html
        && (INLINE.contains(&e.local.as_str()) || e.local == "slot" || e.local.contains('-'))
}

/// HTML elements outside [`INLINE`] that still make no line of their own: replaced elements
/// a browser lays out inside the line, and elements that make no box at all (their content is
/// never text). A word before one and a word after it stay one word in element text, as on
/// the screen.
const IN_LINE_BOXES: [&str; 21] = [
    "area", "audio", "base", "canvas", "embed", "iframe", "img", "link", "map", "meta", "noembed",
    "noframes", "object", "param", "picture", "script", "source", "style", "template", "title",
    "track",
];

/// Form controls and gauges: a browser draws each as a box with a border and padding inside
/// the line, so the words before and after one stand apart on the screen, as at a line break
/// (`Press<button>Go</button>back` shows three words). `meter` and `progress` are in
/// [`INLINE`] for the walk, which reads their text in the line.
const CONTROL_BOXES: [&str; 6] = ["button", "input", "meter", "progress", "select", "textarea"];

/// True for an element that keeps the words before and after it apart in element text (an
/// accessible name or description, an alt text): an HTML element that breaks the line (not
/// [`inline`] and not one of [`IN_LINE_BOXES`]), a shown control of [`CONTROL_BOXES`], and
/// `br`. A hidden input shows no box. MathML and SVG elements do not: a formula's `mi` and
/// `mn` read as one token, as without them.
pub(crate) fn breaks_words(e: &Element) -> bool {
    e.ns == Ns::Html
        && (e.local == "br"
            || (CONTROL_BOXES.contains(&e.local.as_str()) && !hidden_input(e))
            || !(inline(e) || IN_LINE_BOXES.contains(&e.local.as_str())))
}

/// True for `<input type=hidden>`, which a browser does not draw.
fn hidden_input(e: &Element) -> bool {
    e.local == "input"
        && e.attrs
            .iter()
            .any(|(n, v)| n == "type" && v.trim().eq_ignore_ascii_case("hidden"))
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
    /// A processing instruction (XML parsing only): its target (`xml-stylesheet`); its data
    /// is not kept.
    ProcessingInstruction {
        target: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Node {
    pub(crate) kind: NodeKind,
    pub(crate) parent: Option<NodeId>,
    pub(crate) children: Vec<NodeId>,
}

/// One node waiting in [`Tree::flatten`]'s stack.
struct Lift {
    id: NodeId,
    depth: u32,
    /// Its parent in the page.
    from: NodeId,
    /// The shadow root of the tree it is in, when the cap flattened that root; `None` when it
    /// is in the tree of the element being flattened.
    scope: Option<NodeId>,
    /// For a light child of a host whose shadow root the cap flattened: the slot that takes
    /// it (`Some`), or none (`None`).
    slot: Option<Option<NodeId>>,
}

/// Slots of a shadow tree being flattened that take light children: the children, their
/// host and the shadow root of the tree the host is in (`None`: the tree being flattened).
type Waiting = BTreeMap<NodeId, (Vec<NodeId>, NodeId, Option<NodeId>)>;

/// The tree of one page. Node 0 is the document. The arena may hold nodes that are no longer
/// reachable from the document (moved out by the parser, or flattened by the depth cap);
/// walk from [`Tree::document`] to see the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tree {
    pub(crate) nodes: Vec<Node>,
    /// For a node the depth cap lifted (see [`Tree::cap_depth`]): the parent it had in the
    /// page, when that parent is itself one of the lifted nodes (a sibling before it now). The
    /// hidden check reads a lifted node's state from it, so a script's text or the text of a
    /// hidden element is not shown because the cap flattened their nesting.
    pub(crate) lifted: BTreeMap<NodeId, NodeId>,
    /// The values of `lifted`.
    pub(crate) lifted_parents: BTreeSet<NodeId>,
    /// Nodes the depth cap lifted out of a shadow tree, with its root (see
    /// [`Tree::lifted_scope`]).
    pub(crate) shadow_lifted: BTreeMap<NodeId, NodeId>,
    /// Light children of a host whose shadow root the depth cap flattened, with the slot that
    /// takes each (see [`Tree::lifted_slot`]).
    pub(crate) lift_slots: BTreeMap<NodeId, Option<NodeId>>,
    /// Slots of a shadow root the depth cap flattened that take at least one light child:
    /// their own children (the fallback) are not shown.
    pub(crate) filled_slots: BTreeSet<NodeId>,
    /// The shadow roots that attached (their parent is their host).
    pub(crate) shadow_roots: BTreeSet<NodeId>,
    /// Each node of a shadow tree with that tree's root, set once the tree is final
    /// ([`Tree::mark_roots`]).
    roots: BTreeMap<NodeId, NodeId>,
    /// For nodes the depth cap flattened (see [`Tree::cap_depth`]): the line-breaking elements
    /// that ended right before the node, when there were any.
    pub(crate) cap_breaks: BTreeMap<NodeId, Vec<NodeId>>,
    /// Text runs that start with a line break the depth cap put there, not one of the page's
    /// own.
    pub(crate) cap_newlines: BTreeSet<NodeId>,
    /// Attributes holding a `data:` URL that the parser dropped for
    /// `Caps::max_data_url_bytes`, by element: the attribute's name and what is known of it.
    pub(crate) data_cuts: BTreeMap<NodeId, Vec<(String, DataCut)>>,
    /// The `noframes` elements of a frameset page whose raw text was read again as HTML and
    /// put in place of it ([`Tree::graft`]), and in an XML parse every `noframes` and
    /// `noembed` (their content is elements there). Every other HTML `noframes` holds raw
    /// text, which is never shown.
    pub(crate) reread: BTreeSet<NodeId>,
    /// The id ranges of the nodes [`Tree::graft`] added (see [`Tree::from_noframes`]).
    pub(crate) grafted: Vec<(u32, u32)>,
    /// Elements whose text a cap or a stop of the parse cut, with the cap (a
    /// [`crate::CapHit::cap`], or `"stopped"`): see [`Tree::text_cut`].
    pub(crate) text_cuts: BTreeMap<NodeId, &'static str>,
    /// For each HTML `noframes` element the parser made: the byte offset in the page where its
    /// raw text starts (the end of its start tag), exact to about one token.
    pub(crate) raw_starts: BTreeMap<NodeId, u64>,
}

/// A `data:` URL the parser dropped for its size (see [`Tree::data_url_cut`]): its type and
/// its size as written. Its payload is not kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataCut {
    /// The media type's essence in lower case (`image/png`), from a header of at most
    /// [`DataCut::MAX_HEADER`] bytes; empty when the header is longer or names no type.
    pub mime: String,
    /// The attribute value's size in bytes, as written.
    pub bytes: u64,
}

impl DataCut {
    /// Bytes of a dropped URL looked at for its type. Reason: a media type with its
    /// parameters is well under this (the longest registered type names are under 128 bytes);
    /// the rest of the value is payload, which is not read.
    pub const MAX_HEADER: usize = 256;

    /// What is kept of a `data:` URL value that is dropped: the type from its header.
    pub(crate) fn of(value: &str) -> DataCut {
        let v = value.trim_start_matches(|c: char| c <= ' ');
        let head_end = v.len().min(5 + Self::MAX_HEADER);
        let mut end = head_end;
        while !v.is_char_boundary(end) {
            end -= 1;
        }
        let mime = v[..end]
            .find(',')
            .and_then(|comma| crate::url::data_url(&v[..=comma]))
            .map(|d| {
                d.mime
                    .split(';')
                    .next()
                    .unwrap_or_default()
                    .to_ascii_lowercase()
            })
            .unwrap_or_default();
        DataCut {
            mime,
            bytes: value.len() as u64,
        }
    }
}

impl Tree {
    pub(crate) fn new() -> Self {
        Self {
            nodes: vec![Node {
                kind: NodeKind::Document,
                parent: None,
                children: Vec::new(),
            }],
            lifted: BTreeMap::new(),
            lifted_parents: BTreeSet::new(),
            shadow_lifted: BTreeMap::new(),
            lift_slots: BTreeMap::new(),
            filled_slots: BTreeSet::new(),
            shadow_roots: BTreeSet::new(),
            roots: BTreeMap::new(),
            cap_breaks: BTreeMap::new(),
            cap_newlines: BTreeSet::new(),
            data_cuts: BTreeMap::new(),
            reread: BTreeSet::new(),
            grafted: Vec::new(),
            text_cuts: BTreeMap::new(),
            raw_starts: BTreeMap::new(),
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

    /// For a node the depth cap moved out of the element it was inside of in the page: that
    /// element. A reader finds here the text the cap lifted out of a `style` or `script`.
    pub fn lifted_from(&self, id: NodeId) -> Option<NodeId> {
        self.lifted.get(&id).copied()
    }

    /// True when the node came from the content of a frameset page's `noframes` element, which
    /// the parser read again as HTML (spec 12.6). A browser that shows the frames never reads
    /// that content, so its `base`, `meta`, `link` and `title` elements say nothing about the
    /// page: a reader of page-wide facts skips them.
    pub fn from_noframes(&self, id: NodeId) -> bool {
        // The ranges are added in order and do not overlap: a binary search.
        let i = self.grafted.partition_point(|&(_, to)| to <= id.0);
        self.grafted
            .get(i)
            .is_some_and(|&(from, to)| (from..to).contains(&id.0))
    }

    /// For an element whose text a cap or a stop of the parse cut (the text after the cut
    /// never reached the tree, so the element holds less than the page): the cap, as
    /// [`crate::CapHit::cap`] names it, or `"stopped"`. A reader gives no size for that text.
    /// Recorded for the element open where the parse stopped and for an element whose text
    /// the node cap dropped.
    pub fn text_cut(&self, id: NodeId) -> Option<&'static str> {
        self.text_cuts.get(&id).copied()
    }

    /// True for an HTML element whose content the parser keeps as text, not elements (raw
    /// text and escapable raw text: `iframe`, `noembed`, `noframes`, `xmp`, `plaintext`,
    /// `textarea`, `title`), unless the content was read again as HTML (a frameset page's
    /// `noframes`, see [`Tree::graft`], and every one of an XML parse). Such text holds markup
    /// as characters (a script's text among it) and never names a hidden part.
    pub(crate) fn holds_raw_text(&self, id: NodeId) -> bool {
        self.element(id).is_some_and(|e| {
            e.ns == Ns::Html
                && matches!(
                    e.local.as_str(),
                    "iframe" | "noembed" | "noframes" | "xmp" | "plaintext" | "textarea" | "title"
                )
                && !self.reread.contains(&id)
        })
    }

    /// True for a text node of a [`Tree::holds_raw_text`] element, also below the depth cap
    /// (where the text stands after its element).
    pub(crate) fn raw_text(&self, id: NodeId) -> bool {
        self.lifted_from(id)
            .or_else(|| self.parent(id))
            .is_some_and(|p| self.holds_raw_text(p))
    }

    /// True for an element whose content a browser never shows as text: HTML `script`,
    /// `style`, `template`, `textarea` (a form value, read by its own task), `title`, the raw
    /// text containers a browser never shows (`iframe`, `noembed`, and a `noframes` whose
    /// content was not read again as HTML), and SVG `script` and `style`. Every reader of an
    /// element's text skips these ([`TextGuard`]).
    pub(crate) fn hides_text(&self, id: NodeId) -> bool {
        self.element(id).is_some_and(|e| match e.ns {
            Ns::Html => match e.local.as_str() {
                "script" | "style" | "template" | "textarea" | "title" | "iframe" | "noembed" => {
                    true
                }
                "noframes" => !self.reread.contains(&id),
                _ => false,
            },
            Ns::Svg => matches!(e.local.as_str(), "script" | "style"),
            _ => false,
        })
    }

    /// True for a text node whose element in the page is a [`Tree::hides_text`] element, also
    /// below the depth cap (where the text stands after its element).
    pub(crate) fn text_hidden(&self, id: NodeId) -> bool {
        self.lifted_from(id)
            .or_else(|| self.parent(id))
            .is_some_and(|p| self.hides_text(p))
    }

    /// Marks every HTML `noframes` and `noembed` element as holding parsed content, not raw
    /// text (an XML parse reads their content as elements). One step per node.
    pub(crate) fn mark_read_as_markup(&mut self) {
        for i in 0..self.nodes.len() {
            work::add(1);
            let id = NodeId(u32::try_from(i).unwrap_or(u32::MAX));
            if self.element(id).is_some_and(|e| {
                e.ns == Ns::Html && matches!(e.local.as_str(), "noframes" | "noembed")
            }) {
                self.reread.insert(id);
            }
        }
    }

    /// True when the depth cap lifted the node out of a shadow tree into its host's tree (see
    /// [`Tree::lifted_scope`]).
    pub fn lifted_from_shadow(&self, id: NodeId) -> bool {
        self.shadow_lifted.contains_key(&id)
    }

    /// For a node the depth cap lifted out of a shadow tree: that tree's shadow root, which
    /// is no longer the node's ancestor. A style sheet of that root still applies to the node
    /// only, and a `style` element of it styles that root's tree only. `None` for a node that
    /// stays in the tree of the element it was lifted into.
    pub fn lifted_scope(&self, id: NodeId) -> Option<NodeId> {
        self.shadow_lifted.get(&id).copied()
    }

    /// The shadow root of the tree the node is in (DOM "root"), `None` for the document tree.
    /// Below the depth cap a node lifted out of a shadow tree is still of that tree
    /// ([`Tree::lifted_scope`]). One lookup in what [`Tree::mark_roots`] recorded.
    pub(crate) fn tree_root(&self, id: NodeId) -> Option<NodeId> {
        work::add(1);
        self.roots.get(&id).copied()
    }

    /// Records the tree of every node of a shadow tree for [`Tree::tree_root`]: one step per
    /// node, once, after the depth cap; nothing on a page without shadow roots.
    pub(crate) fn mark_roots(&mut self) {
        if self.shadow_roots.is_empty() {
            return;
        }
        let mut stack: Vec<(NodeId, Option<NodeId>)> = vec![(self.document(), None)];
        while let Some((n, scope)) = stack.pop() {
            work::add(1);
            let scope = self.lifted_scope(n).or(scope);
            if let Some(r) = scope {
                self.roots.insert(n, r);
            }
            if let Some(root) = self.element(n).and_then(|e| e.shadow) {
                stack.push((root, Some(root)));
            }
            stack.extend(self.children(n).iter().map(|&c| (c, scope)));
        }
    }

    /// The hosts whose shadow trees hold the node, innermost first: the host of its tree's
    /// root, then the host of that host's tree, and so on. Empty for a node of the document
    /// tree and below the depth cap (where shadow trees are already flat).
    pub(crate) fn hosts_of(&self, id: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        if self.shadow_roots.is_empty() {
            return out;
        }
        let mut at = Some(id);
        while let Some(n) = at {
            work::add(1);
            let p = self.parent(n);
            if self.shadow_roots.contains(&n)
                && let Some(host) = p
            {
                out.push(host);
            }
            at = p;
        }
        out
    }

    /// For a light child of a host whose shadow root the depth cap flattened: `Some` with the
    /// slot that takes it (it stands after that slot now), or `Some(None)` when no slot takes
    /// it (it stands after the shadow content, not rendered). `None` for every other node.
    pub(crate) fn lifted_slot(&self, id: NodeId) -> Option<Option<NodeId>> {
        self.lift_slots.get(&id).copied()
    }

    /// For a node the depth cap flattened: the line-breaking elements that ended right before
    /// it in the page, which the flat list no longer shows. A reader of the flat list
    /// collects them across the nodes it leaves out (hidden runs) and breaks the line before
    /// the next shown run when one of them is shown. `None` when no such element ended there.
    pub fn cap_break(&self, id: NodeId) -> Option<&[NodeId]> {
        self.cap_breaks.get(&id).map(Vec::as_slice)
    }

    /// True when the text node starts with a line break the depth cap added for the elements
    /// of [`Tree::cap_break`] (its own text starts after it).
    pub fn cap_newline(&self, id: NodeId) -> bool {
        self.cap_newlines.contains(&id)
    }

    /// True when an element of [`Tree::cap_break`] for `id` keeps words apart
    /// ([`breaks_words`]): in the page, such an element ended right before `id`.
    pub(crate) fn cap_breaks_words(&self, id: NodeId) -> bool {
        self.cap_break(id)
            .is_some_and(|b| b.iter().any(|&e| self.element(e).is_some_and(breaks_words)))
    }

    /// The `data:` URL of the attribute `name` of the element, when the parser dropped it
    /// for `Caps::max_data_url_bytes`: the element stays, the value is gone.
    pub fn data_url_cut(&self, id: NodeId, name: &str) -> Option<&DataCut> {
        self.data_cuts
            .get(&id)?
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, c)| c)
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
    /// ancestor at `max_depth - 1`) in document order, each without children. Text runs of
    /// the same parent in the page that become neighbours join, with a line break where a
    /// line-breaking element stood between them; runs of different parents stay apart (the
    /// first one ends with that line break). A lifted node whose parent in the page was lifted
    /// too keeps a link to it in `lifted`, so the hidden check can still see a `script` or a
    /// hidden element above it. A shadow tree below the cap joins the flat list as a browser
    /// renders it (see [`Tree::compose`]): its content where its host is, each slot followed by
    /// the light children it takes, then the light children no slot takes; template
    /// contents below the cap are dropped (inert, never shown). Runs once after the build,
    /// because html5ever moves whole subtrees (misnested formatting, foster parenting), so a
    /// check on each append cannot hold the bound. Returns the deepest depth the page asked
    /// for when it was over the cap. Work: one step per node visited; each node is visited once.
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
        // Each entry carries the node's parent in the page, so a lifted node keeps a link to
        // it (`lifted`), and two marks: the shadow root of the tree it was lifted out of, and
        // for a light child of a host whose shadow tree was flattened the slot that takes it
        // (`shadow_lifted`, `lift_slots`). A shadow tree is flattened as a browser renders it
        // (see [`Tree::compose`]): its slots wait in `waiting` for their light children.
        let mut stack: Vec<Lift> = Vec::new();
        let mut waiting = Waiting::new();
        let old = std::mem::take(&mut self.node_mut(parent).children);
        match shadow {
            Some(root) => {
                deepest = deepest.max(Some(leaf + 1));
                self.compose(parent, root, &old, leaf, None, &mut stack, &mut waiting);
            }
            None => stack.extend(old.iter().rev().map(|&c| Lift {
                id: c,
                depth: leaf,
                from: parent,
                scope: None,
                slot: None,
            })),
        }
        let mut last_from: Option<NodeId> = None;
        let mut last_mark: (Option<NodeId>, Option<Option<NodeId>>) = (None, None);
        let mut out: Vec<NodeId> = Vec::with_capacity(old.len());
        // The elements above the current node inside the flattened part, and whether an
        // element that breaks a line (not inline) was left since the last node emitted.
        let mut path: Vec<NodeId> = Vec::new();
        let mut line_break = false;
        // The line-breaking elements left since the last node emitted. Each element is left
        // once, so all lists together hold at most one entry per node.
        let mut breakers: Vec<NodeId> = Vec::new();
        while let Some(Lift {
            id,
            depth: d,
            from,
            scope,
            slot,
        }) = stack.pop()
        {
            work::add(1);
            if d > leaf {
                deepest = deepest.max(Some(d));
            }
            let keep = (d - leaf) as usize;
            while path.len() > keep {
                if let Some(left) = path.pop()
                    && !self.element(left).is_some_and(inline)
                {
                    line_break = true;
                    breakers.push(left);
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
            if let Some(root) = shadow {
                // A host: its shadow content in place of its children, one level down.
                deepest = deepest.max(Some(d + 1));
                self.compose(id, root, &kids, d + 1, scope, &mut stack, &mut waiting);
            } else if let Some((light, host, light_scope)) = waiting.remove(&id) {
                // A slot that takes light children: they stand where it stands, then its own
                // children (its fallback, which the hidden check leaves out).
                stack.extend(kids.iter().rev().map(|&k| Lift {
                    id: k,
                    depth: d + 1,
                    from: id,
                    scope,
                    slot: None,
                }));
                stack.extend(light.iter().rev().map(|&k| Lift {
                    id: k,
                    depth: d + 1,
                    from: host,
                    scope: light_scope,
                    slot: Some(Some(id)),
                }));
            } else {
                stack.extend(kids.iter().rev().map(|&k| Lift {
                    id: k,
                    depth: d + 1,
                    from: id,
                    scope,
                    slot: None,
                }));
            }
            let texts = matches!(self.node(id).kind, NodeKind::Text(_))
                && out
                    .last()
                    .is_some_and(|&l| matches!(self.node(l).kind, NodeKind::Text(_)));
            // Text joins only text of the same parent in the page and the same tree and slot:
            // runs of different parents may differ in what hides them (a `script`, a hidden
            // element, a slot), and a style sheet applies to its own tree only.
            let joins = texts && last_from == Some(from) && last_mark == (scope, slot);
            if texts
                && !joins
                && line_break
                && let NodeKind::Text(cur) = &mut self.node_mut(id).kind
            {
                // Kept apart, the runs still keep the line break between them, at the start of
                // the later run. Whether a browser shows it depends on which of the elements
                // behind it are hidden: `cap_breaks` names them for the reader.
                cur.insert(0, '\n');
                self.cap_newlines.insert(id);
            }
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
                last_from = Some(from);
                last_mark = (scope, slot);
                if from != parent {
                    self.lifted.insert(id, from);
                    self.lifted_parents.insert(from);
                }
                if let Some(root) = scope {
                    self.shadow_lifted.insert(id, root);
                }
                if let Some(s) = slot {
                    self.lift_slots.insert(id, s);
                }
                if !breakers.is_empty() {
                    self.cap_breaks.insert(id, std::mem::take(&mut breakers));
                }
            }
            line_break = false;
            breakers.clear();
            if self.element(id).is_some() {
                path.push(id);
            }
        }
        self.node_mut(parent).children = out;
        deepest
    }

    /// Puts the content of `host` as a browser renders it on [`Tree::flatten`]'s stack, at
    /// `depth`: the children of its shadow root `root` (marked with that root as their scope),
    /// then the light children no slot takes (marked so, in `scope`, the tree the host is in;
    /// the hidden check leaves them out). The light children a slot takes wait in `waiting`
    /// until that slot comes off the stack; the slot is marked as filled. One step per node of
    /// the shadow tree and per light child.
    #[allow(clippy::too_many_arguments)]
    fn compose(
        &mut self,
        host: NodeId,
        root: NodeId,
        light: &[NodeId],
        depth: u32,
        scope: Option<NodeId>,
        stack: &mut Vec<Lift>,
        waiting: &mut Waiting,
    ) {
        self.node_mut(root).parent = None;
        let assigned = crate::walk::assign(self, light, root);
        for (s, kids) in assigned.slots {
            self.filled_slots.insert(s);
            waiting.insert(s, (kids, host, scope));
        }
        stack.extend(assigned.unassigned.iter().rev().map(|&k| Lift {
            id: k,
            depth,
            from: host,
            scope,
            slot: Some(None),
        }));
        let inner = std::mem::take(&mut self.node_mut(root).children);
        stack.extend(inner.iter().rev().map(|&k| Lift {
            id: k,
            depth,
            from: host,
            scope: Some(root),
            slot: None,
        }));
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

    /// Puts the content of `sub`, a page parsed on its own (with no depth cap, so none of its
    /// nodes was lifted), into the element `at` in place of its children: the children of its
    /// `html` element, with `head` and `body` replaced by their children, in order. Text runs
    /// that become neighbours join, as the parser joins them. Every node of `sub` but its
    /// document is added to this arena (its `html`, `head` and `body` unreachable, with no
    /// children). One step per node.
    pub(crate) fn graft(&mut self, at: NodeId, mut sub: Tree) {
        debug_assert!(sub.lifted.is_empty() && sub.cap_breaks.is_empty());
        let offset = u32::try_from(self.nodes.len().saturating_sub(1)).unwrap_or(u32::MAX);
        let map = |id: NodeId| NodeId(id.0.saturating_add(offset));
        let mut roots = Vec::new();
        for &h in sub.children(sub.document()) {
            work::add(1);
            if sub.element(h).is_none() {
                continue;
            }
            for &c in sub.children(h) {
                work::add(1);
                match sub.element(c) {
                    Some(e) if e.ns == Ns::Html && matches!(e.local.as_str(), "head" | "body") => {
                        roots.extend(sub.children(c).iter().copied());
                    }
                    _ => roots.push(c),
                }
            }
        }
        // The content's own document, `html`, `head` and `body` stay behind, unreachable and
        // with no children, so no node has two parents.
        let mut empty = vec![sub.document()];
        for &h in sub.children(sub.document()) {
            empty.push(h);
            empty.extend(sub.children(h).iter().copied().filter(|&c| {
                sub.element(c).is_some_and(|e| {
                    e.ns == Ns::Html && matches!(e.local.as_str(), "head" | "body")
                })
            }));
        }
        for n in empty {
            work::add(1);
            sub.node_mut(n).children.clear();
        }
        for mut node in sub.nodes.into_iter().skip(1) {
            work::add(1);
            node.parent = node.parent.filter(|p| p.0 != 0).map(map);
            for c in &mut node.children {
                *c = map(*c);
            }
            if let NodeKind::Element(e) = &mut node.kind {
                e.template = e.template.map(map);
                e.shadow = e.shadow.map(map);
                if let Some(root) = e.shadow {
                    self.shadow_roots.insert(root);
                }
            }
            self.nodes.push(node);
        }
        for (id, cuts) in sub.data_cuts {
            work::add(1);
            self.data_cuts.insert(map(id), cuts);
        }
        for (id, cap) in sub.text_cuts {
            work::add(1);
            self.text_cuts.insert(map(id), cap);
        }
        let to = u32::try_from(self.nodes.len()).unwrap_or(u32::MAX);
        if offset.saturating_add(1) < to {
            self.grafted.push((offset.saturating_add(1), to));
        }
        self.reread.insert(at);
        for c in std::mem::take(&mut self.node_mut(at).children) {
            self.node_mut(c).parent = None;
        }
        let mut kept: Vec<NodeId> = Vec::with_capacity(roots.len());
        for r in roots.into_iter().map(map) {
            work::add(1);
            let join = matches!(self.node(r).kind, NodeKind::Text(_))
                && kept
                    .last()
                    .is_some_and(|&l| matches!(self.node(l).kind, NodeKind::Text(_)));
            if let (true, Some(&last)) = (join, kept.last()) {
                let text = match &mut self.node_mut(r).kind {
                    NodeKind::Text(t) => std::mem::take(t),
                    _ => String::new(),
                };
                if let NodeKind::Text(prev) = &mut self.node_mut(last).kind {
                    prev.push_str(&text);
                }
                self.node_mut(r).parent = None;
            } else {
                self.node_mut(r).parent = Some(at);
                kept.push(r);
            }
        }
        self.node_mut(at).children = kept;
    }

    pub(crate) fn element_mut(&mut self, id: NodeId) -> Option<&mut Element> {
        match &mut self.node_mut(id).kind {
            NodeKind::Element(e) => Some(e),
            _ => None,
        }
    }
}

/// What a reader of an element's text (a formula, a description, an alt text, an SVG caption
/// or file) skips, met in document order: every [`Tree::hides_text`] element with its
/// content, and below the depth cap the nodes lifted out of such an element (they stand after
/// it, outside it). A script's text and raw text never reach a reader through it.
#[derive(Debug, Default)]
pub(crate) struct TextGuard {
    /// Skipped elements whose content the depth cap lifted out of them.
    blocked: BTreeSet<NodeId>,
    /// Also skip what holds form values (see [`holds_values`]), read only by the form reader.
    values: bool,
}

/// True for an element whose content is a form value, never name text: `select`, `option`,
/// `optgroup`, `datalist`, `textarea` (an option or a text can be a secret, spec 10.4), and
/// a secret control's whole content (a `button` or `output` whose `autocomplete` names a
/// secret).
pub(crate) fn holds_values(tree: &Tree, id: NodeId) -> bool {
    tree.element(id).is_some_and(|e| {
        e.ns == Ns::Html
            && (matches!(
                e.local.as_str(),
                "select" | "option" | "optgroup" | "datalist" | "textarea"
            ) || crate::forms::is_secret_control(tree, id))
    })
}

impl TextGuard {
    /// A guard for names (labels, `aria-labelledby` targets, legends), which must never carry
    /// a form value: it also skips what [`holds_values`].
    pub(crate) fn for_names() -> TextGuard {
        TextGuard {
            blocked: BTreeSet::new(),
            values: true,
        }
    }

    /// For names: true when `id` stands inside what [`holds_values`] (an `option` of a
    /// `select`, a part of a secret `button`), in the page (the depth cap's lifts followed), or
    /// is one: a name read from it would be a form value. At most the depth of the tree.
    pub(crate) fn inside_values(tree: &Tree, id: NodeId) -> bool {
        let mut at = Some(id);
        while let Some(n) = at {
            work::add(1);
            if holds_values(tree, n) {
                return true;
            }
            at = tree.lifted_from(n).or_else(|| tree.parent(n));
        }
        false
    }

    /// True when the reader skips `n` (and, for an element, its children).
    pub(crate) fn skip(&mut self, tree: &Tree, n: NodeId) -> bool {
        let values = self.values;
        let hides = |p: NodeId| tree.hides_text(p) || (values && holds_values(tree, p));
        let inside = tree
            .lifted_from(n)
            .is_some_and(|p| self.blocked.contains(&p) || hides(p));
        let skip = inside || hides(n);
        if skip && tree.lifted_parents.contains(&n) {
            self.blocked.insert(n);
        }
        skip
    }
}
