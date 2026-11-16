// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Tables from grids of drawn rules.

use std::collections::{HashMap, HashSet};

use layoutregions::extract::pairs::Field;
use layoutregions::extract::table::ruled::{
    COLUMN_CUT_WORK, GridPart, RuledIn, boxed_field, column_cuts, edges, ruled_cells,
};
use layoutregions::extract::table::sections::{CUT_WORK, sections};
use layoutregions::extract::table::{
    Cells, LINES_UNSURE, SENTENCE_ACROSS, TITLE_WORK, column_across, title_over,
};
use layoutregions::segment::drawn::{Grids, Line, Unsearched};

use super::banded::{Band, Shared, Taken, banded};
use super::pairs::{
    Top, claim, field_cuts, field_strips, frame_tops, frames, holds_values, pairs_table,
    taken_by_grids, titles_over_values,
};
use super::side::{Beside, SIDE_FOUND_BY, SIDE_WORK, Side, StripKind, side_columns, totals_top};
use super::*;

/// Where a run a table took goes: the table, its row and its cell.
type Claim = Option<(usize, usize, usize)>;

/// A section of a grid: its segments, whether its grid was cut, whether a cut is its bottom
/// or its top, and its grid's place among the page's grids.
struct Part {
    h: Vec<Line>,
    v: Vec<Line>,
    cut: bool,
    cut_below: bool,
    cut_above: bool,
    id: usize,
}

/// The one note of a page for its grids refused with a note: a grid alone says why; several
/// say how many and why, by reason, the reasons in the order they first came. The note stands
/// where the first of them does.
fn page_note(page: u32, refusals: &[(usize, f32, &'static str)]) -> Option<Unsure> {
    let first = refusals.iter().min_by_key(|r| r.0)?;
    let text = (refusals.len() > 1).then(|| {
        format!(
            "Possible tables on page {page} not rebuilt: {}",
            counted(refusals.iter().map(|r| r.2))
        )
    });
    Some(Unsure {
        at: first.0,
        top: first.1,
        reason: first.2.to_string(),
        text,
    })
}

/// Grids of drawn rules: horizontal and vertical lines that meet, with text in their cells.
/// The page's runs are cut at the edges of its fields and columns (see [`cut_runs`]); the
/// columns of totals beside its sections are read first (see [`totals_tables`]), then each
/// section of each grid top to bottom (see [`section`]), the header bands it left (see
/// [`banded`]) and the rows of fields between rules no grid takes (see [`strip_tables`]);
/// last the runs of all tables leave the flow (see [`leave_flow`]). `rules` are the page's
/// drawn rules and `grids` the grids they make; `shapes` are the boxes of what the page draws
/// besides rules (see `PageItems::shapes`), and whether the page draws more of them than it
/// keeps: a table that looked for icons in its cells then says so.
pub(super) fn ruled(
    page: u32,
    flow: &mut Flow,
    (rules, grids, segmented): (&[Rule], Result<&Grids, Unsearched>, &[bool]),
    (shapes, shapes_cut): (&[[f32; 4]], bool),
    area: &Area<'_>,
    stop: &dyn Fn() -> bool,
    found: &mut Found,
) {
    let Grids { hs, vs, groups } = match grids {
        Ok(g) => g,
        Err(Unsearched::TooMany { .. }) => {
            found.skipped.push(format!(
                "ruled tables on page {page} are not looked for: the page draws more than \
                 {MAX_SEGMENTS} straight lines"
            ));
            return;
        }
        Err(Unsearched::Work) => {
            found.skipped.push(format!(
                "ruled tables on page {page} are not looked for: its lines meet too often"
            ));
            return;
        }
    };
    let grids = joint_bounds(
        flow,
        rules,
        grid_parts(page, hs, vs, groups, segmented, found),
    );
    // The horizontal lines a grid takes; the others may bound a column of totals or a strip
    // of fields.
    let taken = taken_by_grids(hs.len(), groups);
    let frames = cut_runs(
        page,
        flow,
        (hs, vs, &frame_tops(hs, vs, groups, true)),
        &grids,
        found,
    );
    let lines = flow_lines(flow);
    let by_y = ByY::new(&flow.runs, &lines);
    let sh = Sheet {
        page,
        flow,
        lines: &lines,
        by_y: &by_y,
        area,
        rules,
        shapes,
        hs,
        vs,
        frames: &frames,
        taken: &taken,
        per_line: table::texted_per_line(&flow.runs),
        stop,
    };
    let mut take = Taking::new(flow.runs.len());
    // A column of totals beside the sections: its totals are pairs, taken first; its other
    // strips join the section beside them, below.
    let sides = totals_tables(
        page,
        flow,
        &by_y,
        (hs, vs, &taken),
        &grids,
        (&mut take.claimed, &mut take.tables),
        found,
    );
    // The tables of totals come first; they have no header row.
    let pairs = take.tables.len();
    for (g, part) in grids.into_iter().enumerate() {
        if g % CHECK_EVERY == CHECK_EVERY - 1 && stop() {
            found.skipped.push(format!(
                "ruled tables on page {page} are looked for only in part: the time limit was \
                 reached"
            ));
            break;
        }
        if section(&sh, &sides, part, &mut take, found) == Next::Stop {
            break;
        }
    }
    if take.title_work > TITLE_WORK {
        found.skipped.push(format!(
            "titles over ruled grids on page {page} are looked for only in part: the page has \
             too many column lines"
        ));
    }
    let strips_from = bands_and_strips(&sh, &mut take, found);
    // Said only where a table looked for an icon in a cell (the boxes are built at the first
    // look): a page of many drawings and no such cell has nothing to say about them.
    if shapes_cut && take.strokes.is_some() {
        found.skipped.push(format!(
            "drawings on page {page} past the first {} paths are not looked at: a cell of a \
             table that holds only such a drawing is not said to hold one",
            crate::text::MAX_SHAPES
        ));
    }
    leave_flow(page, flow, take, (pairs, strips_from), found);
}

/// What the grid search of a page reads: the page, its runs, lines and rules, and the frames
/// of fields between its rules.
struct Sheet<'a> {
    page: u32,
    flow: &'a Flow,
    lines: &'a [FlowLine],
    by_y: &'a ByY,
    area: &'a Area<'a>,
    rules: &'a [Rule],
    /// The boxes of what the page draws besides rules: an icon in a cell is made of them.
    shapes: &'a [[f32; 4]],
    /// The page's horizontal and vertical lines, joined.
    hs: &'a [Line],
    vs: &'a [Line],
    frames: &'a [Frame],
    /// The horizontal lines a grid takes.
    taken: &'a [bool],
    per_line: HashMap<u32, u32>,
    stop: &'a dyn Fn() -> bool,
}

/// What the grid search of a page takes and finds as it goes.
struct Taking {
    /// Runs a grid took, and for each the table and the row and cell it goes to.
    claimed: Vec<Claim>,
    tables: Vec<Planned>,
    /// Runs of grids refused with a note, and those grids: where each stands and why; and
    /// the grids refused without a note.
    held: Vec<bool>,
    refusals: Vec<(usize, f32, &'static str)>,
    quiet: Vec<Quiet>,
    /// Runs of grids and bands refused without a note: their loss speaks for them.
    quietly: Vec<bool>,
    /// Runs that title the section below a cut: no section above takes them, and the section
    /// below, by its grid, has them as its caption once it is a table.
    titles: Vec<bool>,
    pending: HashMap<usize, Vec<usize>>,
    /// Runs of a title line that stand over the rule of another block than the section they
    /// were taken for, each with that rule: the title of the block under that rule (see
    /// [`over_other_rule`] and [`head_blocks`]).
    beside: Vec<(usize, Line)>,
    title_work: usize,
    bands: Vec<Band>,
    /// Cells drawn as icons, the page's rule boxes sorted by their bottom once needed, and
    /// the steps spent looking.
    icons: Vec<(usize, usize, usize, [f32; 4])>,
    strokes: Option<Vec<[f32; 4]>>,
    icon_work: usize,
    /// The grids and bands refused with a note or a loss: the ids of their runs, and why.
    doubts: Doubts,
    /// Tables that go on a table parted at a drawn row kept as laid out: each with the table
    /// whose header rows it repeats.
    repeats: Vec<(usize, usize)>,
}

impl Taking {
    /// Nothing taken yet of a flow of `n` runs.
    fn new(n: usize) -> Taking {
        Taking {
            claimed: vec![None; n],
            tables: Vec::new(),
            held: vec![false; n],
            refusals: Vec::new(),
            quiet: Vec::new(),
            quietly: vec![false; n],
            titles: vec![false; n],
            pending: HashMap::new(),
            beside: Vec::new(),
            title_work: 0,
            bands: Vec::new(),
            icons: Vec::new(),
            strokes: None,
            icon_work: 0,
            doubts: Vec::new(),
            repeats: Vec::new(),
        }
    }
}

/// Whether the grid search goes on with the next section or stops: the time limit was
/// reached, or the page has as many tables as it may.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    Section,
    Stop,
}

/// A section of a grid ready to be read as a table: its segments, its column and row edges
/// (from the top), the heights of its open rows (see [`hanging_rows`]), the runs of its title
/// and whether a column of totals joins it.
struct GridSection {
    h: Vec<Line>,
    v: Vec<Line>,
    xs: Vec<f32>,
    ys: Vec<f32>,
    open: Vec<f32>,
    title: Vec<usize>,
    side: bool,
}

/// One section of a grid (see [`grid_parts`]): its edges (see [`section_edges`]), its title,
/// its open rows and the column of totals it joins. A row of drawn cells goes to the header
/// bands, a section of two rows and two columns or more is read (see [`read_grid`]).
fn section(
    sh: &Sheet<'_>,
    sides: &[Side],
    part: Part,
    take: &mut Taking,
    found: &mut Found,
) -> Next {
    let Part {
        mut h,
        v,
        cut,
        cut_below,
        cut_above,
        id,
    } = part;
    let (mut xs, mut ys) = section_edges(sh, &h, &v, cut_above);
    let mut title = take.pending.remove(&id).unwrap_or_default();
    // The title is only the text over the section's own columns: a title on the same line
    // over the rule of another block heads that block.
    if let (Some(&top), Some(&left), Some(&right)) = (ys.first(), xs.first(), xs.last()) {
        let other = over_other_rule(&sh.flow.runs, sh.hs, &title, top, (left, right));
        for &(i, _) in &other {
            take.titles[i] = false;
        }
        title.retain(|i| !other.iter().any(|o| o.0 == *i));
        take.beside.extend(other);
    }
    if xs.len() >= 2 && ys.len() >= 2 {
        let mut place = TitlePlace {
            flow: sh.flow,
            by_y: sh.by_y,
            claimed: &take.claimed,
            titles: &mut take.titles,
            xs: &xs,
            work: &mut take.title_work,
        };
        // The first section of a cut grid has the line right over the grid as its title,
        // as each section after it has the line right over its cut.
        if cut && !cut_above {
            title.extend(place.over_grid(sh.vs, ys[0]));
        }
        // The line right above a cut is the title of the section below: it leaves this
        // section, and a row of one cell that held only it goes too.
        if cut_below {
            let below = place.above_cut(&v, &mut ys, &mut h);
            take.pending.insert(id, below);
        }
    }
    let open = hanging_rows(sh, take, &v, &xs, &mut ys, &mut h, cut);
    // A strip of a column of totals beside the section, headed on the baseline of its
    // column titles, is one more column of it, parted at each of its row edges.
    let side = joined(sides, &xs, &ys);
    if let Some(side) = side {
        let right = xs[xs.len() - 1];
        xs.push(side.x1);
        for &y in &ys {
            h.push(Line {
                at: y,
                from: right,
                to: side.x1,
            });
        }
    }
    let (cols, rows) = (xs.len().saturating_sub(1), ys.len().saturating_sub(1));
    if rows == 1 && cols >= 2 {
        // A row of drawn cells may head a table whose lines have no rules.
        take.bands.push(Band {
            b: [xs[0], ys[1], xs[cols], ys[0]],
            xs,
            cut,
        });
        return Next::Section;
    }
    if cols < 2 || rows < 2 {
        return Next::Section;
    }
    if rows.saturating_mul(cols) > MAX_SQUARES {
        found.skipped.push(format!(
            "a grid of {rows} by {cols} drawn cells on page {} is not read as a table: it has \
             more than {MAX_SQUARES} cells",
            sh.page
        ));
        return Next::Section;
    }
    read_grid(
        sh,
        take,
        found,
        GridSection {
            h,
            v,
            xs,
            ys,
            open,
            title,
            side: side.is_some(),
        },
    )
}

/// A word gap that holds a joint of rule pieces is a column gap when it is at least this many
/// times the word spacing of its row's text.
const WIDE_GAP: f32 = 1.5;

/// Why a ruled grid is no table: it has more than [`MAX_COLUMNS`] columns only by the sides of
/// boxes for marks (check boxes beside the words of its cells). The refusal is quiet (see
/// [`Refusal::refuse_laid`]): its runs go on to the reader without rules, and what no table
/// without rules takes is kept as laid out, aligned.
pub(crate) const MARK_COLUMNS: &str = "its many columns are the sides of check boxes";

/// Why a ruled grid is no table: the rows its cells were read in would part the lines of one
/// drawn cell (see [`parts_a_cell`]). The refusal is quiet (see [`Refusal::refuse_laid`]): its
/// runs go on to the reader without rules, and what no table without rules takes is kept as
/// laid out, aligned.
pub(crate) const PARTS_A_CELL: &str = "its rows would part the lines of one drawn cell";

/// The usual white space between two words from ink to ink, as a share of the text's size, for
/// a row with no word gap to measure: the space's advance and the side bearings of the letters
/// next to it (as the gaps of a run are measured).
const WORD_SPACE: f32 = 0.33;

/// The column bounds that the horizontal rules of each grid of `parts` draw by joints in their
/// segments (see [`layoutregions::extract::table::ruled::rule_breaks`]; `rules` as drawn), where
/// no vertical rule stands, added row by row as vertical rules (a drawn cell that
/// holds two columns, from and to), before the runs are cut at the column rules, so a run whose
/// word gap holds a bound is cut there. A joint bounds a row's cells when:
/// - every rule of the grid has it (a rule drawn in pieces at some x of its own bounds nothing);
/// - no word of the row covers it; a word gap of a run may hold it only when the gap is clearly
///   wider than the word spacing of the row's text ([`WIDE_GAP`]), so a sentence that crosses
///   the joint at a plain word space stays whole;
/// - the grid has text on both sides of it, between it and the column edges next to it;
/// - the row's cell around it is bounded by inner vertical rules, or the row's text right of the
///   joint starts near it, within a size of its text: a cell across the whole width with text
///   far from every joint is one note, not columns.
fn joint_bounds(flow: &Flow, rules: &[Rule], mut parts: Vec<Part>) -> Vec<Part> {
    let segs: Vec<Line> = rules
        .iter()
        .filter_map(|r| {
            let (x0, x1) = (r.x0.min(r.x1), r.x0.max(r.x1));
            let (y0, y1) = (r.y0.min(r.y1), r.y0.max(r.y1));
            (y1 - y0 < x1 - x0 && y1 - y0 <= SNAP).then_some(Line {
                at: (y0 + y1) / 2.0,
                from: x0,
                to: x1,
            })
        })
        .collect();
    if segs.is_empty() {
        return parts;
    }
    // Whether `g` holds `x`.
    let holds = |g: &crate::layout::Gap, x: f32| g.from <= x && g.to >= x;
    for part in &mut parts {
        let (xs, ys) = edges(&part.h, &part.v);
        if xs.len() < 2 || ys.len() < 3 {
            continue;
        }
        let (left, right) = (xs[0], xs[xs.len() - 1]);
        let (top, bottom) = (ys[0], ys[ys.len() - 1]);
        let inside = |r: &Run| r.y > bottom && r.y < top && !r.text.trim().is_empty();
        let mut added: Vec<Line> = Vec::new();
        // The joints every rule of the grid shares.
        let shared = layoutregions::extract::table::ruled::rule_breaks(&segs, (left, right), &ys);
        for w in ys.windows(2) {
            let (high, low) = (w[0], w[1]);
            for &b in &shared {
                if xs.iter().any(|x| (x - b).abs() <= SNAP) {
                    continue;
                }
                let before = xs
                    .iter()
                    .copied()
                    .filter(|x| *x < b)
                    .fold(f32::MIN, f32::max);
                let after = xs
                    .iter()
                    .copied()
                    .filter(|x| *x > b)
                    .fold(f32::MAX, f32::min);
                let mid = |r: &Run| r.x + r.w / 2.0;
                let sides = flow
                    .runs
                    .iter()
                    .any(|r| inside(r) && mid(r) > before && mid(r) < b)
                    && flow
                        .runs
                        .iter()
                        .any(|r| inside(r) && mid(r) > b && mid(r) < after);
                let row: Vec<&Run> = flow
                    .runs
                    .iter()
                    .filter(|r| r.y > low && r.y < high && !r.text.trim().is_empty())
                    .collect();
                // The word spacing of the row's text: the median of its word gaps, those that
                // hold a joint of the grid left out (they may be column gaps); a row with no
                // other word gap has the usual word space of its size. A gap holds a bound only
                // when it is clearly wider than that: a sentence across the joint is never cut
                // at a plain word space.
                let size = row.iter().map(|r| r.size).fold(1.0f32, f32::max);
                let mut spaces: Vec<f32> = row
                    .iter()
                    .flat_map(|r| r.gaps.iter())
                    .filter(|g| !shared.iter().any(|&j| holds(g, j)))
                    .map(|g| g.to - g.from)
                    .collect();
                spaces.sort_by(f32::total_cmp);
                let spacing = spaces
                    .get(spaces.len() / 2)
                    .copied()
                    .unwrap_or(WORD_SPACE * size);
                let wide =
                    |g: &crate::layout::Gap| holds(g, b) && g.to - g.from >= WIDE_GAP * spacing;
                // Whether a word of `r` covers the joint: its ink is there, in no wide gap.
                let covers = |r: &Run| {
                    r.x < b - SNAP / 2.0 && r.x + r.w > b + SNAP / 2.0 && !r.gaps.iter().any(wide)
                };
                if !sides || row.iter().any(|r| covers(r)) {
                    continue;
                }
                // The row's cell around the joint: bounded by inner vertical rules over the row.
                let reach = |x: f32| {
                    part.v.iter().any(|v| {
                        (v.at - x).abs() <= SNAP && v.from <= low + SNAP && v.to >= high - SNAP
                    })
                };
                let inner = |x: f32| x > left + SNAP && x < right - SNAP && reach(x);
                let bounded = inner(before) || inner(after);
                // Where the row's text right of the joint starts: the start of a run, or of a
                // word after a gap that holds the joint.
                let starts = row.iter().filter_map(|r| {
                    if r.x >= b {
                        return Some(r.x);
                    }
                    r.gaps.iter().find(|g| wide(g)).map(|g| g.to)
                });
                let near = starts.filter(|x| *x < after).any(|x| x - b <= size);
                if bounded || near {
                    added.push(Line {
                        at: b,
                        from: low,
                        to: high,
                    });
                }
            }
        }
        for l in added {
            let at = part.v.partition_point(|v| v.at < l.at);
            part.v.insert(at, l);
        }
    }
    parts
}

/// The column and row edges (from the top) of the section of segments `h` and `v`, cut at
/// rows of fields beyond its rules and, below a cut (`cut_above`), at its own top rule.
fn section_edges(sh: &Sheet<'_>, h: &[Line], v: &[Line], cut_above: bool) -> (Vec<f32>, Vec<f32>) {
    let (mut xs, mut ys) = edges(h, v);
    // Column rules that hang below the grid's lowest rule into a row of fields under it
    // (a frame that holds fields with a value) part the fields, not rows of the grid: the
    // grid ends at that rule. So do column rules that rise over its highest rule into a
    // row of fields over it. Column titles or values over or under the rule are the
    // grid's own open row.
    if let (Some(low), Some(high), Some(&l), Some(&r)) = (
        h.iter().map(|s| s.at).reduce(f32::min),
        h.iter().map(|s| s.at).reduce(f32::max),
        xs.first(),
        xs.last(),
    ) {
        let framed = |at: f32, edge: fn(&Frame) -> f32| {
            sh.frames.iter().any(|f| {
                (edge(f) - at).abs() <= SNAP
                    && f.x0 < r
                    && l < f.x1
                    && holds_values(sh.flow, sh.by_y, f)
            })
        };
        if framed(low, |f| f.top) {
            ys.retain(|y| *y >= low - SNAP);
        }
        if framed(high, |f| f.bottom) {
            ys.retain(|y| *y <= high + SNAP);
        }
        // A row beyond the grid's lowest or highest rule that only the ends of column rules
        // bound and that holds no text is no row of it.
        let empty = |lo: f32, hi: f32| {
            !sh.by_y.runs_between(lo, hi).into_iter().any(|i| {
                let run = &sh.flow.runs[i];
                let (cx, _) = middle(run);
                cx > l && cx < r && !run.text.trim().is_empty()
            })
        };
        if ys.len() >= 3 && ys[0] > high + SNAP && empty(high, ys[0]) {
            ys.remove(0);
        }
        let n = ys.len();
        if n >= 3 && ys[n - 1] < low - SNAP && empty(ys[n - 1], low) {
            ys.pop();
        }
    }
    // A section below a cut reaches only as far left as its own top rule: where another
    // block draws the rule at that height over its left part (fields beside it), the
    // text under that part is the other block's.
    if cut_above && let (Some(&top), Some(&l), Some(&r)) = (ys.first(), xs.first(), xs.last()) {
        let from = own_left(h, sh.hs, top, (l, r));
        if from > xs[0] {
            xs.retain(|x| *x >= from - SNAP);
            if xs.first().is_none_or(|x| *x > from + SNAP) {
                xs.insert(0, from);
            }
        }
    }
    (xs, ys)
}

/// The open rows of a section (see `layoutregions::extract::table::ruled::hanging_rows`), over
/// the free runs of the page that are text.
fn hanging_rows(
    sh: &Sheet<'_>,
    take: &Taking,
    v: &[Line],
    xs: &[f32],
    ys: &mut Vec<f32>,
    h: &mut Vec<Line>,
    cut: bool,
) -> Vec<f32> {
    let holds_text = |bottom: f32, foot: f32| {
        sh.by_y.runs_between(bottom, foot).into_iter().any(|i| {
            let r = &sh.flow.runs[i];
            let (cx, cy) = middle(r);
            !r.off_axis
                && take.claimed[i].is_none()
                && !take.titles[i]
                && cy < foot
                && cx > xs[0]
                && cx < xs[xs.len() - 1]
                && !r.text.trim().is_empty()
        })
    };
    layoutregions::extract::table::ruled::hanging_rows(v, xs, (ys, h), cut, &holds_text)
}

/// How a grid refused is said: a grid that looks like a table (`noted`) gets a note and holds
/// its text as paragraphs; any other grid is a loss only, unless it is a chart's (`chart`),
/// whatever reason refuses it: its text stays free for the detector without rules, as such a
/// grid often frames a table of its own. A figure caption speaks against a table: no note and
/// no loss for it.
struct Refusal<'a> {
    at: usize,
    top: f32,
    /// The grid's bounds (x0, y0, x1, y1).
    bounds: [f32; 4],
    noted: bool,
    chart: bool,
    /// The grid's runs, and the ids of the page's runs (see [`Flow::ids`]).
    mine: &'a [usize],
    ids: &'a [u32],
}

