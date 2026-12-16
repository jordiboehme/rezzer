// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Layout tables of the neutral walk (spec 9.2 and the revision note).
//!
//! A table is page layout only on positive evidence: `role="presentation"` or `"none"`; or no
//! data mark (`caption`, `thead`, `th`, `scope`, `headers`, `summary`, `role="table"` or
//! `"grid"`) and a cell that holds a heading, a nested table, a form, or a list next to other
//! blocks; or no data mark and only one row or only one column. A layout table is unwrapped:
//! its content is read as flow again, row by row, cell by cell, in the order the table shows
//! its rows. A one-row table whose cells hold only inlines keeps them in one paragraph, cells
//! joined by a space (R18). Ids stay where they are and hidden cells stay hidden.
//!
//! The decision is made when the table ends, from facts its cells collected while they were
//! read (block kinds, a form, a nested table), so it costs a few steps per cell. Unwrapped
//! content is never copied again by an outer table: a cell keeps its blocks as linked chunks
//! ([`Chunks`]), and an unwrapped table links its cells' chunks into its container cell in a
//! few steps, however deep layout tables nest.
//!
//! A `data` value inside a cell is a sort key in a data table and text in flow (B3b), and
//! which one is known only when the table ends. So the walk writes it by the flow rule into a
//! marked link ([`value_mark`]): a data table drops the marked text when it flattens its cells
//! ([`strip`]), a layout table turns it into plain text ([`resolve`]).

use super::inline::{append, plain};
use super::{HBlock, HInline};
use crate::{NodeId, work};

/// The `href` of the link that holds the text of a `data` value inside a table cell until its
/// table decides. A parsed page never holds a NUL in an attribute value (the HTML parser
/// turns it into U+FFFD, and the XML parser rejects it), so no link of the page has it.
const VALUE_HREF: &str = "\u{0}data-value";

/// The text of a `data` value inside a cell, marked until its table decides.
pub(super) fn value_mark(text: HInline) -> HInline {
    HInline::Link {
        href: VALUE_HREF.to_owned(),
        title: None,
        rel: Vec::new(),
        inlines: vec![text],
        note: None,
    }
}

pub(super) fn is_mark(i: &HInline) -> bool {
    matches!(i, HInline::Link { href, title: None, .. } if href == VALUE_HREF)
}

/// Inlines with each marked value written as plain text (`keep`) or left out; text around a
/// mark joins as it would have joined without it. Returns how many marks it took.
fn rebuild(items: Vec<HInline>, keep: bool) -> (Vec<HInline>, u32) {
    let mut out: Vec<HInline> = Vec::with_capacity(items.len());
    let mut taken = 0u32;
    let mut join = false;
    // A space after a dropped value that the text before it could not take: it goes before
    // the next content, after the ids between (where the walk puts it without the value).
    let mut carry: Option<HInline> = None;
    for i in items {
        work::add(1);
        if let Some(c) = carry.take() {
            if matches!(i, HInline::Id(_)) {
                carry = Some(c);
            } else if !matches!(i, HInline::Break) {
                append(&mut out, c);
            }
        }
        if join && !keep {
            // After a dropped value: white space the walk wrote because of the value goes
            // where it would have gone without it.
            settle_space(&mut out, Some(&i));
        }
        match i {
            HInline::Link {
                href,
                title,
                rel,
                inlines,
                note,
            } => {
                if href == VALUE_HREF && title.is_none() {
                    taken = taken.saturating_add(1);
                    if keep {
                        for j in inlines {
                            append(&mut out, j);
                        }
                    }
                    join = true;
                    continue;
                }
                let (inlines, n) = rebuild(inlines, keep);
                taken = taken.saturating_add(n);
                if inlines.iter().all(|i| matches!(i, HInline::Id(_))) {
                    // A link that held only the value: as the walk does for a link with no
                    // content, its ids stay in place and no link is made.
                    out.extend(inlines);
                } else {
                    out.push(HInline::Link {
                        href,
                        title,
                        rel,
                        inlines,
                        note,
                    });
                }
            }
            HInline::Text {
                mut text,
                em,
                strong,
                strike,
                code,
            } if join && !keep && text.starts_with(' ') => {
                // A space before the next text: at the end of the last text before the value
                // when that has the same marks (ids between stay after it), and never doubled.
                // With no content before it on its line, it is never shown.
                match out.iter_mut().rev().find(|i| !matches!(i, HInline::Id(_))) {
                    Some(HInline::Text {
                        text: before,
                        em: e,
                        strong: s,
                        strike: k,
                        code: c,
                    }) => {
                        if before.ends_with(' ') {
                            text.remove(0);
                        } else if (*e, *s, *k, *c) == (em, strong, strike, code) {
                            before.push(' ');
                            text.remove(0);
                        } else if text == " " {
                            carry = Some(HInline::Text {
                                text,
                                em,
                                strong,
                                strike,
                                code,
                            });
                            join = false;
                            continue;
                        }
                    }
                    None | Some(HInline::Break) => {
                        text.remove(0);
                    }
                    Some(_) => {}
                }
                if !text.is_empty() {
                    append(
                        &mut out,
                        HInline::Text {
                            text,
                            em,
                            strong,
                            strike,
                            code,
                        },
                    );
                }
            }
            other if join => append(&mut out, other),
            other => out.push(other),
        }
        join = false;
    }
    if join && !keep {
        settle_space(&mut out, None);
    }
    (out, taken)
}

