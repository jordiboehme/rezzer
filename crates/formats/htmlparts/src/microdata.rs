// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Microdata items by the WHATWG microdata model (spec 6.4, Rezzer's call 14), read with
//! Rezzer's own walker over the tree.
//!
//! - An item is an element with `itemscope`. The top-level items are those without
//!   `itemprop`, in tree order; an item is read when a top-level item reaches it as a property
//!   value (directly or through `itemref`), and once, however many properties reach it. The
//!   items are numbered in that order: each top-level item, then what it holds, breadth first,
//!   a holder before what it holds.
//! - The properties of an item are the elements with `itemprop` found from its children and
//!   from the elements its `itemref` names (looked up in its own tree), going down through
//!   elements without `itemscope`, sorted in tree order. Each element is read once per item:
//!   meeting it again (an `itemref` to the item itself or to an ancestor, or two `itemref`
//!   targets of which one holds the other) ends that path and sets [`Microdata::cycle_cut`].
//!   An `itemref` name written twice is one reference.
//! - An element with several `itemprop` names gives one property per distinct name, in the
//!   order written. The value, by the standard's rules: a nested `itemscope` gives a reference
//!   to that item; `meta` its `content`; `audio`, `embed`, `iframe`, `img`, `source`, `track`
//!   and `video` their `src`, `a`, `area` and `link` their `href`, `object` its `data` (an
//!   address as written, stored as an address is: [`crate::stored_href`], no login, no
//!   `data:` payload, no script body; one over [`Caps::max_link_bytes`] is left out); `data`
//!   and `meter` their `value`; `time` its `datetime`, else its text; any other element its
//!   text.
//! - The text is the element's text with white space folded, words kept apart where an
//!   element breaks the line, and cut at [`MICRODATA_VALUE_CHARS`]. It never holds a form
//!   value, a script, a style or raw text: what the readers of names skip is skipped here too.
//!   An `itemprop` on a form control or list that holds values (a password, hidden or
//!   secret-autocomplete control, `textarea`, `select`, `option`, `datalist`), on an element
//!   inside one, or on a `meta` whose `name` or `http-equiv` marks a secret, gives
//!   [`crate::WITHHELD`]; an `itemprop` on a `script` or `style` gives no value. A `title`
//!   gives its text.
//! - The type shown is the last path segment of each `itemtype` address
//!   (`https://schema.org/BlogPosting` gives `BlogPosting`); the full address is kept as
//!   written in [`HEntity::type_addresses`], for every vocabulary. `itemid` is the entity's
//!   id, stored as an address is when it is one.
//! - The name is the first text of `name`, else `headline`, else `alternateName`, as for
//!   JSON-LD; the property it came from is no longer among the properties.
//!
//! Caps: [`Caps::max_items`] items per page, [`Caps::max_itemref_steps`] elements reached
//! through `itemref` per item, [`Caps::max_item_text_nodes`] nodes of text per item, and the
//! entity caps JSON-LD uses: [`Caps::max_properties`] per
//! item, keys cut at [`Caps::max_value_chars`], and [`Caps::max_entity_bytes`] for the page,
//! shared with JSON-LD (the caller passes the bytes JSON-LD used).
//!
//! Work: one step per node of the page to find the items (the clock is not asked: a page
//! without items asks it nothing), one per node in the crawl and in each value's text, which
//! reads at most [`MICRODATA_VALUE_NODES`] nodes, and all of one item's texts together at most
//! [`Caps::max_item_text_nodes`]. A text read in full is read once per page and shared, so
//! items that reach one element through `itemref` copy nothing until an entity keeps it, and
//! once the page's total of entity bytes is spent no value is read. The clock is asked once per item and once
//! per 4,096 steps of crawl and text. A stop keeps the items read before it, without their
//! references to the items not read.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use crate::jsonld::{NAME_KEYS, STORED_COST};
use crate::page_ids::PageIds;
use crate::tree::{NodeId, NodeKind, Ns, TextGuard, Tree, breaks_words, holds_values};
use crate::{
    CapHit, Caps, HEntity, HValue, WITHHELD, address_form, record, schema_term, stored_href, work,
};

