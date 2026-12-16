// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The entities of a page into the page facet and the `entities` graph (spec 6.3, 19.3).
//!
//! Each [`htmlparts::HEntity`] becomes an [`Entity`]; a reference becomes a property with the
//! index of the entity it names and an edge from the holder to it, its kind the property key.
//! The graph holds the entities that take part in an edge, and is made only when there is one:
//! a page of unrelated entities lists them in the facet alone. Blocks that are not JSON go to
//! `page.json_ld_raw` with one Info Damaged loss per page. Every loss here is Info: structured
//! data is not content the page shows (spec 18). No loss holds a value of a block.

use htmlparts::{Caps, HValue, JsonLd};
use rezzer_model::{Edge, Entity, EntityProperty, Graph, LossReason, Node, Page};

use crate::losses::Losses;
use crate::work;

/// Where the losses of structured data are.
pub(crate) const STRUCTURED: &str = "structured data";

/// The graph id and kind of the entities (spec 19.3).
const GRAPH_ID: &str = "entities";
const GRAPH_KIND: &str = "entity";

/// Moves what [`htmlparts::json_ld`] read into the page facet, the graphs and the losses.
pub(crate) fn map(
    ld: JsonLd,
    caps: &Caps,
    page: &mut Page,
    graphs: &mut Vec<Graph>,
    l: &mut Losses,
) {
    losses(&ld, caps, l);
    page.json_ld_raw = ld.raw;
    let mut in_graph = vec![false; ld.entities.len()];
    let mut edges = Vec::new();
    for (i, e) in ld.entities.iter().enumerate() {
        for (key, v) in &e.properties {
            if let HValue::Ref(j) = v {
                work::add(1);
                in_graph[i] = true;
                in_graph[*j as usize] = true;
                edges.push(Edge {
                    from: node_id(i),
                    to: node_id(*j as usize),
                    kind: key.clone(),
                    anchor: None,
                });
            }
        }
    }
    if !edges.is_empty() {
        let nodes = ld
            .entities
            .iter()
            .enumerate()
            .filter(|(i, _)| in_graph[*i])
            .map(|(i, e)| {
                work::add(1);
                let types = e.types.join(", ");
                let label = match (&e.name, types.is_empty()) {
                    (Some(n), false) => format!("{types}: {n}"),
                    (Some(n), true) => n.clone(),
                    (None, false) => types,
                    (None, true) => "entity".to_owned(),
                };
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
    page.entities = ld
        .entities
        .into_iter()
        .map(|e| Entity {
            types: e.types,
            id: e.id,
            name: e.name,
            source: e.source.into(),
            properties: e
                .properties
                .into_iter()
                .map(|(key, v)| match v {
                    HValue::Text(value) => EntityProperty {
                        key,
                        value,
                        entity: None,
                    },
                    HValue::Ref(j) => EntityProperty {
                        key,
                        value: String::new(),
                        entity: Some(j),
                    },
                })
                .collect(),
            more_properties: e.more_properties,
        })
        .collect();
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
                "{} while reading the JSON-LD blocks; the blocks from that point on were not read",
                l.stop_reason()
            ),
            LossReason::Limit,
        );
    }
}
