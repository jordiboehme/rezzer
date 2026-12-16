// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Cell text of data tables, kept as linked chunks of inlines while a table may still be
//! flattened into a cell of an outer data table (R18).
//!
//! A data table that ends inside a cell is not built yet: it is kept as a [`Lazy`] table
//! whose cells are [`ISeq`]s, and a placeholder [`HTable`] stands in the cell's blocks. When
//! the outer table is a data table, the inner one is flattened by linking its cells' chunks
//! into the outer cell in a few steps per cell, so each piece of text is copied once however
//! deep data tables nest. When the placeholder leaves cell context (the outer table was page
//! layout), the table is built then, once.

use super::inline::{append, plain};
use super::{HBlock, HCell, HInline, HTable};
use crate::work;

/// Inlines kept as chunks linked in an [`Inls`] arena.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct ISeq {
    /// The first and the last chunk; `None` when empty. Empty chunks are never linked.
    ends: Option<(usize, usize)>,
    /// It holds an inline that is not an id or a line break.
    pub(super) content: bool,
}

struct IChunk {
    inl: Vec<HInline>,
    next: Option<usize>,
}

/// A cell of a [`Lazy`] table.
pub(super) struct LCell {
    pub(super) seq: ISeq,
    /// Its first column in the table grid.
    pub(super) x: u64,
    pub(super) row_span: u32,
    pub(super) col_span: u32,
    pub(super) header: bool,
}

/// A data table that ended inside a cell, not built yet.
pub(super) struct Lazy {
    pub(super) caption: Option<Vec<HInline>>,
    pub(super) header_rows: usize,
    pub(super) rows: Vec<Vec<LCell>>,
    pub(super) header_column: bool,
    pub(super) sort_keys: Vec<(usize, u64)>,
    pub(super) description: Option<String>,
    pub(super) id: Option<String>,
}

impl Lazy {
    /// Facts a flattened table leaves out: description, header rows, header column, keys.
    pub(super) fn has_facts(&self) -> bool {
        self.description.is_some()
            || self.header_rows > 0
            || self.header_column
            || !self.sort_keys.is_empty()
    }
}

/// The inline chunks and the lazy tables of one walk.
#[derive(Default)]
pub(super) struct Inls {
    items: Vec<IChunk>,
    lazies: Vec<Option<Lazy>>,
    /// Lazy tables still waiting to be flattened or built.
    pub(super) waiting: usize,
}

fn has_content(items: &[HInline]) -> bool {
    items
        .iter()
        .any(|i| !matches!(i, HInline::Id(_) | HInline::Break))
}

impl Inls {
    /// Adds inlines at the end of `seq`.
    pub(super) fn push(&mut self, seq: &mut ISeq, inl: Vec<HInline>) {
        if inl.is_empty() {
            return;
        }
        work::add(1);
        let content = has_content(&inl);
        let n = self.items.len();
        self.items.push(IChunk { inl, next: None });
        self.join(
            seq,
            ISeq {
                ends: Some((n, n)),
                content,
            },
        );
    }

    /// Adds inlines at the start of `seq`.
    pub(super) fn push_front(&mut self, seq: &mut ISeq, inl: Vec<HInline>) {
        let mut front = ISeq::default();
        self.push(&mut front, inl);
        self.join(&mut front, *seq);
        *seq = front;
    }

