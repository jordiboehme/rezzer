// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Notes the page marks (spec 15, R34): a marked note a marked reference points at becomes a
//! Markdown footnote, as the Markdown reader writes them: `Inline::FootnoteRef { id }` at each
//! reference and, at the end of the body, a `Footnotes` section of definitions anchored
//! `fn:<anchor_prefix><label>`.
//!
//! Three steps, so every note's text ends in exactly one place:
//!
//! 1. [`plan`], before the mapping: the notes the walk marked ([`HBlock::Note`]) and the
//!    references ([`NoteMark::Ref`]) are collected, each reference's fragment is looked up
//!    as a link's is (the first element with the id, as written, then percent-decoded), and
//!    every note a reference names gets a label: its id when that is a valid label no earlier
//!    note took (compared with the case folded, as Markdown compares labels), else
//!    `note-<n>`. A reference can point forward, so this runs over the whole body first. The
//!    plan keeps each reference's label by its address, so the mapping writes it with no
//!    second lookup and no clock reading.
//! 2. The mapping (`map`): a named note becomes a footnote section where it stands; a note no
//!    reference names reads as the element it is (an `aside` as an aside, any other element in
//!    place); a reference becomes a footnote reference (its text too when it says more than a
//!    marker); a back link inside a footnote that points at a reference is left out. A
//!    reference that names no such note stays a link and is counted.
//! 3. [`lift`], after the chrome step: the footnote sections a reference in the output names
//!    move into the trailing `Footnotes` section; one no reference names (a stop or a limit
//!    left it out) stays where it stands, and a reference whose definition is not in the
//!    output is written as the page's marker. A list that held moved ones (an endnote list)
//!    gives a count line when each of its items held only its moved note; else every item
//!    keeps its place, and an item whose note moved points at it.
//!
//! A note inside a table, a heading, a caption, another note or below the depth cap is read in
//! place by the walk: its references stay links. Class names never mark notes, so Wikipedia's
//! references stay links and its list stays a list.

use std::collections::{BTreeMap, BTreeSet};

use htmlparts::{Base, HBlock, HInline, NodeId, NoteMark, Tree, needs_base, resolve_checked_with};
use rezzer_model::text::percent_decode;
use rezzer_model::{Anchor, Block, Inline, SectionKind};

use crate::LINK_TIME_EVERY;
use crate::finish::{each_block, each_line};
use crate::links::{IdTargets, element_part, page_fragment};
use crate::work;

/// The title of the trailing section of definitions, as the Markdown reader names it (the
/// renderer's splitter finds the definitions by it).
pub(crate) const FOOTNOTES: &str = "Footnotes";

/// The reserved anchor the `Footnotes` section carries until the final pass gives it its slug.
/// It tells the pass that the section is the reader's own, placed at the end: never the page's
/// first heading, and never the place of an id before it.
pub(crate) const SECTION_ANCHOR: &str = "notes:footnotes";

/// The longest note id kept as a label. Reason: note ids are short (`fn1`, `note-12`,
/// `cite_note-Smith2004-3`); 64 bytes keeps them and keeps a label short in every reference.
pub const MAX_LABEL_BYTES: usize = 64;

/// The nesting a footnote's content is mapped at: it stands in its definition section inside
/// the trailing `Footnotes` section, two levels below the body.
pub(crate) const FOOTNOTE_DEPTH: usize = 2;

/// The words a reference may show and still be only a marker, which the footnote reference
/// replaces. Reason: markers are a number, a letter or a sign (`1`, `[12]`, `a`, `*`, `†`);
/// 8 characters without white space keeps the longest of them (`[1234]`) and keeps any
/// reference that says a word or two (`see Kant`).
pub const MAX_MARKER_CHARS: usize = 8;

