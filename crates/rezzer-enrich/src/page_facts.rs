// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Overview facts of a web page (spec 19.2): what the `page` facet says, one line each,
//! in a fixed order, each only when it has something to say. Every list is in the facet's
//! order or sorted by a stated key, never in the order of a hash map.

use std::collections::{HashMap, HashSet};

use rezzer_model::{Document, FormatId, MainContent, Page};

use crate::work;

/// Names shown in one Overview line of a page (top hosts, custom elements, feeds, entity
/// types, JSON-LD contexts, broken links); the rest are counted. Reason: spec 11.3 shows the
/// ten most linked hosts, and an Overview line is read at a glance: ten names say what the
/// page holds and keep the line short. The `page` facet keeps them all.
const LINE_NAMES: usize = 10;

/// The size in bytes over which the largest data block is named. Reason: spec 13.1 names a
/// large state block ("a data block of 240 KB") because it may hold the page's content; 100 KB
/// (decimal, as the spec writes sizes) is far over an import map or a small configuration
/// block, which say nothing about the content, and under the state blocks of framework pages.
const LARGE_DATA_BLOCK: u64 = 100_000;

/// The media types of a feed (`link rel=alternate`, spec 6.1).
const FEED_TYPES: [&str; 3] = [
    "application/rss+xml",
    "application/atom+xml",
    "application/feed+json",
];

/// Adds the page's facts to `out` in the brief's order, with the further facts of spec 19.2
/// (call 44) placed next to their neighbours in the spec: Main content, Moved after it,
/// Headings, Tables, Lists, Figures, Code blocks, Encoding, Parser, Site name, Source address,
/// Canonical address, Saved, Generator, Robots, Redirect, Published, Modified, Entities, Main
/// entity, JSON-LD context, Links, Top hosts, Feeds, Alternates, Pictures, Scripts, Data
/// blocks, Frames, Templates, Custom elements, Source comments, Forms, Form fields, Required
/// fields, Withheld values (the spec's Forms bullet: count, fields, required fields, withheld
/// values). Every value from the file goes into the Overview as text; the renderer escapes it.
pub(crate) fn facts(doc: &Document, page: &Page, out: &mut Vec<(String, String)>) {
    let mut put = |label: &str, value: String| {
        if !value.trim().is_empty() {
            out.push((label.to_string(), value));
        }
    };
    let mc = rezzer_model::main_content(doc);
    // A mail's HTML body is no page: the lines speak of the body.
    let whole = if doc.is_mail() { "body" } else { "page" };
    put("Main content", main_region(page, &mc, whole));
    put("Moved after it", moved(page));
    put("Headings", headings(&mc));
    put("Tables", tables(&mc, page, whole));
    put("Lists", lists(&mc));
    put(
        "Figures",
        nonzero(page.counts.figures, || format!(" in the whole {whole}")),
    );
    put("Code blocks", code_blocks(&mc, page));
    put("Encoding", encoding(doc, page));
    put("Parser", parser(page));
    put("Site name", first(&page.open_graph, "og:site_name"));
    // A mail's HTML body is no saved page: where it was saved from and the address it claims
    // describe a page, not the mail, and the body does not show them, so they are left out.
    let mail = doc.is_mail();
    if let Some(su) = page
        .source_url
        .as_ref()
        .filter(|s| !mail && !s.url.trim().is_empty())
    {
        put(
            "Source address",
            if su.from.trim().is_empty() {
                su.url.clone()
            } else {
                format!("{} ({})", su.url, su.from)
            },
        );
    }
    put(
        "Canonical address",
        page.canonical.clone().filter(|_| !mail).unwrap_or_default(),
    );
    if !mail {
        put("Saved", saved(page));
    }
    put("Generator", first(&page.meta, "generator"));
    put("Robots", first(&page.meta, "robots"));
    put("Redirect", redirect(page));
    put("Published", dates(page, "published"));
    put("Modified", dates(page, "modified"));
    put("Entities", entities(page));
    put("Main entity", main_entity(page));
    put("JSON-LD context", contexts(page));
    put("Links", links(page));
    put("Top hosts", top_hosts(page));
    put("Feeds", feeds(page));
    put("Alternates", alternates(page));
    put("Pictures", pictures(doc, page));
    put("Scripts", scripts(page));
    put("Data blocks", data_blocks(page));
    let c = &page.counts;
    put("Frames", nonzero(c.frames, String::new));
    put("Templates", nonzero(c.templates, || ", not shown".into()));
    put("Custom elements", custom(page));
    put(
        "Source comments",
        nonzero(c.comments, || ", not shown".into()),
    );
    let (forms, fields, required) = forms(doc);
    put("Forms", forms);
    put("Form fields", fields);
    put("Required fields", required);
    put(
        "Withheld values",
        nonzero(c.withheld, || ", not shown".into()),
    );
}

