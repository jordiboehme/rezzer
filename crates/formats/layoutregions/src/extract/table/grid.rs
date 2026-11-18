// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The cells of lines in columns without rules: pieces of lines apart by white space, columns
//! from the lines with the most common number of pieces, rows from the lines that fill half of
//! them, and the tests a grid of white space gutters must pass.

use std::collections::HashMap;

use super::banded::{long_or_prose, run_on_rows};
use super::{
    CAPTIONED_CELL, CELL_GAP, CONTENTS, CellOut, DRAWN_LINES_UNSURE, GUTTERS_STOPPED,
    GUTTERS_UNSURE, HEADS_STOPPED, ROWS_ALIKE, RUNS_ON, RUNS_OVER_COLUMNS, RunRange, SHORT_CELL,
    TableOut, TitleCut,
};
use crate::extract::pairs::words;
use crate::extract::text::signed_amount;
use crate::file::CURRENCIES;
use crate::line::LineRun;
use crate::segment::cut::SIZE_STEP;
use crate::segment::drawn::{Line, SNAP};

/// Share of the rows of a table without rules whose pieces stay inside the columns.
const CLEAN_ROWS: f32 = 0.8;

/// Each part of a cut title stands within this many sizes of its column's start or of its
/// column's end (a title is set flush left or flush right with its values).
const TITLE_ALIGN: f32 = 0.25;

/// A part of a cut title that covers its column ends at most this many sizes after the
/// column's end.
const COVER_END: f32 = 0.5;

/// A label and its value a word space apart are cut where the value starts within this share
/// of the text size of the left edge the other values of the column share: a point at 10
/// points, the share lines of labels and values line up within (`KV_ALIGN` of the pair
/// rules). A share of the size, so that a block printed smaller or larger is cut the same.
/// Wider, a word of a line of text that runs over both columns starts at the edge by chance
/// more often; narrower, the float noise of a scaled page hides the edge. A reader that keeps
/// the word spaces of its runs only where a rule asks for them keeps those within this share
/// of the start of another run too, so that the cut finds them.
pub const VALUE_EDGE: f32 = 0.1;

/// A run of text of one line, apart from its neighbours by a gap: one cell's text.
#[derive(Debug, Clone)]
pub struct Piece {
    pub x0: f32,
    pub x1: f32,
    /// Range of the runs.
    pub start: usize,
    pub end: usize,
}

/// A line holds at least this many word gaps besides a wide one for its gaps to say whether
/// it is justified prose.
const PROSE_GAPS: usize = 4;

/// A gap after a sentence end in a justified line is at most this many times the line's median
/// word gap (a stretched line widens the space after a full stop more than its word spaces).
const SENTENCE_GAP: f32 = 2.5;

/// The median of the word gaps of the line of runs `start..end`: those inside its runs and those
/// between them. None for a line with fewer than [`PROSE_GAPS`] + 1 gaps. Its work is counted.
fn median_word_gap<R: LineRun>(runs: &[R], start: usize, end: usize) -> Option<f32> {
    let mut gaps: Vec<f32> = Vec::new();
    let mut last: Option<f32> = None;
    for r in &runs[start..end] {
        if let Some(e) = last {
            let g = r.x() - e;
            if g > 0.0 {
                gaps.push(g);
            }
        }
        gaps.extend(r.gaps().map(|g| g.to - g.from).filter(|g| *g > 0.0));
        last = Some(r.x() + r.w());
    }
    crate::work::add(gaps.len() as u64 + (end - start) as u64);
    if gaps.len() <= PROSE_GAPS {
        return None;
    }
    gaps.sort_by(f32::total_cmp);
    Some(gaps[gaps.len() / 2])
}

/// Whether the wide gap between `before` and `after` is the space after a sentence end in a
/// justified line, not a gap between cells: `before` ends a sentence (a word of two letters or
/// more and a full stop, question or exclamation mark), `after` starts with a capital letter,
/// and the gap is at most [`SENTENCE_GAP`] times the line's median word gap (`median`, worked
/// out once when first needed). Positive evidence only: without it the gap parts the line.
fn sentence_gap<R: LineRun>(
    before: &R,
    after: &R,
    gap: f32,
    median: &mut dyn FnMut() -> Option<f32>,
) -> bool {
    let b = before.text().trim_end();
    let Some(word) = b
        .strip_suffix(['.', '?', '!'])
        .and_then(|t| t.split_whitespace().last())
    else {
        return false;
    };
    if word.chars().count() < 2 || !word.chars().all(char::is_alphabetic) {
        return false;
    }
    if !after
        .text()
        .trim_start()
        .chars()
        .next()
        .is_some_and(char::is_uppercase)
    {
        return false;
    }
    median().is_some_and(|m| gap <= SENTENCE_GAP * m)
}

/// The median word gap of the line of runs `start..end`, worked out on the first call.
fn lazy_median<R: LineRun>(
    runs: &[R],
    start: usize,
    end: usize,
) -> impl FnMut() -> Option<f32> + '_ {
    let mut cache: Option<Option<f32>> = None;
    move || *cache.get_or_insert_with(|| median_word_gap(runs, start, end))
}

/// How many pieces [`pieces_of`] finds in the line of runs `start..end`, without building
/// them.
pub fn piece_count<R: LineRun>(runs: &[R], start: usize, end: usize) -> usize {
    let mut n = 0;
    let mut last = f32::MIN;
    let mut median = lazy_median(runs, start, end);
    for (i, r) in runs.iter().enumerate().take(end).skip(start) {
        let gap = r.x() - last;
        if n == 0
            || (gap > CELL_GAP * r.size().max(1.0)
                && !sentence_gap(&runs[i - 1], r, gap, &mut median))
        {
            n += 1;
            last = r.x() + r.w();
        } else {
            last = last.max(r.x() + r.w());
        }
    }
    n
}

/// The pieces of the line of runs `start..end`: runs closer than [`CELL_GAP`] font sizes
/// are one piece.
pub fn pieces_of<R: LineRun>(runs: &[R], start: usize, end: usize) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::new();
    let mut median = lazy_median(runs, start, end);
    for (i, r) in runs.iter().enumerate().take(end).skip(start) {
        let x0 = r.x();
        match out.last_mut() {
            Some(p)
                if x0 - p.x1 <= CELL_GAP * r.size().max(1.0)
                    || sentence_gap(&runs[i - 1], r, x0 - p.x1, &mut median) =>
            {
                p.x1 = p.x1.max(r.x() + r.w());
                p.end = i + 1;
            }
            _ => out.push(Piece {
                x0,
                x1: r.x() + r.w(),
                start: i,
                end: i + 1,
            }),
        }
    }
    out
}

/// White space between two runs of a piece wider than this many sizes is cut where a rule
/// across the table breaks in it: half a cell gap, about two spaces between words.
pub(crate) const JOINT_GAP: f32 = 0.5 * CELL_GAP;

/// The pieces of lines, each cut where a rule across the table breaks (`breaks`, see
/// `ruled::rule_breaks`) in the white space between two of its runs, when that white space
/// is wider than [`JOINT_GAP`] sizes: the joint of the rule draws a column bound there, as a
/// vertical rule would, so two titles less than a cell gap apart (`No.` and `Article` over a
/// narrow first column) are two cells. A break at a word space cuts nothing: a sentence
/// across the joints of a rule stays whole.
pub fn cut_at_breaks<R: LineRun>(
    runs: &[R],
    pieces: &[Vec<Piece>],
    breaks: &[f32],
) -> Vec<Vec<Piece>> {
    if breaks.is_empty() {
        return pieces.to_vec();
    }
    pieces
        .iter()
        .map(|line| {
            let mut out: Vec<Piece> = Vec::with_capacity(line.len());
            for p in line {
                crate::work::add((p.end - p.start) as u64 + 1);
                // The runs of the piece that start a part of their own.
                let mut end = f32::MIN;
                let mut starts: Vec<usize> = Vec::new();
                for (i, r) in runs.iter().enumerate().take(p.end).skip(p.start) {
                    let x0 = r.x();
                    if i > p.start
                        && x0 - end > JOINT_GAP * r.size().max(1.0)
                        && breaks.iter().any(|b| *b >= end && *b <= x0)
                    {
                        starts.push(i);
                    }
                    end = end.max(x0 + r.w());
                }
                if starts.is_empty() {
                    out.push(p.clone());
                    continue;
                }
                let bounds: Vec<usize> =
                    [p.start].into_iter().chain(starts).chain([p.end]).collect();
                for w in bounds.windows(2) {
                    let part = &runs[w[0]..w[1]];
                    out.push(Piece {
                        x0: part.iter().map(LineRun::x).fold(f32::MAX, f32::min),
                        x1: part.iter().map(|r| r.x() + r.w()).fold(f32::MIN, f32::max),
                        start: w[0],
                        end: w[1],
                    });
                }
            }
            out
        })
        .collect()
}

/// The text of runs `start..end`, white space collapsed.
pub fn text_of<R: LineRun>(runs: &[R], start: usize, end: usize) -> String {
    let ids: Vec<usize> = (start..end).collect();
    words(runs, &ids)
}

/// Columns: the x ranges the pieces of the lines with the most common number of pieces fill;
/// the first line may be a header that spans columns.
pub fn columns_of(pieces: &[Vec<Piece>]) -> Vec<(f32, f32)> {
    let mut counts: HashMap<usize, usize> = HashMap::new();
    for p in pieces.iter().filter(|p| p.len() >= 2) {
        *counts.entry(p.len()).or_default() += 1;
    }
    let mode = counts
        .iter()
        .max_by_key(|(n, k)| (**k, **n))
        .map(|(n, _)| *n)
        .unwrap_or(0);
    let mut spans: Vec<(f32, f32)> = pieces
        .iter()
        .enumerate()
        .filter(|(k, p)| p.len() == mode && (*k > 0 || pieces.len() == 1))
        .flat_map(|(_, p)| p.iter().map(|p| (p.x0, p.x1)))
        .collect();
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut columns: Vec<(f32, f32)> = Vec::new();
    for (s, e) in spans {
        match columns.last_mut() {
            Some(c) if s <= c.1 => c.1 = c.1.max(e),
            _ => columns.push((s, e)),
        }
    }
    columns
}

/// `columns` (see [`columns_of`]) with a column of their own for the pieces that stand in a
/// gutter between two of them, in no column, on lines under the first with more pieces than
/// the columns: a column with text in a few rows only (a rate beside one of the totals). A
/// line of no more pieces than the columns with text in a gutter (a note between rows, a cell
/// over two columns) adds none. Such pieces that overlap are one column.
fn with_sparse(columns: Vec<(f32, f32)>, pieces: &[Vec<Piece>]) -> Vec<(f32, f32)> {
    let (Some(first), Some(last)) = (columns.first(), columns.last()) else {
        return columns;
    };
    let (left, right) = (first.1, last.0);
    let mut spans: Vec<(f32, f32)> = pieces
        .iter()
        .skip(1)
        .filter(|l| l.len() > columns.len())
        .flatten()
        .filter(|p| p.x0 > left && p.x1 < right)
        .filter(|p| !columns.iter().any(|c| p.x1 > c.0 && p.x0 < c.1))
        .map(|p| (p.x0, p.x1))
        .collect();
    if spans.is_empty() {
        return columns;
    }
    spans.extend(columns);
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<(f32, f32)> = Vec::new();
    for (s, e) in spans {
        match out.last_mut() {
            Some(c) if s <= c.1 => c.1 = c.1.max(e),
            _ => out.push((s, e)),
        }
    }
    out
}

/// The left edge of the ink of the runs `range`: where their first run with ink starts.
pub(crate) fn ink_start<R: LineRun>(runs: &[R], (start, end): (usize, usize)) -> Option<f32> {
    runs[start..end]
        .iter()
        .find(|r| !r.text().trim().is_empty())
        .map(|r| r.x())
}

