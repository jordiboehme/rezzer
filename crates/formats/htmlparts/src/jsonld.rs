// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! JSON-LD blocks as entities with their relations (spec 6.3, Rezzer's call 13).
//!
//! Only the compact form is read, by its keywords: `@context` (named, never fetched or
//! resolved: there is no network here), `@type` (one or a list), `@id`, `@graph`, nested
//! objects, arrays, `@value`, `@list` and `@set`. There is no JSON-LD expansion: it needs the
//! context documents. Keys are kept as written; schema.org terms read the same with or without
//! the `https://schema.org/` prefix ([`schema_term`]).
//!
//! - Every object with an `@type` is an entity ([`HEntity`]), numbered in page order, a holder
//!   before what it holds. Its name is the first text of `name`, else `headline`, else
//!   `alternateName`; the other keys are its properties, in the order the block writes them.
//! - A value is text (a string, a number, a boolean; `null` is no value) or a reference: a
//!   nested typed object, or an object with only `@id` that names an entity of the page (in
//!   any block, before or after). An `@id` that names none stays its text.
//! - An object without `@type`, `@id` alone, `@value`, `@list` or `@set` is no entity: its keys
//!   join the holder's under the holder's key (`offers.price`).
//! - `@value` gives its value; `@language` is not kept. `@list` and `@set` give their items.
//! - A text value that has the form of an address ([`crate::address_form`]) is stored as an
//!   address is ([`crate::stored_href`]: no login, no `data:` payload, no script body); one
//!   over [`Caps::max_link_bytes`] is left out, never cut. Any other text is cut at
//!   [`Caps::max_value_chars`]. An `@id` is stored the same way, and so is a context.
//! - A context other than schema.org is kept as an `@context` property of each top entity of
//!   its block (the entities no other entity holds) and counted; an inline context (an object
//!   of term definitions) is counted, not read.
//! - A block that is not JSON is kept as written in [`JsonLd::raw`], cut at
//!   [`Caps::max_json_ld_raw_bytes`] (R19): JSON-LD is published metadata by design. A block
//!   over [`Caps::max_json_ld_bytes`] or nested deeper than [`Caps::max_json_depth`] is not
//!   read and not kept. The depth is counted by the brackets before serde_json sees the block,
//!   and the count stops at the first bracket past the cap.
//!
//! Work: the clock (`tick`) is asked once per block and once per entity, and once per 4,096
//! values; nothing asks it for a page without blocks. A stop keeps the blocks read before it
//! and drops the block it hit.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};

use crate::{CapHit, Caps, address_form, record, stored_href, work};

/// A thing a JSON-LD block (and later a microdata item) describes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HEntity {
    /// The types, schema.org terms without their prefix, at most [`Caps::max_properties`].
    pub types: Vec<String>,
    /// For a microdata item: the full `itemtype` address of each of [`HEntity::types`], in
    /// the same order, stored as an address is (empty when it was left out over the address
    /// byte cap). Empty for JSON-LD, whose types are terms.
    pub type_addresses: Vec<String>,
    /// The `@id`, stored as an address is when it is one.
    pub id: Option<String>,
    /// The first text of `name`, else `headline`, else `alternateName`.
    pub name: Option<String>,
    /// True when [`HEntity::name`] was cut at its cap.
    pub name_cut: bool,
    /// `json-ld` (or `microdata`).
    pub source: &'static str,
    /// The properties in the order the block writes them, at most [`Caps::max_properties`].
    pub properties: Vec<(String, HValue)>,
    /// How many more properties the entity had than the cap kept.
    pub more_properties: u32,
    /// True when the entity's block names a context other than schema.org, or holds an inline
    /// context that is not read: its bare keys and types are not known to be schema.org terms.
    /// Every entity of such a block is marked, a nested or `@graph` one too.
    pub foreign_context: bool,
}

