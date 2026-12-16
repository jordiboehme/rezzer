// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The things a page describes as structured data: the `### Entities` part of `## Logic`.
//!
//! One table row per entity (Type, Name, Source, Properties), the `entities` graph when it has
//! an edge, and the JSON-LD blocks that did not parse, as data in fences. A typed value
//! (`key.@type`) and a language (`key.@language`) stand next to their value, not as properties
//! of their own. A value cut at its cap ends in `...`; the loss of the reader says which cap.

use rezzer_model::{Document, Entity, EntityProperty, Graph};

use crate::blocks::{cell_text, fence, pipe_table};
use crate::mermaid;

/// The id of the graph of the entities and their relations.
pub(crate) const ENTITY_GRAPH: &str = "entities";

/// Properties shown per entity; the others are counted. Reason: a row is a summary for
/// finding the entity; six keep the facts a reader looks for first (a date, an author, an
/// address) while a product with 200 properties stays one readable row. The page facet keeps
/// them all.
const SHOWN_PROPERTIES: usize = 6;

/// The mark after a value cut at its cap.
const CUT_MARK: &str = "...";

/// True for the graph [`section`] draws.
pub(crate) fn is_entity_graph(g: &Graph) -> bool {
    g.id == ENTITY_GRAPH
}

/// `### Entities`: the table, the graph when it has an edge and the raw blocks. `None` for a
/// document without entities and raw blocks.
pub(crate) fn section(doc: &Document) -> Option<String> {
    let page = doc.facets.page.as_ref()?;
    if page.entities.is_empty() && page.json_ld_raw.is_empty() {
        return None;
    }
    let mut parts = vec!["### Entities".to_string()];
    if !page.entities.is_empty() {
        let rows: Vec<Vec<String>> = page
            .entities
            .iter()
            .map(|e| row(e, &page.entities))
            .collect();
        let header: Vec<String> = ["Type", "Name", "Source", "Properties"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        parts.push(pipe_table(&header, &[], &rows));
    }
    if let Some(g) = doc
        .facets
        .graphs
        .iter()
        .find(|g| is_entity_graph(g) && !g.edges.is_empty())
    {
        parts.push(mermaid::render(g));
    }
    if !page.json_ld_raw.is_empty() {
        let n = page.json_ld_raw.len();
        parts.push(if n == 1 {
            "1 JSON-LD block is not valid JSON; it is kept as written:".to_string()
        } else {
            format!("{n} JSON-LD blocks are not valid JSON; they are kept as written:")
        });
        for raw in &page.json_ld_raw {
            parts.push(fence(Some("text"), raw));
        }
    }
    Some(parts.join("\n\n"))
}

/// The base key of a JSON-LD datatype or language annotation (`datePublished` of
/// `datePublished.@type`); `None` for any other property. Only JSON-LD writes annotations: a
/// microdata name that ends in `.@type` is a property of its own.
fn annotation<'p>(e: &Entity, p: &'p EntityProperty) -> Option<&'p str> {
    if p.entity.is_some() || e.source != "json-ld" {
        return None;
    }
    p.key
        .strip_suffix(".@type")
        .or_else(|| p.key.strip_suffix(".@language"))
}

/// The keys whose first text names an entity: an annotation of one of them without a value
/// before it belongs to the name.
const NAME_KEYS: [&str; 3] = ["name", "headline", "alternateName"];

/// One shown property: its key, its value and the annotations after it.
struct Shown<'a> {
    prop: &'a EntityProperty,
    notes: Vec<&'a str>,
    /// An annotation with no value of its key before it: shown, but it takes none of the
    /// [`SHOWN_PROPERTIES`] places and is not counted among the rest.
    orphan: bool,
}

fn row(e: &Entity, all: &[Entity]) -> Vec<String> {
    let mut name_notes: Vec<&str> = Vec::new();
    let mut shown: Vec<Shown<'_>> = Vec::new();
    for p in &e.properties {
        let base = annotation(e, p);
        if let Some(base) = base {
            // The annotation belongs to the value written just before it with the same key.
            if let Some(s) = shown.last_mut()
                && s.prop.key == base
                && s.prop.entity.is_none()
            {
                s.notes.push(&p.value);
                continue;
            }
            // A name key's value became the name: its annotation goes with the name.
            if e.name.is_some()
                && NAME_KEYS.contains(&base)
                && !shown.iter().any(|s| s.prop.key == base)
            {
                name_notes.push(&p.value);
                continue;
            }
        }
        shown.push(Shown {
            prop: p,
            notes: Vec::new(),
            orphan: base.is_some(),
        });
    }
    // The six places go to the properties in order; an orphan annotation among them is
    // shown without taking a place.
    let mut places = 0usize;
    let cut = shown
        .iter()
        .position(|s| {
            if s.orphan {
                return false;
            }
            places += 1;
            places > SHOWN_PROPERTIES
        })
        .unwrap_or(shown.len());
    let rest = shown[cut..].iter().filter(|s| !s.orphan).count();
    let more = rest as u64 + u64::from(e.more_properties);
    let mut items: Vec<String> = shown[..cut]
        .iter()
        .map(|s| {
            let value = match s.prop.entity {
                Some(i) => format!("→ {}", target(all, i)),
                None => with_cut(&s.prop.value, s.prop.cut),
            };
            cell_text(&format!("{}={}{}", s.prop.key, value, notes(&s.notes)))
        })
        .collect();
    if more > 0 {
        items.push(format!("and {more} more"));
    }
    let name = e
        .name
        .as_deref()
        .map(|n| {
            cell_text(&format!(
                "{}{}",
                with_cut(n, e.name_cut),
                notes(&name_notes)
            ))
        })
        .unwrap_or_default();
    vec![
        cell_text(&e.types.join(", ")),
        name,
        cell_text(&e.source),
        items.join("<br>"),
    ]
}

/// The text with the cut mark when it was cut.
fn with_cut(text: &str, cut: bool) -> String {
    if cut {
        format!("{text}{CUT_MARK}")
    } else {
        text.to_string()
    }
}

/// ` (Date, de)` for the annotations of a value, empty without any.
fn notes(list: &[&str]) -> String {
    if list.is_empty() {
        String::new()
    } else {
        format!(" ({})", list.join(", "))
    }
}

/// The entity a reference points to, as the graph labels it: `Person: Jo`.
fn target(all: &[Entity], index: u32) -> String {
    let Some(e) = all.get(index as usize) else {
        return format!("entity {} (not on the page)", u64::from(index) + 1);
    };
    let types = e.types.join(", ");
    let name = e.name.as_deref().map(|n| with_cut(n, e.name_cut));
    match (name, types.is_empty()) {
        (Some(n), false) => format!("{types}: {n}"),
        (Some(n), true) => n,
        (None, false) => types,
        (None, true) => format!("entity {}", u64::from(index) + 1),
    }
}
