// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The capped `TreeSink` html5ever builds through. markup5ever 0.40 calls every method with
//! `&self`, so the arena sits in a `RefCell`; no borrow is held across a call back into the
//! parser. Every call adds a work step, the name and identity questions included, because
//! html5ever's own scope walks show up only as those calls.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use html5ever::interface::{ElemName, ElementFlags, NodeOrText, QuirksMode, TreeSink};
use html5ever::tendril::StrTendril;
use html5ever::{Attribute, LocalName, Namespace, QualName, local_name, ns};

use crate::parse::ParseFacts;
use crate::tree::{DataCut, Element, NodeId, NodeKind, Ns, Tree};
use crate::{Caps, probe, record, record_at, work};

/// Steps the depth pass in `finish` may take per node: one visit in the walk, one when the
/// node is flattened, one when it is dropped below a fragment. Reserved before the work cap
/// lets a token through, so the cap holds for the whole parse.
pub(crate) const FINISH_STEPS_PER_NODE: u64 = 3;

/// Steps charged per attribute byte copied into the tree. Reason: html5ever makes a new
/// element with the same attributes every time it reopens a formatting element (`<b>` left
/// open across paragraphs), so the copies are not bounded by the input; charging them as
/// work keeps the bytes held in the tree at most 1/8 of the work allowed, which is linear in
/// the input (8 times the input at 64 steps per byte). Real pages copy each attribute about
/// once, so this adds at most 8 steps per byte of attribute text (a page that is all inline
/// `data:` pictures stays near 8 steps per byte, well under the work cap).
pub(crate) const COPY_STEPS_PER_BYTE: u64 = 8;

/// A handle html5ever holds on a node.
#[derive(Clone)]
pub(crate) enum Handle {
    /// A node in the tree.
    Live(NodeId),
    /// An element made after the node cap was reached. It is in no tree and keeps nothing;
    /// it holds its name only because html5ever asks for it. html5ever owns these handles
    /// (on its stack of open elements), so they cost the sink no memory.
    Dead(Rc<Dead>),
    /// A comment: counted, never kept.
    Comment,
}

pub(crate) struct Dead {
    name: QualName,
    integration_point: bool,
    contents: Option<Rc<Dead>>,
}

impl Dead {
    fn fragment() -> Rc<Self> {
        Rc::new(Self {
            name: no_name(),
            integration_point: false,
            contents: None,
        })
    }
}

/// The name html5ever reads back; owned, so no `RefCell` borrow outlives the call.
#[derive(Debug)]
pub(crate) struct Name(QualName);

impl ElemName for Name {
    fn ns(&self) -> &Namespace {
        &self.0.ns
    }
    fn local_name(&self) -> &LocalName {
        &self.0.local
    }
}

fn no_name() -> QualName {
    QualName::new(None, ns!(), local_name!(""))
}

/// The parser's facts about an element that are not in [`Element`].
struct Meta {
    name: QualName,
    integration_point: bool,
}

struct Inner {
    tree: Tree,
    /// Parallel to the arena: the name of each element node.
    meta: Vec<Option<Meta>>,
    facts: ParseFacts,
    /// The node cap was reached: from here on nothing in the tree changes.
    frozen: bool,
    /// Nodes the page asked for, kept or not.
    asked: u64,
    /// The last thing appended after the freeze was text (one run counts as one node).
    text_run: bool,
    /// The node cap froze the tree (the work cap freezes it too, without this).
    node_cut: bool,
    /// Steps of child scans; with [`Sink::steps`] the work the sink has done.
    scans: Cell<u64>,
    /// The `script` element the parser made last, until it is popped: when the parse is cut
    /// while it is open, its text is cut ([`Tree::text_cut`]).
    open_script: Option<NodeId>,
}