/// Where the runs `range` of one line, a piece over a column of labels and the column of
/// their values, part into a label and its value: at the word that starts
/// at the left edge the values of the other lines share. The gap before that word is a word
/// space (else the line had two pieces), so the gap says nothing; the shared edge does:
///
/// - `labels` and `values` are the left edges of the text the other lines have in the two
///   columns alone. The piece starts within [`VALUE_EDGE`] sizes of the edge of two labels or
///   more, and a word of it starts within that share of the edge of two values or more, more
///   than half of them, with no value starting left of it (it is the column's left edge:
///   values set flush right share no left edge, and nothing is cut by them);
/// - the text from that word on is shaped as a number, a date or a code, or the text before it
///   ends with a colon: a line of text over both columns whose word starts at the edge by
///   chance is no label and its value.
///
/// Gives the run the cut starts in and its byte, byte 0 between two runs (as [`title_cut`]).
/// A word space inside a run is where the glyphs say, else where the run's width shared out by
/// its characters puts it. `None` leaves the piece one cell over both columns.
pub(crate) fn value_cut<R: LineRun>(
    runs: &[R],
    (start, end): (usize, usize),
    labels: &[f32],
    values: &[f32],
) -> Option<(usize, usize)> {
    let size = runs[start..end]
        .iter()
        .map(|r| r.size())
        .fold(1.0f32, f32::max);
    let tol = VALUE_EDGE * size;
    crate::work::add((end - start + labels.len() + values.len()) as u64);
    let x0 = ink_start(runs, (start, end))?;
    if labels.iter().filter(|&&l| (l - x0).abs() <= tol).count() < 2 {
        return None;
    }
    // The left edge of the value column: where a word may start a value.
    let edge = |x: f32| {
        let at = values.iter().filter(|&&v| (v - x).abs() <= tol).count();
        at >= 2 && 2 * at > values.len() && values.iter().all(|&v| v >= x - tol)
    };
    let fits = |before: &str, after: &str| {
        let (before, after) = (before.trim(), after.trim());
        !before.is_empty()
            && !after.is_empty()
            && (before.ends_with(':') || crate::typers::pairs::value_shape(after))
    };
    let rest = |i: usize, byte: usize| {
        let mut t = runs[i].text()[byte..].to_string();
        for r in &runs[i + 1..end] {
            t.push(' ');
            t += r.text();
        }
        t
    };
    let head = |i: usize, byte: usize| {
        let mut t = String::new();
        for r in &runs[start..i] {
            t += r.text();
            t.push(' ');
        }
        t + &runs[i].text()[..byte]
    };
    for (i, r) in runs.iter().enumerate().take(end).skip(start) {
        if r.text().trim().is_empty() {
            continue;
        }
        if i > start && edge(r.x()) && fits(&head(i, 0), &rest(i, 0)) {
            return Some((i, 0));
        }
        // The word starts of the run's text after its first word, by bytes and characters.
        let text = r.text();
        let mut starts: Vec<(usize, usize)> = Vec::new();
        let (mut seen, mut space) = (false, false);
        for (n, (b, ch)) in text.char_indices().enumerate() {
            if ch.is_whitespace() {
                space = seen;
            } else {
                if std::mem::take(&mut space) {
                    starts.push((b, n));
                }
                seen = true;
            }
        }
        let chars = text.chars().count().max(1) as f32;
        let no_gaps = r.gaps().next().is_none();
        for (w, &(byte, to)) in starts.iter().enumerate() {
            let x = match r.gaps().find(|g| g.words == w as u32 + 1) {
                Some(g) => g.to,
                None if no_gaps => r.x() + r.w() * to as f32 / chars,
                None => continue,
            };
            if edge(x) && fits(&head(i, byte), &rest(i, byte)) {
                return Some((i, byte));
            }
        }
    }
    None
}

/// Where a piece of a line goes in a grid: its column, its column span and its range of runs.
type Placement = (usize, u32, (usize, usize));

/// A step from the line above that is under this share of the row pitch is closer than the
/// rows are (see [`Rhythm::thin_line`]): the second line of a cell is set at the leading of
/// its text, a row at that leading and the white space that parts two rows. Less than a
/// tenth of the pitch of such white space is not seen as apart, so a line nearer the pitch
/// than that is not shown to go on.
const CLOSER: f32 = 0.9;

/// What a thin line of a table without rules is (fewer than half of the columns hold text
/// on it). It is never a row of its own: the page cannot tell a sparse row from the second
/// line of the record above it (a second article number, the end of a range, a name and a
/// text that both wrap), so the line stays in the row above and the table says which
/// lines may be rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Thin {
    /// A line of the row above it, as the page shows.
    Joins,
    /// A line of the row above it that may be a row of its own: the table counts it for
    /// its note.
    Unsure,
}

/// What the full rows of a table without rules show of its rows: how far apart they stand
/// and where the text of their first column starts.
struct Rhythm {
    /// The row pitch: the smaller middle one of the steps between two full rows that follow
    /// each other. A wider step is a blank over a group or under the titles, so the middle is
    /// taken from below. None without two such rows.
    pitch: Option<f32>,
    /// Where the text of the first column starts in the full rows under the first line (the
    /// middle one of their starts): the edge of the key column, which names the row. None
    /// when no full row under the first line has text there.
    edge: Option<f32>,
}

impl Rhythm {
    fn of<R: LineRun>(
        runs: &[R],
        pieces: &[Vec<Piece>],
        placed: &[Vec<Placement>],
        full: &[bool],
    ) -> Rhythm {
        let mut steps: Vec<f32> = (1..placed.len())
            .filter(|&k| full[k - 1] && full[k])
            .filter_map(|k| Some(baseline(runs, &pieces[k - 1])? - baseline(runs, &pieces[k])?))
            .filter(|s| *s > 0.0)
            .collect();
        steps.sort_by(f32::total_cmp);
        let mut starts: Vec<f32> = (1..placed.len())
            .filter(|&k| full[k])
            .filter_map(|k| key_start(runs, &placed[k]))
            .collect();
        starts.sort_by(f32::total_cmp);
        Rhythm {
            pitch: steps.get(steps.len().saturating_sub(1) / 2).copied(),
            edge: starts.get(starts.len().saturating_sub(1) / 2).copied(),
        }
    }

    /// What the thin line `k` (its pieces placed as `row`) is. The page shows that it goes
    /// on the row above it when it has no text in the first column (a row is named there),
    /// when its text there is indented against the edge of that column by more than
    /// [`TITLE_ALIGN`] sizes, or when it stands closer to the line above it than the rows
    /// stand to each other ([`CLOSER`]). Every other thin line may be a row of its own,
    /// whatever it holds: it stays a line of the row above and is counted.
    fn thin_line<R: LineRun>(
        &self,
        runs: &[R],
        pieces: &[Vec<Piece>],
        k: usize,
        row: &[Placement],
    ) -> Thin {
        let Some(start) = key_start(runs, row) else {
            return Thin::Joins;
        };
        let size = row
            .iter()
            .find(|x| x.2.1 > x.2.0)
            .map_or(1.0, |x| runs[x.2.0].size());
        let Some(edge) = self.edge else {
            return Thin::Unsure;
        };
        if start - edge > TITLE_ALIGN * size {
            return Thin::Joins;
        }
        let step = match (baseline(runs, &pieces[k - 1]), baseline(runs, &pieces[k])) {
            (Some(over), Some(own)) => over - own,
            _ => return Thin::Unsure,
        };
        let Some(pitch) = self.pitch else {
            return Thin::Unsure;
        };
        if step < CLOSER * pitch {
            return Thin::Joins;
        }
        Thin::Unsure
    }
}

/// The baseline of a line: of the first run of its first piece with runs.
fn baseline<R: LineRun>(runs: &[R], line: &[Piece]) -> Option<f32> {
    line.iter()
        .find(|p| p.end > p.start)
        .map(|p| runs[p.start].y())
}

/// Where the ink of a line's text in the first column starts, if it has text there.
fn key_start<R: LineRun>(runs: &[R], row: &[Placement]) -> Option<f32> {
    row.iter()
        .filter(|x| x.0 == 0)
        .filter_map(|x| ink_start(runs, x.2))
        .min_by(f32::total_cmp)
}

struct GridCell {
    ranges: Vec<(usize, usize)>,
    span: u32,
    pictures: Vec<u32>,
}

/// The cells of a region of lines without rules, each line its `pieces` of `runs`, or why it
/// is no table (`Err`). `rows_needed` is the fewest rows a table there must have; a
/// `table_caption` next to it lets its cells be longer. A line between two rows that runs over
/// the columns (a note) is [`RUNS_OVER_COLUMNS`] and in no cell; the reader keeps its text as
/// it stands.
pub fn grid_cells<R: LineRun>(
    runs: &[R],
    pieces: &[Vec<Piece>],
    rows_needed: usize,
    table_caption: bool,
) -> Result<TableOut, &'static str> {
    grid_cells_with(runs, pieces, Around::default(), rows_needed, table_caption)
}

/// What stands around the lines of a region besides their text: the pictures of the
/// page near them, each with the caller's index for it and its box (x0, y0, x1, y1), and the
/// places where a rule across them breaks (column bounds the rule draws, see
/// `ruled::rule_breaks`).
#[derive(Debug, Clone, Copy, Default)]
pub struct Around<'a> {
    pub pictures: &'a [(u32, [f32; 4])],
    pub breaks: &'a [f32],
    /// The heights of the drawn rules that run across the whole width of the lines, top to
    /// bottom: the drawn rows the lines stand in (see [`by_drawn_row`]).
    pub rules: &'a [f32],
    /// The drawn boxes of the page (x0, y0, x1, y1, from the bottom of the page): a box under
    /// the lines can be the box their stacked lines are the head of (see [`head_band`]).
    pub boxes: &'a [[f32; 4]],
    /// For each line, whether it holds code the page's face marks (see
    /// [`crate::segment::mono::code_text`] without the exception for grids): such a line is
    /// held out of the look for gutters inside pieces, as the gaps between the tokens of lines
    /// of code line up from line to line. Empty when no line is.
    pub code: &'a [bool],
}

/// A line's piece starts at a box's left edge when it lies within this share of the text size
/// of it. The ink of a head's first letter stands a side bearing right of where the head is
/// set (up to about a tenth of the size), and the form draws the box edge where the head is
/// set; the next box stands a gap of about a text size away, and the boxes are wider still. So
/// a quarter of the size tells this box's edge from any other. A share of the size, not points:
/// a form drawn at half the size keeps its reading. Tests: a head 0.2 sizes right of its box's
/// edge is its head, 0.3 sizes right is not.
const HEAD_EDGE: f32 = 0.25;

/// The boxes of a band of head stacks start at most this many text sizes under the band's last
/// line: right under the heads, with at most a line of signs between (a currency sign over the
/// box's values). Boxes further down belong to no head of these lines. The lines of the band
/// stand at most as far apart: the lines of a head follow each other a line pitch apart (about
/// 1.2 sizes), and a row set further above, with a line of space or more between, is no line
/// of the heads. Tests: boxes 1.9 sizes under the last line are the heads' boxes, 2.1 sizes are
/// not; a row 1.9 sizes over the heads goes on in them, 2.1 sizes over them stands apart.
const HEAD_GAP: f32 = 2.0;

/// The boxes a band of head stacks stands over are one row of boxes when their tops lie within
/// this share of the text size of each other. A form draws the boxes of one row from one height
/// (the tops differ by the width of a stroke and the rounding of the drawing, a few hundredths
/// of the size); the boxes of the next row stand at least a line of text lower, more than a
/// size. A quarter of the size keeps the jitter of one row and parts two rows. A share of the
/// size, not points: a form drawn at half the size keeps its reading. Tests: tops 0.2 sizes
/// apart are one row of boxes under the heads, 0.3 sizes apart are not.
const HEAD_TOPS: f32 = 0.25;

/// The most steps the look for a band of head stacks may take for each piece of the region:
/// sixty-four. A piece's look is a binary search of the boxes by their left edge (one step)
/// and a step for each box whose left edge lies within [`HEAD_EDGE`] sizes of the piece's start
/// (a column of boxes drawn under each other is walked whole). The look ends at the first line
/// that is no line of the band, and at the first line whose boxes leave the row of boxes under
/// the lines before it (see [`HEAD_TOPS`]). So `p` pieces looked at over columns of `c` boxes
/// take `p * (c + 1)` steps, against `64` for each piece of the region: a form's band meets a
/// few boxes at each edge (P60: two, a box filled and stroked), and a table of drawn boxes
/// looks at the pieces of one line or two over columns as long as its rows. Pieces that meet
/// more than sixty-three boxes each at their edge, with the region's other pieces too few to
/// pay for them, stand over stacks of boxes no form draws for its heads: the look stops with a
/// note of the limit ([`HEADS_STOPPED`]). Tests: heads whose pieces (seven, all of the region)
/// meet forty-one boxes each (`7 * 42` steps against `7 * 64`) are read, a hundred and one each
/// (`7 * 102`) stop; a bound of thirty-two, or of a hundred and twenty-eight, turns them.
pub const HEAD_WORK: u64 = 64;