impl Refusal<'_> {
    fn refuse(&self, take: &mut Taking, why: &'static str) {
        if why == FIGURE_NEAR {
            return;
        }
        if !self.noted {
            if !self.chart {
                take.quiet
                    .push((self.at, why, Refused::Grid, quiet_place(self.bounds)));
                for &i in self.mine {
                    take.quietly[i] = true;
                }
                take.doubts
                    .push((self.mine.iter().map(|&i| self.ids[i]).collect(), why));
            }
            return;
        }
        take.refusals.push((self.at, self.top, why));
        take.doubts
            .push((self.mine.iter().map(|&i| self.ids[i]).collect(), why));
        for &i in self.mine {
            take.held[i] = true;
        }
    }

    /// Refuses the grid quietly, whether it looks like a table or not, and keeps its text as
    /// laid out, aligned (see [`Found::laid`]): its runs are not held, so they go on to the
    /// reader without rules, which may read them as a table of its own (the rows of a form
    /// rebuilt by its drawn rows); the runs no table takes are kept as laid out. The loss says
    /// both ([`Refused::Laid`]).
    fn refuse_laid(&self, take: &mut Taking, found: &mut Found, why: &'static str) {
        found.laid.extend(self.mine.iter().map(|&i| self.ids[i]));
        if self.chart {
            return;
        }
        take.quiet
            .push((self.at, why, Refused::Laid, quiet_place(self.bounds)));
        for &i in self.mine {
            take.quietly[i] = true;
        }
        take.doubts
            .push((self.mine.iter().map(|&i| self.ids[i]).collect(), why));
    }
}

