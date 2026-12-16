// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Data tables of the neutral walk.
//!
//! A table is read through frames like every other container: `table`, its row groups
//! (`thead`, `tbody`, `tfoot`), `tr`, `td` and `th` (cells are flow containers), and its
//! `caption` (inline only). Each cell keeps its blocks until the table ends; only then are
//! they flattened to inlines with a line break between blocks ([`flatten`]), or read again as
//! flow when the table is page layout (the `layout` module decides).
//!
//! Spans follow the HTML standard: `colspan` 0, a value that is not a number and a negative
//! value are 1; `rowspan` 0 runs to the end of the row group; a value that is not a number is
//! 1; larger values are clamped to [`crate::Caps::max_col_span`] and
//! [`crate::Caps::max_row_span`] as a browser does; every row span ends at the end of its row
//! group. The first `thead` is shown first and the first `tfoot` last, as CSS shows them; the
//! other row groups stay in document order.
//!
//! Hidden content is never shown. A hidden cell keeps its slot as an empty cell (same spans),
//! so the cells after it stay in their columns. A row with no shown cell (a hidden row, a row
//! of hidden cells, a row with no cells) is left out, and a cell above that spans across it
//! spans one row less; when one of its cells spans into a later row, it is kept as a row of
//! empty cells instead, so the cells below stay in their columns.
//!
//! Ids never cross the table: the table's own id is [`HTable::id`]; a row's id goes to the
//! start of its first cell, an id between cells or rows to the start of the next cell, and an
//! id after the last cell to its end. Text a table holds outside its cells (XHTML, which has
//! no foster parenting) is shown before the table, where HTML parsing puts it.
//!
//! A `data` element inside a cell of a data table is the cell's sort key: its value is not
//! written into the cell (the visible text is the content), and a key that differs from the
//! cell's text (white space, the no-break space included, does not count) is counted per
//! column in [`HTable::sort_keys`]. In a layout table it is written
//! as in flow. A `data-sort-value` on an element inside a cell (MediaWiki's sort templates put
//! it on a `span`) is a sort key the same way; the cell's own `data-sort-value` comes first,
//! then the first of these in the cell.
//!
//! A data table inside a cell of a data table is flattened into the cell: its caption, then
//! its cells joined with " / " and its rows with "; " (R18); its other facts (description,
//! header rows, header column, sort keys) are left out and counted.
//!
//! The grid is never built: column positions come from the runs of slots that row spans hold
//! ([`Occupancy`]), a few map steps per cell, so the work is linear in the cells (up to a log
//! factor) whatever the spans say. When a cell's span runs into a slot a cell above still
//! holds (a table model error in the HTML standard), the spans stay as written (a consumer
//! places them as the HTML model does), and the facts that need columns (sort keys, header
//! column) are left out for that table instead of guessed.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use super::inline::{collapse, plain, same_text};
use super::layout::{self, CellShape, Chunks, Seq, TableMarks};
use super::rope::{CellText, ISeq, Inls, LCell, Lazy};
use super::{Close, HBlock, HInline, Kind, Mode, Walker, shows_nothing};
use crate::page_ids::PageIds;
use crate::{LandmarkKind, NodeId, Ns, Tree, work};

/// A data table.
#[derive(Debug, Clone, PartialEq)]
pub struct HTable {
    pub caption: Option<Vec<HInline>>,
    /// The first rows that are header rows: the rows of the first `thead`, else the leading
    /// rows whose cells are all `th`.
    pub header_rows: usize,
    /// The rows with their cells in order. A consumer places each cell in the first slot of
    /// its row that no cell above still holds, as the HTML table model does.
    pub rows: Vec<Vec<HCell>>,
    /// Every row after the header rows starts with a shown `th` or a cell with `scope="row"`
    /// (a header cell spanning rows down starts the rows it covers).
    pub header_column: bool,
    /// Per grid column, the shown cells whose sort key (`data-sort-value` on the cell, else
    /// the first `value` of a `data` element or `data-sort-value` of an element in it)
    /// differs from their text. Sorted by column.
    pub sort_keys: Vec<(usize, u64)>,
    /// The `summary` attribute and the text of the elements `aria-describedby` names.
    pub description: Option<String>,
    pub id: Option<String>,
}

