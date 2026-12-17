// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The cells of a section of a grid of drawn rules, and where a column rule cuts a run of
//! text in two.

use std::collections::{HashMap, HashSet};

use super::banded::{BAND_EDGE, BODY_GAP, row_starts};
#[cfg(doc)]
use super::lines;
use super::{
    CELL_GAP, CROSSES_LINES, CellOut, Cells, EMPTY_CELLS, LINES_UNSURE, MAX_SQUARES,
    NO_ROWS_AND_COLUMNS, PROSE_LINE, PROSE_WORDS, RUNS_INTO_CELL, RunRange, SENTENCE_ACROSS,
    TableOut, alone_on_line, middle, numeric, run_ranges, texted_per_line,
};
use crate::line::{LABEL_STEP, LineRun, PIECE_GAP, is_placeholder};
use crate::segment::drawn::{Line, SNAP, clustered};

/// A grid whose cells are more often empty than this is a form to fill in.
const EMPTY_SHARE: f32 = 0.6;

/// Steps one page may take to cut its runs at column rules; past them the rest stay whole.
pub const COLUMN_CUT_WORK: usize = 1_000_000;

/// The column edges and the row edges (from the top) of a grid of horizontal segments `h`
/// and vertical segments `v`.
pub fn edges(h: &[Line], v: &[Line]) -> (Vec<f32>, Vec<f32>) {
    let mut xs: Vec<f32> = v.iter().map(|s| s.at).collect();
    xs.push(h.iter().map(|s| s.from).fold(f32::MAX, f32::min));
    xs.push(h.iter().map(|s| s.to).fold(f32::MIN, f32::max));
    let mut ys: Vec<f32> = h.iter().map(|s| s.at).collect();
    ys.push(v.iter().map(|s| s.from).fold(f32::MAX, f32::min));
    ys.push(v.iter().map(|s| s.to).fold(f32::MIN, f32::max));
    let mut ys = clustered(ys);
    ys.reverse();
    (clustered(xs), ys)
}

/// A segment of a rule is at least this many [`SNAP`]s long for its ends to mark a column
/// bound: the dashes of a dashed rule are shorter, and their gaps are no bounds.
const BREAK_SEGMENT: f32 = 4.0;

/// Two segments of a rule meet at a joint when the next starts at most this far after the one
/// before ends (they touch, or overlap by up to a snap): a gap wider than that parts dashes.
const JOINT: f32 = 0.5;

/// The places where each horizontal rule of a table at the heights `ys` breaks:
/// a segment of it (of `segs`, the page's horizontal segments as drawn, not joined) ends where
/// the next begins (they touch, see [`JOINT`], or overlap by up to a [`SNAP`]), both segments
/// at least [`BREAK_SEGMENT`] snaps long,
/// inside `within` (the table's left and right end). A place every rule breaks at is a column
/// bound the rules draw, as a vertical rule is one; sorted.
pub fn rule_breaks(segs: &[Line], within: (f32, f32), ys: &[f32]) -> Vec<f32> {
    let long = |s: &Line| s.to - s.from >= BREAK_SEGMENT * SNAP;
    let at = |y: f32| -> Vec<f32> {
        let mut row: Vec<&Line> = segs
            .iter()
            .filter(|s| (s.at - y).abs() <= SNAP && long(s))
            .filter(|s| s.to > within.0 - SNAP && s.from < within.1 + SNAP)
            .collect();
        row.sort_by(|a, b| a.from.total_cmp(&b.from));
        row.windows(2)
            .filter(|w| w[1].from - w[0].to <= JOINT && w[0].to - w[1].from <= SNAP)
            .map(|w| (w[0].to + w[1].from) / 2.0)
            .filter(|x| *x > within.0 + SNAP && *x < within.1 - SNAP)
            .collect()
    };
    let Some((&first, rest)) = ys.split_first() else {
        return Vec::new();
    };
    let others: Vec<Vec<f32>> = rest.iter().map(|&y| at(y)).collect();
    at(first)
        .into_iter()
        .filter(|x| {
            others
                .iter()
                .all(|o| o.iter().any(|b| (b - x).abs() <= SNAP))
        })
        .collect()
}

/// For the rows between the row edges `ys` (from the top) and the column edges `xs`, the
/// heights where the inner column rules of a row end when it has some, all of them hang
/// from its top and they end at one height clear of its bottom, each with that bottom. Each
/// rule is looked at in the rows it reaches into, no more.
pub fn hanging_feet(v: &[Line], xs: &[f32], ys: &[f32]) -> Vec<(f32, f32)> {
    let (left, right) = (xs[0], xs[xs.len() - 1]);
    let rows = ys.len() - 1;
    let mut feet: Vec<Vec<f32>> = vec![Vec::new(); rows];
    let mut standing = vec![false; rows];
    for s in v {
        if s.at <= left + SNAP || s.at >= right - SNAP {
            continue;
        }
        // Rows whose top is above the rule's foot and whose bottom is below its head.
        let first = ys.partition_point(|e| *e >= s.to - SNAP).saturating_sub(1);
        for r in first..rows {
            if ys[r] <= s.from + SNAP {
                break;
            }
            if ys[r + 1] >= s.to - SNAP {
                continue;
            }
            if s.to >= ys[r] - SNAP && s.from > ys[r + 1] + SNAP {
                feet[r].push(s.from);
            } else {
                standing[r] = true;
            }
        }
    }
    feet.into_iter()
        .zip(standing)
        .enumerate()
        .filter_map(|(r, (f, standing))| {
            let f = clustered(f);
            (!standing && f.len() == 1).then(|| (f[0], ys[r + 1]))
        })
        .collect()
}

/// A box of a boxed field is at most this many times as wide as the size of its digits.
const DIGIT_BOX: f32 = 1.5;

/// Whether the grid of column edges `xs` and row edges `ys` (from the top) with the runs
/// `within` of `runs` is boxed fields: columns of one width, narrow as a box for each digit,
/// and in each row at most one run of text, which is digits (with the separators read from
/// marks, see [`is_placeholder`]). Its text is read as it is, and its refusal is no loss.
pub fn boxed_field<R: LineRun>(runs: &[R], within: &[usize], xs: &[f32], ys: &[f32]) -> bool {
    let (Some(first), Some(size)) = (
        xs.windows(2).map(|w| w[1] - w[0]).next(),
        within.iter().map(|&i| runs[i].size()).reduce(f32::max),
    ) else {
        return false;
    };
    let digits = |t: &str| {
        let t = t.trim();
        t.starts_with(|c: char| c.is_ascii_digit())
            && t.chars()
                .all(|c| c.is_ascii_digit() || matches!(c, '.' | ',') || is_placeholder(c))
    };
    let mut rows: HashSet<usize> = HashSet::new();
    xs.len() >= 3
        && first <= DIGIT_BOX * size
        && xs.windows(2).all(|w| (w[1] - w[0] - first).abs() <= SNAP)
        && within.iter().all(|&i| {
            let r = &runs[i];
            let (_, cy) = middle(r);
            digits(r.text()) && rows.insert(ys.partition_point(|e| *e > cy))
        })
}

/// The open rows of a section of column edges `xs` and row edges `ys` (from the top), its
/// vertical segments `v`: a row whose inner column rules all hang from its top and end at one
/// height is a header over lines without rules: a rule across at their feet parts the two,
/// and the row below it (its lines) is open: one cell across that is no spanning box. Only in
/// a cut grid (`cut`) or a row alone, and only over lines of text it is for (`holds_text` of
/// the height range from the row's bottom to the foot). The feet are added to `ys` and as
/// rules to `h`; their heights are returned.
pub fn hanging_rows(
    v: &[Line],
    xs: &[f32],
    (ys, h): (&mut Vec<f32>, &mut Vec<Line>),
    cut: bool,
    holds_text: &dyn Fn(f32, f32) -> bool,
) -> Vec<f32> {
    let mut open: Vec<f32> = Vec::new();
    if xs.len() < 3 || !(cut || ys.len() == 2) {
        return open;
    }
    let feet: Vec<f32> = hanging_feet(v, xs, ys)
        .into_iter()
        .filter(|&(foot, bottom)| holds_text(bottom, foot))
        .map(|(foot, _)| foot)
        .collect();
    for foot in feet {
        let at = ys.partition_point(|e| *e > foot);
        ys.insert(at, foot);
        open.push(foot);
        h.push(Line {
            at: foot,
            from: xs[0],
            to: xs[xs.len() - 1],
        });
    }
    open
}