/// The lines and edges of the grid section `s` without those that only the sides of boxes for
/// one mark draw (see `RuleKind::MarkSide`): an inner edge goes when no other of the page's
/// `rules` lies within [`SNAP`] of it along the section (a flat rule or a rectangle's top or
/// bottom across its width for a row edge, an upright one or a side across its height for a
/// column edge, or the end of one), and with it the section's lines there. The outer edges
/// stay, and so does every edge of a section that would keep fewer than two rows or two
/// columns. A box for one mark that touches a rule of the grid leaves that rule's edge as it is.
fn without_mark_edges(
    rules: &[Rule],
    s: &GridSection,
) -> (Vec<Line>, Vec<Line>, Vec<f32>, Vec<f32>) {
    if !rules.iter().any(|r| r.kind.mark()) {
        return (s.h.clone(), s.v.clone(), s.xs.clone(), s.ys.clone());
    }
    let (Some(&left), Some(&right), Some(&top), Some(&bottom)) =
        (s.xs.first(), s.xs.last(), s.ys.first(), s.ys.last())
    else {
        return (s.h.clone(), s.v.clone(), s.xs.clone(), s.ys.clone());
    };
    // The other rules as flat and upright lines: (at, from, to).
    let (mut flat, mut upright): (Vec<[f32; 3]>, Vec<[f32; 3]>) = (Vec::new(), Vec::new());
    for r in rules.iter().filter(|r| !r.kind.mark()) {
        let (x0, x1) = (r.x0.min(r.x1), r.x0.max(r.x1));
        let (y0, y1) = (r.y0.min(r.y1), r.y0.max(r.y1));
        if r.kind.rect() {
            flat.extend([[y0, x0, x1], [y1, x0, x1]]);
            upright.extend([[x0, y0, y1], [x1, y0, y1]]);
        } else if x1 - x0 >= y1 - y0 {
            flat.push([(y0 + y1) / 2.0, x0, x1]);
        } else {
            upright.push([(x0 + x1) / 2.0, y0, y1]);
        }
    }
    let drawn = |at: f32, (lo, hi): (f32, f32), along: &[[f32; 3]], across: &[[f32; 3]]| {
        along
            .iter()
            .any(|l| (l[0] - at).abs() <= SNAP && l[1] < hi && l[2] > lo)
            || across.iter().any(|l| {
                l[0] > lo - SNAP
                    && l[0] < hi + SNAP
                    && ((l[1] - at).abs() <= SNAP || (l[2] - at).abs() <= SNAP)
            })
    };
    let keep = |edges: &[f32], span: (f32, f32), along: &[[f32; 3]], across: &[[f32; 3]]| {
        let last = edges.len().saturating_sub(1);
        edges
            .iter()
            .enumerate()
            .filter(|&(k, &e)| k == 0 || k == last || drawn(e, span, along, across))
            .map(|(_, &e)| e)
            .collect::<Vec<f32>>()
    };
    let ys = keep(&s.ys, (left, right), &flat, &upright);
    let xs = keep(&s.xs, (bottom, top), &upright, &flat);
    // A section that the box sides alone made a grid of two rows and two columns stays as it
    // is: without them it is a box, which the readers of boxes read.
    if xs.len() < 3 || ys.len() < 3 {
        return (s.h.clone(), s.v.clone(), s.xs.clone(), s.ys.clone());
    }
    let gone = |edges: &[f32], kept: &[f32], at: f32| {
        edges
            .iter()
            .any(|e| (e - at).abs() <= SNAP && !kept.contains(e))
            && !kept.iter().any(|e| (e - at).abs() <= SNAP)
    };
    let h =
        s.h.iter()
            .copied()
            .filter(|l| !gone(&s.ys, &ys, l.at))
            .collect();
    let v =
        s.v.iter()
            .copied()
            .filter(|l| !gone(&s.xs, &xs, l.at))
            .collect();
    (h, v, xs, ys)
}

/// Whether the rows of `table` part the lines of one drawn cell: two lines of one column of the
/// table (cells told by the column they start in, past the places cells over several rows above
/// cover), between the same two drawn row edges `ys` (top to bottom), stand in two rows, the first
/// stands alone on its line (no other cell of its row has text there: a line the cell's text
/// wrapped onto, no record's line), the text goes on from it into the second (it ends without a
/// stop, the next opens with a small letter), and the second line holds no text left of it in its
/// row (a record's key stands left of its description: a description that opens small under a
/// wrapped one is a record of its own). The drawn rows say the lines are one cell's; a cut there
/// would put a piece of the cell in another row. Records the drawing holds two to a drawn row are
/// still parted: each record's lines stand beside its other cells.
///
/// The lines of a row are looked up among the runs of that row only, by baseline, so the work grows
/// with the runs, not with their square. The steps are counted.
fn parts_a_cell(runs: &[Run], table: &TableOut, ys: &[f32]) -> bool {
    // Each run of a cell: its drawn row, the column the cell starts in, its row.
    let mut at: Vec<(usize, usize, usize, usize)> = Vec::new();
    // The runs of each row by baseline: (baseline, column).
    let mut lines: Vec<Vec<(f32, usize)>> = vec![Vec::new(); table.rows.len()];
    // The rows each column is still covered for by a cell over several rows above, as the
    // cells of a row leave out the places such a cell covers.
    let mut covered: Vec<usize> = Vec::new();
    for (r, row) in table.rows.iter().enumerate() {
        let mut k = 0usize;
        let mut next: Vec<usize> = covered.iter().map(|n| n.saturating_sub(1)).collect();
        for cell in row {
            while covered.get(k).is_some_and(|n| *n > 0) {
                k += 1;
            }
            let start = k;
            let span = cell.col_span.max(1) as usize;
            k += span;
            if next.len() < k {
                next.resize(k, 0);
            }
            for n in &mut next[start..k] {
                *n = (*n).max(cell.row_span.max(1) as usize - 1);
            }
            crate::work::add(span as u64);
            let k = start;
            for &i in &cell.runs {
                crate::work::add(1);
                let Some(run) = runs.get(i) else { continue };
                if run.text.trim().is_empty() {
                    continue;
                }
                let (_, cy) = middle(run);
                let band = ys.partition_point(|e| *e > cy).saturating_sub(1);
                at.push((band, k, r, i));
                lines[r].push((run.y, k));
            }
        }
        covered = next;
    }
    for row in &mut lines {
        row.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    }
    // By drawn row and column, then top to bottom and left to right.
    at.sort_by(|a, b| {
        (a.0, a.1)
            .cmp(&(b.0, b.1))
            .then(runs[b.3].y.total_cmp(&runs[a.3].y))
            .then(runs[a.3].x.total_cmp(&runs[b.3].x))
    });
    crate::work::add(at.len() as u64);
    // Whether a run of row `r` other than of column `k` passes `other`, on the line of the run
    // `i` (baselines within a third of its size, as the lines of a band are told apart).
    let on_line = |i: usize, r: usize, other: &dyn Fn(usize) -> bool| {
        let a = &runs[i];
        let near = 0.3 * a.size.max(1.0);
        let row = &lines[r];
        let from = row.partition_point(|o| o.0 - a.y < -near);
        row[from..]
            .iter()
            .take_while(|o| o.0 - a.y <= near)
            .any(|o| {
                crate::work::add(1);
                other(o.1)
            })
    };
    at.windows(2).any(|w| {
        let (a, b) = (&runs[w[0].3], &runs[w[1].3]);
        (w[0].0, w[0].1) == (w[1].0, w[1].1)
            && w[0].2 != w[1].2
            && !a.text.trim_end().ends_with(['.', ':', ';', '!', '?'])
            && b.text
                .trim_start()
                .chars()
                .next()
                .is_some_and(char::is_lowercase)
            && !on_line(w[0].3, w[0].2, &|c| c != w[0].1)
            && !on_line(w[1].3, w[1].2, &|c| c < w[1].1)
    })
}