/// The band of head stacks at the top of `pieces` (lines of a region, top to bottom), as the
/// range of its lines: lines that are the heads of drawn boxes under them, stacked. Every piece
/// of each of these lines starts at the left edge of a box of `boxes` (see [`HEAD_EDGE`]) whose
/// top lies under the line, the boxes so met stand in one row (their tops within [`HEAD_TOPS`]
/// sizes), at most [`HEAD_GAP`] sizes under the band's last line, two boxes or more are met,
/// and one of them holds a stack of two lines or more. Going up from the boxes, the band ends at
/// the first gap between its lines wider than [`HEAD_GAP`] sizes, and at the first line with a
/// piece whose look is not the look of the stack over the same box (see [`same_look`]): a row
/// set further above, or in another face (a title row at the box edges), is no line of the
/// heads, and its lines stay lines of their own before the band. The form states it: a stack of lines over its own box is one cell, the head
/// of that box. An empty range when the lines show no such band. The steps are counted, and
/// the look stops at [`HEAD_WORK`] steps a piece.
fn head_band<R: LineRun>(
    runs: &[R],
    pieces: &[Vec<Piece>],
    boxes: &[[f32; 4]],
) -> Result<std::ops::Range<usize>, &'static str> {
    if boxes.len() < 2 {
        return Ok(0..0);
    }
    let all_pieces: usize = pieces.iter().map(Vec::len).sum();
    let budget = HEAD_WORK.saturating_mul(all_pieces as u64);
    let mut steps = 0u64;
    // The boxes by their left edge.
    let mut by_left: Vec<usize> = (0..boxes.len()).collect();
    by_left.sort_by(|&a, &b| boxes[a][0].total_cmp(&boxes[b][0]));
    crate::work::add(boxes.len() as u64);
    let lefts: Vec<f32> = by_left.iter().map(|&b| boxes[b][0]).collect();
    // For each line of the band: the box each of its pieces starts at, and its baseline and size.
    let mut met: Vec<Vec<usize>> = Vec::new();
    // The look of each piece of each line of the band: the size, weight and slant of its first
    // run with text.
    let mut looks: Vec<Vec<(f32, bool, bool)>> = Vec::new();
    let mut at_line: Vec<(f32, f32)> = Vec::new();
    // The lowest and highest top of the boxes met so far.
    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
    for line in pieces {
        let texted: Vec<&Piece> = line
            .iter()
            .filter(|p| {
                runs[p.start..p.end]
                    .iter()
                    .any(|r| !r.text().trim().is_empty())
            })
            .collect();
        let Some(first) = texted.first() else {
            break;
        };
        let (y, size) = (runs[first.start].y(), runs[first.start].size());
        let tol = HEAD_EDGE * size;
        let mut at: Vec<usize> = Vec::new();
        let mut look: Vec<(f32, bool, bool)> = Vec::new();
        let (mut l, mut h) = (lo, hi);
        for p in &texted {
            let ink = runs[p.start..p.end]
                .iter()
                .find(|r| !r.text().trim().is_empty());
            let x = ink.map_or(p.x0, |r| r.x());
            look.push(ink.map_or((size, false, false), |r| (r.size(), r.bold(), r.italic())));
            // The nearest box under the line whose left edge the piece starts at.
            let from = lefts.partition_point(|e| *e < x - tol);
            let mut under: Option<usize> = None;
            steps += 1;
            crate::work::add(1);
            for &b in by_left[from..]
                .iter()
                .take_while(|&&b| boxes[b][0] <= x + tol)
            {
                steps += 1;
                crate::work::add(1);
                if steps > budget {
                    return Err(HEADS_STOPPED);
                }
                if boxes[b][3] < y && under.is_none_or(|u| boxes[b][3] > boxes[u][3]) {
                    under = Some(b);
                }
            }
            let Some(b) = under else {
                break;
            };
            at.push(b);
            l = l.min(boxes[b][3]);
            h = h.max(boxes[b][3]);
        }
        if at.len() < texted.len() {
            break;
        }
        // A line whose boxes leave the row of boxes under the lines before it: the lines stand
        // over no one row of boxes, and the look ends.
        if h - l > HEAD_TOPS * size {
            return Ok(0..0);
        }
        (lo, hi) = (l, h);
        met.push(at);
        looks.push(look);
        at_line.push((y, size));
    }
    let Some(&(y, size)) = at_line.last() else {
        return Ok(0..0);
    };
    if y - hi > HEAD_GAP * size {
        return Ok(0..0);
    }
    // Going up from the boxes, the band ends at the first gap between its lines wider than
    // `HEAD_GAP` sizes, and at the first line with a piece whose look differs from the look of
    // the stack over the same box (see [`same_look`]).
    let end = met.len();
    let mut stack_look: Vec<(usize, (f32, bool, bool))> = Vec::new();
    let mut start = end;
    while start > 0 {
        let k = start - 1;
        if k + 1 < end && at_line[k].0 - at_line[k + 1].0 > HEAD_GAP * at_line[k + 1].1 {
            break;
        }
        crate::work::add((met[k].len() * stack_look.len().max(1)) as u64);
        let differs = met[k].iter().zip(&looks[k]).any(|(&b, &look)| {
            stack_look
                .iter()
                .find(|(s, _)| *s == b)
                .is_some_and(|(_, first)| !same_look(*first, look))
        });
        if differs {
            break;
        }
        for (&b, &look) in met[k].iter().zip(&looks[k]) {
            if !stack_look.iter().any(|(s, _)| *s == b) {
                stack_look.push((b, look));
            }
        }
        start = k;
    }
    if start == end {
        return Ok(0..0);
    }
    let mut all: Vec<usize> = met[start..].iter().flatten().copied().collect();
    all.sort_unstable();
    let stacked = all.windows(2).any(|w| w[0] == w[1]);
    all.dedup();
    let (lo, hi) = all.iter().fold((f32::MAX, f32::MIN), |(l, h), &b| {
        (l.min(boxes[b][3]), h.max(boxes[b][3]))
    });
    if end - start >= 2 && all.len() >= 2 && stacked && hi - lo <= HEAD_TOPS * size {
        Ok(start..end)
    } else {
        Ok(0..0)
    }
}

/// Two pieces of a head stack share one look: the same weight and slant, and sizes that differ
/// by less than a size step ([`SIZE_STEP`]). The lines of a head are set in one face; a row set
/// over the heads in another weight, slant or size (a title row in bold) is no line of them,
/// however close it stands. A row of the same look one line pitch over the heads cannot be told
/// from one more line of each head by the drawing or the look.
fn same_look(a: (f32, bool, bool), b: (f32, bool, bool)) -> bool {
    let (lo, hi) = (a.0.min(b.0), a.0.max(b.0));
    a.1 == b.1 && a.2 == b.2 && hi < SIZE_STEP * lo
}

/// The heights of the drawn rules of `hs` (lines across the page with their collinear pieces
/// joined, as `segment::drawn::merged` gives them, any order) that run across `x0..x1` whole, top to bottom:
/// the drawn rows lines between `x0` and `x1` stand in (see [`Around::rules`]). An end may fall
/// short by the snap of drawn lines.
pub fn rules_across(hs: &[Line], x0: f32, x1: f32) -> Vec<f32> {
    let mut rules: Vec<f32> = hs
        .iter()
        .filter(|l| l.from.min(l.to) <= x0 + SNAP && l.from.max(l.to) >= x1 - SNAP)
        .map(|l| l.at)
        .collect();
    rules.sort_by(|a, b| b.total_cmp(a));
    rules
}

/// The rows of a grid that run on like prose (`texts`, the cells of `rows`) rebuilt by its
/// drawn rows, when its lines are the lines of tall cells cut into rows: every row stands in
/// one drawn row (between two of the `rules` that run across the lines, top to bottom, with no
/// rule between its lines), most drawn rows hold two rows or more, and the rows of a drawn row
/// have the same cells (count and spans). The drawn rules state the rows; a cell of a drawn
/// row is the cells of its rows in one column, in order. The rows of `out` joined from two rows
/// or more come with it: they are written by their line slots; and whether the runs of every
/// joined row can be set on one line slot for sure (see `lines::slot_lines`): when they cannot,
/// the drawn rows hold but no row can be written. None when the grid shows no such drawn rows,
/// or when the drawn rows may hold records of their own:
/// - a row joined to the row over it with a cell that does not go on: every cell of it that
///   holds text must open with a small letter, after any marks (`(b)`, a dash). Its own key or a
///   value that opens anew is a record, as `B2 | Not paid` under `A1 | Paid by the`; so is a
///   value under an empty key, as `| Zarn` under `Plim | Wex main office` (grouped records,
///   the group's label written once);
/// - two rows of one drawn row with an amount in the same column: one cell holds one amount;
/// - a joined cell with the end of a sentence inside it: prose in narrow columns, not the lines
///   of one tall cell;
/// - joined rows that are all alike, or that still run on from one drawn row into the next:
///   prose runs on across a drawn rule. (A line that runs on into the line under a drawn rule
///   makes its joined cell run on into the cell under the rule too, so the joined rows show it.)
fn by_drawn_row<R: LineRun>(
    runs: &[R],
    rows: &[Vec<GridCell>],
    texts: &[Vec<String>],
    rules: &[f32],
) -> Option<(Vec<Vec<GridCell>>, Vec<usize>, bool)> {
    let band_of = |row: &[GridCell]| -> Option<usize> {
        let ys = row
            .iter()
            .flat_map(|c| &c.ranges)
            .flat_map(|&(s, e)| s..e)
            .filter_map(|i| runs.get(i))
            .filter(|r| !r.text().trim().is_empty())
            .map(|r| r.y());
        let (top, bottom) = ys.fold((f32::MIN, f32::MAX), |(t, b), y| (t.max(y), b.min(y)));
        (top >= bottom)
            .then(|| rules.windows(2).position(|w| w[0] > top && w[1] < bottom))
            .flatten()
    };
    let bands: Vec<usize> = rows.iter().map(|r| band_of(r)).collect::<Option<_>>()?;
    // Most drawn rows hold rows of tall cells: a share of them, not one by chance.
    let mut sizes: Vec<usize> = Vec::new();
    for (k, b) in bands.iter().enumerate() {
        match sizes.last_mut() {
            Some(n) if k > 0 && bands[k - 1] == *b => *n += 1,
            _ => sizes.push(1),
        }
    }
    if 2 * sizes.iter().filter(|&&n| n >= 2).count() <= sizes.len() {
        return None;
    }
    // A cell that goes on from the cell over it: its first letter or digit, after any marks
    // (the brackets of `(b)`, a dash), is a small letter. A capital or a digit opens anew, also
    // as a key in brackets: `(2) Not paid` under `(1) Paid by the` is a record of its own.
    let goes_on_cell = |t: &String| {
        t.chars()
            .find(|c| c.is_alphanumeric())
            .is_none_or(char::is_lowercase)
    };
    let shape = |row: &[GridCell]| row.iter().map(|c| c.span).collect::<Vec<_>>();
    let mut out: Vec<Vec<GridCell>> = Vec::new();
    // The rows of `out` joined from two rows or more.
    let mut joined: Vec<usize> = Vec::new();
    // The columns that hold an amount in a row of the drawn row being built.
    let mut amounts: Vec<bool> = Vec::new();
    for (k, row) in rows.iter().enumerate() {
        let has_amount: Vec<bool> = texts[k].iter().map(|t| amount(t)).collect();
        if k > 0 && bands[k] == bands[k - 1] {
            let goes_on = texts[k].iter().all(goes_on_cell);
            if !goes_on || has_amount.iter().zip(&amounts).any(|(a, b)| *a && *b) {
                return None;
            }
            amounts = amounts
                .iter()
                .zip(&has_amount)
                .map(|(a, b)| *a || *b)
                .collect();
            let last = out.last_mut()?;
            if shape(last) != shape(row) {
                return None;
            }
            for (into, cell) in last.iter_mut().zip(row) {
                into.ranges.extend(&cell.ranges);
                into.pictures.extend(&cell.pictures);
            }
            if joined.last() != Some(&(out.len() - 1)) {
                joined.push(out.len() - 1);
            }
        } else {
            amounts = has_amount;
            out.push(
                row.iter()
                    .map(|c| GridCell {
                        ranges: c.ranges.clone(),
                        span: c.span,
                        pictures: c.pictures.clone(),
                    })
                    .collect(),
            );
        }
    }
    let merged: Vec<Vec<String>> = out
        .iter()
        .map(|r| r.iter().map(|c| cell_text(runs, c)).collect())
        .collect();
    let alike = merged.len() > 1 && merged.iter().all(|r| *r == merged[0]);
    // A joined row is written by its line slots, so line k of each of its cells stands on one
    // line and a record's pieces stay side by side (`(c) Fuel | weekly` after `(b) Food |`
    // with no value); a joined row whose runs cannot all be set on one slot for sure is no
    // rebuild (see `lines::slot_lines`).
    let slots_sure = joined.iter().all(|&k| {
        let of: Vec<Vec<&R>> = out[k]
            .iter()
            .map(|c| {
                let mut ranges = c.ranges.clone();
                ranges.sort_unstable();
                ranges
                    .iter()
                    .flat_map(|&(s, e)| s..e)
                    .filter_map(|i| runs.get(i))
                    .collect()
            })
            .collect();
        let of: Vec<&[&R]> = of.iter().map(Vec::as_slice).collect();
        super::lines::slot_lines(&of).is_some()
    });
    (run_on_rows(&merged).is_empty()
        && !alike
        && !merged.iter().flatten().any(|t| sentence_inside(t)))
    .then_some((out, joined, slots_sure))
}