/// Whether the text of a run that stands over `columns` columns reads as a sentence: at
/// least [`PROSE_WORDS`] words and [`PROSE_LINE`] characters, more words than columns, and
/// most of them words with a small letter and no digit. Values, codes, amounts and flags do
/// not.
pub(crate) fn prose_like(text: &str, columns: usize) -> bool {
    let words: Vec<&str> = text.split_whitespace().collect();
    let worded = words
        .iter()
        .filter(|w| w.chars().any(char::is_lowercase) && !w.chars().any(|c| c.is_ascii_digit()))
        .count();
    words.len() >= PROSE_WORDS.max(columns + 1)
        && text.trim().chars().count() >= PROSE_LINE
        && 2 * worded > words.len()
}

/// Whether the runs `line` of `runs` (one line, left to right) read as one sentence over the
/// columns of `xs` (column edges, left to right): their texts joined by a space read as
/// a sentence (see [`prose_like`]) over at least one inner column edge between the start of
/// the first run and the end of the last. A sentence printed over a ruled row stands across
/// the rules whether it is one run, runs parted at a word gap on a rule, or many runs.
pub(crate) fn sentence_across<R: LineRun>(runs: &[R], line: &[usize], xs: &[f32]) -> bool {
    let (Some(&first), Some(&last)) = (line.first(), line.last()) else {
        return false;
    };
    if xs.len() < 3 {
        return false;
    }
    let (x0, x1) = (runs[first].x(), runs[last].x() + runs[last].w());
    let across = xs[1..xs.len() - 1]
        .iter()
        .filter(|&&e| e > x0 + SNAP && e < x1 - SNAP)
        .count();
    let text: Vec<&str> = line.iter().map(|&i| runs[i].text()).collect();
    across > 0 && prose_like(&text.join(" "), across + 1)
}

/// Whether `run` is a note across the columns of `xs`: a sentence over at least one inner
/// column edge (see [`sentence_across`]). The caller checks that it is the only run on its
/// line.
fn note_across<R: LineRun>(run: &R, xs: &[f32]) -> bool {
    sentence_across(std::slice::from_ref(run), &[0], xs)
}

/// Whether `run` goes on with the line of a note `note` above it: in its size and weight,
/// one line pitch below, and a sentence itself (see [`prose_like`]), so a value alone on
/// the line below a note stays a row of its own. The caller checks that it is alone on its
/// line.
fn goes_on_note<R: LineRun>(note: &R, run: &R) -> bool {
    let pitch = note.y() - run.y();
    (run.size() - note.size()).abs() <= 0.05 * note.size().max(1.0)
        && run.bold() == note.bold()
        && pitch > 0.3 * note.size()
        && pitch <= 1.6 * note.size().max(1.0)
        && prose_like(run.text(), 1)
}

/// A section of a grid of drawn rules, as the run cuts read it: its horizontal and vertical
/// segments, and whether its grid was cut in sections.
#[derive(Debug, Clone, Copy)]
pub struct GridPart<'a> {
    pub h: &'a [Line],
    pub v: &'a [Line],
    pub cut: bool,
}

/// A rule that may cut runs: its place and the heights it cuts at, from and to.
type Span = (f32, f32, f32);

/// A place of rules that may cut runs and the heights they cut at, as sorted ranges apart
/// from each other.
type Place = (f32, Vec<(f32, f32)>);

/// The rules that may cut runs by place (within a tenth of a point).
fn places_of(mut spans: Vec<Span>) -> Vec<Place> {
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut places: Vec<Place> = Vec::new();
    for (x, from, to) in spans {
        match places.last_mut() {
            Some((px, list)) if x - *px <= 0.1 => list.push((from, to)),
            _ => places.push((x, vec![(from, to)])),
        }
    }
    for (_, list) in &mut places {
        list.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut merged: Vec<(f32, f32)> = Vec::with_capacity(list.len());
        for &(from, to) in list.iter() {
            match merged.last_mut() {
                Some(last) if from <= last.1 => last.1 = last.1.max(to),
                _ => merged.push((from, to)),
            }
        }
        *list = merged;
    }
    places
}

/// Where to cut each run of `runs` that an inner column rule of a section of `parts` crosses:
/// in the white space between two of its words, so each part stands in its own column (a
/// value line padded into its fields often has only one or two spaces between two fields).
/// A rule cuts at the heights it is drawn at; the inner rules of a header of hanging rules
/// also cut the lines below them in their section (see [`hanging_feet`]), but not a sentence
/// alone on its line that runs over them as words (a note across the section, see
/// [`prose_like`]). So do the inner column edges of a row of three drawn cells or more (a
/// header band) the lines under it, down to the first of the page's horizontal rules `hs`
/// (sorted by height) as wide as the row or to a gap of [`BODY_GAP`] line heights: its
/// table's lines without rules. A rule within a tenth of the text size of a gap cuts there; a
/// rule inside a word cuts nothing.
///
/// Gives each run to cut (by index, in order) with the gaps to cut it at (by their place
/// among its gaps, sorted), and false when more than `budget` steps were needed: the runs past
/// them stay whole.
pub fn column_cuts<R: LineRun>(
    runs: &[R],
    parts: &[GridPart<'_>],
    hs: &[Line],
    budget: usize,
) -> (Vec<(usize, Vec<usize>)>, bool) {
    // The rules as drawn, and the inner column edges of hanging headers below their feet.
    let (mut drawn, mut hanging): (Vec<Span>, Vec<Span>) = (Vec::new(), Vec::new());
    // The page's lines from the top, for the bodies of rows of drawn cells, once needed.
    let mut lines: Option<Vec<RunRange>> = None;
    for p in parts {
        let (xs, ys) = edges(p.h, p.v);
        if xs.len() < 3 || ys.len() < 2 {
            continue;
        }
        let inner = &xs[1..xs.len() - 1];
        for s in p.v {
            if s.at > xs[0] + SNAP && s.at < xs[xs.len() - 1] - SNAP {
                drawn.push((s.at, s.from, s.to));
            }
        }
        if p.cut || ys.len() == 2 {
            for (foot, bottom) in hanging_feet(p.v, &xs, &ys) {
                hanging.extend(inner.iter().map(|&x| (x, bottom, foot)));
            }
        }
        if ys.len() == 2 && xs.len() >= 4 {
            let (left, right, bottom) = (xs[0], xs[xs.len() - 1], ys[1]);
            let tol = SNAP.max(BAND_EDGE * (right - left));
            let rule = hs[..hs.partition_point(|s| s.at < bottom - SNAP)]
                .iter()
                .rev()
                .find(|s| s.from <= left + tol && s.to >= right - tol)
                .map_or(f32::MIN, |s| s.at);
            // As far down as the band's body reaches: its lines follow each other at most
            // BODY_GAP line heights apart.
            let mut floor = bottom;
            let mut last = bottom;
            let below = lines.get_or_insert_with(|| {
                let mut all = run_ranges(runs);
                all.sort_by(|a, b| b.y.total_cmp(&a.y));
                all
            });
            for l in below.iter().filter(|l| l.y < bottom && l.y > rule) {
                let inside = runs[l.start..l.end].iter().any(|r| {
                    let (cx, _) = middle(r);
                    cx > left - SNAP && cx < right + SNAP && !r.text().trim().is_empty()
                });
                if !inside {
                    continue;
                }
                if last - l.y > BODY_GAP * l.size.max(1.0) {
                    break;
                }
                last = l.y;
                floor = l.y - 0.25 * l.size;
            }
            hanging.extend(inner.iter().map(|&x| (x, floor.max(rule), bottom)));
        }
    }
    if drawn.is_empty() && hanging.is_empty() {
        return (Vec::new(), true);
    }
    let (drawn, hanging) = (places_of(drawn), places_of(hanging));
    let mut work = 0usize;
    let mut done = true;
    // The runs to cut, each with the gaps it is cut at.
    let mut cuts: Vec<(usize, Vec<usize>)> = Vec::new();
    // The last line of a note, which the next line may go on: such a line is not cut either.
    let mut note: Option<&R> = None;
    let per_line = texted_per_line(runs);
    'runs: for (i, r) in runs.iter().enumerate() {
        if r.text().trim().is_empty() {
            continue;
        }
        if let Some(n) = note.filter(|n| n.line() != r.line()) {
            if goes_on_note(n, r) && alone_on_line(&per_line, r) {
                note = Some(r);
                continue;
            }
            note = None;
        }
        if r.off_axis() || r.gaps().next().is_none() {
            continue;
        }
        let (_, cy) = middle(r);
        let tol = 0.1 * r.size().max(1.0);
        let mut at: Vec<usize> = Vec::new();
        // At the hanging edges: the gaps found, the edges crossed and whether one of them
        // falls inside a word.
        let (mut below, mut crossed, mut in_word) = (Vec::new(), 0usize, false);
        for (list, places) in [&drawn, &hanging].into_iter().enumerate() {
            let first = places.partition_point(|p| p.0 <= r.x() + tol);
            // The places go right, so the first gap that does not end before a place only
            // moves forward: one pass over the run's gaps per list.
            let mut gaps = r.gaps().enumerate().peekable();
            for (x, heights) in &places[first..] {
                if *x >= r.x() + r.w() - tol {
                    break;
                }
                work += 1;
                if work > budget {
                    done = false;
                    break 'runs;
                }
                let h = heights.partition_point(|s| s.0 <= cy);
                if h == 0 || heights[h - 1].1 < cy {
                    continue;
                }
                // The first gap that does not end before the rule, and whether the rule lies
                // in it (the gaps are in order).
                while gaps.next_if(|(_, g)| g.to + tol < *x).is_some() {}
                let gap = gaps
                    .peek()
                    .filter(|(_, g)| g.from - tol <= *x)
                    .map(|(k, _)| *k);
                if list == 0 {
                    at.extend(gap);
                    continue;
                }
                crossed += 1;
                match gap {
                    Some(k) => below.push(k),
                    None => in_word = true,
                }
            }
        }
        // A sentence alone on its line that runs over the hanging edges as words (a note)
        // is not cut there.
        if in_word && prose_like(r.text(), crossed + 1) && alone_on_line(&per_line, r) {
            note = Some(r);
        } else {
            at.extend(below);
        }
        at.sort_unstable();
        at.dedup();
        if !at.is_empty() {
            cuts.push((i, at));
        }
    }
    (cuts, done)
}