    /// Links `b` after `a`.
    pub(super) fn join(&mut self, a: &mut ISeq, b: ISeq) {
        work::add(1);
        a.content |= b.content;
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

    /// The inlines of `seq`, text joined across chunks as [`append`] joins it.
    pub(super) fn take(&mut self, seq: ISeq) -> Vec<HInline> {
        let mut out: Vec<HInline> = Vec::new();
        let mut at = seq.ends.map(|e| e.0);
        let last = seq.ends.map(|e| e.1);
        while let Some(n) = at {
            let mut chunk = std::mem::take(&mut self.items[n].inl).into_iter();
            if let Some(first) = chunk.next() {
                work::add(1);
                append(&mut out, first);
            }
            work::add(chunk.len() as u64);
            out.extend(chunk);
            at = if Some(n) == last {
                None
            } else {
                self.items[n].next
            };
        }
        out
    }

    /// The text of `seq` (as [`super::inline::text_of`] reads it), for a sort key check.
    pub(super) fn text(&self, seq: &ISeq) -> String {
        let mut out = String::new();
        let mut at = seq.ends.map(|e| e.0);
        let last = seq.ends.map(|e| e.1);
        while let Some(n) = at {
            work::add(1);
            out.push_str(&super::inline::text_of(&self.items[n].inl));
            at = if Some(n) == last {
                None
            } else {
                self.items[n].next
            };
        }
        out
    }

    /// Keeps a lazy table; the placeholder that stands for it in a cell's blocks: a table
    /// with no rows (a built table always has rows) whose `header_rows` is its number.
    pub(super) fn keep(&mut self, t: Lazy) -> HBlock {
        self.lazies.push(Some(t));
        self.waiting = self.waiting.saturating_add(1);
        HBlock::Table(HTable {
            caption: None,
            header_rows: self.lazies.len() - 1,
            rows: Vec::new(),
            header_column: false,
            sort_keys: Vec::new(),
            description: None,
            id: None,
        })
    }

    /// The lazy table a placeholder stands for.
    pub(super) fn take_lazy(&mut self, t: &HTable) -> Option<Lazy> {
        if !t.rows.is_empty() {
            return None;
        }
        let l = self.lazies.get_mut(t.header_rows)?.take()?;
        self.waiting = self.waiting.saturating_sub(1);
        Some(l)
    }

    /// Builds a lazy table.
    pub(super) fn build(&mut self, t: Lazy) -> HTable {
        let rows = t
            .rows
            .into_iter()
            .map(|r| {
                r.into_iter()
                    .map(|c| HCell {
                        inlines: self.take(c.seq),
                        row_span: c.row_span,
                        col_span: c.col_span,
                        header: c.header,
                    })
                    .collect()
            })
            .collect();
        HTable {
            caption: t.caption,
            header_rows: t.header_rows,
            rows,
            header_column: t.header_column,
            sort_keys: t.sort_keys,
            description: t.description,
            id: t.id,
        }
    }

    /// Builds the lazy tables in blocks that leave cell context. Built tables are not
    /// entered: none holds a placeholder.
    pub(super) fn build_in(&mut self, blocks: &mut [HBlock]) {
        if self.waiting == 0 {
            return;
        }
        let mut stack: Vec<&mut HBlock> = blocks.iter_mut().collect();
        while let Some(b) = stack.pop() {
            work::add(1);
            match b {
                HBlock::Table(t) => {
                    if let Some(l) = self.take_lazy(t) {
                        *t = self.build(l);
                    }
                }
                HBlock::List { items, .. } => {
                    stack.extend(items.iter_mut().flat_map(|i| i.iter_mut()));
                }
                HBlock::Quote { blocks, .. }
                | HBlock::Aside { blocks, .. }
                | HBlock::Note { blocks, .. }
                | HBlock::Region { blocks, .. }
                | HBlock::Details { blocks, .. }
                | HBlock::Figure { blocks, .. } => stack.extend(blocks.iter_mut()),
                HBlock::Heading { .. }
                | HBlock::Paragraph { .. }
                | HBlock::Code { .. }
                | HBlock::Rule
                | HBlock::Math { .. } => {}
            }
        }
    }

    /// A lazy table flattened into a cell (R18): its id and caption, then its rows joined
    /// with "; ", a row's cells with " / ". Every cell up to the last one with content in its
    /// row keeps its slot, an empty or hidden one too, so each value stays in its column. A
    /// slot held by a rowspan from above or by the further columns of a colspan is an empty
    /// slot (the spanning cell's text is not repeated): cells are placed by their column.
    /// Linked, not copied: a few steps per cell. Separators are not bracketed: a table
    /// flattened inside a flattened table (three levels) reads with the same `; ` and ` / `.
    pub(super) fn flatten_lazy(&mut self, t: Lazy) -> ISeq {
        let mut out = ISeq::default();
        let mut head: Vec<HInline> = t.id.into_iter().map(HInline::Id).collect();
        if let Some(c) = t.caption {
            for i in c {
                append(&mut head, i);
            }
            head.push(HInline::Break);
        }
        self.push(&mut out, head);
        let mut any_row = false;
        for row in t.rows {
            work::add(1);
            let last = row.iter().rposition(|c| c.seq.content);
            if last.is_some() && any_row {
                self.push(&mut out, vec![plain("; ")]);
            }
            let mut prev = 0;
            for (k, c) in row.into_iter().enumerate() {
                if last.is_some_and(|l| k <= l) {
                    // Slots from the previous cell's column to this one. Cells overlap only
                    // with a table model error: then at least one separator.
                    let n = if k == 0 {
                        c.x
                    } else {
                        c.x.saturating_sub(prev).max(1)
                    };
                    for _ in 0..n {
                        work::add(1);
                        self.push(&mut out, vec![plain(" / ")]);
                    }
                }
                prev = c.x;
                self.join(&mut out, c.seq);
            }
            any_row |= last.is_some();
        }
        out
    }
}

/// A cell's text while its blocks are flattened: a line break between blocks with content,
/// none before the first or after the last (ids stay where they are).
pub(super) struct CellText {
    pub(super) seq: ISeq,
    content: bool,
    /// Ids and line breaks after the last content: kept back until content follows.
    tail: Vec<HInline>,
}

impl CellText {
    pub(super) fn new() -> CellText {
        CellText {
            seq: ISeq::default(),
            content: false,
            tail: Vec::new(),
        }
    }