pub(crate) struct Sink {
    max_nodes: usize,
    max_depth: u32,
    max_attrs: usize,
    max_attr_bytes: usize,
    max_data_url_bytes: usize,
    inner: RefCell<Inner>,
    /// Sink calls and attribute steps; counted in every build, as the work cap needs them.
    steps: Cell<u64>,
    /// The part of [`Sink::steps`] that is children moved by `reparent_children`. These moves
    /// are paid for by earlier appends, not bounded per token (see [`crate::parse_html`]), so
    /// the debug check of one token's work leaves them out.
    moved: Cell<u64>,
}

/// Attributes whose value may be a `data:` URL with an inline picture or media file.
fn may_hold_data_url(local: &LocalName) -> bool {
    matches!(&**local, "src" | "href" | "srcset" | "data" | "poster")
}

/// A `data:` URL after the leading C0 controls and spaces a URL parser strips.
fn is_data_url(value: &str) -> bool {
    let v = value.trim_start_matches(|c: char| c <= ' ');
    v.get(..5).is_some_and(|s| s.eq_ignore_ascii_case("data:"))
}

fn attr_name(name: &QualName) -> String {
    match &name.prefix {
        Some(p) => format!("{}:{}", &**p, &*name.local),
        None => name.local.to_string(),
    }
}

fn map_ns(ns: &Namespace) -> Ns {
    if *ns == ns!(html) {
        Ns::Html
    } else if *ns == ns!(svg) {
        Ns::Svg
    } else if *ns == ns!(mathml) {
        Ns::MathMl
    } else {
        Ns::Other(ns.to_string())
    }
}

impl Sink {
    /// The tree and the facts of the parse. `before` changes the tree before the depth cap
    /// holds it (the parser reads a frameset page's `noframes` content there).
    pub(crate) fn finish_with(
        self,
        before: impl FnOnce(&mut Tree, &mut ParseFacts),
    ) -> (Tree, ParseFacts) {
        self.step(1);
        let mut inner = self.inner.into_inner();
        before(&mut inner.tree, &mut inner.facts);
        if let Some(deepest) = inner.tree.cap_depth(self.max_depth) {
            record(
                &mut inner.facts.cut,
                "depth",
                deepest,
                u64::from(self.max_depth),
            );
        }
        inner.tree.mark_roots();
        if inner.node_cut {
            record(
                &mut inner.facts.cut,
                "nodes",
                inner.asked,
                self.max_nodes as u64,
            );
        }
        (inner.tree, inner.facts)
    }

    pub(crate) fn new(caps: &Caps) -> Self {
        let tree = Tree::new();
        Self {
            // Node ids are u32; the cap keeps them in range whatever the caller sets.
            max_nodes: caps.max_nodes.min(u32::MAX as usize),
            max_depth: caps.max_depth.max(1),
            max_attrs: caps.max_attrs,
            max_attr_bytes: caps.max_attr_bytes,
            max_data_url_bytes: caps.max_data_url_bytes,
            inner: RefCell::new(Inner {
                tree,
                meta: vec![None],
                facts: ParseFacts::default(),
                frozen: false,
                asked: 1,
                text_run: false,
                node_cut: false,
                scans: Cell::new(0),
                open_script: None,
            }),
            steps: Cell::new(0),
            moved: Cell::new(0),
        }
    }

    /// Counts `n` steps of work: toward the work cap, and in the test counter.
    fn step(&self, n: u64) {
        self.steps.set(self.steps.get().saturating_add(n));
        work::add(n);
    }

    /// The work so far, with the pass that `finish` still runs reserved: the depth pass
    /// visits each node at most [`FINISH_STEPS_PER_NODE`] times.
    pub(crate) fn spent(&self) -> u64 {
        let inner = self.inner.borrow();
        let reserve = FINISH_STEPS_PER_NODE.saturating_mul(inner.tree.len() as u64);
        self.steps
            .get()
            .saturating_add(inner.scans.get())
            .saturating_add(reserve)
    }