/// A cell of a [`HTable`].
#[derive(Debug, Clone, PartialEq)]
pub struct HCell {
    pub inlines: Vec<HInline>,
    pub row_span: u32,
    pub col_span: u32,
    /// A `th`.
    pub header: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Section {
    Head,
    Body,
    Foot,
}

/// A cell while its table is read.
pub(super) struct CellBuild {
    /// Its blocks, linked in the walk's [`Chunks`].
    pub(super) seq: Seq,
    /// The chunks of blocks read in this cell itself (not those of tables unwrapped in it):
    /// the ones that may hold marked `data` values.
    pub(super) own: Vec<usize>,
    /// `data` values read in it: when 0, no chunk needs resolving.
    values: u32,
    pub(super) shape: CellShape,
    /// `data-sort-value` is set on it.
    sort_attr: bool,
    /// Below the depth cap: the containers opened up to it ([`Walker::list_in_cell`]).
    pub(super) framers: u32,
    header: bool,
    row_scope: bool,
    /// 0: to the end of the row group.
    row_span: u32,
    col_span: u32,
    hidden: bool,
    sort_key: Option<String>,
}

impl CellBuild {
    /// Its first column heads the row: a shown header cell.
    fn heads_row(&self) -> bool {
        !self.hidden && (self.header || self.row_scope)
    }
}

/// A row while its table is read. `node` is `None` for the row that cells straight in a table
/// or row group form (XHTML).
pub(super) struct RowBuild {
    node: Option<NodeId>,
    hidden: bool,
    pub(super) cells: Vec<CellBuild>,
}

impl RowBuild {
    pub(super) fn new(node: NodeId) -> RowBuild {
        RowBuild {
            node: Some(node),
            hidden: false,
            cells: Vec::new(),
        }
    }
}

/// A row group while its table is read.
pub(super) struct GroupBuild {
    section: Section,
    rows: Vec<RowBuild>,
    /// The group that rows straight in the table form (no row group element).
    implicit: bool,
}

impl GroupBuild {
    pub(super) fn new(local: &str) -> GroupBuild {
        GroupBuild {
            section: match local {
                "thead" => Section::Head,
                "tfoot" => Section::Foot,
                _ => Section::Body,
            },
            rows: Vec::new(),
            implicit: false,
        }
    }

    pub(super) fn push_row(&mut self, row: RowBuild) {
        self.rows.push(row);
    }

    /// A cell straight in the group: it joins the row such cells form.
    pub(super) fn loose_cell(&mut self, cell: CellBuild) {
        match self.rows.last_mut() {
            Some(r) if r.node.is_none() => r.cells.push(cell),
            _ => self.rows.push(RowBuild {
                node: None,
                hidden: false,
                cells: vec![cell],
            }),
        }
    }

    /// The last row is the hidden row `parent`.
    fn in_hidden_row(&self, parent: Option<NodeId>) -> bool {
        self.rows
            .last()
            .is_some_and(|r| r.hidden && r.node.is_some() && r.node == parent)
    }

    /// A hidden cell: into the hidden row it belongs to (its parent in the page), else as a
    /// loose cell when it sits straight in the group (`own` is the group's element).
    fn hidden_cell(&mut self, cell: CellBuild, parent: Option<NodeId>, own: Option<NodeId>) {
        if self.in_hidden_row(parent) {
            if let Some(r) = self.rows.last_mut() {
                r.cells.push(cell);
            }
        } else if own.is_some() && own == parent {
            self.loose_cell(cell);
        }
    }
}

/// A table while it is read.
pub(super) struct TableBuild {
    id: Option<String>,
    description: Option<String>,
    marks: TableMarks,
    pub(super) caption: Option<Vec<HInline>>,
    /// Content outside the cells: shown before the table.
    before: Vec<HBlock>,
    pub(super) groups: Vec<GroupBuild>,
    /// Ids with no cell yet: they go to the start of the next cell.
    ids: Vec<String>,
}

impl TableBuild {
    pub(super) fn new(
        id: Option<String>,
        description: Option<String>,
        marks: TableMarks,
    ) -> TableBuild {
        TableBuild {
            id,
            description,
            marks,
            caption: None,
            before: Vec::new(),
            groups: Vec::new(),
            ids: Vec::new(),
        }
    }

    /// The group of the rows straight in the table: the last group while it is one, else a
    /// new one.
    pub(super) fn direct(&mut self) -> &mut GroupBuild {
        if !self.groups.last().is_some_and(|g| g.implicit) {
            self.groups.push(GroupBuild {
                section: Section::Body,
                rows: Vec::new(),
                implicit: true,
            });
        }
        let last = self.groups.len() - 1;
        &mut self.groups[last]
    }
}

/// A number by the HTML rules for parsing non-negative integers: leading white space, an
/// optional `+`, digits; anything after the digits is ignored. Digits past `u64` saturate (a
/// huge span is clamped, never read as 1). `None` without a digit or below 0.
fn span_number(v: Option<&str>) -> Option<u64> {
    let v = v?.trim_start_matches([' ', '\t', '\n', '\r', '\x0c']);
    let (neg, rest) = match v.as_bytes().first() {
        Some(b'-') => (true, &v[1..]),
        Some(b'+') => (false, &v[1..]),
        _ => (false, v),
    };
    let mut n: u64 = 0;
    let mut any = false;
    for d in rest.bytes().take_while(u8::is_ascii_digit) {
        any = true;
        n = n.saturating_mul(10).saturating_add(u64::from(d - b'0'));
    }
    (any && !(neg && n > 0)).then_some(n)
}

/// `colspan`: 1 when it is missing, not a number or 0; at most `max`.
fn col_span(v: Option<&str>, max: u32) -> u32 {
    match span_number(v) {
        None | Some(0) => 1,
        Some(n) => u32::try_from(n.min(u64::from(max.max(1)))).unwrap_or(1),
    }
}

/// `rowspan`: 1 when it is missing or not a number; 0 (to the end of the row group) stays;
/// at most `max`.
fn row_span(v: Option<&str>, max: u32) -> u32 {
    match span_number(v) {
        None => 1,
        Some(0) => 0,
        Some(n) => u32::try_from(n.min(u64::from(max.max(1)))).unwrap_or(1),
    }
}

/// Blocks a table holds outside its cells: paragraphs of ids only give their ids, the rest is
/// shown before the table. Returns how many blocks moved before it.
fn route(blocks: Vec<HBlock>, before: &mut Vec<HBlock>, ids: &mut Vec<String>) -> u32 {
    let mut moved = 0u32;
    for b in blocks {
        match b {
            HBlock::Paragraph { inlines, id, .. }
                if inlines.iter().all(|i| matches!(i, HInline::Id(_))) =>
            {
                ids.extend(id);
                ids.extend(inlines.into_iter().filter_map(|i| match i {
                    HInline::Id(v) => Some(v),
                    _ => None,
                }));
            }
            b => {
                moved = moved.saturating_add(1);
                before.push(b);
            }
        }
    }
    moved
}

/// The text of the elements `aria-describedby` names, read once per walk, and the page's ids.
pub(super) struct Descriptions {
    page: Rc<PageIds>,
    /// The text of each target read, `None` when it was too long for the budget left then.
    texts: BTreeMap<NodeId, Option<String>>,
    /// The flat tree the targets are read in, each host assigned once.
    flat: super::shadow::Flat,
    /// Bytes descriptions may still copy: the page's own text, so many tables naming one
    /// large element cannot copy it again and again.
    budget: usize,
    pub(super) left_out: u32,
}

impl Descriptions {
    /// Some element of the document tree has this id.
    pub(super) fn has_id(&self, id: &str) -> bool {
        self.page.get(None, id).is_some()
    }