/// A section of a grid ready to be read as a table: its segments, its column and row edges
/// (from the top), the feet of its open rows (rows of lines without rules under a header of
/// hanging rules), its runs (`mine`) and those of them with text (`within`), both sorted, and
/// how many runs with text each line of the page has (see [`texted_per_line`], built once per
/// page).
pub struct RuledIn<'a> {
    pub h: &'a [Line],
    pub v: &'a [Line],
    pub xs: &'a [f32],
    pub ys: &'a [f32],
    pub open: &'a [f32],
    pub mine: &'a [usize],
    pub within: &'a [usize],
    pub per_line: &'a HashMap<u32, u32>,
}

/// The cells of a section of two rows and two columns or more of `runs`: the cell each square
/// belongs to (see `cell_owners`), its header (see `header_rows_of`), the rows its bands
/// are cut in, and the tests a table must pass (see `grid_refused`, then `refuses`, the
/// reader's tests of the area). Each run goes to the cell of its middle; a run that reaches
/// over its cell's side into white space too, but one that reaches onto the text of another
/// cell on its line is in no cell ([`RUNS_INTO_CELL`]). A first-row cell without text that
/// holds drawn strokes (`strokes` of the cell's box) is an icon. `stop` is the time limit.
pub fn ruled_cells<R: LineRun>(
    runs: &[R],
    s: &RuledIn<'_>,
    stop: &dyn Fn() -> bool,
    refuses: &dyn Fn() -> Option<&'static str>,
    strokes: &mut dyn FnMut([f32; 4]) -> bool,
) -> Cells {
    let (xs, ys, within) = (s.xs, s.ys, s.within);
    debug_assert!(
        within.is_sorted() && s.mine.is_sorted(),
        "the runs come sorted"
    );
    let (cols, rows) = (xs.len() - 1, ys.len() - 1);
    let borders = Borders::new(s.h, s.v, xs, ys);
    let Some(mut owner) = cell_owners(&borders, xs, ys, stop) else {
        return Cells::Stopped;
    };
    let (head, styled) = header_rows_of(runs, within, &borders, xs, ys);
    // An open row (the lines under a header of hanging rules) has a cell for each of the
    // header's columns: each value goes into the column it stands under, and a field
    // left empty is an empty cell.
    let is_open: Vec<bool> = (0..rows)
        .map(|r| s.open.iter().any(|f| (ys[r] - f).abs() <= SNAP))
        .collect();
    for (r, row) in owner.iter_mut().enumerate() {
        if is_open[r] {
            *row = (0..cols).map(|c| (r, c)).collect();
        }
    }
    // A band of the body that no column rule parts, under a header that has them, is
    // read in the header's columns when its lines hold text in two columns or more.
    if head >= 1 && cols >= 3 {
        open_bands(runs, within, head, xs, ys, &mut owner);
    }
    let cells = Squares::new(xs, ys, owner, is_open);
    let row_at = |y: f32| cells.row_at(y);
    let cell_at = |x: f32, y: f32| cells.cell_at(x, y);
    // Rows of the body that only column rules part: the lines of a band that fill at
    // least half of its columns with text, the first of them included, each start a row.
    let (mut anchors, kept) = anchor_rows(runs, within, head, &cells, &row_at, &cell_at);
    // The lines under a header of hanging rules are rows by the header's columns.
    open_anchors(runs, within, (xs, ys), s.open, &row_at, &mut anchors);
    let bands = Bands { anchors };
    // A line of prose across an open row (a note over the section) is one cell across
    // its row of the table; the value lines around it keep their columns.
    let mut spanned: HashSet<(usize, usize)> = HashSet::new();
    for &i in within {
        let run = &runs[i];
        let r = cells.row_at(middle(run).1);
        if !cells.is_open[r] {
            continue;
        }
        if alone_on_line(s.per_line, run) && note_across(run, xs) {
            spanned.insert((r, bands.sub_of(r, run)));
        }
    }
    let planned_count: usize = (0..rows).map(|r| bands.subs(r)).sum();
    if planned_count.saturating_mul(cols) > MAX_SQUARES {
        return Cells::TooLarge {
            rows: planned_count,
            cols,
        };
    }
    let mut with_text: HashSet<((usize, usize), usize)> = HashSet::new();
    for &i in within {
        let r = &runs[i];
        let (cx, cy) = middle(r);
        let o = cells.cell_at(cx, cy);
        with_text.insert((o, bands.sub_of(o.0, r)));
    }
    if let Some(why) = grid_refused(runs, within, &cells, &bands, &with_text, head).or_else(refuses)
    {
        return Cells::Refused(why);
    }
    let (mut planned_rows, place) = plan_grid(&cells, &bands, &spanned, planned_count);
    // Runs in no cell, sorted, with why: runs onto the text of another cell, and the runs of a
    // sentence printed over a row.
    let mut why: Vec<(usize, &'static str)> = onto_other_cells(runs, within, &cells)
        .into_iter()
        .map(|i| (i, RUNS_INTO_CELL))
        .collect();
    for i in sentences_over_rows(runs, within, &cells, s.per_line) {
        if !why.iter().any(|w| w.0 == i) {
            why.push((i, SENTENCE_ACROSS));
        }
    }
    why.sort_unstable_by_key(|w| w.0);
    let unplaced: Vec<usize> = why.iter().map(|w| w.0).collect();
    // The refusals above count an unplaced run as text of the cell of its middle, as they
    // did before the guard; the icon test below looks only at the text a cell keeps.
    let kept_text: HashSet<((usize, usize), usize)> = if unplaced.is_empty() {
        with_text
    } else {
        within
            .iter()
            .filter(|i| unplaced.binary_search(i).is_err())
            .map(|&i| {
                let r = &runs[i];
                let (cx, cy) = middle(r);
                let o = cells.cell_at(cx, cy);
                (o, bands.sub_of(o.0, r))
            })
            .collect()
    };
    for &i in s.mine {
        if unplaced.binary_search(&i).is_ok() {
            continue;
        }
        let run = &runs[i];
        let (cx, cy) = middle(run);
        let o = cells.cell_at(cx, cy);
        let (r, c) = place[&(o, bands.sub_of(o.0, run))];
        planned_rows[r][c].runs.push(i);
    }
    // A cell of the first row without text that holds drawn strokes is a title drawn as
    // an icon.
    let mut icons = Vec::new();
    for (c, o) in cells.owner[0].iter().enumerate() {
        if *o != (0, c) || kept_text.contains(&(*o, 0)) {
            continue;
        }
        let (row_span, col_span) = cells.extent[o];
        let cell = [
            xs[c],
            ys[row_span as usize],
            xs[c + col_span as usize],
            ys[0],
        ];
        if strokes(cell) {
            let (r, k) = place[&(*o, 0)];
            icons.push((r, k, cell));
        }
    }
    // A header of two rows or more in a style of its own is the grid's, as are the rows over
    // the first open row; otherwise the first row is judged by its text.
    let header_rows = if styled {
        head
    } else {
        (0..cells.is_open.iter().position(|o| *o).unwrap_or(0))
            .map(|r| bands.subs(r))
            .sum()
    };
    // A row of the body whose only text is a sentence printed over it is no row of the table:
    // the sentence stands next to the table. Only a row of its own cells (each one row high,
    // together as wide as the table) and with no run left in them goes.
    let mut gone: Vec<usize> = why
        .iter()
        .filter(|w| w.1 == SENTENCE_ACROSS)
        .map(|&(i, _)| {
            let run = &runs[i];
            let (cx, cy) = middle(run);
            let o = cells.cell_at(cx, cy);
            place[&(o, bands.sub_of(o.0, run))].0
        })
        .filter(|&p| {
            let row = &planned_rows[p];
            p > 0
                && p >= header_rows
                && row.iter().all(|c| c.row_span == 1 && c.runs.is_empty())
                && row.iter().map(|c| c.col_span as usize).sum::<usize>() == cols
                && icons.iter().all(|ic| ic.0 != p)
        })
        .collect();
    gone.sort_unstable();
    gone.dedup();
    for &p in gone.iter().rev() {
        planned_rows.remove(p);
    }
    // The rows of the bands kept whole for want of evidence are written by their line slots.
    // A row whose runs cannot all be set on one slot for sure is no row of the table: its runs
    // keep their text where it stands, as laid out, and the reader says so.
    let (mut slotted, mut unsure_lines) = (Vec::new(), 0usize);
    let mut parts: Vec<usize> = Vec::new();
    if !kept.is_empty() {
        let mut out_rows: Vec<usize> = Vec::new();
        for (k, row) in planned_rows.iter().enumerate() {
            let Some(&first) = row.iter().flat_map(|c| &c.runs).next() else {
                continue;
            };
            let band = cells.row_at(middle(&runs[first]).1);
            let Some(&(_, lines)) = kept.iter().find(|b| b.0 == band) else {
                continue;
            };
            let of: Vec<Vec<&R>> = row
                .iter()
                .map(|c| c.runs.iter().map(|&i| &runs[i]).collect())
                .collect();
            let of: Vec<&[&R]> = of.iter().map(Vec::as_slice).collect();
            if super::lines::slot_lines(&of).is_some() {
                slotted.push(k);
                unsure_lines += lines;
            } else {
                out_rows.push(k);
            }
        }
        for &k in out_rows.iter().rev() {
            for c in &mut planned_rows[k] {
                why.extend(c.runs.drain(..).map(|i| (i, LINES_UNSURE)));
            }
            planned_rows.remove(k);
            for s in slotted.iter_mut().filter(|s| **s > k) {
                *s -= 1;
            }
        }
        why.sort_unstable_by_key(|w| w.0);
        // The table goes on after each such row: its rows after it are a part of their own,
        // so the row's text stands between the rows it stood between.
        parts = out_rows
            .iter()
            .enumerate()
            .map(|(j, k)| k - j)
            .filter(|&k| k > 0 && k < planned_rows.len())
            .collect();
        parts.dedup();
    }
    let Some(parts_a_cell) = parts_drawn_cell(runs, within, &planned_rows, &cells, &borders, stop)
    else {
        return Cells::Stopped;
    };
    Cells::Table(TableOut {
        parts_a_cell,
        rows: planned_rows,
        header_rows,
        unplaced: why,
        icons,
        cuts: Vec::new(),
        pictures: Vec::new(),
        unsure_lines,
        slotted,
        parts,
    })
}

/// The drawn cells of a grid of column edges `xs` and row edges `ys` (from the top): for each
/// square (row by row) the number of its drawn cell. Two squares side by side or one over the
/// other are one cell when no rule is drawn between them (the test of [`cell_owners`]), so a
/// drawn cell is the area the rules close, whatever rows and columns the other cells give the
/// grid. Each square and each segment its two sides are looked up in is a counted step (a
/// column edge holds a segment for each row it is ruled in). None when the time limit (`stop`)
/// was reached, as [`cell_owners`] says it.
pub(super) fn drawn_cells(
    borders: &Borders,
    xs: &[f32],
    ys: &[f32],
    stop: &dyn Fn() -> bool,
) -> Option<Vec<usize>> {
    let (cols, rows) = (xs.len() - 1, ys.len() - 1);
    let mut up: Vec<usize> = (0..rows * cols).collect();
    fn root(up: &mut [usize], mut k: usize) -> usize {
        while up[k] != k {
            up[k] = up[up[k]];
            k = up[k];
        }
        k
    }
    fn join(up: &mut [usize], a: usize, b: usize) {
        let (a, b) = (root(up, a), root(up, b));
        if a != b {
            up[a.max(b)] = a.min(b);
        }
    }
    for r in 0..rows {
        if r % 1024 == 1023 && stop() {
            return None;
        }
        for c in 0..cols {
            crate::work::add(1);
            if c > 0 {
                crate::work::add(borders.on_x[c].len() as u64);
                if !Borders::covered(&borders.on_x[c], ys[r + 1], ys[r]) {
                    join(&mut up, r * cols + c - 1, r * cols + c);
                }
            }
            if r > 0 {
                crate::work::add(borders.on_y[r].len() as u64);
                if !Borders::covered(&borders.on_y[r], xs[c], xs[c + 1]) {
                    join(&mut up, (r - 1) * cols + c, r * cols + c);
                }
            }
        }
    }
    Some((0..rows * cols).map(|k| root(&mut up, k)).collect())
}

/// Whether the rows of a table part one cell of the drawing: two runs with text of one drawn
/// cell (see [`drawn_cells`]) stand in `rows` (the table's rows as written) in the rows of two
/// grid rows. The rows the text cuts one grid row in (the records of a band only column rules
/// part, see [`anchor_rows`]) cut every cell of the band alike: they part no drawn cell. Rows
/// of two grid rows hold one drawn cell's text only when the grid's row edges cross the cell
/// where no rule is drawn: a piece of the cell then stands in another row. The steps are
/// counted. None when the time limit (`stop`) was reached.
fn parts_drawn_cell<R: LineRun>(
    runs: &[R],
    within: &[usize],
    rows: &[Vec<CellOut>],
    cells: &Squares<'_>,
    borders: &Borders,
    stop: &dyn Fn() -> bool,
) -> Option<bool> {
    let cols = cells.cols();
    let drawn = drawn_cells(borders, cells.xs, cells.ys, stop)?;
    // The grid row of the first run of each drawn cell met.
    let mut row_of: HashMap<usize, usize> = HashMap::new();
    for cell in rows.iter().flatten() {
        for &i in &cell.runs {
            crate::work::add(1);
            if within.binary_search(&i).is_err() {
                continue;
            }
            let (cx, cy) = middle(&runs[i]);
            let r = cells.row_at(cy);
            let c = cells
                .xs
                .partition_point(|e| *e < cx)
                .saturating_sub(1)
                .min(cols - 1);
            let grid_row = cells.owner[r][c].0;
            if *row_of.entry(drawn[r * cols + c]).or_insert(grid_row) != grid_row {
                return Some(true);
            }
        }
    }
    Some(false)
}

/// The runs of `within` (sorted) that reach over a side of their cell (by more than
/// [`SNAP`], in a row that is not open) onto the ink of a run of another cell on their line:
/// the middle would guess their cell. A run that reaches into white space goes by its middle.
fn onto_other_cells<R: LineRun>(runs: &[R], within: &[usize], cells: &Squares<'_>) -> Vec<usize> {
    // Each run that crosses: its cell and the stretches of it outside the cell.
    type Crossing = (usize, (usize, usize), [(f32, f32); 2]);
    let crossing: Vec<Crossing> = within
        .iter()
        .filter_map(|&i| {
            let r = &runs[i];
            let (o, x0, x1) = crosses(r, cells)?;
            Some((i, o, [(r.x(), x0), (x1, r.x() + r.w())]))
        })
        .collect();
    if crossing.is_empty() {
        return Vec::new();
    }
    let mut by_line: HashMap<u32, Vec<usize>> = HashMap::new();
    for &j in within {
        by_line.entry(runs[j].line()).or_default().push(j);
    }
    crossing
        .into_iter()
        .filter(|&(i, o, outside)| {
            by_line[&runs[i].line()].iter().any(|&j| {
                let other = &runs[j];
                let (cx, cy) = middle(other);
                let (a, b) = (other.x(), other.x() + other.w());
                j != i
                    && cells.cell_at(cx, cy) != o
                    && outside
                        .iter()
                        .any(|&(from, to)| b.min(to) - a.max(from) > 0.0)
            })
        })
        .map(|(i, _, _)| i)
        .collect()
}

/// The runs of `within` (sorted) of each line that reads as a sentence printed over a row (see
/// [`sentence_across`]): the line is alone on its line of the page, in a row that is
/// not open (a note over an open row is one cell across it, see `note_across`), one piece of
/// text (no gap between its runs over [`PIECE_GAP`] sizes: values in cells stand apart), and
/// a run of it reaches over a side of its cell, or its runs stand in two cells or more of a
/// row that holds no other text (a sentence printed over a row of its own; the lines of cells
/// that hold more text are those cells' own). A line that one cell holds whole (a merged cell
/// across the row) is that cell's text.
fn sentences_over_rows<R: LineRun>(
    runs: &[R],
    within: &[usize],
    cells: &Squares<'_>,
    per_line: &HashMap<u32, u32>,
) -> Vec<usize> {
    let mut by_line: HashMap<u32, Vec<usize>> = HashMap::new();
    // The runs with text of each row.
    let mut in_row: HashMap<usize, usize> = HashMap::new();
    for &i in within {
        by_line.entry(runs[i].line()).or_default().push(i);
        *in_row.entry(cells.row_at(middle(&runs[i]).1)).or_default() += 1;
    }
    let mut out = Vec::new();
    for (line, mut l) in by_line {
        if per_line.get(&line).copied().unwrap_or(0) as usize != l.len() {
            continue;
        }
        let row = cells.row_at(middle(&runs[l[0]]).1);
        if cells.is_open[row] {
            continue;
        }
        let owners: HashSet<(usize, usize)> = l
            .iter()
            .map(|&i| {
                let (cx, cy) = middle(&runs[i]);
                cells.cell_at(cx, cy)
            })
            .collect();
        let over_a_side = l.iter().any(|&i| crosses(&runs[i], cells).is_some());
        if !(over_a_side || (owners.len() >= 2 && in_row[&row] == l.len())) {
            continue;
        }
        l.sort_by(|&a, &b| runs[a].x().total_cmp(&runs[b].x()));
        // One piece of text: no gap between its runs wider than a word gap.
        let one_piece = l.windows(2).all(|w| {
            let (a, b) = (&runs[w[0]], &runs[w[1]]);
            b.x() - (a.x() + a.w()) <= PIECE_GAP * a.size().max(b.size())
        });
        if one_piece && sentence_across(runs, &l, cells.xs) {
            out.extend(l);
        }
    }
    out.sort_unstable();
    out
}

/// The cell of `r` (by its middle) and the cell's left and right edges, when `r` reaches over
/// a side of it by more than [`SNAP`]: it crosses a drawn line. In an open row no line is
/// drawn there: a value that runs on into the next field goes by its middle, so it never
/// crosses.
fn crosses<R: LineRun>(r: &R, cells: &Squares<'_>) -> Option<((usize, usize), f32, f32)> {
    let (xs, cols) = (cells.xs, cells.cols());
    let (cx, cy) = middle(r);
    let o = cells.cell_at(cx, cy);
    let (x0, x1) = (xs[o.1], xs[(o.1 + cells.extent[&o].1 as usize).min(cols)]);
    (!cells.is_open[o.0] && (r.x() < x0 - SNAP || r.x() + r.w() > x1 + SNAP)).then_some((o, x0, x1))
}

/// The segments on each boundary of a section of column edges `xs` and row edges `ys` (from
/// the top), found once: its vertical segments by column edge, its horizontal ones by row
/// edge.
pub(super) struct Borders {
    on_x: Vec<Vec<Line>>,
    on_y: Vec<Vec<Line>>,
}

impl Borders {
    pub(super) fn new(h: &[Line], v: &[Line], xs: &[f32], ys: &[f32]) -> Borders {
        let nearest = |edges: &[f32], at: f32| -> Option<usize> {
            let k = edges.partition_point(|e| *e < at);
            [k.checked_sub(1), Some(k)]
                .into_iter()
                .flatten()
                .filter(|&i| i < edges.len() && (edges[i] - at).abs() <= SNAP)
                .min_by(|&a, &b| (edges[a] - at).abs().total_cmp(&(edges[b] - at).abs()))
        };
        let mut on_x: Vec<Vec<Line>> = vec![Vec::new(); xs.len()];
        for s in v {
            if let Some(k) = nearest(xs, s.at) {
                on_x[k].push(*s);
            }
        }
        let ys_up: Vec<f32> = ys.iter().rev().copied().collect();
        let mut on_y: Vec<Vec<Line>> = vec![Vec::new(); ys.len()];
        for s in h {
            if let Some(k) = nearest(&ys_up, s.at) {
                on_y[ys.len() - 1 - k].push(*s);
            }
        }
        Borders { on_x, on_y }
    }

    /// Whether a boundary is drawn over at least half of a cell's side.
    fn covered(segs: &[Line], lo: f32, hi: f32) -> bool {
        let len: f32 = segs
            .iter()
            .map(|s| (s.to.min(hi) - s.from.max(lo)).max(0.0))
            .sum();
        len >= 0.5 * (hi - lo)
    }
}

/// The cell each grid square of a section of column edges `xs` and row edges `ys` (from the
/// top) belongs to: a missing line between two squares joins them, across first, then down
/// where whole cells line up. None when the time limit (`stop`) was reached.
fn cell_owners(
    borders: &Borders,
    xs: &[f32],
    ys: &[f32],
    stop: &dyn Fn() -> bool,
) -> Option<Vec<Vec<(usize, usize)>>> {
    let (cols, rows) = (xs.len() - 1, ys.len() - 1);
    let mut owner: Vec<Vec<(usize, usize)>> = vec![vec![(0, 0); cols]; rows];
    for (r, row) in owner.iter_mut().enumerate() {
        if r % 1024 == 1023 && stop() {
            return None;
        }
        for c in 0..cols {
            row[c] = if c > 0 && !Borders::covered(&borders.on_x[c], ys[r + 1], ys[r]) {
                row[c - 1]
            } else {
                (r, c)
            };
        }
    }
    let span_of = |row: &[(usize, usize)], c: usize| row.iter().filter(|o| **o == row[c]).count();
    for r in 1..rows {
        let mut c = 0;
        while c < cols {
            let span = span_of(&owner[r], c);
            let above = owner[r - 1][c];
            let lined_up =
                owner[r][c] == (r, c) && above.1 == c && span_of(&owner[r - 1], c) == span;
            if lined_up
                && !(c..c + span).any(|k| Borders::covered(&borders.on_y[r], xs[k], xs[k + 1]))
            {
                owner[r][c..c + span].fill(above);
            }
            c += span;
        }
    }
    Some(owner)
}

/// The header of a section of column edges `xs` and row edges `ys` (from the top) with the
/// runs `within`: the grid rows above the first rule under the top border that crosses
/// every column, when rows stand below it; and whether they look it: a style of their own
/// (bold over plain, or another size) in two rows or more. A cell over several rows alone
/// makes no header.
fn header_rows_of<R: LineRun>(
    runs: &[R],
    within: &[usize],
    borders: &Borders,
    xs: &[f32],
    ys: &[f32],
) -> (usize, bool) {
    let (cols, rows) = (xs.len() - 1, ys.len() - 1);
    let head = (1..rows)
        .find(|&k| (0..cols).all(|c| Borders::covered(&borders.on_y[k], xs[c], xs[c + 1])))
        .unwrap_or(0);
    let styled = head >= 2 && {
        let (mut top, mut below): (Vec<&R>, Vec<&R>) = (Vec::new(), Vec::new());
        for &i in within {
            let r = &runs[i];
            let (_, cy) = middle(r);
            let row = ys.partition_point(|e| *e > cy).saturating_sub(1);
            if row < head {
                top.push(r)
            } else {
                below.push(r)
            }
        }
        let median = |runs: &mut Vec<&R>| {
            runs.sort_by(|a, b| a.size().total_cmp(&b.size()));
            runs.get(runs.len() / 2).map_or(0.0, |r| r.size())
        };
        let bold =
            !top.is_empty() && top.iter().all(|r| r.bold()) && below.iter().any(|r| !r.bold());
        let (a, b) = (median(&mut top), median(&mut below));
        !below.is_empty() && (bold || a.max(b) >= LABEL_STEP * a.min(b))
    };
    (head, styled)
}

/// The squares of a section read as a table: its column and row edges (from the top), the
/// cell each grid square belongs to, each cell's extent in squares (rows down and columns
/// across) and its open rows.
struct Squares<'a> {
    xs: &'a [f32],
    ys: &'a [f32],
    owner: Vec<Vec<(usize, usize)>>,
    extent: HashMap<(usize, usize), (u32, u32)>,
    is_open: Vec<bool>,
}