/// Whether a sentence ends inside `t` with more text after it: a word with a small letter in it
/// that ends with a full stop, an exclamation or a question mark, followed by a word that opens
/// with a capital (the next sentence). A word in capitals with a stop (`NO.` in a column title),
/// or a stop followed by a number or a small letter (`desig. 12` in a box label), is an
/// abbreviation, no sentence end. The lines of one tall cell or of one column title hold no
/// such end; prose cut into narrow columns does.
pub(crate) fn sentence_inside(t: &str) -> bool {
    let words: Vec<&str> = t.split_whitespace().collect();
    words.windows(2).any(|w| {
        w[0].ends_with(['.', '!', '?'])
            && w[0].chars().any(char::is_lowercase)
            && w[1].chars().next().is_some_and(char::is_uppercase)
    })
}

/// The text of a cell of a grid: its ranges in the order of the runs, joined by spaces.
fn cell_text<R: LineRun>(runs: &[R], c: &GridCell) -> String {
    let mut ranges = c.ranges.clone();
    ranges.sort_unstable();
    ranges
        .iter()
        .map(|&(s, e)| text_of(runs, s, e))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The column of the pictures that a piece of the header line over no text column names: two
/// pictures or more under the piece (overlapping it in width, their tops under the header's
/// baseline), in no text column. A picture
/// column named by its header (`Bild` over a picture in each row).
fn picture_column(
    (first, baseline): (&[Piece], f32),
    columns: &[(f32, f32)],
    pictures: &[(u32, [f32; 4])],
) -> Option<(f32, f32)> {
    let free = |a: f32, b: f32| !columns.iter().any(|c| b > c.0 && a < c.1);
    first.iter().find_map(|q| {
        if !free(q.x0, q.x1) {
            return None;
        }
        let under: Vec<&[f32; 4]> = pictures
            .iter()
            .map(|(_, p)| p)
            .filter(|p| p[3] < baseline && p[2] > q.x0 && p[0] < q.x1 && free(p[0], p[2]))
            .collect();
        (under.len() >= 2).then(|| {
            under
                .iter()
                .fold((q.x0, q.x1), |(a, b), p| (a.min(p[0]), b.max(p[2])))
        })
    })
}

/// A gap inside a piece (two runs closer than the piece gap) is a gutter between two cells when
/// at least this share of the lines that speak of it bound the same white stretch: a run ends at
/// its left side and the next run starts at its right side. Only the lines whose text is at the
/// stretch speak of it: a line whose text runs across the stretch's middle speaks against it; a
/// line with no text there says nothing, whether it starts right of the stretch, ends left of
/// it, or has a gap there that does not match the stretch (its right end lies further off than
/// the narrower width). Most lines, so that one line set otherwise (a section head beside the
/// first label) does not hide a gutter the other lines show. Between [`GUTTER_UNSURE`] and this
/// share the stretch is no sure gutter and no sure word gap (see [`Gutters::Unsure`]). Tests: 3
/// of 4 and 5 of 6 lines cut, 4 of 6 is unsure, so the share lies above 0.67 and at most 0.75;
/// a line with its gap elsewhere neither counts for nor against a stretch.
const GUTTER_SHARE: f32 = 0.75;

/// A white stretch inside the pieces that more than this share of the lines bound, but fewer
/// than [`GUTTER_SHARE`], is unsure: the page shows a column bound that some lines deny. Half
/// the lines or fewer is what chance gives in a table of short words (first words of the same
/// width in two lines of four), so such a stretch is a word gap, as before the gutters were
/// looked for. Tests: 3 of 6 lines and 2 of 4 stay glued, 4 of 7 is unsure.
const GUTTER_UNSURE: f32 = 0.5;

/// A gutter inside the pieces is at least this many times as wide as its line's word gap (the
/// median of the line's gaps, where it has enough of them, see [`median_word_gap`]): a cell gap
/// holds a space on each side of the white stretch at least. A word gap that lines up in many
/// lines (prose set in the same words line after line, words drawn one by one) is one word gap
/// wide and no gutter. A line of a few gaps (a row of a form) says no word gap, and its gap is
/// judged by the lines alone. Tests: gaps of 12 and 14 cut at a word gap of 6, 11 and 10 do
/// not, so the factor lies above 1.83 and at most 2.
const GUTTER_WORDS: f32 = 2.0;

/// A gap no wider than this share of its text size (the larger size of the two runs beside it,
/// not the largest of the line: a larger label elsewhere in the line widens no word space) is a
/// word space and never a gutter, whatever the lines that bound it say: a word space in
/// Latin text faces is about a quarter to a third of the size, a little more in a loose line.
/// Lines with too few gaps to tell their word gap (see [`GUTTER_WORDS`]) have this bound at
/// least, and a gutter a stretch matches cuts no gap this narrow. Such gaps still speak for the
/// ramp: a stretch they line up in that more than [`GUTTER_UNSURE`] and fewer than
/// [`GUTTER_SHARE`] of the lines bound keeps the region unsure (see [`Gutters::Unsure`]), as a
/// side note beside a column of numbered heads, whose numbers stand a word space before their
/// labels, shows. A value set close before the
/// next label of a form is further apart (5.5 points at size 8, 0.69 sizes). Test: at size 10
/// a gap of 3.5 stays one cell, one of 4.5 is cut, so the share lies in [0.35, 0.45).
const WORD_SPACE: f32 = 0.4;

/// A gutter inside the pieces needs at least this many lines that bound it: two lines that
/// line up are a coincidence of two short texts, three show a column the page keeps.
pub(super) const GUTTER_LINES: usize = 3;

/// The most steps the look for gutters inside pieces may take for each gap of the region:
/// sixty-four. A look at a stretch takes a step for each group of stretches near it (see
/// [`Groups`]): one or two where the gaps share an end, however many lines there are. Gaps
/// that share neither end (a column jittered at both ends) are each a group, and every look
/// meets them all: `n` lines take `n * n` steps against `2n` gaps, so such a column of more than
/// twice the bound in lines (a hundred and twenty-eight) is built against the look and is kept
/// as laid out, with a note that the look stopped ([`Gutters::Stopped`]). The marks a gutter
/// sets are at most the steps of its look, so the whole look stays within twice the bound.
/// Tests: a jittered column of a hundred lines is cut, one of a hundred and forty stops (a
/// bound under fifty, or of seventy or more, turns them).
pub const GUTTER_WORK: u64 = 64;

/// What the look for gutters inside the pieces of a region found (see [`cut_at_gutters`]).
#[derive(Debug, Clone)]
pub enum Gutters {
    /// The pieces cut at the gutters most lines show.
    Cut(Vec<Vec<Piece>>),
    /// A stretch that more than [`GUTTER_UNSURE`] and fewer than [`GUTTER_SHARE`] of the lines
    /// bound: neither a sure gutter nor a sure word gap. Cut or glued, a value could stand in
    /// the wrong cell; the region is no table, and its text is kept as laid out, aligned.
    Unsure,
    /// The look passed [`GUTTER_WORK`] steps a gap: the region is kept as laid out, aligned,
    /// with a note of the limit.
    Stopped,
}

/// The stretches of a look for gutters in groups that share one end, for the matches of a
/// stretch to be counted without a walk of every other stretch (see [`cut_at_gutters`]). A
/// stretch that shares its left end with another is in the group of that end (a column of
/// values set flush left after labels, or the gaps after labels that end at one place); every
/// other stretch is in the group of its right end (values set flush right before labels at one
/// place). Inside a group every part of the match is a bound that holds from some place of the
/// other end on, or up to some place, so the stretches of a group that match a stretch are one
/// part of it, found by binary search; their lines are a difference of running sums. The work
/// of a look is the groups near the stretch, not the stretches: one or two for a column whose
/// gaps share an end, every group when no two gaps share either end (a column jittered at both
/// ends, then bounded by [`GUTTER_WORK`]).
struct Groups {
    /// The groups of a shared left end, then those of a shared right end.
    sides: [Side; 2],
}

/// The groups of one shared end (see [`Groups`]).
struct Side {
    /// The groups share their left end (else their right end).
    left: bool,
    /// The shared end of each group, rising.
    keys: Vec<f32>,
    /// The stretches of each group, by their other end, rising.
    list: Vec<Vec<usize>>,
    /// The other end of each stretch of each group.
    other: Vec<Vec<f32>>,
    /// The lines of the stretches of each group before each place (running sums).
    held: Vec<Vec<usize>>,
}

impl Groups {
    /// `stretches` (left end, right end, the gaps that hold it; in order of the left end, then
    /// the right end) in groups of one end. Its steps are counted: one for each stretch, and two
    /// more for each that shares its left end with none (put in order of its right end).
    fn of(stretches: &[(f32, f32, Vec<usize>)]) -> Groups {
        let empty = |left: bool| Side {
            left,
            keys: Vec::new(),
            list: Vec::new(),
            other: Vec::new(),
            held: Vec::new(),
        };
        let (mut lefts, mut rights) = (empty(true), empty(false));
        let mut alone: Vec<usize> = Vec::new();
        let mut at = 0;
        while at < stretches.len() {
            let a = stretches[at].0;
            let len = stretches[at..].iter().take_while(|s| s.0 == a).count();
            if len == 1 {
                alone.push(at);
            } else {
                lefts.push(
                    a,
                    (at..at + len).map(|s| (s, stretches[s].1, stretches[s].2.len())),
                );
            }
            at += len;
        }
        alone.sort_by(|&x, &y| {
            stretches[x]
                .1
                .total_cmp(&stretches[y].1)
                .then(stretches[x].0.total_cmp(&stretches[y].0))
        });
        crate::work::add((stretches.len() + 2 * alone.len()) as u64);
        let mut at = 0;
        while at < alone.len() {
            let b = stretches[alone[at]].1;
            let len = alone[at..]
                .iter()
                .take_while(|&&s| stretches[s].1 == b)
                .count();
            rights.push(
                b,
                alone[at..at + len]
                    .iter()
                    .map(|&s| (s, stretches[s].0, stretches[s].2.len())),
            );
            at += len;
        }
        Groups {
            sides: [lefts, rights],
        }
    }
}

impl Side {
    /// A group of the shared end `key`: its stretches (the stretch, its other end, its lines)
    /// in order of their other end.
    fn push(&mut self, key: f32, group: impl Iterator<Item = (usize, f32, usize)>) {
        let (mut list, mut other, mut held) = (Vec::new(), Vec::new(), vec![0]);
        for (s, end, lines) in group {
            list.push(s);
            other.push(end);
            held.push(held[held.len() - 1] + lines);
        }
        self.keys.push(key);
        self.list.push(list);
        self.other.push(other);
        self.held.push(held);
    }

    /// The groups whose shared end may let a stretch of them match the stretch `a..b`: a
    /// stretch it matches holds its middle and ends on its right within its width, and its
    /// middle lies in it, so its left end lies within twice the width left of `a` and its right
    /// end within the width right of `b`. The bounds are taken a little wide (a thousandth of
    /// the places, for the rounding of the sums); each group is then judged exactly.
    fn near(&self, a: f32, b: f32) -> std::ops::Range<usize> {
        let (mid, wide) = ((a + b) / 2.0, b - a);
        let slack = 1e-3 * (1.0 + a.abs() + b.abs());
        let (lo, hi) = if self.left {
            (a - 2.0 * wide - slack, mid)
        } else {
            (mid, b + wide + slack)
        };
        self.keys.partition_point(|k| *k < lo)..self.keys.partition_point(|k| *k <= hi)
    }

    /// The part of group `k` that the stretch `a..b` matches (see [`cut_at_gutters`]): each
    /// holds the other's middle and their right ends lie within the narrower width. The same
    /// comparisons as one stretch against another, each split into a bound that holds from some
    /// place of the other end on (`from`) or up to some place (`to`).
    fn matched(&self, k: usize, a: f32, b: f32) -> Option<(usize, usize)> {
        let (mid, wide) = ((a + b) / 2.0, b - a);
        let other = &self.other[k];
        let key = self.keys[k];
        let (from, to) = if self.left {
            // The left end `u` is shared; `v` is the right end of a stretch of the group.
            let u = key;
            if u > mid {
                return None;
            }
            let from = other.partition_point(|&v| {
                !((u + v) / 2.0 >= a && v >= mid && b - v <= wide && b - v <= v - u)
            });
            let to =
                other.partition_point(|&v| (u + v) / 2.0 <= b && v - b <= wide && v - b <= v - u);
            (from, to)
        } else {
            // The right end `v` is shared; `u` is the left end of a stretch of the group.
            let v = key;
            if v < mid || (v - b).abs() > wide {
                return None;
            }
            let from = other.partition_point(|&u| (u + v) / 2.0 < a);
            let to = other
                .partition_point(|&u| u <= mid && (u + v) / 2.0 <= b && (v - b).abs() <= v - u);
            (from, to)
        };
        (from < to).then_some((from, to))
    }
}

/// The pieces of `pieces` (lines of a region, each its pieces left to right) cut at the gutters
/// their own lines show inside them (see [`GUTTER_SHARE`]): a value set close before the next
/// label (a gap under the piece gap) is joined into one piece with it when the lines are read,
/// but when most lines of the region end a run at the same place and start the next run right
/// after it, the white stretch between is a column bound. Two gaps of two lines bound the same
/// stretch when each holds the other's middle and their right ends lie within the narrower
/// gap's width (right-aligned values end a little apart): the match is the same both ways.
/// Every stretch with a gap inside a piece (wide enough against its line's word gap, see
/// [`GUTTER_WORDS`]) is looked at, and one that most lines bound is a gutter: the gaps inside
/// pieces of every stretch it matches are cut, and only those. So the order of the lines plays
/// no part. None when no gutter is found (the pieces as they are), [`Gutters::Unsure`] or
/// [`Gutters::Stopped`] when the region is no table. The steps are counted; gaps of the same
/// ends are one stretch, looked at once.
pub fn cut_at_gutters<R: LineRun>(runs: &[R], pieces: &[Vec<Piece>]) -> Option<Gutters> {
    cut_at_gutters_besides(runs, pieces, &[])
}

/// [`cut_at_gutters`] with the lines `code` marks (see [`Around::code`]) held out: they bound
/// no stretch, speak against none and are never cut.
pub fn cut_at_gutters_besides<R: LineRun>(
    runs: &[R],
    pieces: &[Vec<Piece>],
    code: &[bool],
) -> Option<Gutters> {
    // Every gap between two runs of a line that follow each other: its line, its piece and the
    // run after it (or none between pieces), its left end and its right end.
    struct Gap {
        line: usize,
        inner: Option<(usize, usize)>,
        a: f32,
        b: f32,
        /// The text size of the gap: the larger size of the two runs beside it.
        size: f32,
    }
    let mut gaps: Vec<Gap> = Vec::new();
    // The left and right ends of every run with text.
    let mut spans: Vec<(f32, f32)> = Vec::new();
    let mut texted = 0usize;
    for (k, line) in pieces.iter().enumerate() {
        if code.get(k).copied().unwrap_or(false) {
            continue;
        }
        // The right end of the line's text so far, and the size of the run that ends there.
        let mut last: Option<(f32, f32)> = None;
        let mut any = false;
        for (p, piece) in line.iter().enumerate() {
            for (i, r) in runs.iter().enumerate().take(piece.end).skip(piece.start) {
                crate::work::add(1);
                if r.text().trim().is_empty() {
                    continue;
                }
                any = true;
                spans.push((r.x(), r.x() + r.w()));
                if let Some((e, before)) = last
                    && r.x() > e
                {
                    gaps.push(Gap {
                        line: k,
                        inner: (i > piece.start).then_some((p, i)),
                        a: e,
                        b: r.x(),
                        size: before.max(r.size()),
                    });
                }
                let end = r.x() + r.w();
                last = match last {
                    Some((e, before)) if e >= end => Some((e, before)),
                    _ => Some((end, r.size())),
                };
            }
        }
        texted += usize::from(any);
    }
    if texted < GUTTER_LINES || !gaps.iter().any(|g| g.inner.is_some()) {
        return None;
    }
    // Each line's word gap, where its gaps tell it (see [`median_word_gap`]).
    let word: Vec<Option<f32>> = pieces
        .iter()
        .map(|line| {
            let start = line.iter().map(|p| p.start).min()?;
            let end = line.iter().map(|p| p.end).max()?;
            median_word_gap(runs, start, end)
        })
        .collect();
    // The stretches: gaps of the same ends are one, with the number of lines that hold it (a
    // line holds a stretch once: its gaps do not overlap). In order of their left end, then
    // their right end.
    let mut order: Vec<usize> = (0..gaps.len()).collect();
    order.sort_by(|&x, &y| {
        gaps[x]
            .a
            .total_cmp(&gaps[y].a)
            .then(gaps[x].b.total_cmp(&gaps[y].b))
    });
    crate::work::add(gaps.len() as u64);
    // Each stretch: its ends and the gaps that hold it.
    let mut stretches: Vec<(f32, f32, Vec<usize>)> = Vec::new();
    for &g in &order {
        match stretches.last_mut() {
            Some(s) if s.0 == gaps[g].a && s.1 == gaps[g].b => s.2.push(g),
            _ => stretches.push((gaps[g].a, gaps[g].b, vec![g])),
        }
    }
    // The lines whose text runs across a place: the runs that start at it or before, less those
    // that end before it (the runs of a line do not overlap, so each such run is a line).
    let mut starts: Vec<f32> = spans.iter().map(|s| s.0).collect();
    let mut ends: Vec<f32> = spans.iter().map(|s| s.1).collect();
    starts.sort_by(f32::total_cmp);
    ends.sort_by(f32::total_cmp);
    crate::work::add(spans.len() as u64);
    let across = |x: f32| starts.partition_point(|s| *s <= x) - ends.partition_point(|e| *e < x);
    let groups = Groups::of(&stretches);
    // A gap no wider than a word space of the runs beside it (see [`WORD_SPACE`]).
    let word_space_gap = |g: usize| gaps[g].b - gaps[g].a <= WORD_SPACE * gaps[g].size;
    let budget = GUTTER_WORK.saturating_mul(gaps.len() as u64);
    let mut steps = 0u64;
    // Each stretch looked at (one with a gap inside a piece wide enough against its line's word
    // gap): the share of the lines the stretches it matches hold. A stretch most lines bound is
    // a gutter, and the stretches it matches are marked to be cut (`marks`: for each group, a
    // count that goes up at the first stretch of a matched part and down after its last).
    let mut marks: Vec<Vec<Vec<i32>>> = groups
        .sides
        .iter()
        .map(|side| side.list.iter().map(|g| vec![0; g.len() + 1]).collect())
        .collect();
    let mut marked: Vec<Vec<bool>> = groups
        .sides
        .iter()
        .map(|side| vec![false; side.list.len()])
        .collect();
    let mut looks: Vec<(usize, f32)> = Vec::new();
    let mut parts: Vec<(usize, usize, usize, usize)> = Vec::new();
    for (s, (a, b, held)) in stretches.iter().enumerate() {
        let (a, b) = (*a, *b);
        let wide_enough = |g: usize| {
            gaps[g].inner.is_some() && !word[gaps[g].line].is_some_and(|w| b - a < GUTTER_WORDS * w)
        };
        if !held.iter().any(|&g| wide_enough(g)) {
            continue;
        }
        // A stretch only word spaces hold (see [`WORD_SPACE`]) is never a gutter, but it stays
        // evidence for the ramp: lined up in a share of the lines between [`GUTTER_UNSURE`] and
        // [`GUTTER_SHARE`], it keeps the region unsure.
        let word_spaces = !held.iter().any(|&g| wide_enough(g) && !word_space_gap(g));
        parts.clear();
        let mut lines = 0usize;
        for (d, side) in groups.sides.iter().enumerate() {
            for k in side.near(a, b) {
                steps += 1;
                crate::work::add(1);
                if steps > budget {
                    return Some(Gutters::Stopped);
                }
                if let Some((from, to)) = side.matched(k, a, b) {
                    lines += side.held[k][to] - side.held[k][from];
                    parts.push((d, k, from, to));
                }
            }
        }
        // The lines that bound the stretch speak for it, those whose text runs across its middle
        // against it; a line with no text there (a line that starts right of it) says nothing.
        if lines < GUTTER_LINES {
            continue;
        }
        let share = lines as f32 / (lines + across((a + b) / 2.0)) as f32;
        looks.push((s, share));
        if share >= GUTTER_SHARE && !word_spaces {
            // At most one mark for each group looked at: the marks are bounded by the looks.
            crate::work::add(parts.len() as u64);
            for &(d, k, from, to) in &parts {
                marked[d][k] = true;
                marks[d][k][from] += 1;
                marks[d][k][to] -= 1;
            }
        }
    }
    // A stretch most lines bound is a gutter: every gap inside a piece of the stretches it
    // matches is cut (a line's gap that its own word gap would call a word gap too: the lines
    // of the stretch show the column).
    let mut cut_stretch = vec![false; stretches.len()];
    for (d, side) in groups.sides.iter().enumerate() {
        // A step for each group, and one for each stretch of a marked group.
        crate::work::add(side.list.len() as u64);
        for (k, list) in side.list.iter().enumerate() {
            if !marked[d][k] {
                continue;
            }
            crate::work::add(list.len() as u64);
            let mut on = 0i32;
            for (at, &s) in list.iter().enumerate() {
                on += marks[d][k][at];
                cut_stretch[s] = on > 0;
            }
        }
    }
    // A stretch more than half of the lines bound, that no gutter cuts, is unsure.
    if looks
        .iter()
        .any(|(s, share)| *share > GUTTER_UNSURE && *share < GUTTER_SHARE && !cut_stretch[*s])
    {
        return Some(Gutters::Unsure);
    }
    // The runs a piece is cut before.
    let mut cuts: Vec<(usize, usize, usize)> = stretches
        .iter()
        .zip(&cut_stretch)
        .filter(|(_, cut)| **cut)
        .flat_map(|((_, _, held), _)| held.iter())
        .filter_map(|&g| {
            if word_space_gap(g) {
                return None;
            }
            let (p, i) = gaps[g].inner?;
            Some((gaps[g].line, p, i))
        })
        .collect();
    if cuts.is_empty() {
        return None;
    }
    cuts.sort_unstable();
    cuts.dedup();
    let mut out: Vec<Vec<Piece>> = pieces.to_vec();
    // From the last cut back, so the places of the cuts before stay.
    for &(k, p, i) in cuts.iter().rev() {
        let piece = out[k][p].clone();
        let end_left = runs[piece.start..i]
            .iter()
            .map(|r| r.x() + r.w())
            .fold(f32::MIN, f32::max);
        let left = Piece {
            x0: piece.x0,
            x1: end_left.min(piece.x1),
            start: piece.start,
            end: i,
        };
        let right = Piece {
            x0: runs[i].x().max(piece.x0),
            x1: piece.x1,
            start: i,
            end: piece.end,
        };
        out[k][p] = right;
        out[k].insert(p, left);
    }
    Some(Gutters::Cut(out))
}

/// [`grid_cells`] with what stands `around` the lines. A picture stands in a cell
/// (a picture in each row of an item table) only when it lies inside one
/// column's bounds (the middle of the gutters on both sides, or a break of a rule across the
/// table in the gutter) and the baselines it holds are all lines of one row: a stamp or a logo
/// over several rows, or a picture across a column bound, is no cell's. Pictures never make
/// a column of text; a column of pictures is one only where a title of the header line names
/// it (see [`picture_column`]).
pub fn grid_cells_with<R: LineRun>(
    runs: &[R],
    pieces: &[Vec<Piece>],
    around: Around<'_>,
    rows_needed: usize,
    table_caption: bool,
) -> Result<TableOut, &'static str> {
    let cut = match cut_at_gutters_besides(runs, pieces, around.code) {
        Some(Gutters::Cut(cut)) => Some(cut),
        Some(Gutters::Unsure) => return Err(GUTTERS_UNSURE),
        Some(Gutters::Stopped) => return Err(GUTTERS_STOPPED),
        None => None,
    };
    let pieces = cut.as_deref().unwrap_or(pieces);
    // Stacks of lines at the top, each over its own drawn box: one row, each stack a cell.
    let head = head_band(runs, pieces, around.boxes)?;
    let lines = pieces.len();
    let mut columns = with_sparse(columns_of(pieces), pieces);
    let header = pieces.first().and_then(|first| {
        let p = first.iter().find(|p| p.end > p.start)?;
        Some((first.as_slice(), runs[p.start].y()))
    });
    if let Some(c) = header.and_then(|h| picture_column(h, &columns, around.pictures)) {
        let at = columns.partition_point(|x| x.0 < c.0);
        columns.insert(at, c);
    }
    let cols = columns.len();
    if cols < 2 {
        return Err("no columns");
    }
    let over = |p: &Piece| -> Vec<usize> {
        (0..cols)
            .filter(|&c| p.x1 > columns[c].0 && p.x0 < columns[c].1)
            .collect()
    };
    // The column of each piece, and its range of runs; a line whose piece crosses a gutter is
    // not clean.
    let mut clean = 0usize;
    let mut placed: Vec<Vec<Placement>> = Vec::with_capacity(lines);
    for (k, line) in pieces.iter().enumerate() {
        let mut row = Vec::new();
        let mut ok = true;
        for p in line {
            let hit = over(p);
            let (col, span) = match hit.as_slice() {
                // Text in a gutter belongs to no column: the grid does not hold.
                [] => return Err("some of its text stands between its columns"),
                [c] => (*c, 1),
                many => {
                    if k > 0 {
                        ok = false;
                    }
                    (many[0], (many[many.len() - 1] - many[0] + 1) as u32)
                }
            };
            row.push((col, span, (p.start, p.end)));
        }
        if ok {
            clean += 1;
        }
        placed.push(row);
    }
    // A piece over two columns that goes on into the second at the left edge its values
    // share is a label and its value a word space apart (see [`value_cut`]): it is cut at
    // that edge, and its line is clean when nothing else of it crosses a gutter. The cut
    // that falls inside a run is made once the runs are in their cells. The first line is
    // cut after its titles (below).
    let mut inside: Vec<(usize, usize, usize)> = Vec::new();
    let cut_values = |k: usize,
                      placed: &mut Vec<Vec<Placement>>,
                      inside: &mut Vec<(usize, usize, usize)>|
     -> bool {
        let row = std::mem::take(&mut placed[k]);
        let mut cut_any = false;
        for &(c, span, (start, end)) in &row {
            let cut = (span == 2)
                .then(|| {
                    let starts = |col: usize| -> Vec<f32> {
                        (0..lines)
                            .filter(|&j| j != k)
                            .flat_map(|j| placed[j].iter().filter(move |x| x.0 == col && x.1 == 1))
                            .filter_map(|x| ink_start(runs, x.2))
                            .collect()
                    };
                    value_cut(runs, (start, end), &starts(c), &starts(c + 1))
                })
                .flatten();
            cut_any |= cut.is_some();
            let row = &mut placed[k];
            match cut {
                Some((run, 0)) => {
                    row.push((c, 1, (start, run)));
                    row.push((c + 1, 1, (run, end)));
                }
                Some((run, byte)) => {
                    row.push((c, 1, (start, run + 1)));
                    if run + 1 < end {
                        row.push((c + 1, 1, (run + 1, end)));
                    }
                    inside.push((k, run, byte));
                }
                None => row.push((c, span, (start, end))),
            }
        }
        cut_any && placed[k].iter().all(|x| x.1 == 1)
    };
    for k in 1..lines {
        if cut_values(k, &mut placed, &mut inside) {
            clean += 1;
        }
    }
    if (clean as f32) < CLEAN_ROWS * lines as f32 {
        return Err("its columns are not clean");
    }
    // Rows: lines that fill at least half the columns. A thinner line joins the row of the
    // nearest one above it (lines above the first join the first), and is counted when it
    // may be a row of its own (see [`Rhythm::thin_line`]).
    let filled = |row: &Vec<Placement>| {
        let mut c: Vec<usize> = row.iter().map(|x| x.0).collect();
        c.dedup();
        c.len()
    };
    let full: Vec<bool> = placed.iter().map(|row| 2 * filled(row) >= cols).collect();
    // A line under the first that would join the row of another and has a piece over a gutter,
    // or one that runs past the middle of a gutter (a note between rows), is no text of the
    // cells: it would make one cell of two columns, or put the note in a cell. It stays out of
    // the grid, its text read as it stands.
    let runs_over = |&(col, span, (s, e)): &Placement| {
        let rs = &runs[s..e];
        let x0 = rs.iter().map(|r| r.x()).fold(f32::MAX, f32::min);
        let x1 = rs.iter().map(|r| r.x() + r.w()).fold(f32::MIN, f32::max);
        let before = col
            .checked_sub(1)
            .is_some_and(|c| x0 < (columns[c].1 + columns[col].0) / 2.0);
        let after = columns
            .get(col + 1)
            .is_some_and(|n| x1 > (columns[col].1 + n.0) / 2.0);
        span > 1 || before || after
    };
    let rhythm = Rhythm::of(runs, pieces, &placed, &full);
    // A line of amounts only (see [`amount`]), each under an amount of the row above in its
    // column, is a row of its own too: two amounts in one cell are never one cell's (the rule of
    // a header band's body, see `banded::row_starts`). A date or a range under a date, a whole
    // number under a whole number (two article numbers) and a rate under a rate go on in their
    // cell.
    let mut anchors: Vec<usize> = Vec::new();
    // The columns of the row being built that hold an amount.
    let mut above: Vec<usize> = Vec::new();
    // The lines kept as lines of the row above them without clear evidence.
    let mut unsure_lines = 0usize;
    // The rows written by their line slots (see [`TableOut::slotted`]).
    let mut slotted: Vec<usize> = Vec::new();
    for (k, row) in placed.iter().enumerate() {
        let number = |&(_, span, (s, e)): &Placement| span == 1 && amount(&text_of(runs, s, e));
        let stacked = !anchors.is_empty()
            && !row.is_empty()
            && row.iter().all(|x| number(x) && above.contains(&x.0));
        // A line of a band of head stacks goes on in the band's first row: the drawing states
        // it.
        if k > head.start && k < head.end {
            continue;
        }
        // A thin line that runs over the columns is no line of the cells (a note).
        let thin = if full[k] || stacked || k == 0 || row.iter().any(runs_over) {
            None
        } else {
            Some(rhythm.thin_line(runs, pieces, k, row))
        };
        unsure_lines += usize::from(thin == Some(Thin::Unsure));
        if full[k] || stacked {
            anchors.push(k);
            above.clear();
        }
        above.extend(row.iter().filter(|x| number(x)).map(|x| x.0));
    }
    // The rows are the lines that fill the columns: a thin line is none and makes no table.
    // Heads stacked over their own drawn boxes are stated by the drawing: the boxes are the
    // table's body (empty on a blank form), so the band alone makes the table.
    let rows_needed = if head.is_empty() { rows_needed } else { 1 };
    if anchors.len() < rows_needed.max(1) {
        return Err("too few rows");
    }
    let row_at = rows_of_lines(runs, pieces, &anchors);
    let row_of = |k: usize| row_at[k];
    // Close titles of the first line over two columns are cut at the gutter between them.
    // The cut that falls inside a run is made once the runs are in their cells.
    let first = std::mem::take(&mut placed[0]);
    for (k, &(c, span, (start, end))) in first.iter().enumerate() {
        // Both columns hold text of their own in two lines below or more, and no other line
        // of the first row has text in them.
        let alone = |col: usize| {
            (1..lines)
                .filter(|&j| placed[j].iter().any(|x| x.0 == col && x.1 == 1))
                .count()
                >= 2
        };
        let shared = (1..lines).any(|j| {
            row_of(j) == row_of(0)
                && placed[j]
                    .iter()
                    .any(|x| x.0 <= c + 1 && x.0 + x.1 as usize > c)
        });
        let cut = if span == 2 && !shared && alone(c) && alone(c + 1) {
            // The shape of most values of a column, from its own text in the lines below.
            let shape_of = |col: usize| {
                let shapes: Vec<Option<Shape>> = (1..lines)
                    .flat_map(|j| placed[j].iter().filter(move |x| x.0 == col && x.1 == 1))
                    .map(|x| Shape::of(&text_of(runs, x.2.0, x.2.1)))
                    .collect();
                Shape::most(&shapes)
            };
            // A column with no shape allows no cut.
            let differ = matches!((shape_of(c), shape_of(c + 1)), (Some(a), Some(b)) if a != b);
            title_cut(runs, &pieces[0][k], (columns[c], columns[c + 1]), differ)
        } else {
            None
        };
        let row = &mut placed[0];
        match cut {
            Some((run, 0)) => {
                row.push((c, 1, (start, run)));
                row.push((c + 1, 1, (run, end)));
            }
            Some((run, byte)) => {
                row.push((c, 1, (start, run + 1)));
                if run + 1 < end {
                    row.push((c + 1, 1, (run + 1, end)));
                }
                inside.push((0, run, byte));
            }
            None => row.push((c, span, (start, end))),
        }
    }
    // The first line too, where its titles were not cut.
    cut_values(0, &mut placed, &mut inside);
    // The lines under the first that run over the columns and are no row stay out of the
    // grid, their text read as it stands.
    let mut left: Vec<(usize, usize)> = Vec::new();
    for (k, row) in placed.iter_mut().enumerate().skip(1) {
        if anchors.binary_search(&k).is_err() && row.iter().any(runs_over) {
            left.extend(row.drain(..).map(|x| x.2));
        }
    }
    let mut rows: Vec<Vec<GridCell>> = anchors
        .iter()
        .map(|_| {
            (0..cols)
                .map(|_| GridCell {
                    ranges: Vec::new(),
                    span: 1,
                    pictures: Vec::new(),
                })
                .collect()
        })
        .collect();
    for (k, row) in placed.iter().enumerate() {
        for &(col, span, range) in row {
            let cell = &mut rows[row_of(k)][col];
            cell.ranges.push(range);
            cell.span = cell.span.max(span);
        }
    }
    for (pic, col, row) in cell_pictures(runs, pieces, &columns, around, &row_of) {
        rows[row][col].pictures.push(pic);
    }
    // A cell that spans hides the cells it covers.
    for row in &mut rows {
        let mut c = 0;
        while c < row.len() {
            let span = row[c].span as usize;
            for k in c + 1..(c + span).min(row.len()) {
                let moved = std::mem::take(&mut row[k].ranges);
                row[c].ranges.extend(moved);
                let moved = std::mem::take(&mut row[k].pictures);
                row[c].pictures.extend(moved);
                row[k].span = 0;
            }
            c += span.max(1);
        }
        row.retain(|c| c.span > 0);
    }
    // Each cut inside a run: the cell that holds the run, and the run's place among the runs
    // of the cell, which go to it in their order.
    let cuts: Vec<TitleCut> = inside
        .into_iter()
        .filter_map(|(line, run, byte)| {
            let r0 = row_of(line);
            let cell = rows[r0]
                .iter()
                .position(|c| c.ranges.iter().any(|&(s, e)| (s..e).contains(&run)))?;
            let before = rows[r0][cell]
                .ranges
                .iter()
                .map(|&(s, e)| run.clamp(s, e) - s)
                .sum();
            Some((r0, cell, before, byte))
        })
        .collect();
    let texts: Vec<Vec<String>> = rows
        .iter()
        .map(|r| r.iter().map(|c| cell_text(runs, c)).collect())
        .collect();
    if texts.len() > 1 && texts.iter().all(|r| *r == texts[0]) {
        return Err(ROWS_ALIKE);
    }
    // Short cells, or mostly numbers; longer next to a table caption.
    let short = if table_caption {
        CAPTIONED_CELL
    } else {
        SHORT_CELL
    };
    // Rows that run on like prose only inside the drawn rows they stand in are the lines of
    // tall cells cut into rows: the drawn rows state the rows, so the grid is rebuilt by them,
    // and as many rows are needed as for any grid. The drawn rows say which row each line is
    // in, so no line's row is unsure.
    let (rows, texts) = match long_or_prose(&texts, short) {
        Some(RUNS_ON) if cuts.is_empty() => {
            // A table caption lets fewer rows make a table, but not fewer drawn rows: the
            // rebuild needs as many as a grid without a caption.
            let Some((drawn, joined, sure)) = by_drawn_row(runs, &rows, &texts, around.rules)
                .filter(|d| d.0.len() >= rows_needed.max(1) + usize::from(table_caption))
            else {
                return Err(RUNS_ON);
            };
            if !sure {
                return Err(DRAWN_LINES_UNSURE);
            }
            slotted = joined;
            let texts = drawn
                .iter()
                .map(|r| r.iter().map(|c| cell_text(runs, c)).collect())
                .collect();
            unsure_lines = 0;
            (drawn, texts)
        }
        Some(why) => return Err(why),
        None => (rows, texts),
    };
    // Numbered entries with page numbers in the last column, going up, are a table of
    // contents.
    let pages: Vec<Option<u32>> = texts
        .iter()
        .map(|r| r.last().and_then(|t| t.parse::<u32>().ok()))
        .collect();
    let numbered = texts.iter().all(|r| {
        r.first()
            .and_then(|t| t.split_whitespace().next())
            .is_some_and(|w| {
                w.trim_end_matches('.')
                    .split('.')
                    .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
            })
    });
    if texts.len() >= 3
        && numbered
        && pages.iter().all(Option::is_some)
        && pages.windows(2).all(|w| w[0] <= w[1])
    {
        return Err(CONTENTS);
    }
    let expand = |ranges: &[(usize, usize)]| -> Vec<usize> {
        ranges.iter().flat_map(|&(s, e)| s..e).collect()
    };
    Ok(TableOut {
        rows: rows
            .iter()
            .map(|r| {
                r.iter()
                    .map(|c| CellOut {
                        runs: expand(&c.ranges),
                        row_span: 1,
                        col_span: c.span,
                        status: None,
                    })
                    .collect()
            })
            .collect(),
        header_rows: 0,
        unplaced: expand(&left)
            .into_iter()
            .map(|i| (i, RUNS_OVER_COLUMNS))
            .collect(),
        icons: Vec::new(),
        cuts,
        pictures: rows
            .iter()
            .enumerate()
            .flat_map(|(r, cells)| {
                cells
                    .iter()
                    .enumerate()
                    .flat_map(move |(c, cell)| cell.pictures.iter().map(move |&pic| (r, c, pic)))
            })
            .collect(),
        unsure_lines,
        slotted,
        parts: Vec::new(),
        parts_a_cell: false,
    })
}

