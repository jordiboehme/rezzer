// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The entities of a page into the page facet and the `entities` graph (spec 6.3, 6.4, 19.3).
//!
//! The JSON-LD entities come first, then the microdata items (their references moved by the
//! number of JSON-LD entities, so they index the joined list). Each [`htmlparts::HEntity`]
//! becomes an [`Entity`]; a reference becomes a property with the
//! index of the entity it names and an edge from the holder to it, its kind the property key.
//! Spec 6.3: "The entities and edges form `Graph { id: "entities", kind: "entity" }`": every
//! entity is a node, and the graph is made when the page has an entity. Blocks that are not JSON go to
//! `page.json_ld_raw` with one Info Damaged loss per page. Every loss here is Info: structured
//! data is not content the page shows (spec 18). No loss holds a value of a block.

use htmlparts::{Caps, HValue, JsonLd, Microdata};
use rezzer_model::{Edge, Entity, EntityProperty, Graph, LossReason, Node, Page};

use crate::losses::Losses;
use crate::work;

/// Where the losses of structured data are.
pub(crate) const STRUCTURED: &str = "structured data";

/// The graph id and kind of the entities (spec 19.3).
const GRAPH_ID: &str = "entities";
const GRAPH_KIND: &str = "entity";

/// Characters of a node label of the entities graph. Reason: the label names the entity in a
/// drawing, where a box of a few hundred characters (an entity with many types, a long
/// headline) hides the edges; eighty keep a box readable and the type with the start of the
/// name. The page facet and the Entities table keep the whole name.
const GRAPH_LABEL_CHARS: usize = 80;

/// The mark after a text that was cut, as the Entities table writes it.
const CUT_MARK: &str = "...";

/// The label cut at [`GRAPH_LABEL_CHARS`] characters and marked when cut.
fn capped_label(label: String) -> String {
    match label.char_indices().nth(GRAPH_LABEL_CHARS) {
        Some((at, _)) => format!("{}{CUT_MARK}", &label[..at]),
        None => label,
    }
}

/// Moves what [`htmlparts::json_ld`] and [`htmlparts::microdata`] read into the page facet,
/// the graphs and the losses.
pub(crate) fn map(
    mut ld: JsonLd,
    md: Microdata,
    caps: &Caps,
    page: &mut Page,
    graphs: &mut Vec<Graph>,
    l: &mut Losses,
) {
    losses(&ld, caps, l);
    microdata_losses(&md, l);
    page.json_ld_raw = std::mem::take(&mut ld.raw);
    let shift = u32::try_from(ld.entities.len()).unwrap_or(u32::MAX);
    let mut entities = ld.entities;
    entities.extend(md.entities.into_iter().map(|mut e| {
        for (_, v) in &mut e.properties {
            work::add(1);
            if let HValue::Ref(j) = v {
                *j = j.saturating_add(shift);
            }
        }
        e
    }));
    let mut edges = Vec::new();
    for (i, e) in entities.iter().enumerate() {
        for (key, v) in &e.properties {
            if let HValue::Ref(j) = v {
                work::add(1);
                edges.push(Edge {
                    from: node_id(i),
                    to: node_id(*j as usize),
                    kind: key.clone(),
                    anchor: None,
                });
            }
        }
    }
    if !entities.is_empty() {
        let nodes = entities
            .iter()
            .enumerate()
            .map(|(i, e)| {
                work::add(1);
                let types = e.types.join(", ");
                let name = e.name.as_ref().map(|n| {
                    if e.name_cut {
                        format!("{n}{CUT_MARK}")
                    } else {
                        n.clone()
                    }
                });
                let label = match (name, types.is_empty()) {
                    (Some(n), false) => format!("{types}: {n}"),
                    (Some(n), true) => n,
                    (None, false) => types,
                    (None, true) => "entity".to_owned(),
                };
                let label = capped_label(label);
                Node {
                    id: node_id(i),
                    label,
                    kind: None,
                    anchor: None,
                }
            })
            .collect();
        graphs.push(Graph {
            id: GRAPH_ID.into(),
            kind: GRAPH_KIND.into(),
            nodes,
            edges,
        });
    }
    page.entities = entities
        .into_iter()
        .map(|e| Entity {
            types: e.types,
            type_addresses: e.type_addresses,
            id: e.id,
            name: e.name,
            name_cut: e.name_cut,
            source: e.source.into(),
            properties: e
                .properties
                .into_iter()
                .map(|(key, v)| match v {
                    HValue::Text { text, cut } => EntityProperty {
                        key,
                        value: text,
                        entity: None,
                        cut,
                    },
                    HValue::Ref(j) => EntityProperty {
                        key,
                        value: String::new(),
                        entity: Some(j),
                        cut: false,
                    },
                })
                .collect(),
            more_properties: e.more_properties,
            foreign_context: e.foreign_context,
        })
        .collect();
}