impl<'a> Squares<'a> {
    fn new(
        xs: &'a [f32],
        ys: &'a [f32],
        owner: Vec<Vec<(usize, usize)>>,
        is_open: Vec<bool>,
    ) -> Squares<'a> {
        let mut extent: HashMap<(usize, usize), (u32, u32)> = HashMap::new();
        for (r, row) in owner.iter().enumerate() {
            for (c, o) in row.iter().enumerate() {
                let e = extent.entry(*o).or_insert((0, 0));
                if c == o.1 {
                    e.0 += 1;
                }
                if r == o.0 {
                    e.1 += 1;
                }
            }
        }
        Squares {
            xs,
            ys,
            owner,
            extent,
            is_open,
        }
    }

    fn cols(&self) -> usize {
        self.xs.len() - 1
    }

    /// The grid row at the height `y`.
    fn row_at(&self, y: f32) -> usize {
        self.ys
            .partition_point(|e| *e > y)
            .saturating_sub(1)
            .min(self.ys.len() - 2)
    }

    /// The cell at `(x, y)`.
    fn cell_at(&self, x: f32, y: f32) -> (usize, usize) {
        let c = self
            .xs
            .partition_point(|e| *e < x)
            .saturating_sub(1)
            .min(self.cols() - 1);
        self.owner[self.row_at(y)][c]
    }
}