/// After a dropped value, before `next` (`None`: the end): a space the walk wrote before the
/// value, at the end of the last text, is dropped when a line break or the end follows, as
/// white space there is never shown.
fn settle_space(out: &mut [HInline], next: Option<&HInline>) {
    if !matches!(next, None | Some(HInline::Break)) {
        return;
    }
    if let Some(HInline::Text { text, .. }) =
        out.iter_mut().rev().find(|i| !matches!(i, HInline::Id(_)))
        && text.ends_with(' ')
    {
        text.pop();
    }
}

/// Inlines with the marked values left out (a data table: the value is the cell's sort key).
/// Returns how many marks it took.
pub(super) fn strip(items: Vec<HInline>) -> (Vec<HInline>, u32) {
    if !items.iter().any(holds_mark) {
        return (items, 0);
    }
    rebuild(items, false)
}

fn holds_mark(i: &HInline) -> bool {
    match i {
        HInline::Link { inlines, .. } => is_mark(i) || inlines.iter().any(holds_mark),
        _ => false,
    }
}

/// Writes the marked values in blocks as plain text (a layout table: the content is flow).
/// Tables inside are already decided and are not entered. Returns how many marks it took.
pub(super) fn resolve(blocks: &mut [HBlock]) -> u32 {
    let mut taken = 0u32;
    let mut stack: Vec<&mut HBlock> = blocks.iter_mut().collect();
    let mut fix = |items: &mut Vec<HInline>| {
        if items.iter().any(holds_mark) {
            let (out, n) = rebuild(std::mem::take(items), true);
            *items = out;
            taken = taken.saturating_add(n);
        }
    };
    while let Some(b) = stack.pop() {
        work::add(1);
        match b {
            HBlock::Heading { inlines, .. } | HBlock::Paragraph { inlines, .. } => fix(inlines),
            HBlock::List { items, .. } => {
                stack.extend(items.iter_mut().flat_map(|i| i.iter_mut()));
            }
            HBlock::Quote { blocks, .. }
            | HBlock::Aside { blocks, .. }
            | HBlock::Note { blocks, .. }
            | HBlock::Region { blocks, .. } => {
                stack.extend(blocks.iter_mut());
            }
            HBlock::Details {
                summary, blocks, ..
            } => {
                fix(summary);
                stack.extend(blocks.iter_mut());
            }
            HBlock::Figure {
                blocks, caption, ..
            } => {
                fix(caption);
                stack.extend(blocks.iter_mut());
            }
            HBlock::Code { .. } | HBlock::Rule | HBlock::Table(_) | HBlock::Math { .. } => {}
        }
    }
    taken
}