/// Reads a section of two rows and two columns or more as a table, or refuses it (see
/// [`Refusal`]): what the page says against a table (boxed fields, a figure caption, too many
/// columns, the area) is looked at here, the cells, the header and the tests of the cells in
/// the engine (see [`ruled_cells`]); the runs of a table are claimed for its cells, and a run
/// the cells do not place keeps its text where it stands, with a loss.
fn read_grid(sh: &Sheet<'_>, take: &mut Taking, found: &mut Found, s: GridSection) -> Next {
    let (flow, xs, ys) = (sh.flow, &s.xs, &s.ys);
    let (cols, rows) = (xs.len() - 1, ys.len() - 1);
    let b = [xs[0], ys[rows], xs[cols], ys[0]];
    let inside = |i: usize| {
        let r = &flow.runs[i];
        let (cx, _) = middle(r);
        !r.off_axis && take.claimed[i].is_none() && !take.titles[i] && cx > b[0] && cx < b[2]
    };
    let mine: Vec<usize> = sh
        .by_y
        .runs_between(b[1], b[3])
        .into_iter()
        .filter(|&i| inside(i))
        .collect();
    let within: Vec<usize> = mine
        .iter()
        .copied()
        .filter(|&i| !flow.runs[i].text.trim().is_empty())
        .collect();
    if within.is_empty() || boxed_field(&flow.runs, &within, xs, ys) {
        return Next::Section;
    }
    if take.tables.len() >= MAX_TABLES {
        found.skipped.push(too_many_tables(sh.page));
        return Next::Stop;
    }
    let at = flow.at[within[0]];
    let sizes: Vec<f32> = within.iter().map(|&i| flow.runs[i].size).collect();
    let (caption_line, figure_caption) =
        captions_near(&flow.runs, sh.lines, sh.by_y, b, &sizes, &|i| {
            let (_, cy) = middle(&flow.runs[i]);
            inside(i) && cy > b[1] && cy < b[3]
        });
    let table_caption = caption_line.is_some();
    // A refused grid gets a note when a caption names a table, or when it looks like one:
    // three columns or more with text in two rows or in six squares, and nothing about
    // the area (the page's frame, a picture, tiny text) that rules out a table. Its text
    // then stays paragraphs and no detector without rules takes it.
    let mut text_rows: HashSet<usize> = HashSet::new();
    let mut text_squares: HashSet<(usize, usize)> = HashSet::new();
    for &i in &within {
        let (cx, cy) = middle(&flow.runs[i]);
        let r = ys
            .partition_point(|e| *e > cy)
            .saturating_sub(1)
            .min(rows - 1);
        let c = xs
            .partition_point(|e| *e < cx)
            .saturating_sub(1)
            .min(cols - 1);
        text_rows.insert(r);
        text_squares.insert((r, c));
    }
    // A grid over most of the page is its frame, unless text fills at least half of its
    // squares in three rows and three columns or more: a table as large as the page.
    let dense = dense(rows, cols, text_squares.len());
    let noted = table_caption
        || (cols >= 3
            && (text_rows.len() >= 2 || text_squares.len() >= 6)
            && match sh.area.refuses(b, &sizes) {
                None => true,
                Some(why) => why == PAGE_FRAME && dense,
            });
    let refusal = Refusal {
        at,
        top: b[3],
        bounds: b,
        noted,
        chart: figure_caption || sh.area.on_picture(b),
        mine: &mine,
        ids: &flow.ids,
    };
    // A figure caption next to the grid or inside it is looked at first, so a wide chart
    // gets no note; a grid of many columns is refused before its cells are worked out.
    let texts: Vec<&Run> = within.iter().map(|&i| &flow.runs[i]).collect();
    if figure_caption || caption_inside(&texts) {
        refusal.refuse(take, FIGURE_NEAR);
        return Next::Section;
    }
    // The sides of a box for one mark (a check box beside the words of a cell) part no row and
    // no column: the box is a shape in its cell, so its sides count no column either.
    let (h, v, xs, ys) = without_mark_edges(sh.rules, &s);
    let (xs, ys) = (&xs, &ys);
    if cols > MAX_COLUMNS && refusal.noted && xs.len() - 1 <= MAX_COLUMNS {
        // Its many columns are the sides of boxes for marks: read as text with a note, the
        // lines of its cells would be interleaved, and its rows are no record of the cells.
        // It is refused quietly: its runs go on to the reader without rules, and what that
        // reader reads as no table is kept as laid out, aligned.
        refusal.refuse_laid(take, found, MARK_COLUMNS);
        return Next::Section;
    }
    if cols > MAX_COLUMNS {
        // The bands of the grid between rules across its text that hold a row of column titles
        // of several lines beside titles of one, over values that start under them: read as
        // text, their lines would be interleaved. They are kept as laid out, aligned (see
        // `Found::laid`); the rest of the grid's text is read as the refusal says. A band whose
        // stacks read as prose (an item mark beside its sentences, over the next item) is no
        // row of titles: it keeps its paragraphs.
        use layoutregions::extract::table::lines;
        for (bottom, band) in lines::ruled_bands(&flow.runs, &mine, sh.hs) {
            if lines::kept_as_laid_out(&[lines::stacked_cells(&flow.runs, &band)])
                && !lines::stacks_read_as_prose(&flow.runs, &band)
                && titles_over_values(&flow.runs, sh.by_y, bottom, &band)
            {
                found.laid.extend(band.iter().map(|&i| flow.ids[i]));
            }
        }
        refusal.refuse(take, MANY_COLUMNS);
        return Next::Section;
    }
    let per_line = &sh.per_line;
    let open = &s.open;
    let cells = ruled_cells(
        &flow.runs,
        &RuledIn {
            h: &h,
            v: &v,
            xs,
            ys,
            open,
            mine: &mine,
            within: &within,
            per_line,
        },
        sh.stop,
        &|| sh.area.refuses(b, &sizes),
        &mut |cell| {
            drawn_inside(
                &mut take.strokes,
                (sh.rules, sh.shapes),
                cell,
                &mut take.icon_work,
            )
        },
    );
    let table = match cells {
        Cells::Table(table) => table,
        Cells::Stopped => {
            found.skipped.push(format!(
                "ruled tables on page {} are looked for only in part: the time limit was reached",
                sh.page
            ));
            return Next::Stop;
        }
        Cells::TooLarge { rows, cols } => {
            found.skipped.push(format!(
                "a grid of {rows} by {cols} cells on page {} is not read as a table: it has \
                 more than {MAX_SQUARES} cells; its text stays paragraphs",
                sh.page
            ));
            // No detector without rules takes its text either.
            for &i in &mine {
                take.held[i] = true;
            }
            return Next::Section;
        }
        Cells::Refused(why) => {
            refusal.refuse(take, why);
            return Next::Section;
        }
    };
    // Rows that part the lines of one drawn cell are no rows of the drawing: the grid is
    // refused quietly, so no line of a cell stands in another row. Its runs go on to the
    // reader without rules, and what that reader reads as no table is kept as laid out,
    // aligned.
    if parts_a_cell(&flow.runs, &table, ys) {
        refusal.refuse_laid(take, found, PARTS_A_CELL);
        return Next::Section;
    }
    let t = take.tables.len();
    // A table parted at drawn rows kept as laid out (see `ruled_cells`): each part is a table
    // of its own, so the text of such a row stands between the rows it stood between.
    // The header is judged on the whole table before it is parted (its first row by its text
    // when no rule or style made one), so every part can repeat it. The parts keep the order of
    // the page: a row kept as laid out right under the header leaves a first part of the header
    // rows alone, then the row's text, then the rest under the header again.
    let header_rows = if table.parts.is_empty() || table.header_rows > 0 {
        table.header_rows
    } else {
        let rows: Vec<Vec<Vec<Run>>> = table
            .rows
            .iter()
            .map(|r| {
                r.iter()
                    .map(|c| c.runs.iter().map(|&i| flow.runs[i].clone()).collect())
                    .collect()
            })
            .collect();
        let view: Vec<Vec<&[Run]>> = rows
            .iter()
            .map(|r| r.iter().map(Vec::as_slice).collect())
            .collect();
        layoutregions::extract::table::header_of(&view)
    };
    let mut cuts: Vec<usize> = table.parts.clone();
    cuts.push(table.rows.len());
    let mut from = 0usize;
    let pieces: Vec<TableOut> = cuts
        .iter()
        .map(|&to| {
            let piece = TableOut {
                rows: table.rows[from..to].to_vec(),
                header_rows: if from == 0 { header_rows } else { 0 },
                ..TableOut::default()
            };
            from = to;
            piece
        })
        .collect();
    for (p, piece) in pieces.iter().enumerate() {
        claim_cells(&mut take.claimed, t + p, piece);
    }
    // Lines a drawn band keeps in its cells though the page does not prove that they belong
    // to its record (see `ruled_cells`).
    match table.unsure_lines {
        0 => {}
        1 => found.uncertain.push(format!(
            "1 line of a table on page {} is kept as a line of the row above it: the page \
             does not show whether it goes on that row or is a row of its own",
            sh.page
        )),
        n => found.uncertain.push(format!(
            "{n} lines of a table on page {} are kept as lines of the rows above them: the \
             page does not show whether they go on those rows or are rows of their own",
            sh.page
        )),
    }
    // A run the cells do not place keeps its text where it stands, and no detector after
    // this one takes it into a table.
    if !table.unplaced.is_empty() {
        for &(i, why) in &table.unplaced {
            take.held[i] = true;
            // The lines of a band that cannot be set on the rows for sure are kept as laid
            // out between the parts of the table, aligned: each value in its column.
            if why == LINES_UNSURE {
                found.laid.push(flow.ids[i]);
            }
        }
        // One note for each reason the cells leave runs out (see `ruled_cells`).
        let mut said: Vec<&str> = Vec::new();
        for &(_, why) in &table.unplaced {
            if said.contains(&why) {
                continue;
            }
            said.push(why);
            let what = if why == SENTENCE_ACROSS {
                // The sentence is named by its own first words: it is the text that moved.
                let mut runs: Vec<usize> = table
                    .unplaced
                    .iter()
                    .filter(|u| u.1 == why)
                    .map(|u| u.0)
                    .collect();
                runs.sort_by(|&a, &b| {
                    let (ra, rb) = (&flow.runs[a], &flow.runs[b]);
                    rb.y.total_cmp(&ra.y).then(ra.x.total_cmp(&rb.x))
                });
                let words: Vec<&str> = runs
                    .iter()
                    .flat_map(|&i| flow.runs[i].text.split_whitespace())
                    .take(NAME_WORDS)
                    .collect();
                format!(
                    "text over the table on page {} that starts with \"{}\" reads as a sentence \
                     across the columns of its row: it is read as a paragraph next to the table",
                    sh.page,
                    words.join(" ")
                )
            } else {
                format!(
                    "text in the table on page {} that starts with \"{}\" runs over the side of \
                     its cell into the text of another cell: it is read as a paragraph next to \
                     the table",
                    sh.page,
                    first_words(&flow.runs, &table)
                )
            };
            found.uncertain.push(what);
        }
    }
    for &(r, k, cell) in &table.icons {
        take.icons.push((t, r, k, cell));
    }
    for &i in &s.title {
        take.claimed[i] = Some((t, CAPTION_ROW as usize, 0));
    }
    let at = s.title.iter().map(|&i| flow.at[i]).fold(at, usize::min);
    let mut whole = table.clone();
    let mut drawn = b;
    if !table.parts.is_empty() {
        whole.rows = pieces[0].rows.clone();
        whole.header_rows = header_rows;

        drawn[1] = whole
            .rows
            .iter()
            .flatten()
            .flat_map(|c| &c.runs)
            .map(|&i| flow.runs[i].y - flow.runs[i].size)
            .fold(b[3], f32::min);
        whole.slotted.retain(|&r| r < whole.rows.len());
        found.uncertain.push(format!(
            "a table on page {} goes on after a row it keeps as laid out: the rows after that \
             row are read as a table of their own under the same header",
            sh.page
        ));
    }
    for (p, piece) in pieces.iter().enumerate().skip(1) {
        let start: usize = pieces[..p].iter().map(|q| q.rows.len()).sum();
        let mut part = piece.clone();
        part.slotted = table
            .slotted
            .iter()
            .filter(|&&r| r >= start && r < start + piece.rows.len())
            .map(|&r| r - start)
            .collect();
        let runs: Vec<usize> = part
            .rows
            .iter()
            .flatten()
            .flat_map(|c| c.runs.iter().copied())
            .collect();
        let part_at = runs.iter().map(|&i| flow.at[i]).min().unwrap_or(at);
        let top = runs
            .iter()
            .map(|&i| flow.runs[i].y + flow.runs[i].size)
            .fold(f32::MIN, f32::max);
        let foot = runs
            .iter()
            .map(|&i| flow.runs[i].y - flow.runs[i].size)
            .fold(f32::MAX, f32::min);
        take.repeats.push((t + p, t));
        take.tables.push(Planned {
            at: part_at,
            top,
            rows: planned_rows(&part),
            header_rows: 0,
            trs: Vec::new(),
            additions: Vec::new(),
            tagged: None,
            continues: false,
            caption: Vec::new(),
            found_by: None,
            kind: layoutregions::Kind::Table,
            ids: Vec::new(),
            by: Detector::Ruled,
            drawn: Some([b[0], foot, b[2], top]),
            pictures: Vec::new(),
        });
    }
    let first_part = take.tables.len() - (pieces.len() - 1);
    take.tables.insert(
        first_part,
        Planned {
            at,
            top: b[3],
            rows: planned_rows(&whole),
            header_rows: whole.header_rows,
            trs: Vec::new(),
            additions: Vec::new(),
            tagged: None,
            continues: false,
            caption: Vec::new(),
            found_by: s.side.then_some(SIDE_FOUND_BY),
            kind: if s.side {
                layoutregions::Kind::LabelValue
            } else {
                layoutregions::Kind::Table
            },
            ids: Vec::new(),
            by: Detector::Ruled,
            drawn: Some(drawn),
            pictures: Vec::new(),
        },
    );
    Next::Section
}

/// The tables under the header bands the sections left (see [`banded`]), then the rows of
/// fields between rules no grid takes, in the text no table took (see [`strip_tables`]).
/// Where the tables of the strips start among the page's tables.
fn bands_and_strips(sh: &Sheet<'_>, take: &mut Taking, found: &mut Found) -> usize {
    // Regions without rules never run across a band.
    found.cuts = take.bands.iter().flat_map(|b| [b.b[1], b.b[3]]).collect();
    found.cuts.sort_by(f32::total_cmp);
    banded(
        &Shared {
            page: sh.page,
            flow: sh.flow,
            lines: sh.lines,
            by_y: sh.by_y,
            area: sh.area,
            hs: sh.hs,
            stop: sh.stop,
        },
        std::mem::take(&mut take.bands),
        &mut Taken {
            claimed: &mut take.claimed,
            held: &mut take.held,
            refusals: &mut take.refusals,
            quiet: &mut take.quiet,
            quietly: &mut take.quietly,
            tables: &mut take.tables,
            skipped: &mut found.skipped,
            doubts: &mut take.doubts,
        },
    );
    // Rows of fields between rules no grid takes, in the text no table took.
    let strips_from = take.tables.len();
    // A title that waits for the block under its rule is no field of a row.
    let waits = |i: usize| take.beside.iter().any(|b| b.0 == i);
    let busy: Vec<bool> = (0..sh.flow.runs.len())
        .map(|i| take.claimed[i].is_some() || take.held[i] || take.titles[i] || waits(i))
        .collect();
    let tabled: Vec<bool> = take.claimed.iter().map(Option::is_some).collect();
    let table_rules: Vec<Line> = sh
        .hs
        .iter()
        .zip(sh.taken)
        .filter(|(_, t)| **t)
        .map(|(s, _)| *s)
        .collect();
    strip_tables(
        sh.page,
        sh.flow,
        sh.by_y,
        sh.frames,
        (sh.hs, &table_rules),
        &busy,
        &tabled,
        &mut take.claimed,
        &mut take.held,
        &mut take.tables,
        found,
    );
    head_blocks(sh.flow, take);
    strips_from
}