/// The rows each grid row of a table is cut in: the baselines of their anchor lines, from the
/// top.
struct Bands {
    anchors: Vec<Vec<f32>>,
}

impl Bands {
    /// The rows grid row `r` is cut in.
    fn subs(&self, r: usize) -> usize {
        self.anchors[r].len().max(1)
    }

    /// The row of a band a run goes to: that of the nearest anchor line at or above it.
    fn sub_of<R: LineRun>(&self, r: usize, run: &R) -> usize {
        // The baselines go up: those at or above the run are the last ones.
        let a = &self.anchors[r];
        let tol = 0.3 * run.size().max(1.0);
        let above = a.len() - a.partition_point(|y| *y < run.y() - tol);
        above.saturating_sub(1)
    }
}

/// Why the cells of a table of drawn rules with the runs `within` (in the cells `with_text`
/// of `cells`, cut in the rows of `bands`) are no table, if they are not: most of them are
/// empty, too many of its body span, or too much of its text crosses its lines. `head` is the
/// number of its header rows.
fn grid_refused<R: LineRun>(
    runs: &[R],
    within: &[usize],
    cells: &Squares<'_>,
    bands: &Bands,
    with_text: &HashSet<((usize, usize), usize)>,
    head: usize,
) -> Option<&'static str> {
    let crossing = within
        .iter()
        .filter(|&&i| crosses(&runs[i], cells).is_some())
        .count();
    // Cells counted with the rows each band was cut in; only cells of the body count as
    // spanning, as a header often spans.
    let all: usize = cells.extent.keys().map(|o| bands.subs(o.0)).sum();
    let spanning: usize = cells
        .extent
        .iter()
        .filter(|(o, (rs, cs))| o.0 >= head && rs * cs > 1 && !cells.is_open[o.0])
        .map(|(o, _)| bands.subs(o.0))
        .sum();
    // The fields of an open row are often left empty: its cells do not count here.
    let counted: usize = cells
        .extent
        .keys()
        .filter(|o| !cells.is_open[o.0])
        .map(|o| bands.subs(o.0))
        .sum();
    let empty = counted
        - with_text
            .iter()
            .filter(|(o, _)| !cells.is_open[o.0])
            .count();
    if empty as f32 > EMPTY_SHARE * counted as f32 {
        Some(EMPTY_CELLS)
    } else if 10 * spanning > 3 * all {
        Some(NO_ROWS_AND_COLUMNS)
    } else if 5 * crossing > within.len() {
        Some(CROSSES_LINES)
    } else {
        None
    }
}