/// A run of blocks kept as chunks linked in a [`Chunks`] arena: joined and moved in one step.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Seq {
    /// The first and the last chunk; `None` when empty. Empty chunks are never linked.
    ends: Option<(usize, usize)>,
    /// The blocks it holds.
    pub(super) len: usize,
}

struct Chunk {
    blocks: Vec<HBlock>,
    next: Option<usize>,
}

/// The chunks of the cells of one walk.
#[derive(Default)]
pub(super) struct Chunks {
    items: Vec<Chunk>,
}

impl Chunks {
    /// Adds blocks at the end of `seq`; returns the chunk that holds them (`None` when there
    /// are none).
    pub(super) fn push(&mut self, seq: &mut Seq, blocks: Vec<HBlock>) -> Option<usize> {
        if blocks.is_empty() {
            return None;
        }
        work::add(1);
        let n = self.items.len();
        seq.len = seq.len.saturating_add(blocks.len());
        self.items.push(Chunk { blocks, next: None });
        self.join(
            seq,
            Seq {
                ends: Some((n, n)),
                len: 0,
            },
        );
        Some(n)
    }

    /// Adds blocks at the start of `seq`.
    fn push_front(&mut self, seq: &mut Seq, blocks: Vec<HBlock>) {
        let mut front = Seq::default();
        self.push(&mut front, blocks);
        self.join(&mut front, *seq);
        *seq = front;
    }

    /// Links `b` after `a`.
    pub(super) fn join(&mut self, a: &mut Seq, b: Seq) {
        work::add(1);
        a.len = a.len.saturating_add(b.len);
        let Some((bh, bt)) = b.ends else {
            return;
        };
        a.ends = Some(match a.ends {
            None => (bh, bt),
            Some((ah, at)) => {
                self.items[at].next = Some(bh);
                (ah, bt)
            }
        });
    }

    /// The blocks of a chunk.
    pub(super) fn chunk_mut(&mut self, n: usize) -> &mut Vec<HBlock> {
        &mut self.items[n].blocks
    }

    fn first_mut(&mut self, seq: &Seq) -> Option<&mut HBlock> {
        let (h, _) = seq.ends?;
        self.items[h].blocks.first_mut()
    }

    fn last_mut(&mut self, seq: &Seq) -> Option<&mut HBlock> {
        let (_, t) = seq.ends?;
        self.items[t].blocks.last_mut()
    }

    /// The blocks of `seq`, in order.
    pub(super) fn take(&mut self, seq: Seq) -> Vec<HBlock> {
        let mut out = Vec::with_capacity(seq.len);
        let mut at = seq.ends.map(|e| e.0);
        let last = seq.ends.map(|e| e.1);
        while let Some(n) = at {
            work::add(1);
            out.append(&mut self.items[n].blocks);
            at = if Some(n) == last {
                None
            } else {
                self.items[n].next
            };
        }
        out
    }

    /// The blocks of `seq`, in order, read in place.
    fn each(&self, seq: &Seq, f: &mut dyn FnMut(&HBlock)) {
        let mut at = seq.ends.map(|e| e.0);
        let last = seq.ends.map(|e| e.1);
        while let Some(n) = at {
            for b in &self.items[n].blocks {
                work::add(1);
                f(b);
            }
            at = if Some(n) == last {
                None
            } else {
                self.items[n].next
            };
        }
    }