/// The value of one property.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HValue {
    /// A text, a number or a boolean as text, or an address in its stored form. `cut` is true
    /// when the text was cut at its cap: it holds only the start of what the page wrote.
    Text { text: String, cut: bool },
    /// Another entity: an index into [`JsonLd::entities`].
    Ref(u32),
}

/// What [`json_ld`] read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JsonLd {
    /// The entities of every block, in page order.
    pub entities: Vec<HEntity>,
    /// The blocks that are not JSON, as written, each cut at [`Caps::max_json_ld_raw_bytes`].
    pub raw: Vec<String>,
    /// How many of [`JsonLd::raw`] were cut.
    pub raw_cut: u32,
    /// Distinct contexts other than schema.org: named, never resolved.
    pub contexts: u32,
    /// Inline contexts (objects of term definitions): not read.
    pub inline_contexts: u32,
    /// The caps reached: `"json_ld_blocks"` (value: the blocks of the page), `"json_ld_bytes"`
    /// (value: the largest block left out), `"json_depth"` (a block nested deeper than the cap;
    /// value: the cap plus one, where the count stopped), `"entities"` (value: the typed objects
    /// seen), `"properties"` and `"types"` (value: the most one entity had), `"value_chars"` (a
    /// text cut; value: its length in characters) and `"link_bytes"` (an address left out;
    /// value: its stored length).
    pub cut: Vec<CapHit>,
    /// The clock stopped the reading: the entities are those of the blocks read before.
    pub stopped: bool,
    /// The bytes of [`Caps::max_entity_bytes`] the entities hold, by the cost the total counts:
    /// what is left of the page's total is microdata's ([`crate::microdata`]).
    pub entity_bytes: usize,
}