/// The losses of the microdata read: one Damaged loss for a cut `itemref` loop, one Damaged
/// loss with the count of `itemprop` elements outside every item, one Limit loss per cap
/// reached. None holds a value of the page.
fn microdata_losses(md: &Microdata, l: &mut Losses) {
    if let Some(n) = md.outside_props.filter(|n| *n > 0) {
        l.info(
            STRUCTURED,
            format!(
                "{} outside every microdata item; {} no property of an item and {} text \
                 stays in the body",
                count(
                    n,
                    "element with itemprop stands",
                    "elements with itemprop stand"
                ),
                if n == 1 { "it is" } else { "they are" },
                if n == 1 { "its" } else { "their" },
            ),
            LossReason::Damaged,
        );
    }
    if md.cycle_cut {
        l.info(
            STRUCTURED,
            "a microdata item reached one of its own elements again (an itemref loop, an \
             itemref to the item or its ancestor, or overlapping itemref targets); that path \
             was cut and each element read once per item"
                .to_owned(),
            LossReason::Damaged,
        );
    }
    for hit in &md.cut {
        let what = match hit.cap {
            "items" => format!(
                "the page has more than {} microdata items, the cap; the others were not read \
                 and the properties whose values they are were left out",
                hit.max
            ),
            "itemref_steps" => format!(
                "microdata items that reach more than {} elements through itemref read only the \
                 first {}; the rest of what itemref names was not read",
                hit.max, hit.max
            ),
            "properties" => format!(
                "microdata items with more than {} properties keep the first {}; the others \
                 are counted",
                hit.max, hit.max
            ),
            "types" => format!(
                "microdata items with more than {} types keep the first {}",
                hit.max, hit.max
            ),
            "key_chars" => format!(
                "microdata property names or types longer than {} characters were cut",
                hit.max
            ),
            "value_chars" => format!(
                "microdata values longer than {} characters were cut (a text value stays whole \
                 in the body)",
                hit.max
            ),
            "item_text_nodes" => format!(
                "microdata items whose text values together lie past {} nodes keep what was \
                 read; later text values of such an item were cut or left out (the text stays \
                 in the body)",
                hit.max
            ),
            "value_nodes" => format!(
                "microdata text values that lie past {} nodes of their element were cut or \
                 left out (the text stays in the body)",
                hit.max
            ),
            "entity_bytes" => format!(
                "the entities' keys and values reached the cap of {} bytes for a page; later \
                 microdata properties are counted, not kept, and later types and ids are left \
                 out",
                hit.max
            ),
            "link_bytes" => format!(
                "microdata addresses longer than {} bytes were left out",
                hit.max
            ),
            other => format!("a microdata cap was reached ({other})"),
        };
        l.info(STRUCTURED, what, LossReason::Limit);
    }
    if md.stopped {
        l.info(
            STRUCTURED,
            format!(
                "{} while reading the microdata items; the items from that point on were not \
                 read",
                l.stop_reason()
            ),
            LossReason::Limit,
        );
    }
}