/// Characters kept of a text value. Reason: the text of an item's property is also body text,
/// which stays whole in the body; the entity holds only a copy for its facts, and 500
/// characters keep a name, a date, a price or the start of a description whole (spec 6.4).
pub const MICRODATA_VALUE_CHARS: usize = 500;

/// Nodes read for one text value, the value's element included. Reason: the text of
/// [`MICRODATA_VALUE_CHARS`] characters needs at most that many text nodes and the elements
/// around them, so four times that keeps every real value whole, while nested `itemprop`
/// elements without `itemscope` (each reads the text below it) cost at most this much each,
/// not their whole subtree. A value whose text lies past it keeps what was read, or is left out
/// when nothing was (`CapHit "value_nodes"`).
pub const MICRODATA_VALUE_NODES: usize = 2_048;

/// The steps of crawl and text between two readings of the clock. Reason: as JSON-LD's 4,096
/// values, a few hundred microseconds of work.
const STEPS_PER_READING: u64 = 4_096;

/// What [`microdata`] read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Microdata {
    /// The items, numbered as the module documentation says; [`HValue::Ref`] indexes this
    /// list.
    pub entities: Vec<HEntity>,
    /// An element was met a second time while the properties of one item were read (an
    /// `itemref` loop, an `itemref` to the item's own ancestor, or overlapping targets): it
    /// was read once.
    pub cycle_cut: bool,
    /// The caps reached: `"items"` (value: the items reached), `"itemref_steps"` (value: the
    /// cap plus one, where the crawl stopped), `"properties"` and `"types"` (value: the most
    /// one item had), `"key_chars"` (a property name or type cut at [`Caps::max_value_chars`]),
    /// `"value_chars"` (a value cut at [`MICRODATA_VALUE_CHARS`]), `"value_nodes"` (a text
    /// value cut at [`MICRODATA_VALUE_NODES`]), `"item_text_nodes"` (a text value cut or left
    /// out at [`Caps::max_item_text_nodes`]), `"entity_bytes"` and `"link_bytes"` (an address
    /// left out).
    pub cut: Vec<CapHit>,
    /// The clock stopped the reading.
    pub stopped: bool,
    /// How many elements with `itemprop` are a property of no item: outside every item's
    /// element and reached by no item through `itemref` (an element with `itemprop` and
    /// `itemscope` that no item holds counts too). By the standard they are not items and
    /// their text stays in the body. `None` when not every item was read (the clock stopped
    /// the read, or the item or `itemref` cap was reached): an element an unread item would
    /// reach cannot be told apart from one outside every item.
    pub outside_props: Option<u64>,
    /// The bytes of the page's total of entity bytes in use after the read: those passed in
    /// and those of the items, by the cost JSON-LD counts.
    pub entity_bytes: usize,
}