/// `n` grouped and the tail, or nothing for 0.
fn nonzero(n: u64, tail: impl FnOnce() -> String) -> String {
    if n == 0 {
        String::new()
    } else {
        format!("{}{}", grouped(n), tail())
    }
}

/// `1234567` as `1,234,567`.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn counted(n: u64, one: &str, many: &str) -> String {
    format!("{} {}", grouped(n), if n == 1 { one } else { many })
}

/// At most [`LINE_NAMES`] items joined by `, `, then `and <n> more`.
fn capped_list(items: Vec<String>) -> String {
    let total = items.len();
    capped(items, total)
}

/// The first [`LINE_NAMES`] of `items` joined by `, `, then `and <n> more` for the rest of
/// `total`. Only the shown items are made.
fn capped(items: impl IntoIterator<Item = String>, total: usize) -> String {
    let mut shown: Vec<String> = items.into_iter().take(LINE_NAMES).collect();
    let more = total.saturating_sub(shown.len());
    if more > 0 {
        shown.push(format!("and {more} more"));
    }
    shown.join(", ")
}

/// The main region with its characters and paragraphs when the chrome moved after it, else
/// the whole page (`whole`: "body" for a mail). The paragraphs are those of the main content ([`MainContent`]): the Overview
/// table sizes only the chrome, which is a section; the main content is not.
fn main_region(page: &Page, mc: &MainContent<'_>, whole: &str) -> String {
    let paras = counted(mc.paragraphs as u64, "paragraph", "paragraphs");
    let main = page.landmarks.iter().find(|l| l.kind == "main");
    match (page.moved_chrome_section(), main) {
        (Some(_), Some(m)) => format!(
            "the main region ({}, {paras})",
            counted(m.characters, "character", "characters")
        ),
        // The chrome moved, but the facet holds no main landmark: still the main region, its
        // size in characters unknown.
        (Some(_), None) => format!("the main region ({paras})"),
        (None, _) => format!("the whole {whole}, nothing moved ({paras})"),
    }
}

/// The headings of the main content by level (spec 19.2 "Structure").
fn headings(mc: &MainContent<'_>) -> String {
    let total = mc.heading_count();
    if total == 0 {
        return String::new();
    }
    let each: Vec<String> = mc
        .headings
        .iter()
        .enumerate()
        .filter(|(_, n)| **n > 0)
        .map(|(l, n)| format!("h{} {n}", l + 1))
        .collect();
    format!("{} ({})", grouped(total as u64), each.join(", "))
}

/// The data tables of the main content, as the headings beside them
/// ([`rezzer_model::is_data_table`]), and the layout tables the reader unwrapped (spec 9.2).
/// An unwrapped table leaves no block, so the reader counts those in the whole page, and the
/// line says so.
fn tables(mc: &MainContent<'_>, page: &Page, whole: &str) -> String {
    let mut parts = Vec::new();
    if mc.tables > 0 {
        parts.push(counted(mc.tables as u64, "data table", "data tables"));
    }
    let layout = page.counts.layout_tables;
    if layout > 0 {
        parts.push(format!(
            "{} in the whole {whole} (unwrapped, read as text)",
            counted(layout, "layout table", "layout tables")
        ));
    }
    parts.join(", ")
}