    /// The sink's steps without the children moved and the child scans, for the debug check
    /// of one token's work.
    #[cfg(debug_assertions)]
    pub(crate) fn call_steps(&self) -> u64 {
        self.steps.get().saturating_sub(self.moved.get())
    }

    /// The parse errors reported so far.
    pub(crate) fn parse_errors(&self) -> u32 {
        self.inner.borrow().facts.parse_errors
    }

    /// Records a cap hit found outside the sink (the parse driver and its token gate).
    pub(crate) fn cut(&self, cap: &'static str, value: u64, max: u64) {
        record(&mut self.inner.borrow_mut().facts.cut, cap, value, max);
    }

    /// Records a cap hit of the token gate with the place of its loss (see [`CapHit`]):
    /// `unread` bytes at the end reached no tree, `dropped` start tags were left out and
    /// `skipped` bytes of content were skipped with them.
    ///
    /// [`CapHit`]: crate::CapHit
    #[allow(
        clippy::too_many_arguments,
        reason = "one argument per field of the hit"
    )]
    pub(crate) fn cut_at(
        &self,
        cap: &'static str,
        value: u64,
        max: u64,
        at: u64,
        unread: u64,
        dropped: u64,
        skipped: u64,
    ) {
        record_at(
            &mut self.inner.borrow_mut().facts.cut,
            cap,
            value,
            max,
            Some(at),
            unread,
            dropped,
            skipped,
        );
    }

    /// A cap of the token gate was reached (`"work"`, `"open_elements"`,
    /// `"formatting_entries"` or `"pending_table_text"`): the tree is frozen as it is and the
    /// hit recorded with the place from which nothing more reached the tree.
    pub(crate) fn stop(&self, cap: &'static str, value: u64, max: u64, at: u64, unread: u64) {
        {
            let mut inner = self.inner.borrow_mut();
            inner.frozen = true;
            inner.cut_open(cap);
        }
        self.cut_at(cap, value, max, at, unread, 0, 0);
    }

    /// The parse stops before the end of the text (`tick` said stop, or a cap of the reading
    /// that is no gate cap): a `script` open now has lost the rest of its text. `cap` is the
    /// cap's name, or `"stopped"`.
    pub(crate) fn cut_open(&self, cap: &'static str) {
        self.inner.borrow_mut().cut_open(cap);
    }

    /// Records that the `noframes` element made last starts its raw text at `at` in the page.
    pub(crate) fn raw_start(&self, at: u64) {
        let mut inner = self.inner.borrow_mut();
        let last = NodeId(u32::try_from(inner.tree.len().saturating_sub(1)).unwrap_or(u32::MAX));
        if inner
            .tree
            .element(last)
            .is_some_and(|e| e.ns == Ns::Html && e.local == "noframes")
        {
            inner.tree.raw_starts.insert(last, at);
        }
    }

    /// The attributes that pass the caps, in source order; `existing` attributes are
    /// already on the element and count toward `max_attrs`.
    /// A `data:` URL over its cap is dropped too; its name and type go into `cuts`.
    fn keep_attrs(
        &self,
        inner: &mut Inner,
        attrs: &[Attribute],
        existing: usize,
        cuts: &mut Vec<(String, DataCut)>,
    ) -> Vec<(String, String)> {
        let total = existing + attrs.len();
        let mut out = Vec::with_capacity(attrs.len().min(self.max_attrs.saturating_sub(existing)));
        for a in attrs {
            self.step(1);
            let name_len = a.name.local.len() + a.name.prefix.as_ref().map_or(0, |p| p.len() + 1);
            if name_len > self.max_attr_bytes {
                record(
                    &mut inner.facts.cut,
                    "attr_bytes",
                    name_len as u64,
                    self.max_attr_bytes as u64,
                );
                continue;
            }
            let data = may_hold_data_url(&a.name.local) && is_data_url(&a.value);
            let (cap, max) = if data {
                ("data_url_bytes", self.max_data_url_bytes)
            } else {
                ("attr_bytes", self.max_attr_bytes)
            };
            if a.value.len() > max {
                record(&mut inner.facts.cut, cap, a.value.len() as u64, max as u64);
                if data {
                    // The header is read, at most `DataCut::MAX_HEADER` bytes.
                    self.step(1);
                    cuts.push((attr_name(&a.name), DataCut::of(&a.value)));
                }
                continue;
            }
            if existing + out.len() >= self.max_attrs {
                record(
                    &mut inner.facts.cut,
                    "attrs",
                    total as u64,
                    self.max_attrs as u64,
                );
                break;
            }
            let name = attr_name(&a.name);
            let bytes = (name.len() + a.value.len()) as u64;
            self.step(COPY_STEPS_PER_BYTE.saturating_mul(bytes));
            probe::attr_bytes(bytes);
            out.push((name, a.value.to_string()));
        }
        out
    }
}