/// The runs of all tables of `take` leave the flow at once, each to its cell; the runs held
/// stay where they are. Then the first row of each table but those of totals and of strips
/// (`pairs..strips_from`) is judged as a header by its text, a title drawn as an icon counted
/// as a title; the icons are said as a loss ([`icon_losses`]) and their cells stay empty.
fn leave_flow(
    page: u32,
    flow: &mut Flow,
    mut take: Taking,
    (pairs, strips_from): (usize, usize),
    found: &mut Found,
) {
    read_apart(flow, &mut take, found);
    let Taking {
        claimed,
        mut tables,
        held,
        refusals,
        quiet,
        quietly,
        icons,
        doubts,
        repeats,
        ..
    } = take;
    found.quiet = quiet;
    // The rows of fields refused before (see [`strip_tables`]) said theirs already.
    found.doubts.extend(doubts);
    if let Some(u) = page_note(page, &refusals) {
        found.unsure.push(u);
    }
    if tables.is_empty() {
        if held.contains(&true) {
            found.held = held;
        }
        if quietly.contains(&true) {
            found.quietly = quietly;
        }
        return;
    }
    // The runs of all grids leave the flow at once; the runs held stay where they are.
    let left = |marks: &[bool]| -> Vec<bool> {
        if !marks.contains(&true) {
            return Vec::new();
        }
        marks
            .iter()
            .zip(&claimed)
            .filter(|(_, c)| c.is_none())
            .map(|(h, _)| *h)
            .collect()
    };
    found.held = left(&held);
    found.quietly = left(&quietly);
    if !found.bodies.is_empty() {
        found.bodies = found
            .bodies
            .iter()
            .zip(&claimed)
            .filter(|(_, c)| c.is_none())
            .map(|(b, _)| *b)
            .collect();
    }
    let mut target: Vec<Target> = claimed
        .into_iter()
        .map(|c| c.map(|(t, r, k)| (t as u32, r as u32, k as u32)))
        .collect();
    release_unsure_slots(&mut tables, flow, &mut target, found);
    fill(&mut tables, flow, &target);
    // A title drawn as an icon counts as a header cell while the first row is judged: it
    // stands for its text there. It is no text of the file, so it leaves its cell again, and
    // the table says once which of its titles are drawings.
    let template = tables
        .iter()
        .flat_map(|t| &t.rows)
        .flatten()
        .find_map(|c| c.runs.first())
        .cloned();
    if let Some(template) = &template {
        for &(t, r, k, cell) in &icons {
            let size = template.size;
            tables[t].rows[r][k].runs.push(Run {
                text: ICON.into(),
                x: cell[0] + SNAP,
                y: (cell[1] + cell[3]) / 2.0 - size / 3.0,
                w: cell[2] - cell[0] - 2.0 * SNAP,
                bold: false,
                italic: false,
                mcid: None,
                uri: None,
                ..template.clone()
            });
        }
    }
    for (k, t) in tables.iter_mut().enumerate() {
        if t.header_rows == 0 && k >= pairs && k < strips_from && !repeats.iter().any(|r| r.0 == k)
        {
            t.header_rows = header_of(&t.rows);
        }
    }
    // A table that goes on a table parted at a row kept as laid out repeats its header rows.
    for &(t, from) in &repeats {
        let n = tables[from].header_rows;
        let head: Vec<Vec<PlannedCell>> = tables[from].rows[..n]
            .iter()
            .map(|r| {
                r.iter()
                    .map(|c| PlannedCell {
                        runs: c.runs.clone(),
                        row_span: c.row_span,
                        col_span: c.col_span,
                        status: c.status,
                        slotted: false,
                    })
                    .collect()
            })
            .collect();
        tables[t].rows.splice(0..0, head);
        tables[t].header_rows = n;
    }
    if template.is_some() {
        for &(t, r, k, _) in &icons {
            tables[t].rows[r][k].runs.pop();
        }
    }
    // The words that name each table with an icon: the first of its text, row by row.
    let named = |t: usize| -> String {
        tables[t]
            .rows
            .iter()
            .flatten()
            .map(|c| {
                c.runs
                    .iter()
                    .flat_map(|r| r.text.split_whitespace())
                    .take(NAME_WORDS)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .find(|w| !w.is_empty())
            .unwrap_or_default()
    };
    found.uncertain.extend(icon_losses(page, &icons, &named));
    found.tables.extend(tables);
}

/// The losses of the titles drawn as icons (`icons`: table, row, cell and box of each), one
/// for each table: `the table on page 2 that starts with "Time" has a drawing (an icon or a
/// mark) and no text in the cells 1 and 3 of its first row: they are left empty` (a cell
/// struck out with a cross holds a mark, which cannot be told from a small icon). `named`
/// gives the
/// first words of a table, which tell it from another table of the page (its anchor is not
/// known here); a table without text is `a table on page 2`. The cells are counted from 1 as
/// the row holds them.
fn icon_losses(
    page: u32,
    icons: &[(usize, usize, usize, [f32; 4])],
    named: &dyn Fn(usize) -> String,
) -> Vec<String> {
    let mut by_table: Vec<(usize, Vec<usize>)> = Vec::new();
    for &(t, _, k, _) in icons {
        match by_table.iter_mut().find(|(at, _)| *at == t) {
            Some((_, cells)) => cells.push(k + 1),
            None => by_table.push((t, vec![k + 1])),
        }
    }
    by_table
        .into_iter()
        .map(|(t, mut cells)| {
            cells.sort_unstable();
            let names: Vec<String> = cells.iter().map(usize::to_string).collect();
            let (which, left) = match names.split_last() {
                Some((last, [])) => (format!("cell {last}"), "it is left empty"),
                Some((last, rest)) => (
                    format!("cells {} and {last}", rest.join(", ")),
                    "they are left empty",
                ),
                None => (String::new(), ""),
            };
            let table = match named(t) {
                words if words.is_empty() => format!("a table on page {page}"),
                words => format!("the table on page {page} that starts with \"{words}\""),
            };
            format!(
                "{table} has a drawing (an icon or a mark) and no text in the {which} of its first row: \
                 {left}"
            )
        })
        .collect()
}

/// Puts the runs of each row of fields of `found.apart` in the flow in the order to read them,
/// cell by cell; other runs of the places of the flow from the first of them to the last (a
/// block beside the row, on its lines) follow them in their own order. The places stay, so the
/// rest of the page reads as before, and what is known of each run (the table cell it goes to,
/// a hold) moves with it. A cell's runs on a line that an earlier cell of the row also has get a
/// line of their own, so the two cells are never read as one line; each table whose runs moved
/// stands where its first run now stands.
fn read_apart(flow: &mut Flow, take: &mut Taking, found: &mut Found) {
    fn permute<T: Clone>(v: &mut [T], lo: usize, order: &[usize]) {
        if v.len() < lo + order.len() {
            return;
        }
        let moved: Vec<T> = order.iter().map(|&i| v[i].clone()).collect();
        for (k, x) in moved.into_iter().enumerate() {
            v[lo + k] = x;
        }
    }
    let rows = std::mem::take(&mut found.apart);
    if rows.is_empty() {
        return;
    }
    // Where each run of the flow as it was stands now.
    let mut now: Vec<usize> = (0..flow.runs.len()).collect();
    let mut fresh = flow.runs.iter().map(|r| r.line).max().unwrap_or(0);
    let mut moved_tables: Vec<usize> = Vec::new();
    for cells in rows {
        let cells: Vec<Vec<usize>> = cells
            .into_iter()
            .map(|c| c.into_iter().map(|i| now[i]).collect())
            .collect();
        let mut order: Vec<usize> = cells.iter().flatten().copied().collect();
        let (Some(&lo), Some(&hi)) = (order.iter().min(), order.iter().max()) else {
            continue;
        };
        let mut sorted = order.clone();
        sorted.sort_unstable();
        sorted.dedup();
        if sorted.len() != order.len() {
            continue;
        }
        let rest: Vec<usize> = (lo..=hi)
            .filter(|i| sorted.binary_search(i).is_err())
            .collect();
        order.extend(&rest);
        // Lines of a cell (or of the runs after the row) that an earlier cell of the row has
        // too.
        let mut owned: Vec<u32> = Vec::new();
        let mut lines: Vec<(usize, u32)> = Vec::new();
        for cell in cells.iter().chain(std::iter::once(&rest)) {
            let mine: Vec<u32> = cell.iter().map(|&i| flow.runs[i].line).collect();
            let mut renamed: Vec<(u32, u32)> = Vec::new();
            for (&i, &l) in cell.iter().zip(&mine) {
                if owned.contains(&l) {
                    let n = match renamed.iter().find(|r| r.0 == l) {
                        Some(r) => r.1,
                        None => {
                            fresh += 1;
                            renamed.push((l, fresh));
                            fresh
                        }
                    };
                    lines.push((i, n));
                }
            }
            owned.extend(mine);
        }
        for (i, n) in lines {
            flow.runs[i].line = n;
        }
        for &i in &order {
            if let Some((t, _, _)) = take.claimed[i]
                && !moved_tables.contains(&t)
            {
                moved_tables.push(t);
            }
        }
        // The flow index each original run moves to.
        let mut back: Vec<(usize, usize)> = Vec::new();
        for (k, &i) in order.iter().enumerate() {
            back.push((i, lo + k));
        }
        for n in now.iter_mut() {
            if (lo..=hi).contains(n)
                && let Some(&(_, to)) = back.iter().find(|b| b.0 == *n)
            {
                *n = to;
            }
        }
        permute(&mut flow.runs, lo, &order);
        permute(&mut flow.slots, lo, &order);
        permute(&mut flow.ids, lo, &order);
        // Each cell is a block of its own: its lines go on no line of the next cell.
        let mut k = lo;
        for cell in &cells {
            found.cells.push(flow.ids[k..k + cell.len()].to_vec());
            k += cell.len();
        }
        permute(&mut take.claimed, lo, &order);
        permute(&mut take.held, lo, &order);
        permute(&mut take.quietly, lo, &order);
        permute(&mut take.titles, lo, &order);
        permute(&mut found.bodies, lo, &order);
    }
    for t in moved_tables {
        let first = (0..flow.runs.len()).find(|&i| take.claimed[i].is_some_and(|c| c.0 == t));
        if let (Some(i), Some(table)) = (first, take.tables.get_mut(t)) {
            // The pieces of a run cut at a field edge share its place: a run before the table
            // that shares the place of the table's first run stays before it.
            let shared = i > 0 && flow.at[i - 1] == flow.at[i];
            table.at = flow.at[i] + usize::from(shared);
        }
    }
}

/// Each connected grid of `groups` (of the page's lines `hs` and `vs`) that the ruled detector
/// reads (`segmented`, see `tables::ruled_groups`) in its sections, each
/// judged as a grid of its own, top to bottom; a section of a grid that was cut is no grid's to
/// drop without a word.
fn grid_parts(
    page: u32,
    hs: &[Line],
    vs: &[Line],
    groups: &[(Vec<usize>, Vec<usize>)],
    segmented: &[bool],
    found: &mut Found,
) -> Vec<Part> {
    let mut cut_work = 0usize;
    let mut grids: Vec<Part> = Vec::new();
    for (id, (gh, gv)) in groups.iter().enumerate() {
        if !segmented.get(id).copied().unwrap_or(false) {
            continue;
        }
        let h: Vec<Line> = gh.iter().map(|&j| hs[j]).collect();
        let v: Vec<Line> = gv.iter().map(|&k| vs[k]).collect();
        let parts = sections(&h, &v, hs, &mut cut_work);
        let (cut, last) = (parts.len() > 1, parts.len().saturating_sub(1));
        grids.extend(parts.into_iter().enumerate().map(|(k, (h, v))| Part {
            h,
            v,
            cut,
            cut_below: k < last,
            cut_above: k > 0,
            id,
        }));
    }
    if cut_work > CUT_WORK {
        found.skipped.push(format!(
            "ruled grids on page {page} are cut in sections only in part: the page has too many \
             pieces of lines at the heights of their rules"
        ));
    }
    grids.sort_by(|a, b| {
        let top = |g: &Part| g.h.iter().map(|s| s.at).fold(f32::MIN, f32::max);
        top(b).total_cmp(&top(a))
    });
    grids
}

/// Cuts the runs of the page at the edges of the fields between rules (the frames under the
/// horizontal lines `hs` that `tops` names, see `frame_tops`, with their dividers among `vs`),
/// at a word gap, and at the column lines of the sections `grids`. The frames found.
fn cut_runs(
    page: u32,
    flow: &mut Flow,
    (hs, vs, tops): (&[Line], &[Line], &[Top]),
    grids: &[Part],
    found: &mut Found,
) -> Vec<Frame> {
    let frames = frames(hs, tops, vs);
    if frames.is_none() {
        found.skipped.push(format!(
            "label and value fields between rules on page {page} are not looked for: the page \
             has too many lines"
        ));
    }
    let mut frames = frames.unwrap_or_default();
    // A frame under a grid's lowest rule is a row of fields only when its text holds fields
    // with a value: text under a table's last rule is not.
    if frames.iter().any(|f| f.under_grid) {
        let lines = flow_lines(flow);
        let by_y = ByY::new(&flow.runs, &lines);
        frames.retain(|f| !f.under_grid || holds_values(flow, &by_y, f));
    }
    if !frames.is_empty() {
        apply_cuts(flow, field_cuts(flow, &frames));
    }
    if !cut_at_columns(flow, grids, hs, COLUMN_CUT_WORK) {
        found.skipped.push(format!(
            "text across column lines on page {page} is cut at them only in part: the page has \
             too many runs across its column lines"
        ));
    }
    frames
}

/// The columns of totals beside the sections `grids` (among the page's lines `hs` and `vs`,
/// those no grid takes in `taken`), with the tables of their totals planned in `tables` and
/// their runs in `claimed`.
fn totals_tables(
    page: u32,
    flow: &Flow,
    by_y: &ByY,
    (hs, vs, taken): (&[Line], &[Line], &[bool]),
    grids: &[Part],
    (claimed, tables): (&mut [Claim], &mut Vec<Planned>),
    found: &mut Found,
) -> Vec<Side> {
    let edged: Vec<(Vec<f32>, Vec<f32>)> = grids.iter().map(|p| edges(&p.h, &p.v)).collect();
    let beside: Vec<Beside<'_>> = edged
        .iter()
        .filter(|(xs, ys)| xs.len() >= 2 && ys.len() >= 2)
        .map(|(xs, ys)| Beside {
            left: xs[0],
            right: xs[xs.len() - 1],
            ys,
        })
        .collect();
    let mut work = 0;
    let sides = side_columns(flow, by_y, hs, vs, taken, &beside, &mut work);
    if work > SIDE_WORK {
        found.skipped.push(format!(
            "columns of totals beside ruled tables on page {page} are not looked for: the page \
             has too many lines"
        ));
    }
    for (side, strip) in sides
        .iter()
        .flat_map(|s| s.strips.iter().map(move |t| (s, t)))
    {
        let StripKind::Totals(totals) = &strip.kind else {
            continue;
        };
        let list: Vec<&Field> = totals.iter().collect();
        let Some(mut table) = pairs_table(
            flow,
            &list,
            totals_top(flow, totals),
            (SIDE_FOUND_BY, Detector::SideTotals),
        ) else {
            continue;
        };
        // The rule over the strip, across its column.
        table.drawn = Some([side.x0, strip.top, side.x1, strip.top]);
        claim(claimed, tables.len(), &list);
        tables.push(table);
    }
    sides
}

/// The rows of fields between rules in `frames` (of the page's horizontal rules `hs`), among
/// the runs `busy` does not name (`tabled` the runs of ruled tables), planned in `tables` with
/// their runs in `claimed`; the runs of rows left as text go to `held`.
#[allow(clippy::too_many_arguments)]
fn strip_tables(
    page: u32,
    flow: &Flow,
    by_y: &ByY,
    frames: &[Frame],
    (hs, table_rules): (&[Line], &[Line]),
    busy: &[bool],
    tabled: &[bool],
    claimed: &mut [Claim],
    held: &mut [bool],
    tables: &mut Vec<Planned>,
    found: &mut Found,
) {
    let mut strip_claims = vec![None; flow.runs.len()];
    let mut bodies = Vec::new();
    let text_sizes = layoutregions::file::text_sizes(&flow.runs);
    field_strips(
        page,
        flow,
        by_y,
        frames,
        hs,
        table_rules,
        &|i| busy[i],
        &|i| tabled[i],
        &text_sizes,
        &mut strip_claims,
        held,
        tables,
        &mut found.uncertain,
        &mut found.doubts,
        &mut bodies,
        &mut found.apart,
        &mut found.laid,
    );
    // The runs of each frame of column titles over items, by the frame, and its titles.
    if !bodies.is_empty() {
        found.bodies = vec![None; flow.runs.len()];
        for (ids, names) in bodies {
            let id = found.body_labels.len() as u32;
            for i in ids {
                found.bodies[i] = Some(id);
            }
            found.body_labels.push(names);
        }
    }
    for (c, s) in claimed.iter_mut().zip(strip_claims) {
        if s.is_some() {
            *c = s;
        }
    }
}

/// A section's own top rule that starts right of its left edge by more than this share of its
/// width is short of the edge: a rule a little shorter is the same rule.
const OWN_LEFT: f32 = 0.05;

/// Where the own top rule of a section at height `top` starts, when it starts right of the
/// section's left edge `left` (see [`OWN_LEFT`]; `right` is its right edge) and a rule of
/// another block at that height (among the page's `hs`, sorted by height) covers most of the
/// stretch from `left` up to it; else `left`. `h` are the section's own horizontal segments.
fn own_left(h: &[Line], hs: &[Line], top: f32, (left, right): (f32, f32)) -> f32 {
    let Some(from) = h
        .iter()
        .filter(|s| (s.at - top).abs() <= SNAP)
        .map(|s| s.from)
        .reduce(f32::min)
    else {
        return left;
    };
    if from - left <= OWN_LEFT * (right - left) {
        return left;
    }
    let lo = hs.partition_point(|s| s.at < top - SNAP);
    let other = hs[lo..]
        .iter()
        .take_while(|s| s.at <= top + SNAP)
        .any(|s| s.from <= left + SNAP && s.to < from && s.to - left >= 0.9 * (from - left));
    if other { from } else { left }
}

/// The runs of `title` (the line right over a section's top rule at height `top`) that are
/// not the section's, each with the rule it stands over: a run whose whole extent (its ink,
/// without the blanks drawn before and after it, within a snap) stands over a rule of another block at that height (among the page's `hs`,
/// sorted by height) that lies outside the section's columns (`left` to `right`). Two blocks
/// side by side, each under its own rule, have their titles on one line: the caption of a
/// table is the title over its own rule, and the title over the other rule heads the other
/// block. A title that only reaches past its table's side, with no other rule under it
/// there, stays whole. So does a run that reaches over both rules (both titles in one show,
/// with no column rule between them to cut it): no part of it is handed to a block it does
/// not stand over as a whole, and it stays the line over the section it was taken for.
fn over_other_rule(
    runs: &[Run],
    hs: &[Line],
    title: &[usize],
    top: f32,
    (left, right): (f32, f32),
) -> Vec<(usize, Line)> {
    let lo = hs.partition_point(|s| s.at < top - SNAP);
    let beside: Vec<&Line> = hs[lo..]
        .iter()
        .take_while(|s| s.at <= top + SNAP)
        .filter(|s| s.to <= left + SNAP || s.from >= right - SNAP)
        .collect();
    title
        .iter()
        .filter_map(|&i| {
            let r = &runs[i];
            // Where its ink stands: without the blanks it starts and ends with (their share
            // of the run's width by its characters).
            let chars = r.text.chars().count().max(1) as f32;
            let lead = (r.text.chars().count() - r.text.trim_start().chars().count()) as f32;
            let end = r.text.trim_end().chars().count() as f32;
            let (x0, x1) = (r.x + r.w * lead / chars, r.x + r.w * end / chars);
            let over = beside
                .iter()
                .find(|s| s.from <= x0 + SNAP && x1 <= s.to + SNAP)?;
            Some((i, **over))
        })
        .collect()
}

/// Gives each title over the rule of another block (see [`over_other_rule`]) that no table
/// took since to the table read under that rule, as its caption: the table whose drawn box
/// has its top at the rule and lies within the rule's stretch. The table then stands where
/// its title stands, so the title heads its own block and not the block beside it. A title
/// with no such table stays text where it stands.
fn head_blocks(flow: &Flow, take: &mut Taking) {
    for (i, rule) in std::mem::take(&mut take.beside) {
        if take.claimed[i].is_some() || take.titles[i] {
            continue;
        }
        let under = take.tables.iter().position(|t| {
            t.drawn.is_some_and(|b| {
                (b[3] - rule.at).abs() <= SNAP && b[0] >= rule.from - SNAP && b[2] <= rule.to + SNAP
            })
        });
        if let Some(t) = under {
            take.claimed[i] = Some((t, CAPTION_ROW as usize, 0));
            take.tables[t].at = take.tables[t].at.min(flow.at[i]);
        }
    }
}

/// The column of totals of `sides` that stands beside the section of column edges `xs` and
/// row edges `ys` (from the top) with a strip that joins it: a strip that starts within the
/// section.
fn joined<'s>(sides: &'s [Side], xs: &[f32], ys: &[f32]) -> Option<&'s Side> {
    let (right, top, bottom) = (*xs.last()?, *ys.first()?, *ys.last()?);
    sides.iter().find(|s| {
        let gap = s.x0 - right;
        gap > SNAP
            && gap <= s.gap
            && s.strips.iter().any(|st| {
                matches!(st.kind, StripKind::Joins)
                    && st.top <= top + SNAP
                    && st.top > bottom + SNAP
            })
    })
}