/// The pictures of `around` that stand in a cell of the grid of `columns` (see
/// [`grid_cells_with`]): each picture's place among them, its column and its row (`row_of`
/// gives the row of a line). A picture stands in a row when the baselines it holds are all
/// that row's and it lies inside the row's band (see `band` below): a picture that reaches
/// over a gap into another block is no row's.
fn cell_pictures<R: LineRun>(
    runs: &[R],
    pieces: &[Vec<Piece>],
    columns: &[(f32, f32)],
    around: Around<'_>,
    row_of: &dyn Fn(usize) -> usize,
) -> Vec<(u32, usize, usize)> {
    let cols = columns.len();
    // The baseline of each line.
    let base: Vec<Option<f32>> = pieces
        .iter()
        .map(|l| {
            l.iter()
                .find(|p| p.end > p.start)
                .map(|p| runs[p.start].y())
        })
        .collect();
    // The bound between columns `c` and `c + 1`: a break of a rule in their gutter, else its
    // middle.
    let bound = |c: usize| {
        let (a, b) = (columns[c].1, columns[c + 1].0);
        around
            .breaks
            .iter()
            .copied()
            .find(|x| *x >= a && *x <= b)
            .unwrap_or((a + b) / 2.0)
    };
    // Each row's band: from the last baseline of the row over it (over the first row, the
    // table's tallest row or a line and a half over its first baseline) down to the first baseline of the row under it (under
    // the last row, the table's tallest row under its first baseline, or three lines).
    let rows = (0..pieces.len()).map(row_of).max().map_or(0, |r| r + 1);
    let mut firsts: Vec<Option<(f32, f32)>> = vec![None; rows];
    let mut lasts: Vec<Option<f32>> = vec![None; rows];
    for (l, y) in base.iter().enumerate() {
        if let Some(y) = *y {
            let r = row_of(l);
            let size = pieces[l]
                .iter()
                .find(|p| p.end > p.start)
                .map_or(1.0, |p| runs[p.start].size());
            firsts[r].get_or_insert((y, size));
            lasts[r] = Some(y);
        }
    }
    let tallest = firsts
        .windows(2)
        .filter_map(|w| Some(w[0]?.0 - w[1]?.0))
        .fold(0.0f32, f32::max);
    let band = |r: usize| -> Option<(f32, f32)> {
        let (first, size) = firsts[r]?;
        let top = match r.checked_sub(1).and_then(|o| lasts[o]) {
            Some(y) => y,
            None => first + (1.5 * size).max(tallest),
        };
        let bottom = match firsts.get(r + 1).copied().flatten() {
            Some((y, _)) => y,
            None if tallest > 0.0 => first - tallest,
            None => first - 3.0 * size,
        };
        Some((bottom, top))
    };
    let mut out = Vec::new();
    for &(pic, ref p) in around.pictures {
        let held: Vec<usize> = (0..pieces.len())
            .filter(|&l| base[l].is_some_and(|y| y >= p[1] && y <= p[3]))
            .collect();
        let Some(&first) = held.first() else {
            continue;
        };
        if held.iter().any(|&l| row_of(l) != row_of(first)) {
            continue;
        }
        let inside = band(row_of(first)).is_some_and(|(bottom, top)| p[1] >= bottom && p[3] <= top);
        if !inside {
            continue;
        }
        let col = (0..cols).find(|&c| {
            let left = if c == 0 { f32::MIN } else { bound(c - 1) };
            let right = if c + 1 == cols { f32::MAX } else { bound(c) };
            p[0] >= left && p[2] <= right
        });
        if let Some(col) = col {
            out.push((pic, col, row_of(first)));
        }
    }
    out
}