/// The lists of the main content, a nested one too: unordered and numbered. "Unordered", not
/// "bulleted": the model also makes such a list of a definition list or a list of fields.
fn lists(mc: &MainContent<'_>) -> String {
    let [unordered, numbered] = mc.lists.map(|n| n as u64);
    match (unordered, numbered) {
        (0, 0) => String::new(),
        (b, 0) => format!("{} unordered", grouped(b)),
        (0, n) => format!("{} numbered", grouped(n)),
        (b, n) => format!(
            "{} ({} unordered, {} numbered)",
            grouped(b + n),
            grouped(b),
            grouped(n)
        ),
    }
}

/// The code blocks of the main content by language: by count, then by language, those
/// without one last; at most [`LINE_NAMES`] languages, the rest counted. Blocks without a
/// language are "no language" only when the reader found no code block whose class it did not
/// read ([`rezzer_model::PageCounts::code_language_unread`], whole page); else "language not
/// read", which is true of a block without a class too.
fn code_blocks(mc: &MainContent<'_>, page: &Page) -> String {
    if mc.code.is_empty() {
        return String::new();
    }
    let none = if page.counts.code_language_unread > 0 {
        "language not read"
    } else {
        "no language"
    };
    let total: usize = mc.code.iter().map(|(_, n)| n).sum();
    let each = mc.code.iter().map(|(lang, n)| {
        if lang.is_empty() {
            format!("{none} {n}")
        } else {
            format!("{lang} {n}")
        }
    });
    format!(
        "{} ({})",
        grouped(total as u64),
        capped(each, mc.code.len())
    )
}

/// The spec's Forms bullet: the forms the page lists (its `form` entries), the fields with
/// how many of them the main content holds, and the required ones the same way.
fn forms(doc: &Document) -> (String, String, String) {
    let forms = doc
        .facets
        .embedded
        .iter()
        .filter(|e| {
            work::add(1);
            e.kind == "form"
        })
        .count();
    let fields = &doc.facets.fields;
    if fields.is_empty() {
        return (
            nonzero(forms as u64, String::new),
            String::new(),
            String::new(),
        );
    }
    let main = rezzer_model::main_content_field_list(doc);
    let is_required = |f: &&rezzer_model::FormField| {
        work::add(1);
        f.flags.iter().any(|x| x == "required")
    };
    let with_main = |all: usize, main: usize| {
        if all == main {
            grouped(all as u64)
        } else {
            format!(
                "{} ({} in the main content)",
                grouped(all as u64),
                grouped(main as u64)
            )
        }
    };
    let required = fields.iter().filter(is_required).count();
    let required_main = main.iter().filter(|f| is_required(f)).count();
    (
        nonzero(forms as u64, String::new),
        with_main(fields.len(), main.len()),
        if required == 0 {
            String::new()
        } else {
            with_main(required, required_main)
        },
    )
}

/// The first value of a `meta` name or an Open Graph property, any case.
fn first(list: &[(String, String)], key: &str) -> String {
    list.iter()
        .find(|(k, v)| {
            work::add(1);
            k.eq_ignore_ascii_case(key) && !v.trim().is_empty()
        })
        .map(|(_, v)| v.trim().to_string())
        .unwrap_or_default()
}

/// The page's main entity named (spec 19.2): its types and name, and the names of the entities
/// it names as its author and publisher, for example `Article: The Highway Code, publisher
/// Department for Transport`.
fn main_entity(page: &Page) -> String {
    let Some(e) = page
        .main_entity
        .and_then(|i| page.entities.get(usize::try_from(i).ok()?))
    else {
        return String::new();
    };
    let mut out = entity_label(e);
    let mut refs: Vec<String> = Vec::new();
    let bare = bare_keys_are_schema_org(e);
    for p in &e.properties {
        work::add(1);
        let Some(key) = schema_term(&p.key, bare).filter(|k| matches!(*k, "author" | "publisher"))
        else {
            continue;
        };
        if let Some(t) = p
            .entity
            .and_then(|j| page.entities.get(usize::try_from(j).ok()?))
        {
            refs.push(format!(
                "{key} {}",
                t.name
                    .as_deref()
                    .map_or_else(|| entity_label(t), |n| name_text(n, t.name_cut))
            ));
        }
    }
    let total = refs.len();
    if total > 0 {
        out.push_str(&format!(", {}", capped(refs, total)));
    }
    out
}