/// The place in the planned rows of each cell of a grid (its owner square) and each row a band
/// was cut in: the row and the cell.
type Places = HashMap<((usize, usize), usize), (usize, usize)>;

/// The rows of a table of `cells` cut in the rows of `bands` (`count` of them), the rows
/// `spanned` one cell across, and the place of each cell and each row a band was cut in
/// among them.
fn plan_grid(
    cells: &Squares<'_>,
    bands: &Bands,
    spanned: &HashSet<(usize, usize)>,
    count: usize,
) -> (Vec<Vec<CellOut>>, Places) {
    let mut place: Places = HashMap::new();
    let mut planned_rows: Vec<Vec<CellOut>> = Vec::with_capacity(count);
    for (r, row) in cells.owner.iter().enumerate() {
        for sub in 0..bands.subs(r) {
            let mut planned = Vec::new();
            if spanned.contains(&(r, sub)) {
                for o in row {
                    place.insert((*o, sub), (planned_rows.len(), 0));
                }
                planned.push(CellOut {
                    runs: Vec::new(),
                    row_span: 1,
                    col_span: cells.cols() as u32,
                    status: None,
                });
                planned_rows.push(planned);
                continue;
            }
            for (c, o) in row.iter().enumerate() {
                if *o != (r, c) {
                    continue;
                }
                let (row_span, col_span) = cells.extent[o];
                place.insert((*o, sub), (planned_rows.len(), planned.len()));
                planned.push(CellOut {
                    runs: Vec::new(),
                    row_span,
                    col_span,
                    status: None,
                });
            }
            planned_rows.push(planned);
        }
    }
    (planned_rows, place)
}

/// For each open row (its top one of the feet `open`), the lines of `within` in it that
/// start a row, as `anchors`; a row with fewer than two such lines is left as it is.
fn open_anchors<R: LineRun>(
    runs: &[R],
    within: &[usize],
    (xs, ys): (&[f32], &[f32]),
    open: &[f32],
    row_at: &dyn Fn(f32) -> usize,
    anchors: &mut [Vec<f32>],
) {
    if open.is_empty() {
        return;
    }
    let mut by_row: HashMap<usize, Vec<usize>> = HashMap::new();
    for &i in within {
        let r = row_at(middle(&runs[i]).1);
        if open.iter().any(|f| (ys[r] - f).abs() <= SNAP) {
            by_row.entry(r).or_default().push(i);
        }
    }
    for (r, idx) in by_row {
        let lines = open_rows(runs, &idx, xs);
        if lines.len() >= 2 {
            anchors[r] = lines;
        }
    }
}