/// What the title search of a section looks at and marks.
struct TitlePlace<'a> {
    flow: &'a Flow,
    by_y: &'a ByY,
    claimed: &'a [Option<(usize, usize, usize)>],
    titles: &'a mut Vec<bool>,
    /// The section's column edges.
    xs: &'a [f32],
    work: &'a mut usize,
}

impl TitlePlace<'_> {
    /// The runs between the heights `lo` and `hi` over the section that no table and no
    /// title has taken.
    fn free(&self, lo: f32, hi: f32) -> Vec<usize> {
        let (left, right) = (self.xs[0], self.xs[self.xs.len() - 1]);
        self.by_y
            .runs_between(lo, hi)
            .into_iter()
            .filter(|&i| {
                let r = &self.flow.runs[i];
                let (cx, _) = middle(r);
                !r.off_axis
                    && self.claimed[i].is_none()
                    && !self.titles[i]
                    && cx > left
                    && cx < right
                    && !r.text.trim().is_empty()
            })
            .collect()
    }

    fn take(&mut self, title: &[usize]) {
        for &i in title {
            self.titles[i] = true;
        }
    }

    /// The title right over the grid's top rule at `top`: no column rule of the page
    /// (`vs`, sorted by place) may cross it.
    fn over_grid(&mut self, vs: &[Line], top: f32) -> Vec<usize> {
        let runs = self.free(top, top + 2.0 * MAX_CAPTION_SIZE);
        let (left, right) = (self.xs[0] + SNAP, self.xs[self.xs.len() - 1] - SNAP);
        let work = &mut *self.work;
        let mut crossed = |a: f32, b: f32| column_across(vs, (left, right), (a, b), work);
        let title = title_over(&self.flow.runs, &runs, top, f32::MAX, &mut crossed);
        self.take(&title);
        title
    }

    /// The title right over the cut at the section's bottom (`ys` from the top): no inner
    /// column rule of the section (`v`) may cross it. Its runs leave the section, and a
    /// lowest row of one cell that held only them goes too, with its rules of `h`.
    fn above_cut(&mut self, v: &[Line], ys: &mut Vec<f32>, h: &mut Vec<Line>) -> Vec<usize> {
        let n = ys.len();
        let runs = self.free(ys[n - 1], ys[0]);
        let (left, right) = (self.xs[0] + SNAP, self.xs[self.xs.len() - 1] - SNAP);
        let inner = |s: &&Line| s.at > left && s.at < right;
        let low = runs
            .iter()
            .map(|&i| self.flow.runs[i].y)
            .fold(f32::MAX, f32::min);
        let ceiling = ys
            .iter()
            .copied()
            .filter(|e| *e > low)
            .fold(f32::MAX, f32::min);
        let mut crossed = |a: f32, b: f32| v.iter().filter(inner).any(|s| s.from < b && s.to > a);
        let title = title_over(&self.flow.runs, &runs, ys[n - 1], ceiling, &mut crossed);
        self.take(&title);
        if !title.is_empty() && n >= 3 {
            let (lo, hi) = (ys[n - 1], ys[n - 2]);
            let empty = runs.iter().all(|&i| {
                self.titles[i] || {
                    let (_, cy) = middle(&self.flow.runs[i]);
                    cy > hi || cy < lo
                }
            });
            let parted = v
                .iter()
                .filter(inner)
                .any(|s| s.from < hi - SNAP && s.to > lo + SNAP);
            if empty && !parted {
                ys.pop();
                h.retain(|s| s.at >= hi - SNAP);
            }
        }
        title
    }
}

/// Cuts each run that an inner column rule of a section of `parts` crosses in the white space
/// between two of its words, where the engine says (see `table::ruled::column_cuts`, with
/// the page's horizontal rules `hs`). A cut part keeps the run's place in the reading order.
/// False when more than `budget` steps were needed: the runs past them stay whole.
fn cut_at_columns(flow: &mut Flow, parts: &[Part], hs: &[Line], budget: usize) -> bool {
    let parts: Vec<GridPart<'_>> = parts
        .iter()
        .map(|p| GridPart {
            h: &p.h,
            v: &p.v,
            cut: p.cut,
        })
        .collect();
    let (cuts, done) = column_cuts(&flow.runs, &parts, hs, budget);
    apply_cuts(flow, cuts);
    done
}