/// A schema.org term without its `https://schema.org/` or `http://schema.org/` prefix (any
/// case); any other key as it is.
pub fn schema_term(key: &str) -> &str {
    for prefix in ["https://schema.org/", "http://schema.org/"] {
        if key
            .get(..prefix.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
        {
            return &key[prefix.len()..];
        }
    }
    key
}

/// Reads the JSON-LD blocks of a page (see the module documentation).
pub fn json_ld(blocks: &[String], caps: &Caps, tick: &mut dyn FnMut() -> bool) -> JsonLd {
    let mut r = Reader {
        caps,
        stored: 0,
        tick,
        stopped: false,
        built: Vec::new(),
        typed_seen: 0,
        values: 0,
        cut: Vec::new(),
        tops: Vec::new(),
        block_contexts: Vec::new(),
        block_seen: BTreeSet::new(),
        contexts: BTreeSet::new(),
        inline_contexts: 0,
        block_foreign: false,
    };
    let mut raw = Vec::new();
    let mut raw_cut = 0;
    for (i, block) in blocks.iter().enumerate() {
        work::add(1);
        if i >= caps.max_json_ld_blocks {
            record(
                &mut r.cut,
                "json_ld_blocks",
                blocks.len() as u64,
                caps.max_json_ld_blocks as u64,
            );
            break;
        }
        if r.check().is_err() {
            break;
        }
        if block.len() > caps.max_json_ld_bytes {
            record(
                &mut r.cut,
                "json_ld_bytes",
                block.len() as u64,
                caps.max_json_ld_bytes as u64,
            );
            continue;
        }
        if too_deep(block, caps.max_json_depth) {
            let max = u64::from(caps.max_json_depth);
            record(&mut r.cut, "json_depth", max + 1, max);
            continue;
        }
        match serde_json::from_str::<J>(block) {
            Ok(json) => {
                if r.block(json).is_err() {
                    break;
                }
            }
            Err(_) => {
                let mut end = block.len().min(caps.max_json_ld_raw_bytes);
                while !block.is_char_boundary(end) {
                    end -= 1;
                }
                if end < block.len() {
                    raw_cut += 1;
                }
                raw.push(block[..end].to_owned());
            }
        }
    }
    let built = std::mem::take(&mut r.built);
    // Owned keys, so the entities can be moved out of `built` below; the ids are bounded by
    // `max_entity_bytes`.
    let ids: BTreeMap<String, u32> = {
        let mut ids = BTreeMap::new();
        for (i, b) in built.iter().enumerate() {
            if let Some(id) = &b.id {
                ids.entry(id.clone()).or_insert(i as u32);
            }
        }
        ids
    };
    let entities = built
        .into_iter()
        .map(|b| HEntity {
            types: b.types,
            type_addresses: Vec::new(),
            id: b.id,
            name: b.name,
            name_cut: b.name_cut,
            source: "json-ld",
            properties: b
                .properties
                .into_iter()
                .map(|(k, v)| {
                    work::add(1);
                    let v = match v {
                        Pend::Text(text, cut) => HValue::Text { text, cut },
                        Pend::Ref(i) => HValue::Ref(i),
                        Pend::Id(id) => match ids.get(id.as_str()) {
                            Some(&i) => HValue::Ref(i),
                            None => HValue::Text {
                                text: id,
                                cut: false,
                            },
                        },
                    };
                    (k, v)
                })
                .collect(),
            more_properties: b.more_properties,
            foreign_context: b.foreign,
        })
        .collect();
    JsonLd {
        entities,
        raw,
        raw_cut,
        contexts: u32::try_from(r.contexts.len()).unwrap_or(u32::MAX),
        inline_contexts: r.inline_contexts,
        cut: r.cut,
        stopped: r.stopped,
        entity_bytes: r.stored,
    }
}

/// True when the block opens more than `max` brackets at once, outside its strings. Stops at
/// the first bracket past the cap.
fn too_deep(block: &str, max: u32) -> bool {
    let mut depth = 0u32;
    let mut in_string = false;
    let mut escaped = false;
    for &b in block.as_bytes() {
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'[' | b'{' => {
                work::add(1);
                depth += 1;
                if depth > max {
                    return true;
                }
            }
            b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    false
}

/// A JSON number, kept without a heap allocation: a block of 4 MiB of numbers is two million
/// of them.
#[derive(Clone, Copy)]
enum Num {
    I(i64),
    U(u64),
    F(f64),
}

impl fmt::Display for Num {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Num::I(n) => n.fmt(f),
            Num::U(n) => n.fmt(f),
            // The debug form is the shortest that reads back the same number, and keeps an
            // exponent short (`1e300`, `1.2345678901234568e23`) where the plain form writes
            // every digit.
            Num::F(n) => write!(f, "{n:?}"),
        }
    }
}