/// Reads the microdata items of a page (see the module documentation). `used_entity_bytes`
/// is what JSON-LD already took of [`Caps::max_entity_bytes`].
pub fn microdata(
    tree: &Tree,
    caps: &Caps,
    used_entity_bytes: usize,
    tick: &mut dyn FnMut() -> bool,
) -> Microdata {
    let (tops, loose) = find_items(tree);
    if tops.is_empty() {
        return Microdata {
            entity_bytes: used_entity_bytes,
            outside_props: Some(loose.len() as u64),
            ..Microdata::default()
        };
    }
    let (pos, in_values) = order_and_values(tree);
    let mut r = Reader {
        tree,
        caps,
        tick,
        pos,
        in_values,
        ids: None,
        stored: used_entity_bytes,
        since: 0,
        stopped: false,
        cycle_cut: false,
        cut: Vec::new(),
        index: BTreeMap::new(),
        order: Vec::new(),
        seen: 0,
        memory: BTreeSet::new(),
        item_left: 0,
        texts: BTreeMap::new(),
        loose: loose.into_iter().collect(),
    };
    let mut built: Vec<HEntity> = Vec::new();
    'tops: for top in tops {
        if r.index.contains_key(&top) {
            continue;
        }
        if r.item(top).is_none() {
            continue;
        }
        while built.len() < r.order.len() {
            match r.build(r.order[built.len()]) {
                Ok(e) => built.push(e),
                Err(Stop) => break 'tops,
            }
        }
    }
    if r.stopped {
        // The items not built are not kept, nor the references to them.
        let n = built.len();
        for e in &mut built {
            e.properties
                .retain(|(_, v)| !matches!(v, HValue::Ref(i) if *i as usize >= n));
        }
    }
    let unread = r.stopped
        || r.cut
            .iter()
            .any(|h| h.cap == "items" || h.cap == "itemref_steps");
    Microdata {
        outside_props: (!unread).then_some(r.loose.len() as u64),
        entities: built,
        cycle_cut: r.cycle_cut,
        cut: r.cut,
        stopped: r.stopped,
        entity_bytes: r.stored,
    }
}

/// The top-level items in tree order, and the elements with `itemprop` that stand outside
/// every element with `itemscope` (their own `itemscope` does not count). One step per node
/// of the document; nothing is kept for a page without items or `itemprop`.
fn find_items(tree: &Tree) -> (Vec<NodeId>, Vec<NodeId>) {
    let mut tops = Vec::new();
    let mut loose = Vec::new();
    // Each node with whether an element above it has `itemscope`.
    let mut stack = vec![(tree.document(), false)];
    while let Some((n, inside)) = stack.pop() {
        work::add(1);
        let mut scope = false;
        if tree.element(n).is_some() {
            scope = tree.attr(n, "itemscope").is_some();
            let prop = tree.attr(n, "itemprop").is_some();
            if scope && !prop {
                tops.push(n);
            }
            if prop && !inside {
                loose.push(n);
            }
        }
        let below = inside || scope;
        stack.extend(tree.children(n).iter().rev().map(|&c| (c, below)));
    }
    (tops, loose)
}

/// For each node of the document: its tree-order position (`u32::MAX` for a node outside it:
/// template contents, shadow trees, nodes the parser moved out), and whether it holds form
/// values or stands inside what does, in the page (the depth cap's lifts followed), as
/// [`TextGuard::inside_values`] reads it. One step per node: a node's parent in the page (its
/// parent, or the lifted node before it) comes before it in tree order.
fn order_and_values(tree: &Tree) -> (Vec<u32>, Vec<bool>) {
    let mut pos = vec![u32::MAX; tree.len()];
    let mut flags = vec![false; tree.len()];
    let mut at = 0u32;
    let mut stack = vec![tree.document()];
    while let Some(n) = stack.pop() {
        work::add(1);
        let i = n.0 as usize;
        if i < pos.len() {
            pos[i] = at;
            let up = tree.lifted_from(n).or_else(|| tree.parent(n));
            let inherited = up.is_some_and(|p| flags.get(p.0 as usize).copied().unwrap_or(false));
            flags[i] = inherited || holds_values(tree, n);
        }
        at = at.saturating_add(1);
        stack.extend(tree.children(n).iter().rev());
    }
    (pos, flags)
}

/// The clock stopped the reading.
struct Stop;

/// A text value as read, shared, with whether it was cut at its cap.
type ItemText = (Rc<str>, bool);

/// A property value while an item is read.
enum Val {
    /// Shared, so a text read once per page costs no copy until an entity keeps it; with
    /// whether it was cut at its cap.
    Text(Rc<str>, bool),
    Ref(u32),
}

