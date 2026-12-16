// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Overview facts of a web page (spec 19.2): what the `page` facet says, one line each,
//! in a fixed order, each only when it has something to say. Every list is in the facet's
//! order or sorted by a stated key, never in the order of a hash map.

use std::collections::{HashMap, HashSet};

use rezzer_model::{Block, Document, Inline, Page};

use crate::overview::paragraphs;
use crate::{walk, work};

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

/// Adds the page's facts to `out` in this order: Main content, Moved after it, Encoding,
/// Parser, Source address, Canonical address, Saved, Redirect, Published, Modified, Entities,
/// JSON-LD context, Links, Top hosts, Feeds, Pictures, Scripts, Data blocks, Frames,
/// Templates, Custom elements, Source comments, Withheld values.
pub(crate) fn facts(doc: &Document, page: &Page, out: &mut Vec<(String, String)>) {
    let mut put = |label: &str, value: String| {
        if !value.trim().is_empty() {
            out.push((label.to_string(), value));
        }
    };
    let chrome = chrome_section(page);
    put("Main content", main_content(doc, page, chrome));
    put("Moved after it", moved(page));
    put("Encoding", encoding(doc, page));
    put("Parser", parser(page));
    if let Some(su) = page
        .source_url
        .as_ref()
        .filter(|s| !s.url.trim().is_empty())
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
        page.canonical.clone().unwrap_or_default(),
    );
    put("Saved", saved(page));
    put("Redirect", redirect(page));
    put("Published", dates(page, "published"));
    put("Modified", dates(page, "modified"));
    put("Entities", entities(page));
    put("JSON-LD context", contexts(page));
    put("Links", links(page));
    put("Top hosts", top_hosts(page));
    put("Feeds", feeds(page));
    put("Pictures", pictures(page));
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

/// The anchor of the section that holds the moved chrome, when the chrome moved.
fn chrome_section(page: &Page) -> Option<&str> {
    page.landmarks
        .iter()
        .find(|l| l.kind == "outside" && l.moved)
        .and_then(|l| l.section.as_ref())
        .map(|a| a.0.as_str())
}

fn is_chrome(b: &Block, chrome: Option<&str>) -> bool {
    chrome.is_some_and(|c| matches!(b, Block::Section { anchor: Some(a), .. } if a.0 == c))
}

/// The main region with its characters and paragraphs when the chrome moved after it, else
/// the whole page. The paragraphs are those of the body outside the moved chrome: the
/// Overview table sizes only the chrome, which is a section; the main content is not.
fn main_content(doc: &Document, page: &Page, chrome: Option<&str>) -> String {
    let n: usize = doc
        .body
        .iter()
        .filter(|b| !is_chrome(b, chrome))
        .map(|b| paragraphs(std::slice::from_ref(b)))
        .sum();
    let paras = counted(n as u64, "paragraph", "paragraphs");
    let main = page.landmarks.iter().find(|l| l.kind == "main");
    match (chrome, main) {
        (Some(_), Some(m)) => format!(
            "the main region ({}, {paras})",
            counted(m.characters, "character", "characters")
        ),
        // The chrome moved, but the facet holds no main landmark: still the main region, its
        // size in characters unknown.
        (Some(_), None) => format!("the main region ({paras})"),
        (None, _) => format!("the whole page, nothing moved ({paras})"),
    }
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
    let date = s.date.as_deref().or(s.date_written.as_deref());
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

/// The feeds the head names (`link rel=alternate` of a feed type), in document order.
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
            let address = l.resolved.as_deref().unwrap_or(&l.href);
            Some(match l.title.as_deref().filter(|t| !t.trim().is_empty()) {
                Some(t) => format!("{address} ({base}, \"{t}\")"),
                None => format!("{address} ({base})"),
            })
        })
        .collect();
    capped_list(list)
}

/// The pictures by how they are stored, then the decorative ones, tracking pixels and
/// spacers.
fn pictures(page: &Page) -> String {
    // The stored kinds in a fixed order, each with its words.
    const KINDS: [(&str, &str); 6] = [
        ("data", "inline"),
        ("part", "from the archive"),
        ("part-missing", "missing from the archive"),
        ("local", "local"),
        ("remote", "remote"),
        ("svg", "inline SVG"),
    ];
    let mut by: Vec<(String, u64)> = KINDS.iter().map(|(_, w)| ((*w).to_string(), 0)).collect();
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
        parts.push(format!(
            "{} ({})",
            grouped(page.pictures.len() as u64),
            capped_list(each)
        ));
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

/// The data blocks; the largest named when it is over [`LARGE_DATA_BLOCK`] bytes.
fn data_blocks(page: &Page) -> String {
    let c = &page.counts;
    if c.data_blocks == 0 {
        return String::new();
    }
    match &c.largest_data_block {
        Some((name, bytes)) if *bytes > LARGE_DATA_BLOCK => format!(
            "{}; the largest, {name} ({} bytes), may hold content a script would show",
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

/// The form fields of the main content, by the rule of the renderer's description (a field
/// whose mark stands in the moved chrome is left out, and so is a field without a mark whose
/// form has marks only in the chrome); every field when the chrome did not move.
pub(crate) fn main_fields(doc: &Document) -> usize {
    let fields = &doc.facets.fields;
    let Some(chrome) = doc.facets.page.as_ref().and_then(chrome_section) else {
        return fields.len();
    };
    let mut main: HashSet<&str> = HashSet::new();
    let mut in_chrome: HashSet<&str> = HashSet::new();
    for top in &doc.body {
        let set = if is_chrome(top, Some(chrome)) {
            &mut in_chrome
        } else {
            &mut main
        };
        walk::blocks(std::slice::from_ref(top), |b| {
            walk::block_inlines(b, |list| {
                for i in list {
                    work::add(1);
                    if let Inline::AnchorMark { anchor } = i
                        && anchor.0.starts_with("field:")
                    {
                        set.insert(anchor.0.as_str());
                    }
                }
            });
            true
        });
    }
    let main_forms: HashSet<&str> = main.iter().filter_map(|a| form_of(a)).collect();
    let chrome_forms: HashSet<&str> = in_chrome
        .iter()
        .filter_map(|a| form_of(a))
        .filter(|f| !main_forms.contains(f))
        .collect();
    fields
        .iter()
        .filter(|f| {
            let a = f.anchor.0.as_str();
            if in_chrome.contains(a) {
                return false;
            }
            main.contains(a) || form_of(a).is_none_or(|k| !chrome_forms.contains(k))
        })
        .count()
}

/// The form of a field anchor of a web page: `field:<prefix>form<k>/` of
/// `field:<prefix>form<k>/<name>`; `None` for a field outside any form.
fn form_of(anchor: &str) -> Option<&str> {
    let slash = anchor.find('/')?;
    let head = &anchor[..slash];
    let k = head.rfind("form")?;
    let digits = &head[k + 4..];
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then(|| &anchor[..=slash])
}