/// Two sizes of text within this share of each other are one size.
const SAME_SIZE: f32 = 0.1;

/// A blank between two lines of a row is wider than the steps around it by at least this many
/// sizes of their text: the white space that parts two records.
const BLANK_STEP: f32 = 0.25;

/// The row of each line of a region (its `pieces` of `runs`), the rows starting at the lines
/// `anchors` (sorted): an anchor starts its own row, a line before the first anchor joins the
/// first row. The lines between two anchors go with the row over them, as the wrapped text of
/// its cells, unless the evidence of their place puts some with the row under them
/// (the other cells of a row stand on the second line of a description that wraps, so the
/// description's first line stands over the row's anchor):
/// - the widest step of baselines from the anchor over them, through them, to the anchor under
///   them is a blank (see [`BLANK_STEP`]): the lines under it go with the row under it, the
///   others with the row over it;
/// - with no blank, lines in the plain face under a first row all in bold (a header in its own
///   weight; an item name in bold beside plain values is none), where the first row is the
///   anchor over them, are no text of the first row: they go with the row under them;
/// - either way only when the lines that go down go on into the row under them: each stands in
///   a column of the anchor under it, in its size (a detail line set apart under its own row
///   stays with it).
fn rows_of_lines<R: LineRun>(runs: &[R], pieces: &[Vec<Piece>], anchors: &[usize]) -> Vec<usize> {
    let lines = pieces.len();
    // The baseline, the size and the weight of each line, from its first piece's first run.
    let of = |k: usize| {
        pieces[k].iter().find(|p| p.end > p.start).map(|p| {
            (
                runs[p.start].y(),
                runs[p.start].size(),
                runs[p.start].bold(),
            )
        })
    };
    // Whether every inked run of line `k` is bold: the line is a header in its own weight.
    let all_bold = |k: usize| {
        let mut inked = pieces[k]
            .iter()
            .flat_map(|p| &runs[p.start..p.end])
            .filter(|r| !r.text().trim().is_empty())
            .peekable();
        inked.peek().is_some() && inked.all(|r| r.bold())
    };
    let mut out: Vec<usize> = (0..lines)
        .map(|k| {
            let after = anchors.partition_point(|&a| a < k);
            if anchors.get(after) == Some(&k) {
                after
            } else {
                after.saturating_sub(1)
            }
        })
        .collect();
    for w in 0..anchors.len().saturating_sub(1) {
        let (a, b) = (anchors[w], anchors[w + 1]);
        if b <= a + 1 {
            continue;
        }
        // The steps from the anchor over the lines, between them, and to the anchor under them.
        let mut steps: Vec<(f32, f32)> = Vec::with_capacity(b - a);
        let mut whole = true;
        for k in a..b {
            match (of(k), of(k + 1)) {
                (Some((y0, s0, _)), Some((y1, s1, _))) => steps.push((y0 - y1, s0.max(s1))),
                _ => whole = false,
            }
        }
        if !whole {
            continue;
        }
        let widest = (0..steps.len())
            .max_by(|&i, &j| steps[i].0.total_cmp(&steps[j].0))
            .unwrap_or(0);
        let blank = (0..steps.len())
            .filter(|&i| i != widest)
            .all(|i| steps[widest].0 - steps[i].0 >= BLANK_STEP * steps[widest].1);
        let first_from = if blank {
            // Step `widest` lies between line `a + widest` and the line under it.
            Some(a + widest + 1)
        } else if w == 0 && all_bold(a) {
            (a + 1..b).find(|&k| of(k).is_some_and(|l| !l.2))
        } else {
            None
        };
        // The lines that go down go on into the row under them: each stands in a column of the
        // anchor under it (its text starts where a piece of that line starts), in its font, slant
        // and size (a detail line in a face of its own stays with its row).
        let goes_on = |from: usize| {
            let Some((_, size, _)) = of(b) else {
                return false;
            };
            (from..b).all(|k| {
                pieces[k].iter().filter(|p| p.end > p.start).all(|p| {
                    pieces[b].iter().filter(|q| q.end > q.start).any(|q| {
                        let (a, c) = (&runs[p.start], &runs[q.start]);
                        (q.x0 - p.x0).abs() <= TITLE_ALIGN * size
                            && a.font() == c.font()
                            && a.italic() == c.italic()
                    })
                }) && of(k).is_some_and(|l| (l.1 - size).abs() <= SAME_SIZE * size)
            })
        };
        if let Some(from) = first_from.filter(|&f| goes_on(f)) {
            for slot in out.iter_mut().take(b).skip(from) {
                *slot = w + 1;
            }
        }
    }
    out
}