struct Reader<'a> {
    tree: &'a Tree,
    caps: &'a Caps,
    tick: &'a mut dyn FnMut() -> bool,
    pos: Vec<u32>,
    in_values: Vec<bool>,
    /// The page's ids, read at the first `itemref`.
    ids: Option<PageIds>,
    /// Bytes of the page's total of entity bytes in use.
    stored: usize,
    /// Steps since the clock was last asked.
    since: u64,
    stopped: bool,
    cycle_cut: bool,
    cut: Vec<CapHit>,
    /// The entity number of each item element reached.
    index: BTreeMap<NodeId, u32>,
    /// The item elements in entity order.
    order: Vec<NodeId>,
    /// Items reached, the ones over the cap included.
    seen: u64,
    /// The elements met while the properties of one item are read.
    memory: BTreeSet<NodeId>,
    /// Nodes the current item may still read for its text values
    /// ([`Caps::max_item_text_nodes`]).
    item_left: usize,
    /// The text values read in full (or cut by their own limits, the same for every reader),
    /// once per page: an element several items reach through `itemref` is read once.
    texts: BTreeMap<NodeId, Option<ItemText>>,
    /// The `itemprop` elements outside every item's element that no item has reached yet
    /// (through `itemref`).
    loose: BTreeSet<NodeId>,
}