    /// The text of the blocks of `seq` (marked values left out), for a sort key check.
    pub(super) fn text(&self, seq: &Seq) -> String {
        let mut out = String::new();
        self.each(seq, &mut |b| {
            let mut stack = vec![b];
            while let Some(b) = stack.pop() {
                work::add(1);
                match b {
                    HBlock::Heading { inlines, .. } | HBlock::Paragraph { inlines, .. } => {
                        push_text(&mut out, inlines);
                    }
                    HBlock::List { items, .. } => {
                        stack.extend(items.iter().rev().flat_map(|i| i.iter().rev()));
                    }
                    HBlock::Quote { blocks, .. }
                    | HBlock::Aside { blocks, .. }
                    | HBlock::Note { blocks, .. }
                    | HBlock::Region { blocks, .. } => {
                        stack.extend(blocks.iter().rev());
                    }
                    HBlock::Details {
                        summary, blocks, ..
                    } => {
                        push_text(&mut out, summary);
                        stack.extend(blocks.iter().rev());
                    }
                    HBlock::Figure {
                        blocks, caption, ..
                    } => {
                        stack.extend(blocks.iter().rev());
                        push_text(&mut out, caption);
                    }
                    HBlock::Code { text, .. } => {
                        out.push(' ');
                        out.push_str(text);
                    }
                    HBlock::Math { latex, text, .. } => {
                        out.push(' ');
                        out.push_str(latex.as_deref().unwrap_or(text));
                    }
                    HBlock::Rule | HBlock::Table(_) => {}
                }
            }
        });
        out
    }
}

fn push_text(out: &mut String, items: &[HInline]) {
    out.push(' ');
    for i in items {
        work::add(1);
        match i {
            HInline::Text { text, .. } => out.push_str(text),
            HInline::Link { inlines, .. } if !is_mark(i) => push_text(out, inlines),
            HInline::Break => out.push(' '),
            _ => {}
        }
    }
}

/// What makes a cell's content block structure a data cell does not hold.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct CellShape {
    /// A `th`, or a cell with `scope` or `headers`.
    pub(super) marked: bool,
    pub(super) heading: bool,
    /// A list element (`ul`, `ol`, `menu`, `dir`, `dl`) straight in the cell. Read from the
    /// element, so the depth cap (which reads its items as paragraphs) does not change it.
    pub(super) list: bool,
    /// The list element straight in the cell that has not ended yet: blocks emitted while
    /// it is open are its items.
    pub(super) in_list: Option<NodeId>,
    /// Below the depth cap: the paragraph being read when the list ended is its last item.
    pub(super) list_tail: bool,
    pub(super) form: bool,
    /// A table ended inside it (data or layout).
    pub(super) table: bool,
    /// Blocks besides its lists and their items (paragraphs of ids only not counted), the
    /// blocks of unwrapped tables included.
    pub(super) others: usize,
}

impl CellShape {
    /// Notes a block emitted straight into the cell.
    pub(super) fn note(&mut self, b: &HBlock) {
        let ids_only = matches!(b, HBlock::Paragraph { inlines, id: None, .. }
            if inlines.iter().all(|i| matches!(i, HInline::Id(_))));
        let tail = std::mem::take(&mut self.list_tail) && matches!(b, HBlock::Paragraph { .. });
        if self.in_list.is_none() && !tail && !ids_only && !matches!(b, HBlock::List { .. }) {
            self.others = self.others.saturating_add(1);
        }
        match b {
            HBlock::Heading { .. } => self.heading = true,
            HBlock::Table(_) => self.table = true,
            _ => {}
        }
    }

    /// Adds what a region inside the cell noted (the cell's own marks stay).
    pub(super) fn merge(&mut self, o: CellShape) {
        self.heading |= o.heading;
        self.list |= o.list;
        self.form |= o.form;
        self.table |= o.table;
        self.others = self.others.saturating_add(o.others);
        if self.in_list.is_none() {
            self.in_list = o.in_list;
        }
        self.list_tail |= o.list_tail;
    }

    /// Block structure: a heading, a nested table, a form, or a list next to other blocks.
    pub(super) fn structure(&self) -> bool {
        self.heading || self.table || self.form || (self.list && self.others > 0)
    }
}