    pub(super) fn new(page: Rc<PageIds>) -> Descriptions {
        let budget = page.text_bytes();
        Descriptions {
            page,
            texts: BTreeMap::new(),
            flat: super::shadow::Flat::shared(),
            budget,
            left_out: 0,
        }
    }
}

/// The text of an element, white space folded; what never shows as text left out (scripts,
/// styles, raw text, see [`super::shadow::flat_text`]). `None` when it holds more than `max`
/// bytes: the read stops there.
pub(super) fn node_text(
    tree: &Tree,
    id: NodeId,
    flat: &mut super::shadow::Flat,
    max: usize,
) -> Option<String> {
    super::shadow::flat_text(tree, id, flat, max)
}

impl Walker<'_> {
    /// The description of a table: its `summary`, then the text of each element its
    /// `aria-describedby` names (each once, missing ones skipped).
    pub(super) fn table_description(&mut self, table: NodeId) -> Option<String> {
        let tree = self.tree;
        let mut parts: Vec<String> = Vec::new();
        if let Some(s) = tree
            .attr(table, "summary")
            .map(collapse)
            .filter(|s| !s.is_empty())
        {
            parts.push(s);
        }
        if let Some(d) = self.described(table) {
            parts.push(d);
        }
        (!parts.is_empty()).then(|| parts.join(" "))
    }

    /// The text of each element the `aria-describedby` of `node` names (each once, missing
    /// and empty ones skipped), joined with spaces; within what the descriptions of the page
    /// may still copy (see [`Descriptions`]).
    pub(super) fn described(&mut self, node: NodeId) -> Option<String> {
        let tree = self.tree;
        let refs = tree.attr(node, "aria-describedby")?;
        // An id names an element of the tree the table is in.
        let root = tree.tree_root(node);
        let d = self.descriptions();
        let mut parts: Vec<String> = Vec::new();
        let mut seen = BTreeSet::new();
        let mut cut = false;
        for r in refs.split_ascii_whitespace() {
            work::add(1);
            if !seen.insert(r) {
                continue;
            }
            let Some(n) = d.page.get(root, r) else {
                continue;
            };
            let flat = &mut d.flat;
            // A text longer than the budget left is never copied, and the budget only
            // shrinks: its read stops there, and it stays too long for later tables.
            let budget = d.budget;
            let text = d
                .texts
                .entry(n)
                .or_insert_with(|| node_text(tree, n, flat, budget));
            let Some(text) = text.as_ref().filter(|t| t.len() <= d.budget) else {
                cut = true;
                continue;
            };
            if text.is_empty() {
                continue;
            }
            d.budget -= text.len();
            parts.push(text.clone());
        }
        if cut {
            d.left_out = d.left_out.saturating_add(1);
        }
        (!parts.is_empty()).then(|| parts.join(" "))
    }

    /// A cell's facts from its element.
    fn cell_build(&self, id: NodeId, local: &str, hidden: bool) -> CellBuild {
        let tree = self.tree;
        let sort_attr = !hidden && tree.attr(id, "data-sort-value").is_some();
        CellBuild {
            seq: Seq::default(),
            own: Vec::new(),
            values: 0,
            shape: CellShape {
                marked: local == "th"
                    || tree.attr(id, "scope").is_some()
                    || tree.attr(id, "headers").is_some(),
                ..CellShape::default()
            },
            sort_attr,
            framers: self.flat_framers.last().copied().unwrap_or(0),
            header: local == "th",
            row_scope: tree
                .attr(id, "scope")
                .is_some_and(|s| s.trim().eq_ignore_ascii_case("row")),
            row_span: row_span(tree.attr(id, "rowspan"), self.spans.1),
            col_span: col_span(tree.attr(id, "colspan"), self.spans.0),
            hidden,
            sort_key: if hidden {
                None
            } else {
                tree.attr(id, "data-sort-value").map(str::to_owned)
            },
        }
    }