/// Cuts each run `cuts` names (by its place in `flow`, in order) at its gaps listed (sorted):
/// the parts keep the run's slot and its place in the reading order.
fn apply_cuts(flow: &mut Flow, cuts: Vec<(usize, Vec<usize>)>) {
    if cuts.is_empty() {
        return;
    }
    let all = std::mem::take(flow);
    let extra: usize = cuts.iter().map(|c| c.1.len()).sum();
    let n = all.runs.len() + extra;
    let mut out = Flow {
        runs: Vec::with_capacity(n),
        slots: Vec::with_capacity(n),
        at: Vec::with_capacity(n),
        ids: Vec::with_capacity(n),
    };
    let mut next = cuts.into_iter().peekable();
    let places = all.at.into_iter().zip(all.ids);
    for (i, ((run, slot), (place, id))) in
        all.runs.into_iter().zip(all.slots).zip(places).enumerate()
    {
        let Some((_, at)) = next.next_if(|c| c.0 == i) else {
            out.runs.push(run);
            out.slots.push(slot);
            out.at.push(place);
            out.ids.push(id);
            continue;
        };
        // From the right, so the gaps to the left keep their numbers.
        let mut parts: Vec<Run> = Vec::with_capacity(at.len() + 1);
        let mut rest = run;
        for &k in at.iter().rev() {
            let Some((before, after)) = rest.cut_at(k) else {
                break;
            };
            parts.push(after);
            rest = before;
        }
        parts.push(rest);
        for part in parts.into_iter().rev() {
            out.runs.push(part);
            out.slots.push(slot);
            out.at.push(place);
            out.ids.push(id);
        }
    }
    *flow = out;
}

/// Words of a table's first cell with text that name the table in a loss.
const NAME_WORDS: usize = 6;

/// The first [`NAME_WORDS`] words of the first cell of `table` (row by row) that holds text,
/// its runs in the order of `runs`: what names the table in a loss, between quotes, so a
/// backslash in the text is escaped first (`\\`), then a quote (`\"`).
fn first_words(runs: &[Run], table: &TableOut) -> String {
    let words = |c: &layoutregions::extract::table::CellOut| {
        let mut idx = c.runs.clone();
        idx.sort_unstable();
        idx.iter()
            .flat_map(|&i| runs[i].text.split_whitespace())
            .take(NAME_WORDS)
            .collect::<Vec<_>>()
            .join(" ")
    };
    table
        .rows
        .iter()
        .flatten()
        .map(words)
        .find(|w| !w.is_empty())
        .unwrap_or_default()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
}

/// What stands for a title drawn as an icon while the first row is judged as a header: a
/// word like any title. It is never written.
const ICON: &str = "(icon)";

/// Steps one page may take to look for icons in the cells of its tables.
const ICON_WORK: usize = 1_000_000;