impl Inner {
    /// One step of a child scan, counted toward the work cap.
    fn scan(&self) {
        self.scans.set(self.scans.get() + 1);
        work::add(1);
    }

    /// Asks for `n` new nodes. False when the tree is frozen or the cap is reached now (which
    /// freezes it).
    fn room(&mut self, n: usize, max_nodes: usize) -> bool {
        self.asked = self.asked.saturating_add(n as u64);
        self.text_run = false;
        if self.frozen {
            return false;
        }
        if self.tree.len() + n > max_nodes {
            self.frozen = true;
            self.node_cut = true;
            self.cut_open("nodes");
            return false;
        }
        true
    }

    /// The text of the open `script`, if any, is cut here by `cap` (the first cut counts).
    fn cut_open(&mut self, cap: &'static str) {
        if let Some(id) = self.open_script.take() {
            self.tree.text_cuts.entry(id).or_insert(cap);
        }
    }

    /// Text that the frozen tree drops; one run of text counts as one asked node.
    fn dropped_text(&mut self) {
        if !self.text_run {
            self.asked = self.asked.saturating_add(1);
            self.text_run = true;
        }
    }

    fn push(&mut self, kind: NodeKind, meta: Option<Meta>) -> NodeId {
        self.meta.push(meta);
        self.tree.push(kind)
    }

    /// Takes a node out of its parent's children, looking from the end (where the parser
    /// works); each look is a work step.
    fn detach(&mut self, id: NodeId) {
        let Some(parent) = self.tree.node(id).parent else {
            return;
        };
        self.tree.node_mut(id).parent = None;
        let mut i = self.tree.node(parent).children.len();
        while i > 0 {
            i -= 1;
            self.scan();
            if self.tree.node(parent).children[i] == id {
                self.tree.node_mut(parent).children.remove(i);
                return;
            }
        }
        // A fragment (template contents, shadow root) is not among its parent's children.
    }

    fn index_in_parent(&self, id: NodeId) -> Option<(NodeId, usize)> {
        let parent = self.tree.node(id).parent?;
        let kids = &self.tree.node(parent).children;
        let mut i = kids.len();
        while i > 0 {
            i -= 1;
            self.scan();
            if kids[i] == id {
                return Some((parent, i));
            }
        }
        None
    }

    fn text_mut(&mut self, id: NodeId) -> Option<&mut String> {
        match &mut self.tree.node_mut(id).kind {
            NodeKind::Text(t) => Some(t),
            _ => None,
        }
    }
}

impl TreeSink for Sink {
    type Handle = Handle;
    type Output = (Tree, ParseFacts);
    type ElemName<'a> = Name;

    fn finish(self) -> (Tree, ParseFacts) {
        self.finish_with(|_, _| {})
    }

    fn parse_error(&self, _msg: Cow<'static, str>) {
        self.step(1);
        let mut inner = self.inner.borrow_mut();
        inner.facts.parse_errors = inner.facts.parse_errors.saturating_add(1);
    }