/// What [`plan`] decided.
#[derive(Debug, Default)]
pub(crate) struct Plan {
    /// The label of each note a reference names, by its element.
    pub(crate) labels: BTreeMap<NodeId, String>,
    /// The label each reference names, by its address as written: the mapping writes a
    /// reference from it, with no second lookup and no clock reading of its own (the plan
    /// paid both), so a reference the plan resolved is always written as one.
    pub(crate) ref_labels: BTreeMap<String, String>,
    /// The ids of the references that name such a note: back links to them are left out.
    pub(crate) ref_ids: BTreeSet<String>,
    /// The time ran out while the references were looked up: no note is labelled, every
    /// reference stays a link.
    pub(crate) stopped: bool,
    /// References looked up so far, for the clock ([`LINK_TIME_EVERY`]).
    looked_up: u64,
}

/// The pieces of the walk the plan visits.
enum Item<'a> {
    Block(&'a HBlock),
    Line(&'a [HInline]),
}

/// The element a note reference's address names in this page: its fragment, as a link's is
/// read (the address resolved against the base, the same document, the element part of the
/// fragment, the first element with that id as written, then percent-decoded). `None` for an
/// address into another document or one whose base is not known.
fn target(
    href: &str,
    base: Option<&Base>,
    unknown_base: Option<&str>,
    targets: &IdTargets,
) -> Option<NodeId> {
    targets.node_of(&fragment(href, base, unknown_base)?)
}

/// The element part of the fragment of an address into this page, as the link pass reads it.
fn fragment(href: &str, base: Option<&Base>, unknown_base: Option<&str>) -> Option<String> {
    if unknown_base.is_some_and(|sc| needs_base(sc, href)) {
        return None;
    }
    let resolved = resolve_checked_with(base, href).ok()?;
    let f = page_fragment(&resolved, base)?;
    Some(element_part(f).to_string())
}

/// True when a back link's address names one of the references in `ref_ids`.
pub(crate) fn names_a_reference(
    href: &str,
    base: Option<&Base>,
    unknown_base: Option<&str>,
    ref_ids: &BTreeSet<String>,
) -> bool {
    let Some(f) = fragment(href, base, unknown_base) else {
        return false;
    };
    ref_ids.contains(&f) || (f.contains('%') && ref_ids.contains(&percent_decode(&f)))
}

/// True when a note id can be a label as it is: the renderer writes it unchanged, the anchor
/// pass does not cut it.
fn valid_label(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_LABEL_BYTES
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// Finds the notes and the references of the walk's blocks, and labels each note a reference
/// names (see the module). No label is one of `taken` (the caller's
/// [`crate::BodyState::note_labels`]: `<anchor_prefix><label>`, case folded), so two bodies or
/// a body and the footnotes around it never share a label. `tick` is read at the first
/// reference and every [`LINK_TIME_EVERY`] after it, as the link pass reads it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn plan(
    blocks: &[HBlock],
    tree: &Tree,
    base: Option<&Base>,
    unknown_base: Option<&str>,
    targets: &IdTargets,
    taken: &BTreeSet<String>,
    prefix: &str,
    tick: &mut dyn FnMut() -> bool,
) -> Plan {
    let free = |folded: &str| taken.is_empty() || !taken.contains(&format!("{prefix}{folded}"));
    let mut out = Plan::default();
    // The notes in page order, and the set of them for the lookups.
    let mut notes: Vec<NodeId> = Vec::new();
    let mut is_note: BTreeSet<NodeId> = BTreeSet::new();
    let mut refs: Vec<(&str, Option<&str>)> = Vec::new();
    let mut stack: Vec<Item<'_>> = blocks.iter().rev().map(Item::Block).collect();
    while let Some(item) = stack.pop() {
        work::add(1);
        match item {
            // The order of the references does not matter: each is looked up on its own.
            Item::Line(list) => {
                for i in list {
                    work::add(1);
                    if let HInline::Link {
                        href,
                        inlines,
                        note,
                        ..
                    } = i
                    {
                        if let Some(NoteMark::Ref { id }) = note {
                            refs.push((href, id.as_deref()));
                        }
                        stack.push(Item::Line(inlines));
                    }
                }
            }
            Item::Block(b) => match b {
                HBlock::Heading { inlines, .. } | HBlock::Paragraph { inlines, .. } => {
                    stack.push(Item::Line(inlines));
                }
                HBlock::List { items, .. } => {
                    for item in items.iter().rev() {
                        stack.extend(item.iter().rev().map(Item::Block));
                    }
                }
                HBlock::Quote { blocks, .. }
                | HBlock::Aside { blocks, .. }
                | HBlock::Region { blocks, .. } => {
                    stack.extend(blocks.iter().rev().map(Item::Block));
                }
                // A summary becomes a plain title: a reference there stays text.
                HBlock::Details { blocks, .. } => {
                    stack.extend(blocks.iter().rev().map(Item::Block));
                }
                HBlock::Figure {
                    blocks, caption, ..
                } => {
                    stack.push(Item::Line(caption));
                    stack.extend(blocks.iter().rev().map(Item::Block));
                }
                HBlock::Note { blocks, node, .. } => {
                    if is_note.insert(*node) {
                        notes.push(*node);
                    }
                    stack.extend(blocks.iter().rev().map(Item::Block));
                }
                // A table caption becomes a plain title: a reference there stays text.
                HBlock::Table(t) => {
                    for row in t.rows.iter().rev() {
                        for cell in row.iter().rev() {
                            stack.push(Item::Line(&cell.inlines));
                        }
                    }
                }
                HBlock::Code { .. } | HBlock::Rule | HBlock::Math { .. } => {}
            },
        }
    }
    let mut named: BTreeSet<NodeId> = BTreeSet::new();
    // Each address once: references to one note share it.
    let mut by_href: BTreeMap<&str, Option<NodeId>> = BTreeMap::new();
    for (href, id) in refs {
        work::add(1);
        let node = match by_href.get(href) {
            Some(n) => *n,
            None => {
                if !out.time(tick) {
                    break;
                }
                let n = target(href, base, unknown_base, targets).filter(|n| is_note.contains(n));
                by_href.insert(href, n);
                n
            }
        };
        if let Some(node) = node {
            named.insert(node);
            if let Some(id) = id {
                out.ref_ids.insert(id.to_string());
            }
        }
    }
    if out.stopped {
        // A stopped plan labels nothing: every note stays in place and every reference stays
        // a link, so no note depends on references that were not looked up.
        out.ref_ids.clear();
        return out;
    }
    // Labels in page order: first every note's own id that can be one, then `note-<n>` for
    // the rest, `n` its place among the named notes or the next number no label took. The
    // numbers only grow, so no name is tried twice.
    let named: Vec<NodeId> = notes.into_iter().filter(|n| named.contains(n)).collect();
    // Markdown matches footnote labels with their case folded (CommonMark: Unicode case fold,
    // white space collapsed): `a` and `A` are one label. A valid label is ASCII without white
    // space, so its folded form is its ASCII lowercase.
    let mut used: BTreeSet<String> = BTreeSet::new();
    for node in &named {
        work::add(1);
        if let Some(id) = tree.attr(*node, "id")
            && valid_label(id)
            && free(&id.to_ascii_lowercase())
            && used.insert(id.to_ascii_lowercase())
        {
            out.labels.insert(*node, id.to_string());
        }
    }
    let mut next = 1usize;
    for (k, node) in named.iter().enumerate() {
        if out.labels.contains_key(node) {
            continue;
        }
        let mut n = next.max(k + 1);
        loop {
            work::add(1);
            let name = format!("note-{n}");
            if free(&name) && used.insert(name.clone()) {
                out.labels.insert(*node, name);
                break;
            }
            n += 1;
        }
        next = n + 1;
    }
    for (href, node) in by_href {
        work::add(1);
        if let Some(label) = node.and_then(|n| out.labels.get(&n)) {
            out.ref_labels.insert(href.to_string(), label.clone());
        }
    }
    out
}

impl Plan {
    /// Reads the clock at the first reference and every [`LINK_TIME_EVERY`] after it; false
    /// once it said stop.
    fn time(&mut self, tick: &mut dyn FnMut() -> bool) -> bool {
        if self.stopped {
            return false;
        }
        if self.looked_up.is_multiple_of(LINK_TIME_EVERY) && !tick() {
            self.stopped = true;
            return false;
        }
        self.looked_up += 1;
        true
    }
}

/// True when a reference's content is only a marker (see [`MAX_MARKER_CHARS`]): text and
/// ids, and text that is one short word once brackets are taken off.
pub(crate) fn only_marker(inlines: &[HInline]) -> bool {
    let mut text = String::new();
    for i in inlines {
        work::add(1);
        match i {
            HInline::Text { text: t, .. } => {
                if text.len() > MAX_MARKER_CHARS * 4 {
                    return false;
                }
                text.push_str(t);
            }
            HInline::Id(_) | HInline::Break => {}
            _ => return false,
        }
    }
    let t = text
        .trim()
        .trim_start_matches(['[', '('])
        .trim_end_matches([']', ')'])
        .trim();
    t.chars().count() <= MAX_MARKER_CHARS && !t.chars().any(char::is_whitespace)
}

/// What [`lift`] did besides moving the definitions.
#[derive(Debug, Default)]
pub(crate) struct Lifted {
    /// Items of lists that also held moved notes but held no note of their own: they stay.
    pub(crate) items_kept: u32,
}

/// The label of a footnote definition section.
fn definition_label(b: &Block) -> Option<&str> {
    match b {
        Block::Section {
            title: None,
            anchor: Some(a),
            ..
        } => a.0.strip_prefix("fn:"),
        _ => None,
    }
}

/// True when the blocks hold nothing a reader sees: only paragraphs of marks.
fn holds_nothing(blocks: &[Block]) -> bool {
    blocks.iter().all(|b| match b {
        Block::Paragraph { inlines, .. } => inlines
            .iter()
            .all(|i| matches!(i, Inline::AnchorMark { .. })),
        _ => false,
    })
}

/// The count line that takes the place of a list whose every item was a moved note.
fn count_line(n: usize) -> String {
    crate::plural::count(
        n,
        "note is written as a footnote",
        "notes are written as footnotes",
    )
}

/// The footnote references in `list` and its link texts. Link texts nest at most `MAX_NEST`
/// levels (the mapping writes deeper links as text), which bounds the recursion.
fn refs_in(list: &[Inline], out: &mut BTreeSet<String>) {
    for i in list {
        work::add(1);
        match i {
            Inline::FootnoteRef { id } => {
                out.insert(id.clone());
            }
            Inline::Link { inlines, .. } => refs_in(inlines, out),
            _ => {}
        }
    }
}

/// Writes each footnote reference whose definition is not in `defined` as the page's marker
/// (or nothing, when the reference's own text was kept before it).
fn unpair(list: &mut Vec<Inline>, defined: &BTreeSet<String>, markers: &BTreeMap<String, String>) {
    let mut k = 0;
    while k < list.len() {
        work::add(1);
        match &mut list[k] {
            Inline::FootnoteRef { id } if !defined.contains(id.as_str()) => {
                match markers.get(id.as_str()).filter(|m| !m.is_empty()) {
                    Some(m) => list[k] = Inline::plain(m.clone()),
                    None => {
                        list.remove(k);
                        continue;
                    }
                }
            }
            Inline::Link { inlines, .. } => unpair(inlines, defined, markers),
            _ => {}
        }
        k += 1;
    }
}

/// Moves every footnote definition section into a trailing `Footnotes` section, in output
/// order (see the module for the lists that held them). Two rules hold in the output, whatever
/// a limit or a stop left out: a definition moves only when a reference to it is in the output
/// (else its content stays where it stands), and a reference stays only when its definition,
/// with content, is in the output (else the page's marker, `markers` by the reference's id,
/// takes its place).
pub(crate) fn lift(blocks: &mut Vec<Block>, markers: &BTreeMap<String, String>) -> Lifted {
    let mut facts = Lifted::default();
    let mut refs: BTreeSet<String> = BTreeSet::new();
    let mut defined: BTreeSet<String> = BTreeSet::new();
    each_block(blocks, &mut |b| {
        if let Some(label) = definition_label(b)
            && let Block::Section { blocks: inner, .. } = &*b
            && !inner.is_empty()
            && !holds_nothing(inner)
        {
            defined.insert(label.to_string());
        }
        each_line(b, &mut |list| refs_in(list, &mut refs));
    });
    if refs.iter().any(|r| !defined.contains(r)) {
        each_block(blocks, &mut |b| {
            each_line(b, &mut |list| unpair(list, &defined, markers));
        });
    }
    let keep: BTreeSet<String> = refs.intersection(&defined).cloned().collect();
    let mut defs: Vec<Block> = Vec::new();
    lift_in(blocks, &mut defs, &mut facts, &keep);
    if !defs.is_empty() {
        blocks.push(Block::Section {
            kind: SectionKind::Other,
            title: Some(FOOTNOTES.into()),
            anchor: Some(Anchor(SECTION_ANCHOR.into())),
            blocks: defs,
        });
    }
    facts
}

/// Moves the definitions out of `blocks` into `defs`. The recursion follows the model's
/// nesting, which the mapping keeps within `MAX_NEST` levels (plus the chrome sections).
fn lift_in(
    blocks: &mut Vec<Block>,
    defs: &mut Vec<Block>,
    facts: &mut Lifted,
    keep: &BTreeSet<String>,
) {
    let old = std::mem::take(blocks);
    for mut b in old {
        work::add(1);
        if let Some(label) = definition_label(&b) {
            if keep.contains(label) {
                defs.push(b);
            } else if let Block::Section {
                blocks: mut inner, ..
            } = b
            {
                // No reference to it is in the output: its content stays where it stands.
                lift_in(&mut inner, defs, facts, keep);
                blocks.append(&mut inner);
            }
            continue;
        }
        match &mut b {
            Block::Section { blocks: inner, .. }
            | Block::Quote { blocks: inner, .. }
            | Block::Callout { blocks: inner, .. } => lift_in(inner, defs, facts, keep),
            Block::List { items, anchor, .. } => {
                // The labels moved out of each item, in order.
                let mut moved: Vec<Vec<String>> = Vec::with_capacity(items.len());
                for item in items.iter_mut() {
                    let before = defs.len();
                    lift_in(item, defs, facts, keep);
                    moved.push(
                        defs[before..]
                            .iter()
                            .filter_map(definition_label)
                            .map(str::to_string)
                            .collect(),
                    );
                }
                if moved.iter().all(Vec::is_empty) {
                    blocks.push(b);
                    continue;
                }
                let all = !items.is_empty()
                    && items
                        .iter()
                        .zip(&moved)
                        .all(|(item, m)| !m.is_empty() && holds_nothing(item));
                if all {
                    let mut inlines: Vec<Inline> = items
                        .iter()
                        .flatten()
                        .flat_map(|p| match p {
                            Block::Paragraph { inlines, .. } => inlines.clone(),
                            _ => Vec::new(),
                        })
                        .collect();
                    inlines.push(Inline::plain(count_line(items.len())));
                    blocks.push(Block::Paragraph {
                        inlines,
                        role: None,
                        anchor: anchor.take(),
                    });
                    continue;
                }
                for (item, m) in items.iter_mut().zip(moved) {
                    if m.is_empty() {
                        facts.items_kept = facts.items_kept.saturating_add(1);
                        continue;
                    }
                    let refs = m.into_iter().map(|id| Inline::FootnoteRef { id }).collect();
                    item.push(Block::paragraph(refs));
                }
            }
            _ => {}
        }
        blocks.push(b);
    }
}

/// The anchor of a footnote definition.
pub(crate) fn definition_anchor(prefix: &str, label: &str) -> Anchor {
    Anchor(format!("fn:{prefix}{label}"))
}