/// The node id of the entity at `index` in the graph: `e1`, `e2` and so on.
fn node_id(index: usize) -> String {
    format!("e{}", index + 1)
}

/// `n` with the singular or the plural word.
fn count(n: u64, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

fn losses(ld: &JsonLd, caps: &Caps, l: &mut Losses) {
    if !ld.raw.is_empty() {
        let n = ld.raw.len() as u64;
        let mut what = format!(
            "{} not valid JSON; {} kept as written in the page facet (json_ld_raw) and not read",
            count(n, "JSON-LD block is", "JSON-LD blocks are"),
            if n == 1 { "it is" } else { "they are" },
        );
        if ld.raw_cut > 0 {
            what.push_str(&format!(
                "; {} cut at {} bytes",
                if ld.raw_cut == 1 && n == 1 {
                    "it was".to_owned()
                } else if ld.raw_cut == 1 {
                    "1 of them was".to_owned()
                } else {
                    format!("{} of them were", ld.raw_cut)
                },
                caps.max_json_ld_raw_bytes
            ));
        }
        l.info(STRUCTURED, what, LossReason::Damaged);
    }
    if ld.contexts > 0 {
        l.info(
            STRUCTURED,
            format!(
                "{} other than schema.org {} not resolved (Rezzer never fetches a context); the \
                 keys are kept as written and the context is named in the @context property of \
                 the block's entities",
                count(
                    u64::from(ld.contexts),
                    "JSON-LD context",
                    "JSON-LD contexts"
                ),
                if ld.contexts == 1 { "was" } else { "were" },
            ),
            LossReason::NotImplemented,
        );
    }
    if ld.inline_contexts > 0 {
        l.info(
            STRUCTURED,
            format!(
                "{} not read; the keys are kept as written",
                count(
                    u64::from(ld.inline_contexts),
                    "inline JSON-LD context was",
                    "inline JSON-LD contexts were"
                ),
            ),
            LossReason::NotImplemented,
        );
    }
    for hit in &ld.cut {
        let what = match hit.cap {
            "json_ld_blocks" => format!(
                "the page has {} JSON-LD blocks, more than the cap of {}; the others were not read",
                hit.value, hit.max
            ),
            "json_ld_bytes" => format!(
                "JSON-LD blocks larger than the cap of {} bytes were not read (the largest has {} \
                 bytes)",
                hit.max, hit.value
            ),
            "json_depth" => format!(
                "JSON-LD blocks nested deeper than the cap of {} were not read",
                hit.max
            ),
            "entities" => format!(
                "the JSON-LD blocks describe {} things, more than the cap of {} entities; the \
                 others were not read",
                hit.value, hit.max
            ),
            "properties" => format!(
                "JSON-LD entities with more than {} properties keep the first {}; the others are \
                 counted",
                hit.max, hit.max
            ),
            "types" => format!(
                "JSON-LD entities with more than {} types keep the first {}",
                hit.max, hit.max
            ),
            "value_chars" => format!(
                "JSON-LD values or keys longer than {} characters were cut",
                hit.max
            ),
            "entity_bytes" => format!(
                "the entities' keys and values reached the cap of {} bytes for a page; later \
                 properties are counted, not kept, and later types, ids and names are left out",
                hit.max
            ),
            "link_bytes" => format!(
                "JSON-LD addresses longer than {} bytes were left out",
                hit.max
            ),
            other => format!("a JSON-LD cap was reached ({other})"),
        };
        l.info(STRUCTURED, what, LossReason::Limit);
    }
    if ld.stopped {
        l.info(
            STRUCTURED,
            format!(
                "{} while reading the JSON-LD blocks; the blocks from that point on and the \
                 page's microdata items were not read",
                l.stop_reason()
            ),
            LossReason::Limit,
        );
    }
}