/// The baselines, going up, of the lines that start a row in an open row (lines without
/// rules under a header of hanging rules) that holds the runs `idx`, in lines by baseline, by
/// the rule of a body under a header band ([`row_starts`]) in the columns of `xs`. A note
/// across the columns (see [`note_across`]) is a row of its own; a line that goes on with it
/// (the only run on its line, in its style, one line pitch below) joins it, and the line after
/// the note starts a row.
fn open_rows<R: LineRun>(runs: &[R], idx: &[usize], xs: &[f32]) -> Vec<f32> {
    let cols = xs.len() - 1;
    let mut placed: Vec<(usize, usize)> = idx
        .iter()
        .map(|&i| {
            let (cx, _) = middle(&runs[i]);
            let c = xs
                .partition_point(|e| *e < cx)
                .saturating_sub(1)
                .min(cols - 1);
            (i, c)
        })
        .collect();
    placed.sort_by(|a, b| runs[b.0].y().total_cmp(&runs[a.0].y()));
    // Lines from the top: each its baseline, the text of its columns and its runs.
    struct Line {
        y: f32,
        cells: Vec<(usize, String)>,
        runs: Vec<usize>,
    }
    let mut lines: Vec<Line> = Vec::new();
    for (i, c) in placed {
        let r = &runs[i];
        if lines
            .last()
            .is_none_or(|l| l.y - r.y() > 0.3 * r.size().max(1.0))
        {
            lines.push(Line {
                y: r.y(),
                cells: Vec::new(),
                runs: Vec::new(),
            });
        }
        let Some(line) = lines.last_mut() else {
            continue;
        };
        line.runs.push(i);
        match line.cells.iter_mut().find(|p| p.0 == c) {
            Some(p) => p.1.push_str(r.text()),
            None => line.cells.push((c, r.text().to_string())),
        }
    }
    let mut used: Vec<usize> = lines
        .iter()
        .flat_map(|l| l.cells.iter().map(|p| p.0))
        .collect();
    used.sort_unstable();
    used.dedup();
    let pieces: Vec<Vec<(usize, bool)>> = lines
        .iter()
        .map(|l| l.cells.iter().map(|(c, t)| (*c, numeric(t))).collect())
        .collect();
    let mut starting = row_starts(&pieces, used.len());
    // The run of a line that is its only run.
    let only = |l: &Line| match l.runs.as_slice() {
        [i] => Some(&runs[*i]),
        _ => None,
    };
    let mut in_note: Option<&R> = None;
    for (k, line) in lines.iter().enumerate() {
        let run = only(line);
        let goes_on = match (in_note, run) {
            (Some(note), Some(r)) => goes_on_note(note, r),
            _ => false,
        };
        if goes_on {
            starting[k] = false;
            in_note = run;
        } else if let Some(r) = run.filter(|r| note_across(*r, xs)) {
            starting[k] = true;
            in_note = Some(r);
        } else {
            if in_note.is_some() {
                starting[k] = true;
            }
            in_note = None;
        }
    }
    // Kept going up, for a search by baseline.
    let mut starts: Vec<f32> = lines
        .iter()
        .zip(starting)
        .filter(|(_, starts)| *starts)
        .map(|(l, _)| l.y)
        .collect();
    starts.reverse();
    starts
}

/// Opens the bands of the body below the header that one cell fills from side to side: when
/// at least two of a band's lines hold text in two of the header's columns or more, and at
/// most a quarter of its pieces of text reach over a column's side, each of its squares is a
/// cell of its own.
fn open_bands<R: LineRun>(
    runs: &[R],
    within: &[usize],
    head: usize,
    xs: &[f32],
    ys: &[f32],
    owner: &mut [Vec<(usize, usize)>],
) {
    let (rows, cols) = (ys.len() - 1, xs.len() - 1);
    let whole: Vec<bool> = (0..rows)
        .map(|r| r >= head && owner[r].iter().all(|o| *o == (r, 0)))
        .collect();
    if !whole.contains(&true) {
        return;
    }
    // The runs of each such band: baseline, size and extent.
    let mut bands: Vec<Vec<(f32, f32, f32, f32)>> = vec![Vec::new(); rows];
    for &i in within {
        let run = &runs[i];
        let (_, cy) = middle(run);
        let r = ys
            .partition_point(|e| *e > cy)
            .saturating_sub(1)
            .min(rows - 1);
        if whole[r] {
            bands[r].push((run.y(), run.size().max(1.0), run.x(), run.x() + run.w()));
        }
    }
    let column = |x: f32| {
        xs.partition_point(|e| *e < x)
            .saturating_sub(1)
            .min(cols - 1)
    };
    for (r, band) in bands.iter_mut().enumerate() {
        if band.len() < 4 {
            continue;
        }
        band.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.2.total_cmp(&b.2)));
        // Lines of pieces (runs closer than a cell gap): those in two columns or more, and
        // pieces that reach over a column's side.
        let (mut spread, mut pieces, mut crossing) = (0usize, 0usize, 0usize);
        let mut k = 0;
        while k < band.len() {
            let (y, size, _, _) = band[k];
            let mut e = k + 1;
            while e < band.len() && y - band[e].0 <= 0.3 * size {
                e += 1;
            }
            let line = &mut band[k..e];
            line.sort_by(|a, b| a.2.total_cmp(&b.2));
            let mut spans: Vec<(f32, f32)> = Vec::new();
            for &(_, size, x0, x1) in line.iter() {
                match spans.last_mut() {
                    Some(p) if x0 - p.1 <= CELL_GAP * size => p.1 = p.1.max(x1),
                    _ => spans.push((x0, x1)),
                }
            }
            let mut used: Vec<usize> = spans.iter().map(|p| column((p.0 + p.1) / 2.0)).collect();
            used.dedup();
            if used.len() >= 2 {
                spread += 1;
            }
            pieces += spans.len();
            crossing += spans
                .iter()
                .filter(|p| column(p.0 + SNAP) != column(p.1 - SNAP))
                .count();
            k = e;
        }
        // Text that runs over the columns (a note across the table) keeps the band whole.
        if spread >= 2 && 4 * crossing <= pieces {
            owner[r] = (0..cols).map(|c| (r, c)).collect();
        }
    }
}

/// How many columns must have a title of the same count of lines (two or more) before those
/// lines prove that a drawn band is one record. One title of several lines is often a long
/// title that wraps in a narrow column; two titles that agree on their count are a layout
/// choice: the table sets each record in that many lines. The count is a floor: the titles of
/// that count must also be more than half of the columns (see [`titles_prove_records`]).
pub(super) const PROVING_TITLES: usize = 2;

/// How many bands of the body must agree with the titles before they prove the records. One
/// band of `k` lines may be one record whose cells wrap, or a pair of records; two bands that
/// agree show the table's pattern. A total band is no evidence either way (see
/// [`band_fit`]).
pub(super) const PROVING_BANDS: usize = 2;

/// How a band of the body stands to titles of `k` lines (see [`titles_prove_records`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BandFit {
    /// Every column of a `k`-line title holds `k` lines or none: one record of `k` lines.
    Agrees,
    /// Every column of a `k`-line title holds one line or none (a total or a note): no
    /// second line to cut, so no evidence; the band keeps its own rows.
    Summary,
    /// Anything else: a band the titles neither prove nor explain.
    Other,
}

/// How the band `band` (lines of each column) stands to the titles `heads` of `k` lines. The
/// columns of a one-line title may hold any count: a name that wraps to more lines than the
/// titles is still one record when the columns of the titles agree.
pub(super) fn band_fit(heads: &[usize], k: usize, band: &[usize]) -> BandFit {
    if band.len() != heads.len() {
        return BandFit::Other;
    }
    let proving = || {
        heads
            .iter()
            .zip(band)
            .filter(|(h, _)| **h == k)
            .map(|p| *p.1)
    };
    if proving().all(|n| n <= 1) {
        BandFit::Summary
    } else if proving().all(|n| n == 0 || n == k) {
        BandFit::Agrees
    } else {
        BandFit::Other
    }
}