    /// Opens a cell: the ids waiting in the table go to its start, content the table holds
    /// outside its cells goes before the table.
    pub(super) fn open_cell(&mut self, id: NodeId, local: &str) -> Option<Close> {
        self.flush_end();
        let t = self
            .frames
            .iter()
            .rposition(|f| matches!(f.kind, Kind::Table(_)));
        let mut ids = Vec::new();
        if let Some(t) = t {
            let mut stray = Vec::new();
            for f in &mut self.frames[t..] {
                stray.append(&mut f.blocks);
            }
            if let Kind::Table(b) = &mut self.frames[t].kind {
                let b = &mut **b;
                let moved = route(stray, &mut b.before, &mut b.ids);
                self.table_stray = self.table_stray.saturating_add(moved);
                ids = std::mem::take(&mut b.ids);
            }
        }
        let cell = self.cell_build(id, local, false);
        let close = self.push_frame(id, Kind::Cell(cell));
        self.open_cells = self.open_cells.saturating_add(1);
        for v in ids {
            self.top().inl.push(HInline::Id(v));
        }
        close
    }

    /// A hidden `tr`, `td` or `th`: a hidden row is recorded, so its cells can keep their
    /// slots; a hidden cell keeps its slot as an empty cell.
    pub(super) fn hidden_table_part(&mut self, id: NodeId) {
        let tree = self.tree;
        let Some(e) = tree.element(id) else {
            return;
        };
        if e.ns != Ns::Html || self.mode() != Mode::Flow {
            return;
        }
        let local = e.local.as_str();
        let parent = tree.lifted.get(&id).copied().or_else(|| tree.parent(id));
        match local {
            "tr" => {
                let row = RowBuild {
                    node: Some(id),
                    hidden: true,
                    cells: Vec::new(),
                };
                let f = self.top();
                if f.node != parent {
                    return;
                }
                match &mut f.kind {
                    Kind::Table(t) => t.direct().push_row(row),
                    Kind::Group(g) => g.push_row(row),
                    _ => {}
                }
            }
            "td" | "th" => {
                let cell = self.cell_build(id, local, true);
                let f = self.top();
                let own = f.node;
                match &mut f.kind {
                    Kind::Row(r) if own == parent => r.cells.push(cell),
                    Kind::Group(g) => g.hidden_cell(cell, parent, own),
                    Kind::Table(t) => {
                        let in_row = t
                            .groups
                            .last()
                            .is_some_and(|g| g.implicit && g.in_hidden_row(parent));
                        if in_row || own == parent {
                            t.direct().hidden_cell(cell, parent, own);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// A heading or a `form` element: the cell it is in (the nearest, inside its table)
    /// holds block structure. Read from the element, not its block, so the depth cap (which
    /// reads a heading as a paragraph) does not change the decision.
    pub(super) fn mark_cell(&mut self, heading: bool) {
        for f in self.frames.iter_mut().rev() {
            work::add(1);
            match &mut f.kind {
                Kind::Cell(c) => {
                    if heading {
                        c.shape.heading = true;
                    } else {
                        c.shape.form = true;
                    }
                    return;
                }
                Kind::Table(_)
                | Kind::Group(_)
                | Kind::Row(_)
                | Kind::TableCaption
                | Kind::Root => return,
                _ => {}
            }
        }
    }

    /// A `data` element with a value inside a table cell: the value is the cell's sort key
    /// (when it has none), not text of the cell. False outside a cell.
    pub(super) fn data_in_cell(&mut self, value: &str) -> bool {
        for f in self.frames.iter_mut().rev() {
            work::add(1);
            match &mut f.kind {
                Kind::Cell(c) => {
                    if c.sort_key.is_none() {
                        c.sort_key = Some(value.to_owned());
                    }
                    c.values = c.values.saturating_add(1);
                    return true;
                }
                Kind::Table(_)
                | Kind::Group(_)
                | Kind::Row(_)
                | Kind::TableCaption
                | Kind::Root => return false,
                _ => {}
            }
        }
        false
    }

    /// A `data-sort-value` on a shown element inside a table cell (not the cell itself): the
    /// cell's sort key when it has none yet, as a `data` value is. MediaWiki's sort templates
    /// put it on a `span` in the cell. The nearest open cell takes it; outside a cell it says
    /// nothing. The value stays an attribute: no text changes.
    pub(super) fn sort_value_in_cell(&mut self, value: &str) {
        for f in self.frames.iter_mut().rev() {
            work::add(1);
            match &mut f.kind {
                Kind::Cell(c) => {
                    if c.sort_key.is_none() {
                        c.sort_key = Some(value.to_owned());
                        c.sort_attr = true;
                    }
                    return;
                }
                Kind::Table(_)
                | Kind::Group(_)
                | Kind::Row(_)
                | Kind::TableCaption
                | Kind::Root => return,
                _ => {}
            }
        }
    }
}

/// The slots that row spans hold, for one row group: maximal runs of held columns, and the
/// cells holding them with the row where each ends. Spans never overlap here: a span that
/// would is a table model error, and positions stop being read then.
#[derive(Default)]
struct Occupancy {
    /// Maximal runs of held columns: start to end.
    runs: BTreeMap<u64, u64>,
    /// The cells: start column to end column, whether the cell heads its rows, and the kept
    /// row of the table it starts in.
    cells: BTreeMap<u64, (u64, bool, usize)>,
    /// The row where cells stop holding their slots, to their start columns.
    ends: BTreeMap<usize, Vec<u64>>,
}

impl Occupancy {
    /// Frees the slots of cells that end at row `row`.
    fn expire(&mut self, row: usize) {
        while let Some(entry) = self.ends.first_entry() {
            if *entry.key() > row {
                break;
            }
            for s in entry.remove() {
                work::add(1);
                if let Some((e, _, _)) = self.cells.remove(&s) {
                    self.unrun(s, e);
                }
            }
        }
    }

    fn unrun(&mut self, s: u64, e: u64) {
        let Some((&rs, &re)) = self.runs.range(..=s).next_back() else {
            return;
        };
        self.runs.remove(&rs);
        if rs < s {
            self.runs.insert(rs, s);
        }
        if e < re {
            self.runs.insert(e, re);
        }
    }

    /// Holds `[s, e)` until row `end`.
    fn hold(&mut self, s: u64, e: u64, end: usize, heads: (bool, usize)) {
        work::add(1);
        self.cells.insert(s, (e, heads.0, heads.1));
        self.ends.entry(end).or_default().push(s);
        let mut start = s;
        let mut stop = e;
        if let Some((&rs, &re)) = self.runs.range(..s).next_back()
            && re == s
        {
            self.runs.remove(&rs);
            start = rs;
        }
        if let Some(re) = self.runs.remove(&e) {
            stop = re;
        }
        self.runs.insert(start, stop);
    }

    /// The first free column from `x`.
    fn free_from(&self, x: u64) -> u64 {
        match self.runs.range(..=x).next_back() {
            Some((_, &re)) if re > x => re,
            _ => x,
        }
    }

    /// The first held column after free column `x`.
    fn next_held(&self, x: u64) -> Option<u64> {
        self.runs.range(x..).next().map(|(&s, _)| s)
    }

    /// Whether the cell holding column 0 heads its rows, and the kept row it starts in.
    fn heads_column_0(&self) -> (bool, usize) {
        self.cells.get(&0).map_or((false, 0), |c| (c.1, c.2))
    }
}

/// A cell with its place.
struct Placed {
    cell: CellBuild,
    row_span: u32,
    x: u64,
}

/// Places the cells of one row group and adds its kept rows to `rows`, with per kept row
/// whether its first column holds a header cell and the kept row that cell starts in
/// (`heads`). `unsure`: a span ran into a held
/// slot (from then on positions are not read).
fn place_group(
    g: GroupBuild,
    rows: &mut Vec<Vec<Placed>>,
    heads: &mut Vec<(bool, usize)>,
    unsure: &mut bool,
) {
    let n = g.rows.len();
    let reach = |i: usize, c: &CellBuild| -> usize {
        if c.row_span == 0 {
            n - i
        } else {
            (c.row_span as usize).min(n - i)
        }
    };
    // A row with no shown cell is left out, unless a cell of it spans into a later row.
    let keep: Vec<bool> = g
        .rows
        .iter()
        .enumerate()
        .map(|(i, r)| {
            work::add(1);
            r.cells.iter().any(|c| !c.hidden || reach(i, c) > 1)
        })
        .collect();
    let mut kept_before = Vec::with_capacity(n + 1);
    kept_before.push(0usize);
    for &k in &keep {
        let last = kept_before.last().copied().unwrap_or(0);
        kept_before.push(last + usize::from(k));
    }
    let mut occ = Occupancy::default();
    for (i, row) in g.rows.into_iter().enumerate() {
        occ.expire(i);
        let mut cur = 0u64;
        // The kept row this row becomes (a row with a cell spanning down is always kept).
        let at = rows.len();
        let mut first: Option<(bool, usize)> = None;
        let mut held: Vec<(u64, u64, usize, (bool, usize))> = Vec::new();
        let mut placed = Vec::with_capacity(row.cells.len());
        for cell in row.cells {
            work::add(1);
            let r = reach(i, &cell).max(1);
            let mut x = 0;
            if !*unsure {
                x = occ.free_from(cur);
                let end = x.saturating_add(u64::from(cell.col_span));
                if occ.next_held(x).is_some_and(|s| s < end) {
                    *unsure = true;
                }
                cur = end;
                if x == 0 {
                    first = Some((cell.heads_row(), at));
                }
                if r > 1 {
                    held.push((x, end, i + r, (cell.heads_row(), at)));
                }
            }
            // Rows left out between do not count.
            let row_span = (kept_before[i + r] - kept_before[i]).max(1);
            placed.push(Placed {
                row_span: u32::try_from(row_span).unwrap_or(u32::MAX),
                cell,
                x,
            });
        }
        let head = first.unwrap_or_else(|| occ.heads_column_0());
        if !*unsure {
            for (s, e, end, h) in held {
                occ.hold(s, e, end, h);
            }
        }
        if keep[i] {
            rows.push(placed);
            heads.push(head);
        }
    }
}

/// The blocks an empty table (no kept row) leaves: its caption as a paragraph with its id, or
/// its ids alone.
fn empty_table(id: Option<String>, caption: Option<Vec<HInline>>, ids: Vec<String>) -> Vec<HBlock> {
    let mut inlines = caption.unwrap_or_default();
    inlines.extend(ids.into_iter().map(HInline::Id));
    if inlines.iter().any(|i| !matches!(i, HInline::Id(_))) {
        return vec![HBlock::Paragraph {
            inlines,
            role: None,
            id,
        }];
    }
    let all: Vec<HInline> = id.map(HInline::Id).into_iter().chain(inlines).collect();
    if all.is_empty() {
        return Vec::new();
    }
    vec![HBlock::Paragraph {
        inlines: all,
        role: None,
        id: None,
    }]
}

/// What ending a table gives its container.
pub(super) enum Out {
    /// Blocks: a data table with what goes before it, or what an empty table leaves.
    Blocks(Vec<HBlock>),
    /// The content of a layout table, read as flow.
    Layout(Seq),
}

/// What ending a table found besides its blocks.
#[derive(Default)]
pub(super) struct TableFacts {
    /// Cell spans overlap: the header column and sort keys were not read (data tables only).
    pub(super) model_error: bool,
    /// Blocks outside the cells moved before the table.
    pub(super) stray: u32,
    /// Unwrapped as layout by the evidence of its cells (not by its role).
    pub(super) layout: bool,
    /// Tables whose facts were left out: this one (unwrapped) and those flattened in it.
    pub(super) left_out: u32,
    /// Data tables flattened into its cells.
    pub(super) nested: u32,
    /// Marked `data` values written or left out.
    pub(super) values: u32,
    /// Regions flattened into its cells (they are counted as landmarks read in place).
    pub(super) regions: u32,
    /// The `main` regions among them.
    pub(super) mains: u32,
    /// `main` regions flattened into its cells that show nothing: not counted above.
    pub(super) empty_mains: u32,
}

/// Where a table ends: inside a table cell (a data table is then kept lazy, it may be
/// flattened), and whether the walk was stopped.
#[derive(Clone, Copy)]
pub(super) struct Ending {
    pub(super) in_cell: bool,
    pub(super) stopped: bool,
}

/// Ends a table: what it gives its container, in order, and its facts. `stray`: the blocks
/// the table frame holds outside its cells.
pub(super) fn finish(
    mut t: TableBuild,
    stray: Vec<HBlock>,
    chunks: &mut Chunks,
    inls: &mut Inls,
    at: Ending,
) -> (Out, TableFacts) {
    let Ending { in_cell, stopped } = at;
    let mut ids = std::mem::take(&mut t.ids);
    let moved = route(stray, &mut t.before, &mut ids);
    let mut out = std::mem::take(&mut t.before);
    // The data marks and the block structure, read on every cell (hidden ones and those of
    // rows left out too: a mark is what the page wrote).
    let mut marked = t.marks.data || t.caption.is_some();
    let mut structure = false;
    for g in &t.groups {
        marked |= g.section == Section::Head;
        for c in g.rows.iter().flat_map(|r| r.cells.iter()) {
            work::add(1);
            marked |= c.shape.marked;
            structure |= !c.hidden && c.shape.structure();
        }
    }
    // As CSS shows them (CSS 2.1, 17.2): the first thead first, the first tfoot last; other
    // row groups, later theads and tfoots too, in document order.
    let mut groups = t.groups;
    let head = groups
        .iter()
        .position(|g| g.section == Section::Head)
        .map(|i| groups.remove(i));
    let has_head = head.is_some();
    let feet = groups
        .iter()
        .position(|g| g.section == Section::Foot)
        .map(|i| groups.remove(i));
    let body = groups;
    let mut rows: Vec<Vec<Placed>> = Vec::new();
    let mut heads: Vec<(bool, usize)> = Vec::new();
    let mut unsure = false;
    let mut head_rows = 0;
    for (k, g) in head.into_iter().chain(body).chain(feet).enumerate() {
        let before = rows.len();
        place_group(g, &mut rows, &mut heads, &mut unsure);
        if k == 0 && has_head {
            head_rows = rows.len() - before;
        }
    }
    // A caption with no text gives no caption; its ids go to the start of the first cell.
    let mut caption_ids: Vec<String> = Vec::new();
    let caption = match t.caption {
        Some(c) if c.iter().any(|i| !matches!(i, HInline::Id(_))) => Some(c),
        Some(c) => {
            caption_ids.extend(c.into_iter().filter_map(|i| match i {
                HInline::Id(v) => Some(v),
                _ => None,
            }));
            None
        }
        None => None,
    };
    let mut facts = TableFacts {
        stray: moved,
        ..TableFacts::default()
    };
    if rows.is_empty() {
        caption_ids.append(&mut ids);
        out.extend(empty_table(t.id, caption, caption_ids));
        return (Out::Blocks(out), facts);
    }
    let header_rows = if head_rows > 0 {
        head_rows
    } else {
        rows.iter()
            .take_while(|r| !r.is_empty() && r.iter().all(|p| p.cell.header))
            .count()
    };
    // A header cell of a header row that spans into the body does not start the body rows.
    let header_column = !unsure
        && rows.len() > header_rows
        && heads[header_rows..]
            .iter()
            .all(|&(h, from)| h && from >= header_rows);
    // The real width: the column after the last one a cell starts in. A span past it covers
    // columns no cell starts in, so it ends there (only the last cell of a row can reach it,
    // so no cell moves).
    let width = rows
        .iter()
        .flatten()
        .map(|p| p.x.saturating_add(1))
        .max()
        .unwrap_or(1);
    // Page layout (spec 9.2 and the revision note): by its role, else with no data mark by
    // the block structure of a cell or by having one row or one column (positions are known
    // only without a table model error).
    let one_row = rows.len() == 1;
    let by_cells = !marked && (structure || one_row || (!unsure && width == 1));
    // A stopped walk flattens nothing more: the table is read like a layout table, its
    // content kept as it is (the walk reports that it stopped).
    if t.marks.presentation || by_cells || stopped {
        facts.layout = by_cells && !t.marks.presentation && !stopped;
        let mut left = !stopped && (t.description.is_some() || header_rows > 0 || header_column);
        let mut lead: Vec<String> = t.id.into_iter().collect();
        lead.append(&mut caption_ids);
        let mut content = Seq::default();
        if let Some(c) = caption {
            chunks.push(
                &mut content,
                vec![HBlock::Paragraph {
                    inlines: c,
                    role: None,
                    id: None,
                }],
            );
        }
        for row in rows {
            // Cells of one row that each hold at most one block: one paragraph when they
            // hold only inlines (R18). Read in place, so this is a few steps per cell.
            let small = one_row && row.iter().all(|p| p.cell.seq.len <= 1);
            let mut taken: Vec<Vec<HBlock>> = Vec::new();
            for p in row {
                work::add(1);
                let c = p.cell;
                if c.hidden {
                    continue;
                }
                if c.sort_attr
                    && let Some(key) = &c.sort_key
                    && !same_text(key, &chunks.text(&c.seq))
                {
                    left = true;
                }
                if c.values > 0 {
                    for &n in &c.own {
                        facts.values = facts
                            .values
                            .saturating_add(layout::resolve(chunks.chunk_mut(n)));
                    }
                }
                if small {
                    taken.push(chunks.take(c.seq));
                } else {
                    chunks.join(&mut content, c.seq);
                }
            }
            if small {
                match layout::one_paragraph(taken) {
                    Ok(blocks) => {
                        chunks.push(&mut content, blocks);
                    }
                    Err(cells) => {
                        for blocks in cells {
                            chunks.push(&mut content, blocks);
                        }
                    }
                }
            }
        }
        layout::place_ids(chunks, &mut content, lead, ids);
        facts.left_out = u32::from(left && !stopped);
        let mut seq = Seq::default();
        chunks.push(&mut seq, out);
        chunks.join(&mut seq, content);
        return (Out::Layout(seq), facts);
    }
    facts.model_error = unsure;
    let mut flat = Flat::default();
    let mut sort: BTreeMap<usize, u64> = BTreeMap::new();
    let last = rows.len() - 1;
    let mut out_rows: Vec<Vec<LCell>> = Vec::with_capacity(rows.len());
    for (r, row) in rows.into_iter().enumerate() {
        let n = row.len();
        let mut cells = Vec::with_capacity(n);
        for (c, p) in row.into_iter().enumerate() {
            work::add(1);
            let mut seq = if p.cell.hidden {
                ISeq::default()
            } else {
                let blocks = chunks.take(p.cell.seq);
                flatten(blocks, inls, &mut flat)
            };
            if !unsure
                && let Some(key) = &p.cell.sort_key
                && !same_text(key, &inls.text(&seq))
            {
                *sort
                    .entry(usize::try_from(p.x).unwrap_or(usize::MAX))
                    .or_default() += 1;
            }
            if r == 0 && c == 0 && !caption_ids.is_empty() {
                let first: Vec<HInline> = std::mem::take(&mut caption_ids)
                    .into_iter()
                    .map(HInline::Id)
                    .collect();
                inls.push_front(&mut seq, first);
            }
            if r == last && c + 1 == n {
                let end: Vec<HInline> = std::mem::take(&mut ids)
                    .into_iter()
                    .map(HInline::Id)
                    .collect();
                inls.push(&mut seq, end);
            }
            let col_span = if unsure {
                p.cell.col_span
            } else {
                let room = width.saturating_sub(p.x).max(1);
                u32::try_from(u64::from(p.cell.col_span).min(room)).unwrap_or(p.cell.col_span)
            };
            cells.push(LCell {
                seq,
                x: p.x,
                row_span: p.row_span,
                col_span,
                header: p.cell.header,
            });
        }
        out_rows.push(cells);
    }
    facts.nested = flat.nested;
    facts.left_out = flat.left_out;
    facts.regions = flat.regions;
    facts.mains = flat.mains;
    facts.empty_mains = flat.empty_mains;
    facts.values = flat.values;
    let table = Lazy {
        caption,
        header_rows,
        rows: out_rows,
        header_column,
        sort_keys: sort.into_iter().collect(),
        description: t.description,
        id: t.id,
    };
    // Inside a cell it may still be flattened into an outer data table: kept, not built.
    out.push(if in_cell {
        inls.keep(table)
    } else {
        HBlock::Table(inls.build(table))
    });
    (Out::Blocks(out), facts)
}

/// What flattening cells found: data tables flattened, those of them whose facts were left
/// out, and marked `data` values left out.
#[derive(Default)]
struct Flat {
    nested: u32,
    left_out: u32,
    values: u32,
    /// Regions flattened with their cell, and the `main` ones among them.
    regions: u32,
    mains: u32,
    /// `main` regions that show nothing ([`shows_nothing`]): an id alone does not make a main.
    empty_mains: u32,
}

/// Adds the inlines of one block to a cell's text. Marked `data` values are left out: in a
/// data table they are sort keys.
fn push_part(cell: &mut CellText, inls: &mut Inls, part: Vec<HInline>, flat: &mut Flat) {
    let (part, taken) = layout::strip(part);
    flat.values = flat.values.saturating_add(taken);
    cell.part(inls, part);
}

/// A cell's blocks as text, a line break between blocks; a data table inside it is
/// flattened by [`Inls::flatten_lazy`].
fn flatten(blocks: Vec<HBlock>, inls: &mut Inls, flat: &mut Flat) -> ISeq {
    let mut cell = CellText::new();
    for b in blocks {
        push_block(&mut cell, inls, b, flat);
    }
    cell.done(inls)
}

fn ids_of(id: Option<String>) -> Vec<HInline> {
    id.into_iter().map(HInline::Id).collect()
}

fn push_block(cell: &mut CellText, inls: &mut Inls, b: HBlock, flat: &mut Flat) {
    work::add(1);
    match b {
        HBlock::Heading { inlines, id, .. } | HBlock::Paragraph { inlines, id, .. } => {
            let mut part = ids_of(id);
            part.extend(inlines);
            push_part(cell, inls, part, flat);
        }
        HBlock::Math {
            latex,
            text,
            display,
            fallback,
        } => {
            // A display formula in a cell stands in its line.
            let part = vec![HInline::Math {
                latex,
                text,
                display,
                fallback,
            }];
            push_part(cell, inls, part, flat);
        }
        HBlock::List {
            ordered,
            start,
            numbers,
            items,
            id,
        } => {
            push_part(cell, inls, ids_of(id), flat);
            let first = i64::from(start.unwrap_or(1));
            for (k, item) in items.into_iter().enumerate() {
                let mut seq = flatten(item, inls, flat);
                if ordered {
                    let n = numbers
                        .as_ref()
                        .and_then(|v| v.get(k).copied())
                        .unwrap_or_else(|| {
                            first.saturating_add(i64::try_from(k).unwrap_or(i64::MAX))
                        });
                    inls.push_front(&mut seq, vec![plain(&format!("{n}. "))]);
                }
                cell.rope(inls, seq);
            }
        }
        HBlock::Region {
            kind, blocks, id, ..
        } => {
            // The cell's text holds the region's: it is a landmark read in place. A region that
            // shows nothing (only ids) reads as without them: no landmark, an empty main.
            if shows_nothing(&blocks) {
                if kind == LandmarkKind::Main {
                    flat.empty_mains = flat.empty_mains.saturating_add(1);
                }
            } else {
                flat.regions = flat.regions.saturating_add(1);
                if kind == LandmarkKind::Main {
                    flat.mains = flat.mains.saturating_add(1);
                }
            }
            push_part(cell, inls, ids_of(id), flat);
            for b in blocks {
                push_block(cell, inls, b, flat);
            }
        }
        HBlock::Quote { blocks, id, .. }
        | HBlock::Aside { blocks, id }
        | HBlock::Note { blocks, id, .. } => {
            push_part(cell, inls, ids_of(id), flat);
            for b in blocks {
                push_block(cell, inls, b, flat);
            }
        }
        HBlock::Code { text, id, .. } => {
            let mut part = ids_of(id);
            for (k, line) in text.lines().enumerate() {
                if k > 0 {
                    part.push(HInline::Break);
                }
                if !line.is_empty() {
                    part.push(HInline::Text {
                        text: line.to_owned(),
                        em: false,
                        strong: false,
                        strike: false,
                        code: true,
                    });
                }
            }
            push_part(cell, inls, part, flat);
        }
        HBlock::Rule => {}
        HBlock::Details {
            summary,
            blocks,
            id,
            ..
        } => {
            let mut part = ids_of(id);
            part.extend(summary);
            push_part(cell, inls, part, flat);
            for b in blocks {
                push_block(cell, inls, b, flat);
            }
        }
        HBlock::Figure {
            blocks,
            caption,
            id,
        } => {
            push_part(cell, inls, ids_of(id), flat);
            for b in blocks {
                push_block(cell, inls, b, flat);
            }
            push_part(cell, inls, caption, flat);
        }
        HBlock::Table(t) => {
            flat.nested = flat.nested.saturating_add(1);
            let lazy = match inls.take_lazy(&t) {
                Some(l) => l,
                // A built table (none is built inside a cell; kept for safety).
                None => lazy_of(t, inls),
            };
            flat.left_out = flat.left_out.saturating_add(u32::from(lazy.has_facts()));
            let seq = inls.flatten_lazy(lazy);
            cell.rope(inls, seq);
        }
    }
}

/// A built table as a lazy one.
fn lazy_of(t: HTable, inls: &mut Inls) -> Lazy {
    let rows = t
        .rows
        .into_iter()
        .map(|r| {
            let mut x = 0u64;
            r.into_iter()
                .map(|c| {
                    let mut seq = ISeq::default();
                    inls.push(&mut seq, c.inlines);
                    let at = x;
                    x = x.saturating_add(u64::from(c.col_span.max(1)));
                    LCell {
                        seq,
                        x: at,
                        row_span: c.row_span,
                        col_span: c.col_span,
                        header: c.header,
                    }
                })
                .collect()
        })
        .collect();
    Lazy {
        caption: t.caption,
        header_rows: t.header_rows,
        rows,
        header_column: t.header_column,
        sort_keys: t.sort_keys,
        description: t.description,
        id: t.id,
    }
}