/// The schema.org addresses a term may be written under (any case).
const SCHEMA_ORG: [&str; 2] = ["https://schema.org/", "http://schema.org/"];

/// The schema.org term of a property key: the key without a schema.org address in front, or
/// a bare key (no `:` or `/`) when the entity's bare keys are schema.org's (`bare`). `None`
/// for a key of another vocabulary (`https://example.org/vocab/author`).
fn schema_term(key: &str, bare: bool) -> Option<&str> {
    for prefix in SCHEMA_ORG {
        if key
            .get(..prefix.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
        {
            return Some(&key[prefix.len()..]);
        }
    }
    (bare && !key.contains([':', '/'])).then_some(key)
}

/// True when an entity's bare keys are schema.org terms: a microdata item whose types are all
/// schema.org addresses, or a JSON-LD entity the reader did not mark as of another vocabulary
/// ([`rezzer_model::Entity::foreign_context`]: a context of another vocabulary, or an inline
/// one not read) and without an `@context` property of one.
fn bare_keys_are_schema_org(e: &rezzer_model::Entity) -> bool {
    if e.source == "microdata" {
        return !e.type_addresses.is_empty()
            && e.type_addresses
                .iter()
                .all(|a| schema_term(a, false).is_some());
    }
    !e.foreign_context
        && !e.properties.iter().any(|p| {
            work::add(1);
            p.key == "@context"
        })
}

/// A name, with the cut mark when the reader cut it.
fn name_text(name: &str, cut: bool) -> String {
    if cut {
        format!("{name}...")
    } else {
        name.to_string()
    }
}

/// `Article: The Highway Code`: the types and the name, or what of them there is.
fn entity_label(e: &rezzer_model::Entity) -> String {
    let types = capped(e.types.iter().cloned(), e.types.len());
    match (e.name.as_deref(), types.is_empty()) {
        (Some(n), false) => format!("{types}: {}", name_text(n, e.name_cut)),
        (Some(n), true) => name_text(n, e.name_cut),
        (None, false) => types,
        (None, true) => "an entity without type or name".into(),
    }
}

/// The alternate versions the head names with a language (`link rel=alternate hreflang`,
/// spec 19.2), in document order: only those with a web address ([`HeadLink::web_address`]:
/// an absolute http(s) address, or one the reader resolved against a web base).
///
/// [`HeadLink::web_address`]: rezzer_model::HeadLink::web_address
fn alternates(page: &Page) -> String {
    let mut list: Vec<String> = Vec::new();
    let mut total = 0usize;
    for l in &page.links {
        work::add(1);
        let alternate = l
            .rel
            .split_ascii_whitespace()
            .any(|w| w.eq_ignore_ascii_case("alternate"));
        let Some(lang) = l.hreflang.as_deref().filter(|h| !h.trim().is_empty()) else {
            continue;
        };
        if !alternate {
            continue;
        }
        // Only a web address: a file path or a script stub is no version of the page.
        let Some(address) = l.web_address() else {
            continue;
        };
        total += 1;
        if list.len() < LINE_NAMES {
            list.push(format!("{} {address}", lang.trim()));
        }
    }
    capped(list, total)
}

/// The moved regions by kind in page order, with the characters they hold.
fn moved(page: &Page) -> String {
    let mut kinds: Vec<(&str, u64)> = Vec::new();
    let mut sum = 0u64;
    for l in page
        .landmarks
        .iter()
        .filter(|l| l.moved && l.kind != "outside")
    {
        work::add(1);
        sum = sum.saturating_add(l.characters);
        match kinds.iter_mut().find(|(k, _)| *k == l.kind) {
            Some((_, n)) => *n += 1,
            None => kinds.push((&l.kind, 1)),
        }
    }
    if kinds.is_empty() {
        return String::new();
    }
    let chars = page
        .landmarks
        .iter()
        .find(|l| l.kind == "outside" && l.moved)
        .map_or(sum, |l| l.characters);
    let each: Vec<String> = kinds
        .iter()
        .map(|&(k, n)| match k {
            "header" | "footer" | "aside" | "dialog" => counted(n, k, &format!("{k}s")),
            "other" => counted(n, "run of other content", "runs of other content"),
            k => counted(n, &format!("{k} region"), &format!("{k} regions")),
        })
        .collect();
    format!(
        "{} ({})",
        each.join(", "),
        counted(chars, "character", "characters")
    )
}

/// The encoding used and how it was found; the declared label when it differs.
fn encoding(doc: &Document, page: &Page) -> String {
    let Some(used) = doc
        .source
        .encoding
        .as_deref()
        .filter(|e| !e.trim().is_empty())
    else {
        return String::new();
    };
    let mut notes: Vec<String> = Vec::new();
    if !page.encoding_from.trim().is_empty() {
        notes.push(page.encoding_from.clone());
    }
    if let Some(d) = page
        .declared_encoding
        .as_deref()
        .filter(|d| !d.trim().is_empty() && !d.trim().eq_ignore_ascii_case(used))
    {
        notes.push(format!("declared {d}"));
    }
    if notes.is_empty() {
        used.to_string()
    } else {
        format!("{used} ({})", notes.join("; "))
    }
}

/// The parser and the document type declaration.
fn parser(page: &Page) -> String {
    if page.parser.trim().is_empty() {
        return String::new();
    }
    match &page.doctype {
        Some(d) => format!("{}, doctype {d}", page.parser),
        // Without a doctype a browser reads an HTML page in quirks mode.
        None if page.parser == "html" => "html, no doctype (quirks mode)".into(),
        None => format!("{}, no doctype", page.parser),
    }
}

fn saved(page: &Page) -> String {
    let Some(s) = &page.saved else {
        return String::new();
    };
    // A date that could not be read as one is shown as the record wrote it, and says so.
    let date = s.date.clone().or_else(|| {
        s.date_written
            .as_deref()
            .map(|d| format!("{d} (as written, not read as a date)"))
    });
    let date = date.as_deref();
    match (date, s.tool.as_deref()) {
        (Some(d), Some(t)) => format!("{d} by {t}"),
        (Some(d), None) => d.to_string(),
        (None, Some(t)) => format!("by {t}"),
        (None, None) => String::new(),
    }
}

fn redirect(page: &Page) -> String {
    let Some(r) = &page.refresh else {
        return String::new();
    };
    let after = counted(u64::from(r.seconds), "second", "seconds");
    match r.target.as_deref().filter(|t| !t.trim().is_empty()) {
        Some(t) => format!("to {t} after {after}"),
        None => format!("reloads the page after {after}"),
    }
}

/// The dates of one key: each value once, in the order met, with every source that gives it,
/// so dates that disagree show every source. At most [`LINE_NAMES`] values.
fn dates(page: &Page, key: &str) -> String {
    let mut values: Vec<(&str, Vec<&str>)> = Vec::new();
    let mut at: HashMap<&str, usize> = HashMap::new();
    for d in page.dates.iter().filter(|d| d.key == key) {
        work::add(1);
        let v = d.value.trim();
        match at.get(v) {
            Some(&i) => values[i].1.push(&d.source),
            None => {
                at.insert(v, values.len());
                values.push((v, vec![&d.source]));
            }
        }
    }
    let mut shown: Vec<String> = values
        .iter()
        .take(LINE_NAMES)
        .map(|(v, sources)| {
            let names = sources.iter().map(|s| (*s).to_string());
            format!("{v} ({})", capped(names, sources.len()))
        })
        .collect();
    let more = values.len().saturating_sub(LINE_NAMES);
    if more > 0 {
        shown.push(format!("and {more} more"));
    }
    shown.join("; ")
}

/// The entities and their types, counted in the order first met.
fn entities(page: &Page) -> String {
    if page.entities.is_empty() {
        return String::new();
    }
    let mut types: Vec<(&str, u64)> = Vec::new();
    let mut at: HashMap<&str, usize> = HashMap::new();
    for e in &page.entities {
        let untyped = ["untyped"];
        let names: Vec<&str> = if e.types.is_empty() {
            untyped.to_vec()
        } else {
            e.types.iter().map(String::as_str).collect()
        };
        for t in names {
            work::add(1);
            match at.get(t) {
                Some(&i) => types[i].1 += 1,
                None => {
                    at.insert(t, types.len());
                    types.push((t, 1));
                }
            }
        }
    }
    format!(
        "{} ({})",
        grouped(page.entities.len() as u64),
        capped_list(types.iter().map(|(t, n)| format!("{t} {n}")).collect())
    )
}

/// The JSON-LD contexts other than schema.org (spec 6.3): the reader keeps each as an
/// `@context` property of the entity; they are named, never fetched.
fn contexts(page: &Page) -> String {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut list: Vec<String> = Vec::new();
    for e in page.entities.iter().filter(|e| e.source == "json-ld") {
        for p in e.properties.iter().filter(|p| p.key == "@context") {
            work::add(1);
            let v = p.value.trim();
            if !v.is_empty() && seen.insert(v) {
                list.push(v.to_string());
            }
        }
    }
    if list.is_empty() {
        return String::new();
    }
    format!("{} not resolved; keys as written", capped_list(list))
}

fn links(page: &Page) -> String {
    let s = &page.link_stats;
    let mut parts: Vec<String> = Vec::new();
    if s.internal > 0 {
        parts.push(format!("{} internal", grouped(s.internal)));
    }
    if s.external > 0 {
        parts.push(format!("{} external", grouped(s.external)));
    }
    if s.broken > 0 {
        let mut broken = format!("{} broken", grouped(s.broken));
        if !s.broken_first.is_empty() {
            broken.push_str(&format!(" ({})", capped_list(s.broken_first.clone())));
        }
        parts.push(broken);
    }
    parts.join(", ")
}

/// The external hosts linked most, by count, then by host name; at most [`LINE_NAMES`].
fn top_hosts(page: &Page) -> String {
    let mut hosts: Vec<&(String, u64)> = page.link_stats.top_hosts.iter().collect();
    work::add(hosts.len() as u64);
    hosts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    hosts
        .iter()
        .take(LINE_NAMES)
        .map(|(h, n)| format!("{h} {n}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The feeds the head names (`link rel=alternate` of a feed type) with a web address, in
/// document order.
fn feeds(page: &Page) -> String {
    let list: Vec<String> = page
        .links
        .iter()
        .filter_map(|l| {
            work::add(1);
            let alternate = l
                .rel
                .split_ascii_whitespace()
                .any(|w| w.eq_ignore_ascii_case("alternate"));
            let kind = l.media_type.as_deref()?;
            let base = kind.split(';').next().unwrap_or("").trim();
            let feed = FEED_TYPES.iter().any(|t| t.eq_ignore_ascii_case(base));
            if !(alternate && feed) {
                return None;
            }
            // Only a web address, as for the alternates.
            let address = l.web_address()?;
            Some(match l.title.as_deref().filter(|t| !t.trim().is_empty()) {
                Some(t) => format!("{address} ({base}, \"{t}\")"),
                None => format!("{address} ({base})"),
            })
        })
        .collect();
    capped_list(list)
}

/// The pictures by how they are stored, how many distinct pictures the body shows when one
/// stands at several places, the pictures extracted to files and those of them that need
/// vision (spec 19.2), then the decorative ones, tracking pixels and spacers.
fn pictures(doc: &Document, page: &Page) -> String {
    // The stored kinds in a fixed order, each with its words. A part comes from what holds
    // the page: an archive for MHTML, the mail for a mail, never an archive for a mail.
    const KINDS: [(&str, &str); 6] = [
        ("data", "inline"),
        ("part", "from the {}"),
        ("part-missing", "missing from the {}"),
        ("local", "local"),
        ("remote", "remote"),
        ("svg", "inline SVG"),
    ];
    let holder = match doc.source.format {
        FormatId::Mhtml => "archive",
        FormatId::Eml | FormatId::Emlx | FormatId::Mbox => "mail",
        _ => "file that holds the page",
    };
    let mut by: Vec<(String, u64)> = KINDS
        .iter()
        .map(|(_, w)| (w.replace("{}", holder), 0))
        .collect();
    let mut decorative = 0u64;
    for p in &page.pictures {
        work::add(1);
        if !p.decorative.is_empty() {
            decorative += 1;
        }
        match KINDS.iter().position(|(k, _)| *k == p.kind) {
            Some(i) => by[i].1 += 1,
            None => match by[KINDS.len()..].iter_mut().find(|(k, _)| *k == p.kind) {
                Some((_, n)) => *n += 1,
                None => by.push((p.kind.clone(), 1)),
            },
        }
    }
    let mut parts: Vec<String> = Vec::new();
    if !page.pictures.is_empty() {
        let each: Vec<String> = by
            .iter()
            .filter(|(_, n)| *n > 0)
            .map(|(k, n)| format!("{n} {k}"))
            .collect();
        let mut line = format!(
            "{} ({})",
            grouped(page.pictures.len() as u64),
            capped_list(each)
        );
        // One picture drawn at several places (a logo in the header and the footer) is one.
        let (places, distinct) = crate::overview::images(doc);
        if distinct > 0 && distinct < places {
            line.push_str(&format!(", {} distinct", grouped(distinct as u64)));
        }
        parts.push(line);
    }
    // A picture of the file's own, not a picture of a block of the text. "Carried": the file
    // holds its bytes; whether they are written to a file depends on the output folder, which
    // the Overview does not know.
    let (mut extracted, mut vision) = (0u64, 0u64);
    for a in doc.assets.iter().filter(|a| a.shows.is_none()) {
        work::add(1);
        if a.mime.starts_with("image/") {
            extracted += 1;
            if a.needs_vision {
                vision += 1;
            }
        }
    }
    if extracted > 0 {
        let mut line = format!("{} carried", grouped(extracted));
        if vision > 0 {
            let verb = if vision == 1 { "needs" } else { "need" };
            line.push_str(&format!(", {} {verb} vision", grouped(vision)));
        }
        parts.push(line);
    }
    if decorative > 0 {
        parts.push(format!("{} decorative", grouped(decorative)));
    }
    let c = &page.counts;
    if c.tracking_pixels > 0 {
        parts.push(counted(
            c.tracking_pixels,
            "tracking pixel",
            "tracking pixels",
        ));
    }
    if c.spacers > 0 {
        parts.push(counted(c.spacers, "spacer", "spacers"));
    }
    parts.join("; ")
}

fn scripts(page: &Page) -> String {
    let c = &page.counts;
    let handlers = counted(
        c.handlers,
        "event handler attribute",
        "event handler attributes",
    );
    match (c.scripts, c.handlers) {
        (0, 0) => String::new(),
        (0, _) => format!("{handlers}, not run"),
        (n, 0) => format!("{}, not run", grouped(n)),
        (n, _) => format!("{}, not run; {handlers}", grouped(n)),
    }
}

/// The data blocks; the largest listed one named when it is over [`LARGE_DATA_BLOCK`] bytes
/// (a block past the listing's limits is counted, not looked at, so "listed").
fn data_blocks(page: &Page) -> String {
    let c = &page.counts;
    if c.data_blocks == 0 {
        return String::new();
    }
    match &c.largest_data_block {
        Some((name, bytes)) if *bytes > LARGE_DATA_BLOCK => format!(
            "{}; the largest listed, {name} ({} bytes), may hold content a script would show",
            grouped(c.data_blocks),
            grouped(*bytes)
        ),
        _ => grouped(c.data_blocks),
    }
}

/// The custom elements that hold no content in the file (spec 13.6), with their names.
fn custom(page: &Page) -> String {
    let list = &page.counts.custom_elements;
    if list.is_empty() {
        return String::new();
    }
    work::add(list.len() as u64);
    let total = list.iter().map(|(_, n)| *n).fold(0u64, u64::saturating_add);
    let names = capped(list.iter().map(|(n, _)| n.clone()), list.len());
    format!(
        "{} {} no content in the file ({names}); scripts would build it",
        grouped(total),
        if total == 1 { "holds" } else { "hold" }
    )
}