    fn get_document(&self) -> Handle {
        self.step(1);
        Handle::Live(NodeId(0))
    }

    fn elem_name<'a>(&'a self, target: &'a Handle) -> Name {
        self.step(1);
        match target {
            Handle::Live(id) => {
                let inner = self.inner.borrow();
                let name = inner.meta[id.0 as usize].as_ref().map(|m| m.name.clone());
                Name(name.unwrap_or_else(no_name))
            }
            Handle::Dead(d) => Name(d.name.clone()),
            Handle::Comment => Name(no_name()),
        }
    }

    fn create_element(&self, name: QualName, attrs: Vec<Attribute>, flags: ElementFlags) -> Handle {
        self.step(1);
        let mut inner = self.inner.borrow_mut();
        let template = flags.template;
        let integration_point = flags.mathml_annotation_xml_integration_point;
        if !inner.room(if template { 2 } else { 1 }, self.max_nodes) {
            return Handle::Dead(Rc::new(Dead {
                name,
                integration_point,
                contents: template.then(Dead::fragment),
            }));
        }
        let mut cuts = Vec::new();
        let attrs = self.keep_attrs(&mut inner, &attrs, 0, &mut cuts);
        let element = Element {
            ns: map_ns(&name.ns),
            local: name.local.to_string(),
            prefix: name.prefix.as_ref().map(|p| p.to_string()),
            attrs,
            template: None,
            shadow: None,
        };
        let id = inner.push(
            NodeKind::Element(element),
            Some(Meta {
                name,
                integration_point,
            }),
        );
        if !cuts.is_empty() {
            inner.tree.data_cuts.insert(id, cuts);
        }
        if inner.tree.element(id).is_some_and(|e| e.local == "script") {
            inner.open_script = Some(id);
        }
        if template {
            let contents = inner.push(NodeKind::Document, None);
            inner.tree.node_mut(contents).parent = Some(id);
            if let Some(e) = inner.tree.element_mut(id) {
                e.template = Some(contents);
            }
        }
        Handle::Live(id)
    }

    fn create_comment(&self, _text: StrTendril) -> Handle {
        self.step(1);
        let mut inner = self.inner.borrow_mut();
        inner.facts.comments = inner.facts.comments.saturating_add(1);
        Handle::Comment
    }

    fn create_pi(&self, target: StrTendril, _data: StrTendril) -> Handle {
        self.step(1);
        let mut inner = self.inner.borrow_mut();
        if !inner.room(1, self.max_nodes) {
            return Handle::Dead(Dead::fragment());
        }
        let target = target.to_string();
        Handle::Live(inner.push(NodeKind::ProcessingInstruction { target }, None))
    }

    fn append(&self, parent: &Handle, child: NodeOrText<Handle>) {
        self.step(1);
        let mut inner = self.inner.borrow_mut();
        let is_text = matches!(child, NodeOrText::AppendText(_));
        let Handle::Live(p) = parent else {
            if is_text {
                inner.dropped_text();
            }
            return;
        };
        let p = *p;
        if inner.frozen {
            if is_text {
                inner.dropped_text();
            }
            return;
        }
        match child {
            NodeOrText::AppendText(t) => {
                let last = inner.tree.children(p).last().copied();
                if let Some(s) = last.and_then(|l| inner.text_mut(l)) {
                    s.push_str(&t);
                } else if inner.room(1, self.max_nodes) {
                    let id = inner.push(NodeKind::Text(t.to_string()), None);
                    inner.tree.node_mut(id).parent = Some(p);
                    inner.tree.node_mut(p).children.push(id);
                } else {
                    inner.dropped_text();
                }
            }
            NodeOrText::AppendNode(Handle::Live(c)) => {
                inner.detach(c);
                inner.tree.node_mut(c).parent = Some(p);
                inner.tree.node_mut(p).children.push(c);
            }
            NodeOrText::AppendNode(_) => {}
        }
    }

    fn append_based_on_parent_node(
        &self,
        element: &Handle,
        prev_element: &Handle,
        child: NodeOrText<Handle>,
    ) {
        self.step(1);
        let has_parent = match element {
            Handle::Live(id) => self.inner.borrow().tree.parent(*id).is_some(),
            _ => false,
        };
        if has_parent {
            self.append_before_sibling(element, child);
        } else {
            self.append(prev_element, child);
        }
    }

    fn append_doctype_to_document(
        &self,
        name: StrTendril,
        public_id: StrTendril,
        system_id: StrTendril,
    ) {
        self.step(1);
        let mut inner = self.inner.borrow_mut();
        inner.facts.doctype = Some(name.to_string());
        if !inner.room(1, self.max_nodes) {
            return;
        }
        let kind = NodeKind::Doctype {
            name: name.to_string(),
            public_id: public_id.to_string(),
            system_id: system_id.to_string(),
        };
        let id = inner.push(kind, None);
        inner.tree.node_mut(id).parent = Some(NodeId(0));
        inner.tree.node_mut(NodeId(0)).children.push(id);
    }

    fn mark_script_already_started(&self, _node: &Handle) {
        self.step(1);
    }

    fn pop(&self, node: &Handle) {
        self.step(1);
        let mut inner = self.inner.borrow_mut();
        if let Handle::Live(id) = node
            && inner.open_script == Some(*id)
        {
            inner.open_script = None;
        }
    }

    fn get_template_contents(&self, target: &Handle) -> Handle {
        self.step(1);
        match target {
            Handle::Live(id) => {
                let inner = self.inner.borrow();
                match inner.tree.element(*id).and_then(|e| e.template) {
                    Some(c) => Handle::Live(c),
                    None => Handle::Dead(Dead::fragment()),
                }
            }
            Handle::Dead(d) => Handle::Dead(d.contents.clone().unwrap_or_else(Dead::fragment)),
            Handle::Comment => Handle::Dead(Dead::fragment()),
        }
    }

    fn same_node(&self, x: &Handle, y: &Handle) -> bool {
        self.step(1);
        match (x, y) {
            (Handle::Live(a), Handle::Live(b)) => a == b,
            (Handle::Dead(a), Handle::Dead(b)) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }

    fn set_quirks_mode(&self, mode: QuirksMode) {
        self.step(1);
        self.inner.borrow_mut().facts.quirks = mode == QuirksMode::Quirks;
    }

    fn append_before_sibling(&self, sibling: &Handle, new_node: NodeOrText<Handle>) {
        self.step(1);
        let mut inner = self.inner.borrow_mut();
        let is_text = matches!(new_node, NodeOrText::AppendText(_));
        let (Handle::Live(s), false) = (sibling, inner.frozen) else {
            if is_text {
                inner.dropped_text();
            }
            return;
        };
        let s = *s;
        match new_node {
            NodeOrText::AppendText(t) => {
                let Some((p, i)) = inner.index_in_parent(s) else {
                    return;
                };
                let before = if i > 0 {
                    Some(inner.tree.children(p)[i - 1])
                } else {
                    None
                };
                if let Some(text) = before.and_then(|b| inner.text_mut(b)) {
                    text.push_str(&t);
                } else if inner.room(1, self.max_nodes) {
                    let id = inner.push(NodeKind::Text(t.to_string()), None);
                    inner.tree.node_mut(id).parent = Some(p);
                    inner.tree.node_mut(p).children.insert(i, id);
                } else {
                    inner.dropped_text();
                }
            }
            NodeOrText::AppendNode(Handle::Live(n)) => {
                inner.detach(n);
                let Some((p, i)) = inner.index_in_parent(s) else {
                    return;
                };
                inner.tree.node_mut(n).parent = Some(p);
                inner.tree.node_mut(p).children.insert(i, n);
            }
            NodeOrText::AppendNode(_) => {}
        }
    }

    fn add_attrs_if_missing(&self, target: &Handle, attrs: Vec<Attribute>) {
        self.step(1);
        let Handle::Live(id) = target else { return };
        let mut inner = self.inner.borrow_mut();
        if inner.frozen {
            return;
        }
        let Some(existing) = inner.tree.element(*id).map(|e| &e.attrs) else {
            return;
        };
        let count = existing.len();
        let missing: Vec<Attribute> = attrs
            .into_iter()
            .filter(|a| {
                self.step(count as u64);
                let name = attr_name(&a.name);
                !existing.iter().any(|(n, _)| *n == name)
            })
            .collect();
        let mut cuts = Vec::new();
        let added = self.keep_attrs(&mut inner, &missing, count, &mut cuts);
        if let Some(e) = inner.tree.element_mut(*id) {
            e.attrs.extend(added);
        }
        if !cuts.is_empty() {
            inner.tree.data_cuts.entry(*id).or_default().extend(cuts);
        }
    }

    fn associate_with_form(
        &self,
        _target: &Handle,
        _form: &Handle,
        _nodes: (&Handle, Option<&Handle>),
    ) {
        self.step(1);
    }

    fn remove_from_parent(&self, target: &Handle) {
        self.step(1);
        let mut inner = self.inner.borrow_mut();
        if let (Handle::Live(id), false) = (target, inner.frozen) {
            inner.detach(*id);
        }
    }

    fn reparent_children(&self, node: &Handle, new_parent: &Handle) {
        self.step(1);
        let mut inner = self.inner.borrow_mut();
        let (Handle::Live(from), Handle::Live(to), false) = (node, new_parent, inner.frozen) else {
            return;
        };
        let (from, to) = (*from, *to);
        if from == to {
            return;
        }
        let kids = std::mem::take(&mut inner.tree.node_mut(from).children);
        self.step(kids.len() as u64);
        self.moved
            .set(self.moved.get().saturating_add(kids.len() as u64));
        for &k in &kids {
            inner.tree.node_mut(k).parent = Some(to);
        }
        inner.tree.node_mut(to).children.extend(kids);
    }

    fn is_mathml_annotation_xml_integration_point(&self, handle: &Handle) -> bool {
        self.step(1);
        match handle {
            Handle::Live(id) => self.inner.borrow().meta[id.0 as usize]
                .as_ref()
                .is_some_and(|m| m.integration_point),
            Handle::Dead(d) => d.integration_point,
            Handle::Comment => false,
        }
    }

    fn set_current_line(&self, _line_number: u64) {
        self.step(1);
    }

    fn allow_declarative_shadow_roots(&self, _intended_parent: &Handle) -> bool {
        self.step(1);
        true
    }

    fn attach_declarative_shadow(
        &self,
        location: &Handle,
        template: &Handle,
        _attrs: &[Attribute],
    ) -> bool {
        self.step(1);
        let mut inner = self.inner.borrow_mut();
        let (Handle::Live(host), Handle::Live(t), false) = (location, template, inner.frozen)
        else {
            return false;
        };
        let (host, t) = (*host, *t);
        let Some(root) = inner.tree.element(t).and_then(|e| e.template) else {
            return false;
        };
        match inner.tree.element_mut(host) {
            // A host takes one shadow root, and only an element that can take one does
            // (else the template stays an ordinary inert template).
            Some(e) if e.shadow.is_none() && crate::walk::can_host(e) => e.shadow = Some(root),
            _ => return false,
        }
        // The template element stays out of the tree; html5ever keeps adding the shadow
        // content through it (its contents are the root).
        inner.tree.node_mut(root).parent = Some(host);
        inner.tree.shadow_roots.insert(root);
        true
    }

    fn maybe_clone_an_option_into_selectedcontent(&self, _option: &Handle) {
        // Not cloned: the copy would show the chosen option's text twice in the read.
        self.step(1);
    }
}