    /// Adds the inlines of one block (text joined as [`append`] joins it).
    pub(super) fn part(&mut self, inls: &mut Inls, items: Vec<HInline>) {
        let mut part: Vec<HInline> = Vec::with_capacity(items.len());
        for i in items {
            work::add(1);
            append(&mut part, i);
        }
        let Some(last) = part
            .iter()
            .rposition(|i| !matches!(i, HInline::Id(_) | HInline::Break))
        else {
            // No content: ids and breaks wait with the tail.
            self.tail.extend(part);
            return;
        };
        let rest = part.split_off(last + 1);
        self.lead(inls);
        // Breaks before the first content of the cell are dropped.
        if !self.content {
            let first = part
                .iter()
                .position(|i| !matches!(i, HInline::Id(_) | HInline::Break))
                .unwrap_or(0);
            let mut k = 0;
            part.retain(|i| {
                k += 1;
                k > first || !matches!(i, HInline::Break)
            });
        }
        inls.push(&mut self.seq, part);
        self.content = true;
        self.tail = rest;
    }

    /// Adds linked inlines with no leading or trailing line breaks (a flattened table, a list
    /// item).
    pub(super) fn rope(&mut self, inls: &mut Inls, seq: ISeq) {
        if !seq.content {
            let ids = inls.take(seq);
            self.tail.extend(ids);
            return;
        }
        self.lead(inls);
        inls.join(&mut self.seq, seq);
        self.content = true;
    }

    /// Before new content: the kept tail, then a line break when content came before.
    fn lead(&mut self, inls: &mut Inls) {
        let mut tail = std::mem::take(&mut self.tail);
        if self.content {
            tail.push(HInline::Break);
        } else {
            tail.retain(|i| !matches!(i, HInline::Break));
        }
        inls.push(&mut self.seq, tail);
    }

    /// The cell's text: the tail without its line breaks.
    pub(super) fn done(mut self, inls: &mut Inls) -> ISeq {
        let mut tail = std::mem::take(&mut self.tail);
        tail.retain(|i| !matches!(i, HInline::Break));
        inls.push(&mut self.seq, tail);
        self.seq
    }
}