/// The marks of a `table` element.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct TableMarks {
    /// `role="presentation"` or `"none"`.
    pub(super) presentation: bool,
    /// `summary`, `role="table"` or `"grid"`.
    pub(super) data: bool,
}

impl TableMarks {
    /// `aria`: the table has a global ARIA naming or describing attribute (`aria-label`,
    /// `aria-labelledby`, `aria-describedby`); ARIA then has browsers ignore
    /// `presentation` and `none`, so the table keeps its role.
    pub(super) fn of(role: Option<&str>, summary: bool, aria: bool) -> TableMarks {
        // The first token of `role` is read (a browser takes the first token it knows; a
        // page that starts with an unknown token keeps the table).
        let role = role
            .and_then(|r| r.split_ascii_whitespace().next())
            .map(str::to_ascii_lowercase);
        let role = role.as_deref();
        TableMarks {
            presentation: !aria && matches!(role, Some("presentation" | "none")),
            data: summary || matches!(role, Some("table" | "grid")),
        }
    }
}

/// The paragraph a one-row layout table gives when every cell holds at most one paragraph:
/// the cells' inlines joined by a space between cells with content. The first paragraph
/// keeps its id and role; the id of a later one goes before its inlines. The cells back
/// unchanged when a cell holds anything else or fewer than two cells hold a block.
pub(super) fn one_paragraph(cells: Vec<Vec<HBlock>>) -> Result<Vec<HBlock>, Vec<Vec<HBlock>>> {
    let inline_only = cells
        .iter()
        .all(|c| c.len() <= 1 && c.iter().all(|b| matches!(b, HBlock::Paragraph { .. })));
    let with_blocks = cells.iter().filter(|c| !c.is_empty()).count();
    if !inline_only || with_blocks < 2 {
        return Err(cells);
    }
    let mut out: Vec<HInline> = Vec::new();
    let mut first: Option<(Option<&'static str>, Option<String>)> = None;
    let mut content = false;
    for b in cells.into_iter().flatten() {
        let HBlock::Paragraph { inlines, role, id } = b else {
            continue;
        };
        let mut part: Vec<HInline> = Vec::new();
        if first.is_none() {
            first = Some((role, id));
        } else {
            part.extend(id.map(HInline::Id));
        }
        part.extend(inlines);
        let has = part
            .iter()
            .any(|i| !matches!(i, HInline::Id(_) | HInline::Break));
        if has && content {
            append(&mut out, plain(" "));
        }
        content |= has;
        for i in part {
            work::add(1);
            append(&mut out, i);
        }
    }
    let (role, id) = first.unwrap_or_default();
    Ok(vec![HBlock::Paragraph {
        inlines: out,
        role,
        id,
    }])
}

/// Puts ids at the start (`lead`) and the end (`tail`) of unwrapped content: into its first
/// or last paragraph, else into a paragraph of their own, so no id crosses a block.
pub(super) fn place_ids(chunks: &mut Chunks, seq: &mut Seq, lead: Vec<String>, tail: Vec<String>) {
    if !lead.is_empty() {
        let ids: Vec<HInline> = lead.into_iter().map(HInline::Id).collect();
        match chunks.first_mut(seq) {
            Some(HBlock::Paragraph { inlines, .. }) => {
                work::add(inlines.len() as u64);
                inlines.splice(0..0, ids);
            }
            _ => chunks.push_front(seq, vec![ids_paragraph(ids)]),
        }
    }
    if !tail.is_empty() {
        let ids: Vec<HInline> = tail.into_iter().map(HInline::Id).collect();
        match chunks.last_mut(seq) {
            Some(HBlock::Paragraph { inlines, .. }) => inlines.extend(ids),
            _ => {
                chunks.push(seq, vec![ids_paragraph(ids)]);
            }
        }
    }
}

fn ids_paragraph(inlines: Vec<HInline>) -> HBlock {
    HBlock::Paragraph {
        inlines,
        role: None,
        id: None,
    }
}