impl Reader<'_> {
    fn check(&mut self) -> Result<(), Stop> {
        if self.stopped || !(self.tick)() {
            self.stopped = true;
            return Err(Stop);
        }
        Ok(())
    }

    /// Counts `n` steps and asks the clock every [`STEPS_PER_READING`].
    fn charge(&mut self, n: u64) -> Result<(), Stop> {
        work::add(n);
        self.since += n;
        if self.since >= STEPS_PER_READING {
            self.since = 0;
            self.check()?;
        }
        Ok(())
    }

    /// The entity number of an item element, given one when it is new and the item cap has
    /// room; `None` past the cap.
    fn item(&mut self, el: NodeId) -> Option<u32> {
        if let Some(&i) = self.index.get(&el) {
            return Some(i);
        }
        self.seen += 1;
        if self.order.len() >= self.caps.max_items {
            record(
                &mut self.cut,
                "items",
                self.seen,
                self.caps.max_items as u64,
            );
            return None;
        }
        let i = self.order.len() as u32;
        self.index.insert(el, i);
        self.order.push(el);
        Some(i)
    }

    fn build(&mut self, el: NodeId) -> Result<HEntity, Stop> {
        self.check()?;
        self.item_left = self.caps.max_item_text_nodes;
        let mut e = HEntity {
            source: "microdata",
            ..HEntity::default()
        };
        self.types(el, &mut e);
        if let Some(id) = self.tree.attr(el, "itemid") {
            e.id = self
                .ident(id)
                .filter(|id| self.keep(id.len() + STORED_COST));
        }
        let props = self.crawl(el)?;
        for p in props {
            self.property(p, &mut e)?;
        }
        self.name(&mut e);
        Ok(e)
    }

    /// The types of `itemtype`, each its last path segment, with its full address as written
    /// (stored as an address is) in [`HEntity::type_addresses`] at the same place.
    fn types(&mut self, el: NodeId, e: &mut HEntity) {
        let Some(list) = self.tree.attr(el, "itemtype") else {
            return;
        };
        let mut count = 0u64;
        for t in list.split_ascii_whitespace() {
            work::add(1 + t.len() as u64);
            count += 1;
            if e.types.len() >= self.caps.max_properties {
                continue;
            }
            let seg = last_segment(t);
            if seg.is_empty() {
                continue;
            }
            let seg = self.cut_key(seg);
            // An address over the byte cap is left out: an empty one names no vocabulary.
            let address = self.address(t).unwrap_or_default();
            if self.keep(seg.len() + address.len() + 2 * STORED_COST) {
                e.types.push(seg);
                e.type_addresses.push(address);
            }
        }
        if count > self.caps.max_properties as u64 {
            record(
                &mut self.cut,
                "types",
                count,
                self.caps.max_properties as u64,
            );
        }
    }

    /// The property elements of item `el` in tree order (see the module documentation).
    /// Children are taken one at a time, so a wide element costs only what is read of it.
    fn crawl(&mut self, el: NodeId) -> Result<Vec<NodeId>, Stop> {
        let tree = self.tree;
        self.memory.clear();
        self.memory.insert(el);
        let mut pending: Vec<Frame<'_>> = vec![Frame::Kids(tree.children(el), 0, false)];
        if let Some(refs) = tree.attr(el, "itemref") {
            let root = tree.tree_root(el);
            let mut names: BTreeSet<&str> = BTreeSet::new();
            for name in refs.split_ascii_whitespace() {
                // The set compares the name a few times per level: charged by its length.
                self.charge(1 + name.len() as u64)?;
                if !names.insert(name) {
                    continue;
                }
                let ids = self.ids.get_or_insert_with(|| PageIds::new(tree));
                if let Some(target) = ids.get(root, name) {
                    pending.push(Frame::One(target));
                }
            }
        }
        let mut found = Vec::new();
        let mut through_ref = 0usize;
        while let Some(frame) = pending.last_mut() {
            let (n, via_ref) = match frame {
                Frame::One(n) => {
                    let n = *n;
                    pending.pop();
                    (n, true)
                }
                Frame::Kids(kids, next, via) => match kids.get(*next) {
                    Some(&n) => {
                        *next += 1;
                        (n, *via)
                    }
                    None => {
                        pending.pop();
                        continue;
                    }
                },
            };
            self.charge(1)?;
            if tree.element(n).is_none() {
                continue;
            }
            if via_ref {
                through_ref += 1;
                if through_ref > self.caps.max_itemref_steps {
                    record(
                        &mut self.cut,
                        "itemref_steps",
                        through_ref as u64,
                        self.caps.max_itemref_steps as u64,
                    );
                    // What the references reach beyond the cap is not read; the item's own
                    // elements still are.
                    pending.retain(|f| matches!(f, Frame::Kids(_, _, false)));
                    continue;
                }
            }
            if !self.memory.insert(n) {
                self.cycle_cut = true;
                continue;
            }
            if tree.attr(n, "itemscope").is_none() {
                pending.push(Frame::Kids(tree.children(n), 0, via_ref));
            }
            if tree.attr(n, "itemprop").is_some() {
                if !self.loose.is_empty() {
                    // A loose element reached through `itemref` is a property after all.
                    self.loose.remove(&n);
                }
                found.push(n);
            }
        }
        let pos = &self.pos;
        found.sort_by_key(|n| pos.get(n.0 as usize).copied().unwrap_or(u32::MAX));
        work::add(found.len() as u64);
        Ok(found)
    }

    /// The properties of one element: one per distinct name, all with its value.
    fn property(&mut self, p: NodeId, e: &mut HEntity) -> Result<(), Stop> {
        let Some(names) = self.tree.attr(p, "itemprop") else {
            return Ok(());
        };
        let mut distinct: BTreeSet<&str> = BTreeSet::new();
        let mut value: Option<Option<Val>> = None;
        for name in names.split_ascii_whitespace() {
            self.charge(1 + name.len() as u64)?;
            if !distinct.insert(name) {
                continue;
            }
            if self.full(e) {
                continue;
            }
            // Past the page's total of entity bytes nothing more is kept: no value is read.
            if self.stored >= self.caps.max_entity_bytes {
                record(
                    &mut self.cut,
                    "entity_bytes",
                    self.stored as u64 + 1,
                    self.caps.max_entity_bytes as u64,
                );
                e.more_properties = e.more_properties.saturating_add(1);
                continue;
            }
            // The value is read once, when the first name has room for it.
            if value.is_none() {
                value = Some(self.value(p)?);
            }
            let Some(Some(v)) = &value else {
                return Ok(());
            };
            let v = match v {
                Val::Text(t, cut) => Val::Text(Rc::clone(t), *cut),
                Val::Ref(i) => Val::Ref(*i),
            };
            let key = self.cut_key(name);
            self.push(e, &key, v);
        }
        Ok(())
    }

    /// The value of a property element; `None` for no value.
    fn value(&mut self, p: NodeId) -> Result<Option<Val>, Stop> {
        let tree = self.tree;
        if tree.attr(p, "itemscope").is_some() {
            return Ok(self.item(p).map(Val::Ref));
        }
        if self.in_values.get(p.0 as usize).copied().unwrap_or(false) {
            return Ok(Some(Val::Text(WITHHELD.into(), false)));
        }
        let Some(el) = tree.element(p) else {
            return Ok(None);
        };
        let local = if el.ns == Ns::Html {
            el.local.as_str()
        } else {
            ""
        };
        let address_of = |name: &str| match tree.attr(p, name) {
            Some(v) => Some(Some(v)),
            // A `data:` address the parser dropped for its size: no value, never a wrong one.
            None if tree.data_url_cut(p, name).is_some() => Some(None),
            None => Some(Some("")),
        };
        let addr = match local {
            "meta" => {
                if secret_meta(tree, p) {
                    return Ok(Some(Val::Text(WITHHELD.into(), false)));
                }
                let content = tree.attr(p, "content").unwrap_or("");
                let (t, cut) = self.cut_text(content);
                return Ok(Some(Val::Text(t.into(), cut)));
            }
            "audio" | "embed" | "iframe" | "img" | "source" | "track" | "video" => {
                address_of("src")
            }
            "a" | "area" | "link" => address_of("href"),
            "object" => address_of("data"),
            "data" | "meter" => {
                let v = tree.attr(p, "value").unwrap_or("");
                let (t, cut) = self.cut_text(v);
                return Ok(Some(Val::Text(t.into(), cut)));
            }
            "time" => match tree.attr(p, "datetime") {
                Some(v) => {
                    let (t, cut) = self.cut_text(v);
                    return Ok(Some(Val::Text(t.into(), cut)));
                }
                None => None,
            },
            _ => None,
        };
        if let Some(a) = addr {
            return Ok(a
                .and_then(|a| self.address(a))
                .map(|a| Val::Text(a.into(), false)));
        }
        if let Some(t) = self.texts.get(&p) {
            work::add(1);
            return Ok(t.clone().map(|(t, cut)| Val::Text(t, cut)));
        }
        if self.item_left == 0 {
            record(
                &mut self.cut,
                "item_text_nodes",
                (self.caps.max_item_text_nodes + 1) as u64,
                self.caps.max_item_text_nodes as u64,
            );
            return Ok(None);
        }
        let limit = self.item_left.min(MICRODATA_VALUE_NODES);
        let (text, used, over) = self.text(p, limit)?;
        self.item_left -= used;
        if over && limit < MICRODATA_VALUE_NODES {
            // Cut by the item's budget: another item may read it whole, so it is not kept.
            record(
                &mut self.cut,
                "item_text_nodes",
                (self.caps.max_item_text_nodes + 1) as u64,
                self.caps.max_item_text_nodes as u64,
            );
        } else {
            if over {
                record(
                    &mut self.cut,
                    "value_nodes",
                    (MICRODATA_VALUE_NODES + 1) as u64,
                    MICRODATA_VALUE_NODES as u64,
                );
            }
            self.texts.insert(p, text.clone());
        }
        Ok(text.map(|(t, cut)| Val::Text(t, cut)))
    }

    /// The text of an element (see the module documentation), within `limit` nodes and
    /// [`MICRODATA_VALUE_CHARS`] characters: the text (`None` when the element shows none or
    /// nothing was read before the limit), the nodes read, and whether the limit cut it. A
    /// `title` gives its text: it is plain text, never a form value, and the guard skips it
    /// only because a browser does not show it in the page.
    fn text(&mut self, p: NodeId, limit: usize) -> Result<(Option<ItemText>, usize, bool), Stop> {
        let tree = self.tree;
        let mut guard = TextGuard::for_names();
        let title = tree
            .element(p)
            .is_some_and(|e| e.ns == Ns::Html && e.local == "title");
        if !title && guard.skip(tree, p) {
            return Ok((None, 1, false));
        }
        enum Visit {
            Node(NodeId),
            End,
        }
        let mut out = String::new();
        let mut chars = 0usize;
        let mut space = false;
        let mut nodes = 0usize;
        let mut over_chars = false;
        let mut over_nodes = false;
        let mut stack = vec![Visit::Node(p)];
        'read: while let Some(v) = stack.pop() {
            let n = match v {
                Visit::Node(n) => n,
                Visit::End => {
                    space = true;
                    continue;
                }
            };
            if nodes == limit {
                over_nodes = true;
                break;
            }
            nodes += 1;
            self.charge(1)?;
            if tree.cap_breaks_words(n) {
                space = true;
            }
            let breaks = n != p && tree.element(n).is_some_and(breaks_words);
            if breaks {
                space = true;
            }
            if n != p && guard.skip(tree, n) {
                continue;
            }
            match tree.kind(n) {
                NodeKind::Text(t) => {
                    let mut used = 0u64;
                    for c in t.chars() {
                        used += 1;
                        if c.is_ascii_whitespace() {
                            space = true;
                            continue;
                        }
                        if chars == MICRODATA_VALUE_CHARS {
                            over_chars = true;
                            break;
                        }
                        if space && !out.is_empty() {
                            // A cut never ends on the folded space.
                            if chars + 1 == MICRODATA_VALUE_CHARS {
                                over_chars = true;
                                break;
                            }
                            out.push(' ');
                            chars += 1;
                        }
                        space = false;
                        out.push(c);
                        chars += 1;
                    }
                    self.charge(used)?;
                    if over_chars {
                        break 'read;
                    }
                }
                _ => {
                    if breaks {
                        stack.push(Visit::End);
                    }
                    stack.extend(tree.children(n).iter().rev().map(|&c| Visit::Node(c)));
                }
            }
        }
        if over_chars {
            record(
                &mut self.cut,
                "value_chars",
                (MICRODATA_VALUE_CHARS + 1) as u64,
                MICRODATA_VALUE_CHARS as u64,
            );
        }
        // Nothing read before the limit: no value, never an empty one.
        let cut = over_chars || over_nodes;
        let text = (!(over_nodes && out.is_empty())).then(|| (Rc::from(out), cut));
        Ok((text, nodes, over_nodes))
    }

    /// Chooses the name; the property it came from leaves the properties.
    fn name(&mut self, e: &mut HEntity) {
        for key in NAME_KEYS {
            work::add(e.properties.len() as u64);
            let at = e
                .properties
                .iter()
                .position(|(k, v)| matches!(v, HValue::Text { .. }) && schema_term(k) == key);
            if let Some(at) = at {
                let (_, v) = e.properties.remove(at);
                if let HValue::Text { text, cut } = v {
                    e.name = Some(text);
                    e.name_cut = cut;
                }
                return;
            }
        }
    }

    /// Adds a property when the page's total of entity bytes allows it; else it is counted.
    fn push(&mut self, e: &mut HEntity, key: &str, v: Val) {
        let cost = key.len()
            + STORED_COST
            + match &v {
                Val::Text(t, _) => t.len() + STORED_COST,
                Val::Ref(_) => 0,
            };
        if !self.keep(cost) {
            e.more_properties = e.more_properties.saturating_add(1);
            return;
        }
        work::add(key.len() as u64);
        let v = match v {
            Val::Text(t, cut) => {
                work::add(t.len() as u64);
                HValue::Text {
                    text: t.to_string(),
                    cut,
                }
            }
            Val::Ref(i) => HValue::Ref(i),
        };
        e.properties.push((key.to_owned(), v));
    }

    /// True when the entity holds as many properties as the cap allows; the property asked
    /// for is counted.
    fn full(&mut self, e: &mut HEntity) -> bool {
        let max = self.caps.max_properties;
        if e.properties.len() < max {
            return false;
        }
        e.more_properties = e.more_properties.saturating_add(1);
        let asked = (e.properties.len() as u64) + u64::from(e.more_properties);
        record(&mut self.cut, "properties", asked, max as u64);
        true
    }

    /// Takes `n` bytes from the page's total of entity bytes; false (and the cap recorded)
    /// when they do not fit.
    fn keep(&mut self, n: usize) -> bool {
        let max = self.caps.max_entity_bytes;
        match self.stored.checked_add(n) {
            Some(total) if total <= max => {
                self.stored = total;
                true
            }
            _ => {
                record(
                    &mut self.cut,
                    "entity_bytes",
                    self.stored.saturating_add(n) as u64,
                    max as u64,
                );
                false
            }
        }
    }

    /// A key or type cut at [`Caps::max_value_chars`].
    fn cut_key(&mut self, s: &str) -> String {
        let max = self.caps.max_value_chars;
        match s.char_indices().nth(max) {
            None => s.to_owned(),
            Some((end, _)) => {
                record(
                    &mut self.cut,
                    "key_chars",
                    s.chars().count() as u64,
                    max as u64,
                );
                s[..end].to_owned()
            }
        }
    }

    /// An attribute value cut at [`MICRODATA_VALUE_CHARS`], with whether it was cut.
    fn cut_text(&mut self, s: &str) -> (String, bool) {
        work::add(1);
        match s.char_indices().nth(MICRODATA_VALUE_CHARS) {
            None => (s.to_owned(), false),
            Some((end, _)) => {
                work::add(end as u64);
                record(
                    &mut self.cut,
                    "value_chars",
                    (MICRODATA_VALUE_CHARS + 1) as u64,
                    MICRODATA_VALUE_CHARS as u64,
                );
                (s[..end].to_owned(), true)
            }
        }
    }

    /// An address in its stored form; `None` (and the cap recorded) over the byte cap.
    fn address(&mut self, a: &str) -> Option<String> {
        work::add(1 + a.len().min(self.caps.max_link_bytes) as u64);
        let stored = stored_href(a);
        if stored.len() > self.caps.max_link_bytes {
            record(
                &mut self.cut,
                "link_bytes",
                stored.len() as u64,
                self.caps.max_link_bytes as u64,
            );
            return None;
        }
        Some(stored)
    }

    /// An identifier: an address as [`Reader::address`] stores it, any other text as written,
    /// left out over the address byte cap (a cut identifier would name another thing).
    fn ident(&mut self, s: &str) -> Option<String> {
        if address_form(s) {
            return self.address(s);
        }
        if s.len() > self.caps.max_link_bytes {
            record(
                &mut self.cut,
                "link_bytes",
                s.len() as u64,
                self.caps.max_link_bytes as u64,
            );
            return None;
        }
        work::add(s.len() as u64);
        Some(s.to_owned())
    }
}

/// What the crawl of one item reads next: an element an `itemref` names, or the children of
/// an element from the next one on (with whether an `itemref` led there).
enum Frame<'t> {
    One(NodeId),
    Kids(&'t [NodeId], usize, bool),
}

/// True for a `meta` whose `name` or `http-equiv` marks its content a secret (Global
/// Constraints): never copied, also when it carries `itemprop`.
fn secret_meta(tree: &Tree, p: NodeId) -> bool {
    tree.attr(p, "name").is_some_and(|n| {
        crate::head::SECRET_NAMES
            .iter()
            .any(|s| n.eq_ignore_ascii_case(s))
    }) || tree.attr(p, "http-equiv").is_some_and(|n| {
        crate::head::SECRET_EQUIV
            .iter()
            .any(|s| n.eq_ignore_ascii_case(s))
    })
}

/// The last path segment of an `itemtype` address: after the last `/` or `#`, a trailing `/`
/// left out (`http://data-vocabulary.org/Person/` gives `Person`); a type without either as
/// it is.
fn last_segment(t: &str) -> &str {
    let t = t.strip_suffix('/').unwrap_or(t);
    match t.rfind(['/', '#']) {
        Some(at) => &t[at + 1..],
        None => t,
    }
}