/// Whether the lines of a region (their `pieces`) are a paragraph set full (justified): every
/// line starts where the others do, and every line of two pieces or more ends where they end,
/// within half a size; every line of three pieces or
/// more has gaps that are even (the word spacing of a line set full is the same between all its
/// words), and two lines or more are such lines; and their words are prose: a piece opens with
/// a small letter, or the gaps differ from line to line by more than half a size (each line set
/// full is spaced to fill the measure on its own). The rows of a table have gaps of the widths
/// their cells leave, which are not even on a row, and a grid of cells of one width whose gaps
/// are even (numbers flush right) has the same gaps on every row and no word in small letters.
/// A line of two pieces shows nothing: one gap is always even, and a gap at the edge of a cell
/// gap may join two words of a line set full into one piece.
pub fn set_full<R: LineRun>(runs: &[R], pieces: &[Vec<Piece>], lines: &[RunRange]) -> bool {
    let tol = 0.5
        * lines
            .iter()
            .map(|l| l.size)
            .fold(f32::MAX, f32::min)
            .max(1.0);
    let used: Vec<&Vec<Piece>> = pieces.iter().filter(|l| !l.is_empty()).collect();
    let left = used
        .iter()
        .flat_map(|l| l.first())
        .map(|p| p.x0)
        .fold(f32::MAX, f32::min);
    let right = used
        .iter()
        .flat_map(|l| l.last())
        .map(|p| p.x1)
        .fold(f32::MIN, f32::max);
    // A line of one piece (one word, which no spacing can fill out, or a line whose spaces are
    // too narrow to part it) starts at the left edge only.
    let edges = used.iter().all(|l| {
        l.first().is_some_and(|p| (p.x0 - left).abs() <= tol)
            && (l.len() < 2 || l.last().is_some_and(|p| (p.x1 - right).abs() <= tol))
    });
    if !edges {
        return false;
    }
    // The even gap of each line of three pieces or more.
    let mut spacing: Vec<f32> = Vec::new();
    for l in used.iter().filter(|l| l.len() >= 3) {
        let gaps: Vec<f32> = l.windows(2).map(|w| w[1].x0 - w[0].x1).collect();
        let (lo, hi) = gaps
            .iter()
            .fold((f32::MAX, f32::MIN), |(lo, hi), &g| (lo.min(g), hi.max(g)));
        if hi - lo > tol {
            return false;
        }
        spacing.push(0.5 * (lo + hi));
    }
    if spacing.len() < 2 {
        return false;
    }
    let (lo, hi) = spacing
        .iter()
        .fold((f32::MAX, f32::MIN), |(lo, hi), &g| (lo.min(g), hi.max(g)));
    let small = used.iter().flat_map(|l| l.iter()).any(|p| {
        text_of(runs, p.start, p.end)
            .trim_start()
            .chars()
            .next()
            .is_some_and(char::is_lowercase)
    });
    small || hi - lo > tol
}