/// A JSON value with the keys of each object in the order the block writes them (serde_json's
/// own map sorts them).
enum J {
    Null,
    Bool(bool),
    Num(Num),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

impl<'de> Deserialize<'de> for J {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<J, D::Error> {
        d.deserialize_any(JVisitor)
    }
}

struct JVisitor;

impl<'de> Visitor<'de> for JVisitor {
    type Value = J;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> Result<J, E> {
        work::add(1);
        Ok(J::Bool(v))
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<J, E> {
        work::add(1);
        Ok(J::Num(Num::I(v)))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<J, E> {
        work::add(1);
        Ok(J::Num(Num::U(v)))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<J, E> {
        work::add(1);
        Ok(J::Num(Num::F(v)))
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<J, E> {
        work::add(1);
        Ok(J::Str(v.to_owned()))
    }

    fn visit_string<E: de::Error>(self, v: String) -> Result<J, E> {
        work::add(1);
        Ok(J::Str(v))
    }

    fn visit_unit<E: de::Error>(self) -> Result<J, E> {
        work::add(1);
        Ok(J::Null)
    }

    fn visit_none<E: de::Error>(self) -> Result<J, E> {
        work::add(1);
        Ok(J::Null)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<J, A::Error> {
        work::add(1);
        let mut items = Vec::new();
        while let Some(item) = seq.next_element::<J>()? {
            items.push(item);
        }
        Ok(J::Arr(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<J, A::Error> {
        work::add(1);
        let mut entries = Vec::new();
        while let Some(entry) = map.next_entry::<String, J>()? {
            entries.push(entry);
        }
        Ok(J::Obj(entries))
    }
}

/// A property value while the blocks are read: an `@id` reference is resolved at the end,
/// when every entity of the page is known.
enum Pend {
    /// A text and whether it was cut at its cap.
    Text(String, bool),
    Ref(u32),
    Id(String),
}

/// A name key's first text: its place among the properties, the value count then, the key as
/// written, the text and whether it was cut.
type NameText = (usize, u64, String, String, bool);

/// An entity while it is read.
#[derive(Default)]
struct Built {
    types: Vec<String>,
    id: Option<String>,
    name: Option<String>,
    name_cut: bool,
    properties: Vec<(String, Pend)>,
    more_properties: u32,
    /// [`HEntity::foreign_context`].
    foreign: bool,
    /// The first text of `name`, `headline` and `alternateName`, with the place among the
    /// properties where it was written, the value count then (the order of writing), the key
    /// as written and whether the text was cut.
    names: [Option<NameText>; 3],
}

/// The keys that may name an entity, in the order they count.
pub(crate) const NAME_KEYS: [&str; 3] = ["name", "headline", "alternateName"];

/// The clock stopped the reading.
struct Stop;

/// The bytes a stored text costs beyond its length in [`Caps::max_entity_bytes`]: a `String`
/// (24 bytes on a 64-bit target) and the rounding of its heap block by the allocator (at least
/// 16 bytes). Reason: the total bounds what the entities make the reader hold, and a one-byte
/// key holds about 40 bytes, so counting the length alone would let many short texts hold 40
/// times the total. The same cost as the stored addresses of the body.
pub(crate) const STORED_COST: usize = 40;

struct Reader<'a> {
    caps: &'a Caps,
    /// Bytes of the texts the entities hold, by [`STORED_COST`].
    stored: usize,
    tick: &'a mut dyn FnMut() -> bool,
    stopped: bool,
    built: Vec<Built>,
    typed_seen: u64,
    values: u64,
    cut: Vec<CapHit>,
    /// The entities of the current block that no entity holds.
    tops: Vec<usize>,
    /// The contexts of the current block, stored, each once, in the order written.
    block_contexts: Vec<String>,
    /// The same contexts as a set, for the check for one already seen.
    block_seen: BTreeSet<String>,
    /// Every context of the page, stored.
    contexts: BTreeSet<String>,
    inline_contexts: u32,
    /// The current block names a context other than schema.org or holds an inline one not
    /// read ([`HEntity::foreign_context`]).
    block_foreign: bool,
}

impl Reader<'_> {
    fn check(&mut self) -> Result<(), Stop> {
        if self.stopped || !(self.tick)() {
            self.stopped = true;
            return Err(Stop);
        }
        Ok(())
    }

    /// One parsed block. A stop inside it drops what it built.
    fn block(&mut self, json: J) -> Result<(), Stop> {
        let start = self.built.len();
        let inline_before = self.inline_contexts;
        self.tops.clear();
        self.block_contexts.clear();
        self.block_seen.clear();
        self.block_foreign = false;
        if let Err(stop) = self.node(json, None) {
            self.built.truncate(start);
            self.inline_contexts = inline_before;
            return Err(stop);
        }
        let contexts = std::mem::take(&mut self.block_contexts);
        work::add(contexts.iter().map(|c| 1 + c.len() as u64).sum());
        let tops = std::mem::take(&mut self.tops);
        if !contexts.is_empty() {
            for &top in &tops {
                // One reading per top entity: a block of many tops and many contexts ends on
                // time.
                if let Err(stop) = self.check() {
                    self.built.truncate(start);
                    self.inline_contexts = inline_before;
                    return Err(stop);
                }
                self.put_contexts(top, &contexts);
            }
        }
        self.tops = tops;
        if self.block_foreign {
            work::add((self.built.len() - start) as u64);
            for b in &mut self.built[start..] {
                b.foreign = true;
            }
        }
        // Counted for the page only when the block was read whole.
        self.contexts.extend(contexts.iter().cloned());
        self.block_contexts = contexts;
        Ok(())
    }

    /// Puts the contexts of its block at the front of a top entity, in order. Once the entity
    /// cannot take the next one (it holds the property cap, or the page's total of entity bytes
    /// has no room for it), that one and the rest are counted in one step, so the work per
    /// entity is at most the cap, never the number of contexts.
    fn put_contexts(&mut self, top: usize, contexts: &[String]) {
        let max = self.caps.max_properties;
        for (put, c) in contexts.iter().enumerate() {
            work::add(1);
            let cost = "@context".len() + c.len() + 2 * STORED_COST;
            let fits = self.stored.saturating_add(cost) <= self.caps.max_entity_bytes;
            if put >= max || !fits {
                // At the property cap the property cap is the reason, as before the byte total.
                if put < max {
                    record(
                        &mut self.cut,
                        "entity_bytes",
                        self.stored.saturating_add(cost) as u64,
                        self.caps.max_entity_bytes as u64,
                    );
                }
                let b = &mut self.built[top];
                let rest = u32::try_from(contexts.len() - put).unwrap_or(u32::MAX);
                b.more_properties = b.more_properties.saturating_add(rest);
                if put >= max {
                    let asked = (b.properties.len() as u64) + u64::from(b.more_properties);
                    record(&mut self.cut, "properties", asked, max as u64);
                }
                return;
            }
            self.stored += cost;
            let b = &mut self.built[top];
            b.properties
                .insert(put, ("@context".to_owned(), Pend::Text(c.clone(), false)));
            if b.properties.len() > max {
                b.properties.pop();
                b.more_properties = b.more_properties.saturating_add(1);
                let asked = (b.properties.len() as u64) + u64::from(b.more_properties);
                record(&mut self.cut, "properties", asked, max as u64);
            }
        }
    }

    /// A value, with the entity and key that hold it when there is one.
    fn node(&mut self, v: J, holder: Option<(usize, &str)>) -> Result<(), Stop> {
        work::add(1);
        self.values += 1;
        // Reason: a block of many plain values under one entity asks the clock no other way;
        // 4,096 values is a few hundred microseconds of work.
        if self.values.is_multiple_of(4096) {
            self.check()?;
        }
        match v {
            J::Null => {}
            J::Bool(b) => self.scalar(holder, if b { "true" } else { "false" }),
            J::Num(n) => self.scalar(holder, &n.to_string()),
            J::Str(s) => self.scalar(holder, &s),
            J::Arr(items) => {
                for item in items {
                    self.node(item, holder)?;
                }
            }
            J::Obj(entries) => self.object(entries, holder)?,
        }
        Ok(())
    }

    fn scalar(&mut self, holder: Option<(usize, &str)>, text: &str) {
        let Some((e, key)) = holder else {
            return;
        };
        let name_at = NAME_KEYS.iter().position(|k| *k == schema_term(key));
        if let Some(n) = name_at
            && self.built[e].names[n].is_none()
        {
            if let Some((t, cut)) = self.text_cut(text)
                && self.keep(key.len() + t.len() + 2 * STORED_COST)
            {
                work::add(key.len() as u64);
                let at = self.built[e].properties.len();
                self.built[e].names[n] = Some((at, self.values, key.to_owned(), t, cut));
            }
            return;
        }
        if self.full(e) {
            return;
        }
        if let Some((t, cut)) = self.text_cut(text) {
            self.push(e, key, Pend::Text(t, cut));
        }
    }

    /// Adds a property to entity `e` (its room already checked by [`Reader::full`]) when the
    /// page's total of entity bytes allows it; else it is counted.
    fn push(&mut self, e: usize, key: &str, v: Pend) {
        let cost = key.len()
            + STORED_COST
            + match &v {
                Pend::Text(t, _) | Pend::Id(t) => t.len() + STORED_COST,
                Pend::Ref(_) => 0,
            };
        if !self.keep(cost) {
            let b = &mut self.built[e];
            b.more_properties = b.more_properties.saturating_add(1);
            return;
        }
        work::add(key.len() as u64);
        self.built[e].properties.push((key.to_owned(), v));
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

    /// True when entity `e` can still take a property: below the property cap and the page's
    /// total. Counts nothing.
    fn room(&self, e: usize) -> bool {
        self.built[e].properties.len() < self.caps.max_properties
            && self.stored < self.caps.max_entity_bytes
    }

    /// A key as read: cut at the character cap once, where it is read, so no copy of it is
    /// longer.
    fn key(&mut self, mut k: String) -> String {
        let max = self.caps.max_value_chars;
        if let Some((end, _)) = k.char_indices().nth(max) {
            record(
                &mut self.cut,
                "value_chars",
                k.chars().count() as u64,
                max as u64,
            );
            k.truncate(end);
        }
        k
    }

    /// True when entity `e` holds as many properties as the cap allows; the property asked
    /// for is counted.
    fn full(&mut self, e: usize) -> bool {
        let max = self.caps.max_properties;
        let b = &mut self.built[e];
        if b.properties.len() < max {
            return false;
        }
        b.more_properties = b.more_properties.saturating_add(1);
        let asked = (b.properties.len() as u64) + u64::from(b.more_properties);
        record(&mut self.cut, "properties", asked, max as u64);
        true
    }

    /// [`Reader::text_cut`] without the cut flag.
    fn text(&mut self, s: &str) -> Option<String> {
        self.text_cut(s).map(|(t, _)| t)
    }

    /// A text value in its stored form: an address as an address is stored (left out over
    /// the byte cap, never cut), any other text cut at the character cap; with whether it was
    /// cut.
    fn text_cut(&mut self, s: &str) -> Option<(String, bool)> {
        if address_form(s) {
            let stored = stored_href(s);
            if stored.len() > self.caps.max_link_bytes {
                record(
                    &mut self.cut,
                    "link_bytes",
                    stored.len() as u64,
                    self.caps.max_link_bytes as u64,
                );
                return None;
            }
            return Some((stored, false));
        }
        Some(self.cut_chars(s))
    }

    /// An identifier in its stored form: an address as [`Reader::text`] stores it, any other
    /// identifier as written, left out over the address byte cap (a cut identifier would name
    /// another thing).
    fn ident(&mut self, s: &str) -> Option<String> {
        if address_form(s) {
            return self.text(s);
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
        Some(s.to_owned())
    }

    /// `s` cut at the character cap, with whether it was cut.
    fn cut_chars(&mut self, s: &str) -> (String, bool) {
        let max = self.caps.max_value_chars;
        match s.char_indices().nth(max) {
            None => (s.to_owned(), false),
            Some((end, _)) => {
                record(
                    &mut self.cut,
                    "value_chars",
                    s.chars().count() as u64,
                    max as u64,
                );
                (s[..end].to_owned(), true)
            }
        }
    }

    /// The key of a value inside an untyped object: the holder's key, a dot and its own, cut
    /// at the character cap. Both keys are already cut, so this copies at most about twice the
    /// cap.
    fn joined(&mut self, outer: &str, inner: &str) -> String {
        let max = self.caps.max_value_chars;
        let mut k = String::with_capacity(outer.len() + 1 + inner.len());
        let mut cut = false;
        for (chars, c) in outer.chars().chain(['.']).chain(inner.chars()).enumerate() {
            if chars == max {
                cut = true;
                break;
            }
            k.push(c);
        }
        work::add(k.len() as u64);
        if cut {
            record(
                &mut self.cut,
                "value_chars",
                (outer.chars().count() + 1 + inner.chars().count()) as u64,
                max as u64,
            );
        }
        k
    }

    /// The contexts of an `@context` value. Each counts as a value for the clock; the set
    /// keeps the check for one already seen in the block logarithmic.
    fn context(&mut self, v: &J) -> Result<(), Stop> {
        self.values += 1;
        if self.values.is_multiple_of(4096) {
            self.check()?;
        }
        match v {
            J::Str(s) if !schema_org(s) => {
                self.block_foreign = true;
                // The set compares the text a few times per level: charged by its length.
                work::add(1 + s.len() as u64);
                if let Some(c) = self.ident(s)
                    && self.block_seen.insert(c.clone())
                {
                    self.block_contexts.push(c);
                }
            }
            J::Arr(items) => {
                for item in items {
                    self.context(item)?;
                }
            }
            // An object that only keeps schema.org as its vocabulary is read as schema.org;
            // any other is counted, not read, and its block's keys are not schema.org's.
            J::Obj(entries) if schema_vocab_only(entries) => {}
            J::Obj(_) => {
                self.inline_contexts = self.inline_contexts.saturating_add(1);
                self.block_foreign = true;
            }
            _ => {}
        }
        Ok(())
    }

    fn object(
        &mut self,
        mut entries: Vec<(String, J)>,
        holder: Option<(usize, &str)>,
    ) -> Result<(), Stop> {
        if let Some(c) = take(&mut entries, "@context") {
            self.context(&c)?;
        }
        // A value object is a literal: its `@type` is the datatype, never an entity type.
        if let Some(v) = take(&mut entries, "@value") {
            let language = take(&mut entries, "@language");
            let datatype = take(&mut entries, "@type");
            self.node(v, holder)?;
            if let Some((e, key)) = holder
                && !key.is_empty()
            {
                for (keyword, x) in [("@language", language), ("@type", datatype)] {
                    if let Some(J::Str(t)) = x
                        && self.room(e)
                    {
                        let joined = self.joined(key, keyword);
                        self.scalar(Some((e, &joined)), &t);
                    }
                }
            }
            return Ok(());
        }
        if let Some(first) = take(&mut entries, "@type") {
            // A second `@type` key adds its types.
            let mut types = Vec::new();
            for t in
                std::iter::once(first).chain(std::iter::from_fn(|| take(&mut entries, "@type")))
            {
                match t {
                    J::Arr(items) => types.extend(items),
                    one => types.push(one),
                }
            }
            return self.entity(J::Arr(types), entries, holder);
        }
        if let Some(items) = take(&mut entries, "@list").or_else(|| take(&mut entries, "@set")) {
            return self.node(items, holder);
        }
        if let Some(graph) = take(&mut entries, "@graph") {
            self.node(graph, None)?;
        }
        let only_id = entries.len() == 1 && entries[0].0 == "@id";
        match holder {
            Some((e, key)) if only_id => {
                let Some((_, J::Str(id))) = entries.pop() else {
                    return Ok(());
                };
                if !self.full(e)
                    && let Some(id) = self.ident(&id)
                {
                    self.push(e, key, Pend::Id(id));
                }
            }
            Some((e, key)) => {
                for (k, v) in entries {
                    // The joined key is only built while the holder can take a property: past
                    // that point the values are counted and the key is never used.
                    let joined = if self.room(e) {
                        let k = self.key(k);
                        self.joined(key, &k)
                    } else {
                        String::new()
                    };
                    self.node(v, Some((e, &joined)))?;
                }
            }
            None => {
                for (_, v) in entries {
                    self.node(v, None)?;
                }
            }
        }
        Ok(())
    }

    fn entity(
        &mut self,
        types: J,
        mut entries: Vec<(String, J)>,
        holder: Option<(usize, &str)>,
    ) -> Result<(), Stop> {
        self.typed_seen += 1;
        if self.built.len() >= self.caps.max_entities {
            record(
                &mut self.cut,
                "entities",
                self.typed_seen,
                self.caps.max_entities as u64,
            );
            // Not an entity: what it holds is still looked at, so the count is whole.
            for (_, v) in entries {
                self.node(v, None)?;
            }
            return Ok(());
        }
        self.check()?;
        let idx = self.built.len();
        match holder {
            Some((e, key)) => {
                if !self.full(e) {
                    self.push(e, key, Pend::Ref(idx as u32));
                }
            }
            None => self.tops.push(idx),
        }
        let mut built = Built::default();
        let type_list = match types {
            J::Arr(items) => items,
            one => vec![one],
        };
        let mut type_count = 0u64;
        for t in type_list {
            work::add(1);
            let J::Str(t) = t else { continue };
            let term = schema_term(&t);
            if term.is_empty() {
                continue;
            }
            type_count += 1;
            if built.types.len() >= self.caps.max_properties {
                continue;
            }
            let term = term.to_owned();
            if let Some(t) = self.text(&term)
                && self.keep(t.len() + STORED_COST)
            {
                built.types.push(t);
            }
        }
        if type_count > self.caps.max_properties as u64 {
            record(
                &mut self.cut,
                "types",
                type_count,
                self.caps.max_properties as u64,
            );
        }
        if let Some(J::Str(id)) = take(&mut entries, "@id") {
            built.id = self
                .ident(&id)
                .filter(|id| self.keep(id.len() + STORED_COST));
        }
        self.built.push(built);
        for (k, v) in entries {
            if k == "@graph" {
                self.node(v, None)?;
            } else {
                let k = self.key(k);
                self.node(v, Some((idx, &k)))?;
            }
        }
        self.finish(idx);
        Ok(())
    }

    /// Chooses the name; the name keys not chosen go back among the properties where the
    /// block wrote them.
    fn finish(&mut self, idx: usize) {
        let names = std::mem::take(&mut self.built[idx].names);
        let mut back: Vec<NameText> = Vec::new();
        let mut chosen = false;
        for (at, order, key, text, cut) in names.into_iter().flatten() {
            if chosen {
                back.push((at, order, key, text, cut));
            } else {
                self.built[idx].name = Some(text);
                self.built[idx].name_cut = cut;
                chosen = true;
            }
        }
        back.sort_by_key(|(at, order, _, _, _)| (*at, *order));
        for (shift, (at, _, key, text, cut)) in back.into_iter().enumerate() {
            work::add(1);
            if self.full(idx) {
                continue;
            }
            let props = &mut self.built[idx].properties;
            let at = (at + shift).min(props.len());
            props.insert(at, (key, Pend::Text(text, cut)));
        }
    }
}

/// Takes the first entry with this key out of an object.
fn take(entries: &mut Vec<(String, J)>, key: &str) -> Option<J> {
    let at = entries.iter().position(|(k, _)| k == key)?;
    Some(entries.remove(at).1)
}

/// True for a context that names schema.org (`https://schema.org`, with or without `www.`, a
/// path or a trailing slash, any case).
/// True for an inline context that keeps schema.org's terms and defines none of its own: only
/// `@vocab` with a schema.org address, `@language` and `@version`. Another `@vocab` or a term
/// definition could give a bare key another meaning, so any other key makes the context one
/// not read.
fn schema_vocab_only(entries: &[(String, J)]) -> bool {
    work::add(entries.len() as u64);
    entries.iter().all(|(k, v)| match (k.as_str(), v) {
        ("@vocab", J::Str(s)) => schema_org(s),
        ("@language" | "@version", _) => true,
        _ => false,
    })
}

fn schema_org(context: &str) -> bool {
    let c = context.trim().to_ascii_lowercase();
    let rest = c
        .strip_prefix("https://")
        .or_else(|| c.strip_prefix("http://"))
        .unwrap_or(&c);
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    rest == "schema.org" || rest.starts_with("schema.org/")
}