/// The count `k` of lines in a record when the titles prove that each drawn band of the body
/// that agrees with them is one record. `heads` holds the lines of each column's title,
/// `lines_per_band` the lines of each column in each band of the body that has text. The
/// proof needs all of:
/// - at least [`PROVING_TITLES`] columns have a title of `k` lines (`k` 2 or more), and they
///   are more than half of the columns: in a wide table two titles that wrap in narrow columns
///   are no layout choice of the whole table;
/// - every other column has a title of one line (a column without a title or with a title of
///   a third count is no evidence, and no proof);
/// - at least [`PROVING_BANDS`] bands agree with the titles (see [`band_fit`]), and they are
///   more than the bands of [`BandFit::Other`]; total bands count neither way;
/// - the title row is no band like the others: at least one column holds another count of
///   lines in every full agreeing band (each column of a `k`-line title holds `k`) than its
///   title. A grid without a header takes its first band
///   as the titles, and a band of two records over bands of two records proves nothing.
pub(super) fn titles_prove_records(
    heads: &[usize],
    lines_per_band: &[Vec<usize>],
) -> Option<usize> {
    let k = heads.iter().copied().max()?;
    let support = heads.iter().filter(|&&h| h == k).count();
    if k < 2 || support < PROVING_TITLES || 2 * support <= heads.len() {
        return None;
    }
    if heads.iter().any(|&h| h != 1 && h != k) {
        return None;
    }
    let fits: Vec<BandFit> = lines_per_band
        .iter()
        .map(|b| band_fit(heads, k, b))
        .collect();
    let agree: Vec<&Vec<usize>> = lines_per_band
        .iter()
        .zip(&fits)
        .filter(|p| *p.1 == BandFit::Agrees)
        .map(|p| p.0)
        .collect();
    let other = fits.iter().filter(|f| **f == BandFit::Other).count();
    if agree.len() < PROVING_BANDS || agree.len() <= other {
        return None;
    }
    // Judged on the full bands (each column of a title of `k` lines holds `k`): a total with
    // an empty cell says nothing of the title row.
    let full: Vec<&&Vec<usize>> = agree
        .iter()
        .filter(|b| heads.iter().zip(b.iter()).all(|(&h, &n)| h != k || n == k))
        .collect();
    let apart = !full.is_empty() && (0..heads.len()).any(|c| full.iter().all(|b| b[c] != heads[c]));
    apart.then_some(k)
}

/// The lines of each column's title among the runs of the header `titles` (baseline, size,
/// cell): `None` when the runs of one column lie in more than one header cell (a group title
/// over its sub titles), whose lines are no title of that many lines.
fn title_lines(titles: &[(f32, f32, (usize, usize))], cols: usize) -> Option<Vec<usize>> {
    let mut cell_of: Vec<Option<(usize, usize)>> = vec![None; cols];
    for t in titles {
        let at = cell_of.get_mut(t.2.1)?;
        match at {
            Some(o) if *o != t.2 => return None,
            _ => *at = Some(t.2),
        }
    }
    let runs: Vec<(f32, f32, usize)> = titles.iter().map(|t| (t.0, t.1, t.2.1)).collect();
    Some(lines_per_column(&runs, cols))
}

/// The lines of each of `cols` columns among `runs` (baseline, size, column): runs of one
/// column whose baselines lie within a third of their size of the line's first are one line.
fn lines_per_column(runs: &[(f32, f32, usize)], cols: usize) -> Vec<usize> {
    let mut out = vec![0usize; cols];
    for (c, n) in out.iter_mut().enumerate() {
        let mut ys: Vec<(f32, f32)> = runs
            .iter()
            .filter(|r| r.2 == c)
            .map(|r| (r.0, r.1))
            .collect();
        ys.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut first: Option<f32> = None;
        for (y, size) in ys {
            if first.is_none_or(|f| f - y > 0.3 * size) {
                first = Some(y);
                *n += 1;
            }
        }
    }
    out
}

/// For each grid row of `cells` (its `is_open` says which are rows under a header of hanging
/// rules), the baselines of the lines that start a row in it, going up: empty when the band
/// is one row. A band of the body whose cells are each one square and of which at least two
/// hold text is cut when at least two of its lines are anchors: lines with text in at least
/// half of the cells that hold text in the band (an empty first cell included). No band is
/// cut when the rules part most bands into one record each, nor when the titles prove that it
/// is one record or leave it unexplained (see [`titles_prove_records`]); with it, the count of
/// the grid rows of such unexplained bands, each with the count of its lines the cut would
/// have made rows (unsure lines; the band is written by line slots, see
/// [`lines::slot_lines`]).
fn anchor_rows<R: LineRun>(
    runs: &[R],
    within: &[usize],
    head: usize,
    cells: &Squares<'_>,
    row_at: &dyn Fn(f32) -> usize,
    cell_at: &dyn Fn(f32, f32) -> (usize, usize),
) -> (Vec<Vec<f32>>, Vec<(usize, usize)>) {
    let (is_open, owner, extent) = (&cells.is_open, &cells.owner, &cells.extent);
    let rows = is_open.len();
    let mut out: Vec<Vec<f32>> = vec![Vec::new(); rows];
    // Bands of the body with text in two cells or more, and of those the ones with two lines
    // or more that fill the band and start in its first cell.
    let (mut texted, mut records) = (0usize, 0usize);
    // The runs of each band, by baseline from the top.
    let mut bands: Vec<Vec<(f32, f32, usize)>> = vec![Vec::new(); rows];
    // The runs of the header, by their cell, for the lines of each title.
    let mut titles: Vec<(f32, f32, (usize, usize))> = Vec::new();
    for &i in within {
        let r = &runs[i];
        let (cx, cy) = middle(r);
        let row = row_at(cy);
        let o = cell_at(cx, cy);
        if row >= head && o.0 == row {
            bands[row].push((r.y(), r.size().max(1.0), o.1));
        } else if row < head {
            titles.push((r.y(), r.size().max(1.0), o));
        }
    }
    // The lines of each column in each band of the body with text, for the proof of the
    // titles; a band merged across its squares or open is no record of the grid's columns,
    // so it leaves no proof. Bands without text say nothing and are left out.
    let cols = owner.first().map_or(0, Vec::len);
    let mut lines_per_band: Vec<Vec<usize>> = Vec::new();
    let mut band_rows: Vec<usize> = Vec::new();
    let mut whole_bands = head >= 1;
    for (r, band) in bands.iter_mut().enumerate() {
        let one_high = owner[r]
            .iter()
            .all(|o| o.0 == r && extent.get(o) == Some(&(1, 1)));
        if r >= head && !band.is_empty() {
            whole_bands &= one_high && !is_open[r];
            lines_per_band.push(lines_per_column(band, cols));
            band_rows.push(r);
        }
        // An open row is cut by its own lines (see [`open_anchors`]).
        if band.len() < 2 || !one_high || is_open[r] {
            continue;
        }
        band.sort_by(|a, b| b.0.total_cmp(&a.0));
        // Lines: runs whose baselines lie within a third of their size of the line's first.
        let mut lines: Vec<(f32, Vec<usize>)> = Vec::new();
        for &(y, size, c) in band.iter() {
            match lines.last_mut() {
                Some((ly, cells)) if *ly - y <= 0.3 * size => cells.push(c),
                _ => lines.push((y, vec![c])),
            }
        }
        let mut used: Vec<usize> = band.iter().map(|b| b.2).collect();
        used.sort_unstable();
        used.dedup();
        // One cell of text is a block of lines, not records.
        if used.len() < 2 {
            continue;
        }
        let first = used[0];
        let (mut anchors, mut keyed) = (Vec::new(), 0usize);
        for (y, cells) in lines.iter_mut() {
            cells.sort_unstable();
            cells.dedup();
            if 2 * cells.len() >= used.len() {
                anchors.push(*y);
                if cells.first() == Some(&first) {
                    keyed += 1;
                }
            }
        }
        texted += 1;
        if keyed >= 2 {
            records += 1;
        }
        if anchors.len() >= 2 {
            // Kept going up, for a search by baseline.
            out[r] = anchors.into_iter().rev().collect();
        }
    }
    // When rules part the body in bands and most of them hold one record (one line that
    // fills the band and starts in its first cell), the rules part the records: a band with
    // more such lines is a record whose cells wrap, and is not cut.
    if texted >= 2 && 2 * records < texted {
        out.iter_mut().for_each(Vec::clear);
    }
    // When the titles have as many lines as the bands hold (see [`titles_prove_records`]), a
    // band that agrees is one record set in that many lines: it is not cut, its lines stay
    // lines of its cells. A total band keeps its own rows. A band the titles neither prove
    // nor explain is not cut either (a cut would part a record on no evidence): its lines stay
    // in its cells and are counted as unsure, so the table says so.
    let mut kept: Vec<(usize, usize)> = Vec::new();
    let heads = title_lines(&titles, cols);
    let proof = heads
        .as_ref()
        .filter(|_| whole_bands)
        .and_then(|h| titles_prove_records(h, &lines_per_band).map(|k| (h, k)));
    if let Some((heads, k)) = proof {
        for (r, band) in band_rows.iter().zip(&lines_per_band) {
            match band_fit(heads, k, band) {
                BandFit::Agrees => out[*r].clear(),
                BandFit::Summary => {}
                BandFit::Other => {
                    if !out[*r].is_empty() {
                        kept.push((*r, out[*r].len() - 1));
                    }
                    out[*r].clear();
                }
            }
        }
    }
    (out, kept)
}