/// Whether two lines alone (`lines`, their `pieces`) are a header of titles over one row of
/// values: their pieces stand in the same three columns or more, piece for piece, the first
/// of titles (one word each, no digit) over a row that holds a digit (`Pos Datum Betrag` over
/// `1 15.01.2026 9,99`). Blocks side by side that open with a name of two words or more (a
/// firm over its street beside a bank over its account) are no titles over values.
pub fn titles_over_values<R: LineRun>(
    runs: &[R],
    lines: &[RunRange],
    pieces: &[Vec<Piece>],
) -> bool {
    if lines.len() != 2 || pieces.len() != 2 {
        return false;
    }
    let digit = |p: &Piece| {
        runs[p.start..p.end]
            .iter()
            .any(|r| r.text().chars().any(|c| c.is_ascii_digit()))
    };
    let title =
        |p: &Piece| !digit(p) && text_of(runs, p.start, p.end).split_whitespace().count() == 1;
    // Each title stands in one column with the value under it: their starts or their ends
    // meet (within half a size), as columns set flush left or flush right do. Words of two
    // lines set full (justified) share the lines' outer edges, and a middle word stands about
    // in the middle, but no word between them starts or ends where the one under it does:
    // middles that meet are no evidence.
    let tol = 0.5
        * lines
            .iter()
            .map(|l| l.size)
            .fold(f32::MAX, f32::min)
            .max(1.0);
    let meet = |p: &Piece, q: &Piece| (p.x0 - q.x0).abs() <= tol || (p.x1 - q.x1).abs() <= tol;
    // Two lines whose words stand equal gaps apart and that share both outer edges are set
    // full (justified): prose, whatever words of theirs meet by chance.
    let even = |line: &[Piece]| {
        let gaps: Vec<f32> = line.windows(2).map(|w| w[1].x0 - w[0].x1).collect();
        let (lo, hi) = gaps
            .iter()
            .fold((f32::MAX, f32::MIN), |(l, h), &g| (l.min(g), h.max(g)));
        hi - lo <= tol
    };
    // Two lines that share both outer edges, as lines set to one measure do.
    let outer = |a: &[Piece], b: &[Piece]| {
        a.first()
            .zip(b.first())
            .is_some_and(|(p, q)| (p.x0 - q.x0).abs() <= tol)
            && a.last()
                .zip(b.last())
                .is_some_and(|(p, q)| (p.x1 - q.x1).abs() <= tol)
    };
    pieces[0].len() >= 3
        && pieces[0].len() == pieces[1].len()
        && pieces[0]
            .iter()
            .zip(&pieces[1])
            .all(|(p, q)| p.x0 < q.x1 && q.x0 < p.x1 && meet(p, q))
        && !(even(&pieces[0]) && even(&pieces[1]) && outer(&pieces[0], &pieces[1]))
        && pieces[0].iter().all(title)
        && pieces[1].iter().any(digit)
        && !prose_row(
            &text_of(runs, lines[1].start, lines[1].end),
            even(&pieces[1]) && outer(&pieces[0], &pieces[1]),
        )
}

/// Whether the second of two lines reads as the end of a sentence that goes on from the line
/// over it: it opens with a small letter, or it ends with a full stop and is `set_full` to the
/// measure of the line over it (its words even gaps apart, both its edges at that line's
/// edges), as a line of prose set full is (`Die 3 Hinweise.`). A row of values does not open
/// with a small letter, and its cells stand where their columns start or end: its last cell
/// may end with the stop of an abbreviation (`12 Stk.`, `Muster Co. KG.`).
pub(crate) fn prose_row(text: &str, set_full: bool) -> bool {
    let t = text.trim();
    t.starts_with(char::is_lowercase) || (t.ends_with('.') && set_full)
}

/// The shape of a value: what a column of values holds. A shape read wrong may only keep a
/// title merged, never cut one, so the shapes are few and broad.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// A whole number, a decimal or an amount: digits with thousands or decimal marks, a sign
    /// before them and a currency sign or code before or after them (`1.200`, `-6,98`,
    /// `12,50 EUR`, `\u{20ac} 3,00`).
    Number,
    /// A number with a percent sign (`19%`, `19 %`).
    Percent,
    /// A day, a month and a year in range, parted by dots, slashes or hyphens (`01.01.2026`,
    /// `2026-01-01`, `1/31/2026`, `31.01.26`).
    Date,
    /// Letters and no digits (`Std`, `Stk`).
    Text,
}

impl Shape {
    /// The shape of `text`; none for a value with digits in a form none of the shapes knows
    /// (`12,-`, `6,98-`, `(6,98)`, `8:00`, `50 ct`, `1.2.24`) and for one with neither digits
    /// nor letters.
    pub fn of(text: &str) -> Option<Shape> {
        let t = text.trim();
        if let Some(n) = t.strip_suffix('%')
            && number(n.trim_end())
        {
            return Some(Shape::Percent);
        }
        if date(t) {
            return Some(Shape::Date);
        }
        let mut n = t;
        for c in CURRENCIES {
            n = n.strip_prefix(c).unwrap_or(n).trim();
            n = n.strip_suffix(c).unwrap_or(n).trim();
        }
        if number(n) {
            return Some(Shape::Number);
        }
        let letters = t.chars().any(char::is_alphabetic);
        let digits = t.chars().any(|c| c.is_ascii_digit());
        (letters && !digits).then_some(Shape::Text)
    }

    /// The shape more than half of `shapes` have; none on a tie, without a majority, when
    /// most values have no shape, or without values.
    pub fn most(shapes: &[Option<Shape>]) -> Option<Shape> {
        shapes
            .iter()
            .find(|s| s.is_some() && 2 * shapes.iter().filter(|x| x == s).count() > shapes.len())
            .copied()
            .flatten()
    }
}

/// Whether `text` is a number: a sign before it, digits, or groups of three digits after
/// the first one to three parted by one thousands mark (a dot, a comma or a space), and a
/// decimal part after the other mark (`1.234,56`, `1,200`, `1 200`, `-6,98`, `3.50`).
fn number(text: &str) -> bool {
    let t = text.strip_prefix(['-', '+']).unwrap_or(text);
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
    // The decimal part: after the last dot or comma, unless that mark is the one between
    // groups of three (then the number has none).
    let whole = |s: &str, mark: Option<char>| -> bool {
        let Some(mark) = mark else { return digits(s) };
        let groups: Vec<&str> = s.split(mark).collect();
        (1..=3).contains(&groups[0].len())
            && groups.iter().all(|g| digits(g))
            && groups[1..].iter().all(|g| g.len() == 3)
    };
    let marks = |s: &str| s.chars().find(|c| matches!(c, '.' | ',' | ' '));
    if whole(t, marks(t)) || digits(t) {
        return true;
    }
    // A decimal part after the last dot or comma, the whole part before it with the other
    // mark (or a space) between groups of three, if any.
    let Some(at) = t.rfind(['.', ',']) else {
        return false;
    };
    let (int, dec) = (&t[..at], &t[at + 1..]);
    let decimal = t[at..].chars().next();
    let thousands = marks(int);
    digits(dec) && thousands != decimal && whole(int, thousands)
}

/// Whether `text` is a date: three groups of digits parted by one kind of mark, a year of
/// four digits first (`2026-01-01`) or last, or of two digits last after a day and a month of
/// two digits each (`31.01.26`), and a day and a month in range (day first, or month first
/// with slashes: `1/31/2026`).
fn date(text: &str) -> bool {
    let Some(mark) = text.chars().find(|c| matches!(c, '.' | '/' | '-')) else {
        return false;
    };
    let parts: Vec<&str> = text.split(mark).collect();
    let [a, b, c] = parts[..] else { return false };
    if [a, b, c]
        .iter()
        .any(|p| p.is_empty() || !p.chars().all(|ch| ch.is_ascii_digit()))
    {
        return false;
    }
    let value = |p: &str| p.parse::<u32>().unwrap_or(0);
    let day = |d: &str| (1..=31).contains(&value(d)) && d.len() <= 2;
    let month = |m: &str| (1..=12).contains(&value(m)) && m.len() <= 2;
    if a.len() == 4 {
        return month(b) && day(c);
    }
    // A year of two digits only after a day and a month of two digits each.
    let year = c.len() == 4 || (c.len() == 2 && a.len() == 2 && b.len() == 2);
    year && ((day(a) && month(b)) || (mark == '/' && month(a) && day(b)))
}

/// Whether `text` is an amount: a number (see [`Shape::Number`]) with a decimal part of two
/// digits (`20,00`, `1.000,00`, `12,50 EUR`), or such a number with a minus after it (`12,50-`,
/// a deduction or a credit). Whole numbers, rates and dates are none.
pub fn amount(text: &str) -> bool {
    let text = text.trim();
    let text = if signed_amount(text) {
        &text[..text.len() - 1]
    } else {
        text
    };
    if Shape::of(text) != Some(Shape::Number) {
        return false;
    }
    let mut t = text;
    for c in CURRENCIES {
        t = t.trim_start_matches(c).trim_end_matches(c).trim();
    }
    t.rfind(['.', ','])
        .is_some_and(|at| t.len() - at == 3 && t[at + 1..].bytes().all(|c| c.is_ascii_digit()))
}

/// Where the piece `p` of a header line, over the columns `left` and `right` side by side, is
/// cut into two titles: the last word space whose words before it end before `right` and
/// whose words after it start after `left`, so that each part stands over one column only.
/// Gives the run whose text the cut starts in, and its byte; byte 0 when the cut lies between
/// two runs. A word space inside a run is where the glyphs say, else where the run's width
/// shared out by its characters puts it.
///
/// One title over both columns has word spaces over the gutter too, so a cut also needs
/// (for the first):
/// - the two columns hold values of different shapes (see [`Shape`]): two close titles head
///   different kinds of values (a quantity and a tax rate), a title over both stands over
///   values of one kind (`Gesamt Preis` over two columns of numbers, `Date Range` over two
///   columns of dates);
/// - each part lines up with its own column, at its start or at its end, or covers the
///   column's whole width and ends at most [`COVER_END`] after it (see [`TITLE_ALIGN`];
///   values set inside a wider title, as a digit under `Menge`); a title centered over two
///   columns wider than its words does neither (the words before the space never reach into
///   the other column, see above). Measured: the parts of close titles over values set inside
///   them end 0.29 to 0.38 sizes after their columns, the words of titles centered over two
///   narrow columns 1.2 sizes and more;
/// - the words on both sides of the space do not start with a small letter: a title starts
///   with a capital, a digit or a sign, and a word in small letters goes on the words before
///   it (`Gueltig von bis`, `Zeitraum der Leistung`).
///
/// The small letter is what tells the two apart; the line-up alone cannot. A title of many
/// words set from the first column's start lines up with both columns as two close titles
/// do: measured over sizes, fonts, weights and row counts, its last word starts 0.07 to 0.09
/// sizes from the second column, while close titles stand up to 0.159 sizes off. The small
/// letter is a signal of the text of German and English titles, not a rule fitted to
/// samples. Where these cannot tell, the title stays one cell over both columns: a merged
/// cell is never a wrong cell.
pub(crate) fn title_cut<R: LineRun>(
    runs: &[R],
    p: &Piece,
    (left, right): ((f32, f32), (f32, f32)),
    differ: bool,
) -> Option<(usize, usize)> {
    let size = runs[p.start..p.end]
        .iter()
        .map(|r| r.size())
        .fold(1.0f32, f32::max);
    let near = |a: f32, b: f32| (a - b).abs() <= TITLE_ALIGN * size;
    // A part from `x0` to `x1` over the whole width of `column`, ending near its end, over
    // values of another shape than the other column's.
    let covers = |x0: f32, x1: f32, column: (f32, f32)| {
        x0 <= column.0 + TITLE_ALIGN * size
            && x1 >= column.1 - TITLE_ALIGN * size
            && x1 <= column.1 + COVER_END * size
    };
    // A space from `from` to `to` that lets both parts stand over their own column, each lined
    // up with it, between two words that start with no small letter.
    let fits = |from: f32, to: f32, before: &str, after: &str| {
        let small = |w: &str| w.chars().next().is_some_and(char::is_lowercase);
        let last = before.split_whitespace().next_back().unwrap_or("");
        differ
            && from > left.0
            && from <= right.0
            && to >= left.1
            && to < right.1
            && (near(p.x0, left.0) || near(from, left.1) || covers(p.x0, from, left))
            && (near(to, right.0) || near(p.x1, right.1) || covers(to, p.x1, right))
            && !small(last)
            && !small(after.trim_start())
    };
    let mut cut = None;
    for i in p.start..p.end {
        let r = &runs[i];
        if i > p.start {
            let prev = &runs[i - 1];
            if !r.text().trim().is_empty()
                && fits(prev.x() + prev.w(), r.x(), prev.text(), r.text())
            {
                cut = Some((i, 0));
            }
        }
        // The word starts of the run's text after its first word, by bytes and characters.
        let text = r.text();
        let mut starts: Vec<(usize, usize, usize)> = Vec::new();
        let (mut seen, mut space) = (false, None);
        for (n, (b, ch)) in text.char_indices().enumerate() {
            if ch.is_whitespace() {
                if seen && space.is_none() {
                    space = Some(n);
                }
            } else {
                if let Some(from) = space.take() {
                    starts.push((b, from, n));
                }
                seen = true;
            }
        }
        let chars = text.chars().count().max(1) as f32;
        let no_gaps = r.gaps().next().is_none();
        for (w, &(byte, from, to)) in starts.iter().enumerate() {
            let words = w as u32 + 1;
            let (x0, x1) = match r.gaps().find(|g| g.words == words) {
                Some(g) => (g.from, g.to),
                None if no_gaps => (
                    r.x() + r.w() * from as f32 / chars,
                    r.x() + r.w() * to as f32 / chars,
                ),
                None => continue,
            };
            if fits(x0, x1, &text[..byte], &text[byte..]) {
                cut = Some((i, byte));
            }
        }
    }
    cut
}