/// Whether something drawn lies inside `cell` (x0, y0, x1, y1), off its sides. `strokes` are
/// the boxes of `rules` and the `shapes` (what the page draws in curves and slanted lines: an
/// icon of filled curves has no rule in it) sorted by their bottom, built at the first look.
fn drawn_inside(
    strokes: &mut Option<Vec<[f32; 4]>>,
    (rules, shapes): (&[Rule], &[[f32; 4]]),
    cell: [f32; 4],
    work: &mut usize,
) -> bool {
    let boxes = strokes.get_or_insert_with(|| {
        let mut b: Vec<[f32; 4]> = rules
            .iter()
            .map(|r| {
                [
                    r.x0.min(r.x1),
                    r.y0.min(r.y1),
                    r.x0.max(r.x1),
                    r.y0.max(r.y1),
                ]
            })
            .chain(shapes.iter().copied())
            .collect();
        b.sort_by(|a, b| a[1].total_cmp(&b[1]));
        b
    });
    let lo = boxes.partition_point(|b| b[1] < cell[1] + SNAP);
    for b in &boxes[lo..] {
        *work += 1;
        crate::work::add(1);
        if b[1] > cell[3] - SNAP || *work > ICON_WORK {
            return false;
        }
        if b[0] > cell[0] + SNAP && b[2] < cell[2] - SNAP && b[3] < cell[3] - SNAP {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(at: f32, from: f32, to: f32) -> Line {
        Line { at, from, to }
    }

    /// A run of `text` on the baseline 100 in the size 10, 6 points a character, with a gap
    /// at each stretch of spaces.
    fn spaced(text: &str, x: f32) -> Run {
        let mut gaps = Vec::new();
        let mut words = 0u32;
        let mut prev = ' ';
        for (k, c) in text.char_indices() {
            if c != ' ' && prev == ' ' && k > 0 {
                gaps.push(crate::layout::Gap {
                    words,
                    from: x + 6.0 * (text[..k].trim_end().chars().count()) as f32,
                    to: x + 6.0 * k as f32,
                });
            }
            if c != ' ' && prev == ' ' {
                words += 1;
            }
            prev = c;
        }
        Run {
            page: 1,
            text: text.into(),
            x,
            y: 100.0,
            w: 6.0 * text.chars().count() as f32,
            h: 10.0,
            size: 10.0,
            bold: false,
            italic: false,
            family: 0,
            mcid: None,
            uri: None,
            line: 0,
            off_axis: false,
            note: false,
            gaps: crate::layout::Gaps::new(gaps),
        }
    }

    /// A grid of one row from 90 to 120 over the column edges `xs`, its rules drawn the full
    /// height.
    fn one_row(xs: &[f32]) -> Part {
        let (left, right) = (xs[0], xs[xs.len() - 1]);
        Part {
            h: vec![seg(90.0, left, right), seg(120.0, left, right)],
            v: xs.iter().map(|&x| seg(x, 90.0, 120.0)).collect(),
            cut: false,
            cut_below: false,
            cut_above: false,
            id: 0,
        }
    }

    fn flow_of(runs: Vec<Run>) -> Flow {
        let n = runs.len();
        Flow::new(runs, vec![crate::layout::Slot::Free; n])
    }

    /// The work steps of asking whether the rows of a table part a drawn cell, the table one
    /// drawn row of `n` rows of two cells, each cell one line that goes on from the line over
    /// it (no stop, a small letter), so that each line is looked at.
    fn parted_work(n: usize) -> Option<u64> {
        let mut runs = Vec::new();
        let mut rows = Vec::new();
        for k in 0..n {
            let y = 10.0 + 12.0 * (n - k) as f32;
            for x in [40.0f32, 200.0] {
                runs.push(Run {
                    y,
                    ..spaced("plim wex", x)
                });
            }
            rows.push(
                (0..2)
                    .map(|c| layoutregions::extract::table::CellOut {
                        runs: vec![2 * k + c],
                        row_span: 1,
                        col_span: 1,
                        status: None,
                    })
                    .collect(),
            );
        }
        let table = TableOut {
            rows,
            ..TableOut::default()
        };
        let ys = [12.0 * (n + 2) as f32, 0.0];
        let before = crate::work::work_steps()?;
        assert!(!parts_a_cell(&runs, &table, &ys));
        let after = crate::work::work_steps()?;
        Some(after - before)
    }

    /// Whether the rows of a table part a drawn cell is asked with work in line with its runs,
    /// not their square: each line is looked up among the lines of its own row. Measured
    /// 17,497 steps for 5,000 runs and 69,997 for 20,000 (4.0 times); a look at every run of the
    /// table took 199,980,000 for 20,000.
    #[test]
    fn asking_whether_rows_part_a_cell_costs_work_in_line_with_the_runs() {
        let (Some(small), Some(large)) = (parted_work(2_500), parted_work(10_000)) else {
            // A release build does not count work.
            return;
        };
        assert!(
            large < 5 * small,
            "{small} steps for 5,000 runs, {large} for 20,000"
        );
    }

    /// Whether the rows of a table of one drawn row part a drawn cell: a first row of a cell over
    /// two columns and a cell in the third, `upper` in it alone on its line; a second row of a
    /// cell in each column, the second holding `middle`, the third `lower`, on a line under it.
    fn spans_part(upper: &str, middle: &str, lower: &str) -> bool {
        let at = |text: &str, x: f32, y: f32| Run {
            y,
            ..spaced(text, x)
        };
        let runs = vec![
            at(upper, 300.0, 200.0),
            at(middle, 160.0, 188.0),
            at(lower, 300.0, 188.0),
        ];
        let cell = |runs: Vec<usize>, col_span: u32| layoutregions::extract::table::CellOut {
            runs,
            row_span: 1,
            col_span,
            status: None,
        };
        let table = TableOut {
            rows: vec![
                vec![cell(vec![], 2), cell(vec![0], 1)],
                vec![cell(vec![], 1), cell(vec![1], 1), cell(vec![2], 1)],
            ],
            ..TableOut::default()
        };
        parts_a_cell(&runs, &table, &[300.0, 0.0])
    }

    /// Cells are told apart by the column they start in, not by their place in their row: in a
    /// row whose first cell spans two columns, its second cell stands in the third column. A
    /// line there that goes on into the third column of the next row parts a cell; a line of the
    /// second column of the next row (the second cell there) is another column's.
    #[test]
    fn a_parted_cell_is_found_by_the_column_a_cell_starts_in() {
        assert!(spans_part("over the plim", "", "with the gorm"));
        assert!(!spans_part("over the plim", "with the gorm", "Tolt"));
        // A line that opens anew parts nothing.
        assert!(!spans_part("over the plim", "", "With the gorm"));
    }

    /// Whether the rows of a table of one drawn row part a drawn cell: a first row of a cell
    /// over two rows in the first column, then `second` and `third` in the second and third
    /// columns, alone on their line; a second row of a cell in each of the second and third
    /// columns (the first is the cell from above), holding `lower` in `column`, on a line under.
    fn row_spans_part(second: &str, third: &str, lower: &str, column: usize) -> bool {
        let at = |text: &str, x: f32, y: f32| Run {
            y,
            ..spaced(text, x)
        };
        let x = [40.0f32, 160.0, 300.0];
        let runs = vec![
            at(second, x[1], 200.0),
            at(third, x[2], 200.0),
            at(lower, x[column], 188.0),
        ];
        let cell = |runs: Vec<usize>, row_span: u32| layoutregions::extract::table::CellOut {
            runs,
            row_span,
            col_span: 1,
            status: None,
        };
        let (d, e) = if column == 1 {
            (vec![2], vec![])
        } else {
            (vec![], vec![2])
        };
        let table = TableOut {
            rows: vec![
                vec![cell(vec![], 2), cell(vec![0], 1), cell(vec![1], 1)],
                vec![cell(d, 1), cell(e, 1)],
            ],
            ..TableOut::default()
        };
        parts_a_cell(&runs, &table, &[300.0, 0.0])
    }

    /// The columns of the cells of a row under a cell over two rows start after that cell: a
    /// line of the third column that goes on into the third column of the next row parts a
    /// cell, and a line of the second column does not go on into the third.
    #[test]
    fn a_parted_cell_is_found_by_its_column_under_a_cell_over_two_rows() {
        assert!(row_spans_part("", "over the plim", "with the gorm", 2));
        assert!(!row_spans_part("over the plim", "", "with the gorm", 2));
        assert!(row_spans_part("over the plim", "", "with the gorm", 1));
    }

    /// Two titles on one line, each over the rule of its own
    /// block. The title over the other block's rule is not the caption of the table under
    /// the section's own rule; a title over the table's own rule stays, however far it
    /// reaches, and so does a title with no other rule under it.
    #[test]
    fn a_title_over_another_rule_is_not_the_caption() {
        let runs = [spaced("Staff", 42.0), spaced("Wages", 282.0)];
        let own = seg(96.0, 282.0, 458.0);
        let other = seg(96.0, 42.0, 270.0);
        let ask = |hs: &[Line], cols: (f32, f32)| -> Vec<usize> {
            over_other_rule(&runs, hs, &[0, 1], 96.0, cols)
                .iter()
                .map(|o| o.0)
                .collect()
        };
        // The left title stands over the other rule: it leaves, with that rule.
        let found = over_other_rule(&runs, &[other, own], &[0, 1], 96.0, (282.0, 458.0));
        assert_eq!(found, [(0, other)]);
        // The same from the other side: the section left, the other rule right of it.
        assert_eq!(ask(&[other, own], (42.0, 270.0)), [1]);
        // One rule across both titles, the section as wide as it: the whole line stays.
        assert_eq!(ask(&[seg(96.0, 42.0, 458.0)], (42.0, 458.0)), [0usize; 0]);
        // No rule under the left title: it only reaches past the table's side and stays.
        assert_eq!(ask(&[own], (282.0, 458.0)), [0usize; 0]);
        // The other rule at another height is no rule of that line.
        for (at, leaves) in [(96.0 + SNAP, true), (96.0 + SNAP + 0.5, false)] {
            let hs = [own, seg(at, 42.0, 270.0)];
            assert_eq!(ask(&hs, (282.0, 458.0)) == [0], leaves, "{at}");
        }
        // The other rule ends before the title does (42 to 72), by more than a snap: the
        // title does not stand over it with its whole extent and stays where it is.
        for (to, leaves) in [(72.0 - SNAP, true), (71.5 - SNAP, false)] {
            let hs = [seg(96.0, 30.0, to), own];
            assert_eq!(ask(&hs, (282.0, 458.0)) == [0], leaves, "{to}");
        }
        // And it starts after the title does.
        for (from, leaves) in [(42.0 + SNAP, true), (42.5 + SNAP, false)] {
            let hs = [seg(96.0, from, 270.0), own];
            assert_eq!(ask(&hs, (282.0, 458.0)) == [0], leaves, "{from}");
        }
        // Both titles in one run (one show with blanks between
        // them, 42 to 312). Its middle stands over the other rule, but the run reaches over
        // both rules and no column rule cuts it: it is handed to no other block and stays
        // the line over the section, from either side.
        let joined = [spaced(&format!("Staff{}Wages", " ".repeat(35)), 42.0)];
        for cols in [(282.0, 458.0), (42.0, 270.0)] {
            let found = over_other_rule(&joined, &[other, own], &[0], 96.0, cols);
            assert_eq!(found, [], "{cols:?}");
        }
        // A blank drawn before the title is no ink. The title
        // whose show string starts with a blank (6 wide, drawn from 36) has its ink from 42
        // and stands over the other rule from end to end; so does one with two blanks from
        // 30. With its ink from 39 (the blank from 33) it starts more than a snap before the
        // rule and stays.
        for (x, text, leaves) in [
            (36.0, " Staff", true),
            (30.0, "  Staff", true),
            (33.0, " Staff", false),
        ] {
            let runs = [spaced(text, x), spaced("Wages", 282.0)];
            let found = over_other_rule(&runs, &[other, own], &[0, 1], 96.0, (282.0, 458.0));
            assert_eq!(found == [(0, other)], leaves, "{x} {text:?}");
        }
        // A rule that lies within the section's columns is the section's own.
        assert_eq!(
            ask(&[seg(96.0, 42.0, 300.0), own], (282.0, 458.0)),
            [0usize; 0]
        );
    }

    /// The engine says where a column rule cuts a run (see `table::ruled::column_cuts`); the
    /// reader cuts its own run there, and the parts keep its place.
    #[test]
    fn a_column_rule_cuts_a_run_between_two_words() {
        // "AA  BB CC" from 0: AA ends at 12, BB starts at 24; the rule at 20 lies in the gap.
        let mut flow = flow_of(vec![spaced("AA  BB CC", 0.0)]);
        assert!(cut_at_columns(
            &mut flow,
            &[one_row(&[-10.0, 20.0, 100.0])],
            &[],
            100
        ));
        let texts: Vec<&str> = flow.runs.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, ["AA", " BB CC"]);
        assert_eq!((flow.runs[0].x, flow.runs[0].w), (0.0, 12.0));
        assert_eq!((flow.runs[1].x, flow.runs[1].w), (24.0, 30.0));
        assert_eq!(flow.runs[1].gaps.len(), 1);
        assert_eq!(flow.runs[1].gaps[0].words, 1);
        assert_eq!(flow.at, [0, 0]);
    }

    #[test]
    fn cuts_past_the_budget_leave_the_rest_whole() {
        let runs: Vec<Run> = (0..3).map(|_| spaced("AA  BB", 0.0)).collect();
        let mut flow = flow_of(runs);
        assert!(!cut_at_columns(
            &mut flow,
            &[one_row(&[-10.0, 20.0, 100.0])],
            &[],
            2
        ));
        let texts: Vec<&str> = flow.runs.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, ["AA", " BB", "AA", " BB", "AA  BB"]);
    }

    /// A run of `text` at `x` on the baseline `y` in `size`, 0.6 of the size a character, with
    /// no gaps.
    fn sized(text: &str, x: f32, y: f32, size: f32, line: u32) -> Run {
        Run {
            y,
            w: 0.6 * size * text.chars().count() as f32,
            h: size,
            size,
            line,
            gaps: crate::layout::Gaps::default(),
            ..spaced(text, x)
        }
    }

    /// A value run of `text` from `x` on the value line of [`fields_row`], with one gap `gap`
    /// wide after its first `chars` characters (its first group, with what leads it).
    fn grouped(text: &str, x: f32, chars: usize, gap: f32) -> Run {
        let mut r = sized(text, x, 100.0, 9.5, 1);
        r.w += gap - 5.7;
        let from = x + 5.7 * chars as f32;
        r.gaps = crate::layout::Gaps::new(vec![crate::layout::Gap {
            words: text[..text.char_indices().nth(chars).map_or(0, |c| c.0)]
                .split_whitespace()
                .count() as u32,
            from,
            to: from + gap,
        }]);
        r
    }

    /// One row of fields between the rules at 96 and 121 from 40 to 220 with the drawn
    /// `dividers`: small `labels` (text and start) on one line over the `values`, through
    /// the pass that cuts the runs and the pass that reads the rows. Whether a run was cut,
    /// the tables found, the losses that say [`IN_NUMBER`], whether every run is kept as
    /// text with that doubt, and all the losses.
    fn fields_row(
        labels: &[(&str, f32)],
        values: Vec<Run>,
        dividers: &[f32],
    ) -> (bool, usize, usize, bool, usize) {
        use layoutregions::extract::pairs::strips::IN_NUMBER;
        let mut runs: Vec<Run> = labels
            .iter()
            .map(|&(text, x)| sized(text, x, 113.0, 6.6, 0))
            .collect();
        runs.extend(values);
        let mut flow = flow_of(runs);
        let frames = [Frame {
            x0: 40.0,
            x1: 220.0,
            bottom: 96.0,
            top: 121.0,
            dividers: dividers.to_vec(),
            spans: vec![(96.0, 121.0)],
            under_grid: false,
        }];
        // The pass before the rows are read: where the runs are cut.
        let cuts = field_cuts(&flow, &frames);
        let cut = !cuts.is_empty();
        apply_cuts(&mut flow, cuts);
        let lines = flow_lines(&flow);
        let by_y = ByY::new(&flow.runs, &lines);
        let hs = [seg(96.0, 40.0, 220.0), seg(121.0, 40.0, 220.0)];
        let none = vec![false; flow.runs.len()];
        let mut claimed = vec![None; flow.runs.len()];
        let mut held = vec![false; flow.runs.len()];
        let mut tables = Vec::new();
        let mut found = Found::default();
        strip_tables(
            1,
            &flow,
            &by_y,
            &frames,
            (&hs, &[]),
            &none,
            &none,
            &mut claimed,
            &mut held,
            &mut tables,
            &mut found,
        );
        let said = found
            .uncertain
            .iter()
            .filter(|u| u.contains(IN_NUMBER))
            .count();
        let kept = held.iter().all(|&h| h) && found.doubts.iter().any(|d| d.1 == IN_NUMBER);
        (cut, tables.len(), said, kept, found.uncertain.len())
    }

    /// No run cut, no table, one loss that says the edge in the number, every run kept.
    const KEPT_AS_TEXT: (bool, usize, usize, bool, usize) = (false, 0, 1, true, 1);

    /// A row of fields between rules with a drawn
    /// divider in the digit group gap of a number, or inside the number, is neither cut at the
    /// gap nor read with the number in one field: the digits say one number and the divider
    /// says two fields. No run of it is cut, no table takes it, and its text is kept as it
    /// stands, which is said. With the divider less than a character into the number, out of
    /// reach of the gap, the row is read as fields, the amount whole.
    #[test]
    fn a_row_of_fields_with_a_divider_in_a_digit_group_gap_is_kept_as_text() {
        // The number starts at 130, its group gap 1.6 wide after its first group.
        let read = |number: &str, divider: f32, count: Option<&str>| {
            let first = number.chars().take_while(char::is_ascii_digit).count();
            let mut values: Vec<Run> = count
                .map(|c| sized(c, 44.0, 100.0, 9.5, 1))
                .into_iter()
                .collect();
            values.push(grouped(number, 130.0, first, 1.6));
            fields_row(
                &[("Count", 44.0), ("Amount", divider + 12.0)],
                values,
                &[divider],
            )
        };
        let amount = "1\u{2009}234,56";
        for count in [None, Some("7")] {
            for divider in [135.0, 136.0, 140.0] {
                assert_eq!(
                    read(amount, divider, count),
                    KEPT_AS_TEXT,
                    "divider at {divider}"
                );
            }
            assert_eq!(read("123\u{2009}456", 148.0, count), KEPT_AS_TEXT);
        }
        // Out of reach of the gap: a row of two fields, nothing said.
        assert_eq!(read(amount, 133.0, Some("7")), (false, 1, 0, false, 0));
    }

    /// A number led by a sign (`-`, `+`, U+2212), an opening
    /// bracket, a currency sign or a currency code, with a drawn divider in its digit group
    /// gap, is kept as text and said: no table holds the sign and the first group as the
    /// value of the field before the divider. The other way: letters before the first digit
    /// that are no currency code make a code, cut at the divider as before.
    #[test]
    fn a_row_of_fields_with_a_divider_in_the_group_gap_of_a_signed_number_is_kept_as_text() {
        // The value run starts at 130, the divider 0.8 into its gap of 1.6.
        let read = |text: &str, chars: usize| {
            let divider = 130.0 + 5.7 * chars as f32 + 0.8;
            let mut value = grouped(text, 130.0, chars, 1.6);
            value.w -= 4.1;
            fields_row(
                &[("Count", 44.0), ("Amount", divider + 12.0)],
                vec![value],
                &[divider],
            )
        };
        for (text, chars) in [
            ("\u{2212}1 234,56", 2),
            ("(1 234,56)", 2),
            ("[1 234]", 2),
            ("\u{20ac}1 234,56", 2),
            ("$12 345.00", 3),
            ("EUR1 234,56", 4),
            ("-\u{20ac}1 234,56", 3),
            ("\u{20ac} 1 234,56", 3),
            ("EUR 1 234,56", 5),
            ("AB 1 234", 4),
        ] {
            assert_eq!(read(text, chars), KEPT_AS_TEXT, "{text}");
        }
        for (text, chars) in [("AB1 234,56", 3), ("Nr1 234", 3), ("#1 234,56", 2)] {
            assert_eq!(read(text, chars), (true, 1, 0, false, 0), "{text}");
        }
    }

    /// A field edge from the start of a label (no drawn divider)
    /// in the digit group gap of a number or inside the number leaves the row as text, as a
    /// drawn divider there does, and says so. The other way: a value line with no group after
    /// its gap is cut at the label's start and read as a row of two fields.
    #[test]
    fn a_row_of_fields_with_a_label_start_in_a_number_is_kept_as_text() {
        // The value line starts at 44, its second word under the second label.
        let read = |labels: [&str; 2], second: f32, text: &str, gap: f32| {
            let first = text.chars().take_while(|c| *c != ' ').count();
            fields_row(
                &[(labels[0], 44.0), (labels[1], second)],
                vec![grouped(text, 44.0, first, gap)],
                &[],
            )
        };
        for (labels, second, text, gap) in [
            (["A", "B"], 58.0, "12 345", 2.6),
            (["A", "B"], 56.0, "7 500", 6.3),
            (["A", "B"], 56.0, "7 500,00", 6.3),
            (["No", "Qty"], 60.0, "12 345", 4.6),
            (["No", "Qty"], 62.0, "12 345", 6.6),
            // The label start over the middle of "345", away from the group gap.
            (["A", "B"], 68.0, "12 345", 2.6),
            (["No", "Qty"], 68.0, "12 345", 4.6),
        ] {
            assert_eq!(
                read(labels, second, text, gap),
                KEPT_AS_TEXT,
                "{text} under {second}"
            );
        }
        for (labels, second, text, gap) in [
            (["A", "B"], 58.0, "12 3456", 2.6),
            (["No", "Qty"], 60.0, "12 34,5", 4.6),
        ] {
            assert_eq!(
                read(labels, second, text, gap),
                (true, 1, 0, false, 0),
                "{text} under {second}"
            );
        }
    }

    /// A backslash and a quote in the first words that name a table in a loss are escaped: the
    /// name stands between quotes in the loss.
    #[test]
    fn a_quote_in_a_table_name_is_escaped() {
        use layoutregions::extract::table::CellOut;
        let runs = vec![spaced("Muster \"Plus\" A\\B GmbH", 10.0)];
        let table = TableOut {
            rows: vec![vec![
                CellOut::default(),
                CellOut {
                    runs: vec![0],
                    row_span: 1,
                    col_span: 1,
                    status: None,
                },
            ]],
            ..TableOut::default()
        };
        assert_eq!(
            first_words(&runs, &table),
            "Muster \\\"Plus\\\" A\\\\B GmbH"
        );
    }
}
