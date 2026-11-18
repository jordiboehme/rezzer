// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Blocks of preformatted text: lines set in a monospaced face, one under the other, indented
//! on the grid of the face's characters (code, a configuration file, a terminal session).
//! Their lines and the white space at their start are meaning, so the block is kept whole
//! before the whitespace cut and the style steps, and no pair, table or list is read in it.
//!
//! Lines in a monospaced face alone are no block: a print run sets labels and values, an
//! address and the rows of a table in one too. The evidence is the indentation of the run of
//! lines as a whole (the lines in the face between text in another face or the edge of the
//! page): lines that start one or more characters right of its left edge, on the grid of the
//! face. A run is a block as a whole or not at all, its lines at the left edge included: a
//! part of a listing is no listing of its own, and the pair and table rules never see one.
//! A print run sets its columns apart as runs of their own on one line and sets amounts flush
//! right; code ends its lines where they end. Where the face is the face of a page's data (an
//! address, labels, values standing alone in it), the page has no blocks
//! ([`page_face`]).

use std::collections::HashMap;

use crate::input::{FontKind, TextRun};
use crate::work;

/// The least share of a line's ink characters set in a monospaced face for the line to be a
/// line of code: all of them. A line with any text in another face is a line of text, its
/// code a code span in it, however much of the line the code fills (a key and its value
/// before a comma of the text).
pub const MONO_LINE_SHARE: f32 = 1.0;

/// The fewest lines of a block. One line in a monospaced face is a statement in its text
/// (inline code), not a block; two lines with one indented are an address over its next line
/// as often as code. Three lines with two indented are code.
pub const MIN_BLOCK_LINES: usize = 3;

/// The fewest lines of a block that start right of its left edge on the grid of the face.
/// One indented line is the second line of an address set one blank in, or a value under its
/// label; two that both stand on the grid of the face are a structure.
pub const MIN_INDENTED: usize = 2;

/// How far the start of a line may stand from a whole number of characters right of the
/// block's left edge, in characters: a quarter, as glyph positions are rounded by the writer
/// and a quarter of a character is far under the step of one character.
pub const GRID_TIE: f32 = 0.25;

/// The widest white space inside a line, in characters, before it is a gap between columns:
/// two blanks and a half. Code puts one blank between its words.
pub const WIDE_GAP: f32 = 2.5;

/// The most lines of a block that are rows of columns (two gaps of [`WIDE_GAP`] or more), as
/// a share of its lines. A comment aligned after its value makes one wide gap on its line,
/// so one gap is no evidence; a row of a table set in the face has a gap between each two
/// of its cells, two or more on a row of three cells or more, and nearly every row has
/// them. Code with two aligned columns on a line is rare: a quarter of the lines is far over
/// it and far under a table.
pub const COLUMNED_SHARE: f32 = 0.25;

/// The most lines of a block that end in one column while they start in more than one, as a
/// share of its lines. Lines that start in other columns and end in one are set flush right
/// (a column of amounts), not indented. Lines of code end where their text ends: more than
/// half of them in one column, from different starts, is no code.
pub const FLUSH_RIGHT_SHARE: f32 = 0.5;

/// The least share of a page's lines in a monospaced face (every line whose text is all in the
/// face) that stand in listings shaped as code (see [`page_face`]) for the face to be code on
/// the page. On a page of documentation the face is set apart for code: its lines stand in
/// listings, and few stand alone (a command of one line). On a print run the face is the
/// face of the data: an address, labels and values, a title stand alone in it. Half is where
/// the face stops being mostly listings.
pub const BLOCKED_SHARE: f32 = 0.5;

/// How far the next line of a listing may stand under the one before it, in text sizes: six.
/// A listing keeps blank lines between its sections, and a browser sets a line of code at 1.2
/// to 1.5 sizes, so one blank line is a step of 2.4 to 3 sizes and three are up to 6. Lines
/// further apart with nothing between them are two things on the page (an address at the
/// head and one at the foot of a form), not one listing.
pub const MAX_STEP: f32 = 6.0;

/// How much larger than the text in other faces on its page a block may be set, as a share of
/// that text's size. Code is set at the size of the text around it or smaller (a browser
/// sets it at 0.8 to 1 em); the share covers the rounding of sizes. The data a print run
/// sets in the face over its template is larger than the template's labels (10 points over
/// 6 to 9).
pub const CODE_SIZE_TIE: f32 = 0.05;

/// How many times the pitch of a block (the middle step from one of its lines to the next) a
/// step must be to hold a blank line: one and a half. A blank line doubles the step; half a
/// pitch is far over the jitter of baselines and far under a blank line.
pub const BLANK_STEP: f32 = 1.5;

/// A listing that goes on over a page break, judged as code with the part on the other page
/// (see [`listing_edges`]): the line number of the first line of the run of monospaced lines
/// a page starts in that goes on from the page before, and of the one it ends in that goes on
/// onto the next page.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Edges {
    pub starts: Option<u32>,
    pub ends: Option<u32>,
}

/// A page as [`listing_edges`] reads it: its runs in the order of their places, and the line
/// numbers of its running headers and footers (they part no listing).
#[derive(Debug, Clone, Copy)]
pub struct EdgePage<'a> {
    pub texts: &'a [TextRun],
    pub furniture: &'a [u32],
}

/// One line of runs in a monospaced face.
#[derive(Debug, Clone)]
struct Line {
    /// The run ids of the line, in the order given.
    ids: Vec<u32>,
    /// The baseline and the text size.
    y: f32,
    size: f32,
    /// Where its first ink starts, and where its last ink ends.
    start: f32,
    end: f32,
    /// The advance of one character of its monospaced runs, if any has ink.
    advance: Option<f32>,
    /// The line is set in a monospaced face (see [`MONO_LINE_SHARE`]); a line with no ink
    /// has no face and goes with the block around it.
    mono: bool,
    /// The line is a row of columns: two gaps of [`WIDE_GAP`] or more.
    columned: bool,
    /// Where the last piece of the line starts, when it stands after a gap of [`WIDE_GAP`] or
    /// more.
    tail: Option<f32>,
    inked: bool,
    /// Every run with text of its line on the page is among the runs looked at: the line is
    /// whole, not a column of a wider line.
    whole: bool,
}

/// The advance of one character of a run in a monospaced face: its width over its
/// characters, and whether that is exact. A run with white space at an end may have that
/// white space in its width or not (a host may put a blank before a word that has no glyph):
/// its width over its characters from the first ink to the last is a guess then.
pub fn advance(r: &TextRun) -> Option<(f32, bool)> {
    let n = r.text.chars().count();
    let inner = r.text.trim().chars().count();
    if r.font_kind != FontKind::Monospace || inner == 0 || r.w <= 0.0 {
        return None;
    }
    Some(if inner == n {
        (r.w / n as f32, true)
    } else {
        (r.w / inner as f32, false)
    })
}

/// The advance of the face in `runs`: the middle of the exact advances (see [`advance`]),
/// else of the guesses.
fn advance_of<'a>(runs: impl Iterator<Item = &'a TextRun>) -> Option<f32> {
    let mut exact: Vec<f32> = Vec::new();
    let mut guess: Vec<f32> = Vec::new();
    for r in runs {
        match advance(r) {
            Some((a, true)) => exact.push(a),
            Some((a, false)) => guess.push(a),
            None => {}
        }
    }
    let list = if exact.is_empty() {
        &mut guess
    } else {
        &mut exact
    };
    list.sort_by(f32::total_cmp);
    list.get(list.len() / 2).copied()
}

/// Where the ink of a run starts and ends. A run in the monospaced face of advance `each`
/// holds its characters from the first ink to the last in that advance; the room its width
/// has beyond them is white space at its start, as far as its blanks there reach (a run's
/// width ends with its ink). A run in another face counts white space in its own characters'
/// advance.
fn ink_span(r: &TextRun, each: Option<f32>) -> Option<(f32, f32)> {
    let n = r.text.chars().count();
    let inner = r.text.trim().chars().count();
    if inner == 0 {
        return None;
    }
    let lead = r.text.chars().take_while(|c| c.is_whitespace()).count();
    match each.filter(|e| *e > 0.0 && r.font_kind == FontKind::Monospace) {
        Some(each) => {
            let ink = inner as f32 * each;
            let room = (r.w - ink).max(0.0).min(lead as f32 * each);
            Some((r.x + room, r.x + room + ink))
        }
        None => {
            let each = r.w / n as f32;
            let tail = r
                .text
                .chars()
                .rev()
                .take_while(|c| c.is_whitespace())
                .count();
            Some((r.x + lead as f32 * each, r.x + r.w - tail as f32 * each))
        }
    }
}

fn ink(text: &str) -> usize {
    text.chars().filter(|c| !c.is_whitespace()).count()
}

/// The lines of the runs `ids` (in reading order): consecutive ids of one line number.
/// `per_line` is the number of runs with text of each line number of the page
/// ([`crate::extract::table::texted_per_line`]); none says every line is whole.
fn lines_of(texts: &[TextRun], ids: &[u32], per_line: Option<&HashMap<u32, u32>>) -> Vec<Line> {
    let mut groups: Vec<Vec<u32>> = Vec::new();
    let mut at: Option<u32> = None;
    for &id in ids {
        let line = texts.get(id as usize).map(|r| r.line);
        match groups.last_mut() {
            Some(g) if line.is_none() || line == at => g.push(id),
            _ => {
                groups.push(vec![id]);
                at = line;
            }
        }
    }
    work::add(ids.len() as u64);
    groups
        .into_iter()
        .map(|ids| {
            let mut runs: Vec<&TextRun> =
                ids.iter().filter_map(|&i| texts.get(i as usize)).collect();
            runs.sort_by(|a, b| a.x.total_cmp(&b.x));
            let all: usize = runs.iter().map(|r| ink(&r.text)).sum();
            let mono: usize = runs
                .iter()
                .filter(|r| r.font_kind == FontKind::Monospace)
                .map(|r| ink(&r.text))
                .sum();
            let advance = advance_of(runs.iter().copied());
            let spans: Vec<(f32, f32)> = runs.iter().filter_map(|r| ink_span(r, advance)).collect();
            // The wide gaps: between two runs, and blanks inside a run.
            let gaps = advance.map_or(0, |each| {
                let between = spans
                    .windows(2)
                    .filter(|w| w[1].0 - w[0].1 >= WIDE_GAP * each)
                    .count();
                let blanks = " ".repeat(WIDE_GAP.ceil() as usize);
                let inside: usize = runs
                    .iter()
                    .map(|r| {
                        r.text
                            .trim()
                            .split(blanks.as_str())
                            .filter(|p| !p.trim().is_empty())
                            .count()
                            .saturating_sub(1)
                    })
                    .sum();
                between + inside
            });
            // The last piece of the line stands after a wide gap: a value at the end of a row.
            // Where the last piece of the line starts when it stands after a wide gap: a value
            // at the end of a row, or a comment after its value.
            let tail = advance.and_then(|each| {
                let blanks = " ".repeat(WIDE_GAP.ceil() as usize);
                if let Some(w) = spans.windows(2).last()
                    && w[1].0 - w[0].1 >= WIDE_GAP * each
                {
                    return Some(w[1].0);
                }
                let (r, span) = runs
                    .iter()
                    .zip(runs.iter().map(|r| ink_span(r, advance)))
                    .rev()
                    .find(|(r, _)| !r.text.trim().is_empty())?;
                let text = r.text.trim();
                let at = text.rfind(blanks.as_str())?;
                let lead = text[at..].chars().take_while(|c| c.is_whitespace()).count();
                let before = text[..at].chars().count() + lead;
                Some(span?.0 + before as f32 * each)
            });
            let texted = runs.iter().filter(|r| !r.text.trim().is_empty()).count();
            let whole = match (per_line, runs.first()) {
                (Some(per), Some(r)) => per.get(&r.line).is_none_or(|n| *n as usize == texted),
                _ => true,
            };
            Line {
                whole,
                y: runs.first().map_or(0.0, |r| r.y),
                size: runs.iter().map(|r| r.size).fold(0.0, f32::max),
                start: spans.iter().map(|s| s.0).fold(f32::MAX, f32::min),
                end: spans.iter().map(|s| s.1).fold(f32::MIN, f32::max),
                advance,
                columned: gaps >= 2,
                tail,
                mono: all > 0 && mono as f32 >= MONO_LINE_SHARE * all as f32,
                inked: all > 0,
                ids,
            }
        })
        .collect()
}

/// Whether the lines `block` (inked lines only) are a preformatted block: at least
/// [`MIN_BLOCK_LINES`] lines, each whole on its line of the page, every one on the grid of
/// the face from the block's left edge, at least [`MIN_INDENTED`] of them right of it, at
/// most [`FLUSH_RIGHT_SHARE`] of them ending in one column from different starts, and at
/// most [`COLUMNED_SHARE`] of them rows of columns (two wide gaps, or a last piece after a
/// wide gap that ends in a column with another such line). One wide gap on a line is no
/// evidence against code: comments aligned after their values are set so.
fn is_block(block: &[&Line]) -> bool {
    block.len() >= MIN_BLOCK_LINES && shape(block).is_some_and(|indented| indented >= MIN_INDENTED)
}

/// Whether the lines `block` are set as data, not as code: a line is part of a wider line of
/// the page, a line stands off the grid of the face, or the lines are rows of columns or end
/// flush right (see [`is_block`]).
fn is_data(block: &[&Line]) -> bool {
    shape(block).is_none()
}

/// The lines of `block` indented on the grid of the face, when the lines are set as code may
/// be: each whole on its line of the page, every one on the grid of the face from the block's
/// left edge, at most [`FLUSH_RIGHT_SHARE`] of them ending in one column from different
/// starts and at most [`COLUMNED_SHARE`] of them rows of columns. `None` for lines set as data.
fn shape(block: &[&Line]) -> Option<usize> {
    if block.is_empty() || block.iter().any(|l| !l.whole) {
        return None;
    }
    let mut advances: Vec<f32> = block.iter().filter_map(|l| l.advance).collect();
    advances.sort_by(f32::total_cmp);
    let &each = advances.get(advances.len() / 2)?;
    if each <= 0.0 {
        return None;
    }
    let left = block.iter().map(|l| l.start).fold(f32::MAX, f32::min);
    let mut indented = 0;
    for l in block {
        let cells = (l.start - left) / each;
        if (cells - cells.round()).abs() > GRID_TIE {
            return None;
        }
        if cells.round() >= 1.0 {
            indented += 1;
        }
    }
    // The lines set flush right: of the lines that end in one column, the most there are,
    // when they start in more than one column (lines of one length that start together are
    // no edge on the right).
    let col = |x: f32| ((x - left) / each).round() as i64;
    let mut ends: Vec<(i64, i64)> = block.iter().map(|l| (col(l.end), col(l.start))).collect();
    ends.sort_unstable();
    let flush = ends
        .chunk_by(|a, b| a.0 == b.0)
        .filter(|g| g.iter().any(|e| e.1 != g[0].1))
        .map(<[(i64, i64)]>::len)
        .max()
        .unwrap_or(0);
    let n = block.len() as f32;
    // A column set flush right after a gap (amounts at the end of rows): the most lines whose
    // last piece follows a wide gap and that end in one column while that piece starts in
    // more than one. Comments aligned after their values start in one column: when two end
    // in one column too they are as long, and that is no column of amounts.
    let mut tails: Vec<(i64, i64)> = block
        .iter()
        .filter(|l| !l.columned)
        .filter_map(|l| l.tail.map(|t| (col(l.end), col(t))))
        .collect();
    tails.sort_unstable();
    let right = tails
        .chunk_by(|a, b| a.0 == b.0)
        .filter(|g| g.len() >= 2 && g.iter().any(|e| e.1 != g[0].1))
        .map(<[(i64, i64)]>::len)
        .max()
        .unwrap_or(0);
    let columned = block.iter().filter(|l| l.columned).count() + right;
    ((flush as f32) <= FLUSH_RIGHT_SHARE * n && (columned as f32) <= COLUMNED_SHARE * n)
        .then_some(indented)
}

/// The runs of monospaced lines among `lines`: each a maximal run of consecutive lines in a
/// monospaced face (see [`MONO_LINE_SHARE`]) with no line of other text between them, each
/// under the one before it by at most [`MAX_STEP`] sizes (a line that goes up is the top of
/// the next column) and ending right of the run's left edge (a line left of it is a note in
/// the margin). Blank lines between them part no run: a listing keeps the blank lines between
/// its sections. Each run as its first and last line and its lines with ink.
fn runs(lines: &[Line]) -> Vec<(usize, usize, Vec<usize>)> {
    let mut out = Vec::new();
    let mut k = 0;
    while k < lines.len() {
        if !lines[k].mono {
            k += 1;
            continue;
        }
        let mut members = vec![k];
        let mut last = k;
        let mut left = lines[k].start;
        let mut j = k + 1;
        while j < lines.len() {
            let (a, b) = (&lines[last], &lines[j]);
            if !b.inked {
                j += 1;
                continue;
            }
            let size = a.size.max(b.size).max(1.0);
            let step = a.y - b.y;
            if !(b.mono && step > 0.0 && step <= MAX_STEP * size && b.end > left) {
                break;
            }
            left = left.min(b.start);
            members.push(j);
            last = j;
            j += 1;
        }
        out.push((k, last, members));
        k = last + 1;
    }
    out
}

/// The line number of a line.
fn number(texts: &[TextRun], l: &Line) -> Option<u32> {
    l.ids
        .first()
        .and_then(|&i| texts.get(i as usize))
        .map(|r| r.line)
}

/// The preformatted blocks among the runs `ids` (in reading order), each as its run ids in
/// that order. A block is a run of monospaced lines (see [`runs`]) that [`is_block`] says is
/// one as a whole, or that goes on over a page break as code (`edges`). A run that is no
/// block has no block in it. Lines with no ink inside a block are part of it. Every other run
/// is in no block. `per_line` counts the runs with text of each line of the page
/// ([`crate::extract::table::texted_per_line`]): a line of `ids` that is part of a wider line
/// of the page (a column of a print run) is no line of a block.
pub fn mono_blocks(
    texts: &[TextRun],
    ids: &[u32],
    per_line: &HashMap<u32, u32>,
    edges: Edges,
) -> Vec<Vec<u32>> {
    // A page without a run in a monospaced face has no block: the lines are not walked.
    if !ids.iter().any(|&i| {
        texts
            .get(i as usize)
            .is_some_and(|r| r.font_kind == FontKind::Monospace)
    }) {
        return Vec::new();
    }
    let lines = lines_of(texts, ids, Some(per_line));
    let mut out = Vec::new();
    for (k, last, members) in runs(&lines) {
        let inked: Vec<&Line> = members.iter().map(|&m| &lines[m]).collect();
        let goes_on = members.iter().any(|&m| {
            let n = number(texts, &lines[m]);
            n.is_some() && (n == edges.starts || n == edges.ends)
        });
        if goes_on || is_block(&inked) {
            // The blank lines between its first and its last line are the block's.
            out.push(
                lines[k..=last]
                    .iter()
                    .flat_map(|l| l.ids.iter().copied())
                    .collect(),
            );
        }
    }
    out
}

/// Where the listings of `pages` (in page order) go on over a page break as code: a page
/// whose last run of monospaced lines ends its text (its running footer aside) and a next
/// page whose first run starts its text (its running header aside) hold one listing. It is
/// code when the two parts are one block as a whole, or when either part is a block alone: a
/// line of a listing next to code is never read as anything but code. The edges of each page.
pub fn listing_edges(pages: &[EdgePage<'_>]) -> Vec<Edges> {
    let mut out = vec![Edges::default(); pages.len()];
    // For each page: its lines, the run its text starts in and the run it ends in.
    type Part = (Vec<Line>, Option<Vec<usize>>, Option<Vec<usize>>);
    let parts: Vec<Part> = pages
        .iter()
        .map(|p| {
            if !p.texts.iter().any(|r| r.font_kind == FontKind::Monospace) {
                return (Vec::new(), None, None);
            }
            let per_line = crate::extract::table::texted_per_line(p.texts);
            let ids: Vec<u32> = (0..p.texts.len() as u32)
                .filter(|&i| !p.furniture.contains(&p.texts[i as usize].line))
                .collect();
            let lines = lines_of(p.texts, &ids, Some(&per_line));
            let first = lines.iter().position(|l| l.inked);
            let last = lines.iter().rposition(|l| l.inked);
            let found = runs(&lines);
            let top = found
                .iter()
                .find(|(k, ..)| Some(*k) == first)
                .map(|(.., m)| m.clone());
            let bottom = found
                .iter()
                .find(|(_, l, _)| Some(*l) == last)
                .map(|(.., m)| m.clone());
            (lines, top, bottom)
        })
        .collect();
    for n in 1..pages.len() {
        let (before, _, Some(end)) = &parts[n - 1] else {
            continue;
        };
        let (after, Some(start), _) = &parts[n] else {
            continue;
        };
        let a: Vec<&Line> = end.iter().map(|&m| &before[m]).collect();
        let b: Vec<&Line> = start.iter().map(|&m| &after[m]).collect();
        let both: Vec<&Line> = a.iter().chain(&b).copied().collect();
        if is_block(&both) || is_block(&a) || is_block(&b) {
            out[n - 1].ends = number(pages[n - 1].texts, a[0]);
            out[n].starts = number(pages[n].texts, b[0]);
        }
    }
    out
}

#[cfg(debug_assertions)]
thread_local! {
    static FACE_CALLS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many times [`page_face`] judged a page on this thread so far; `None` in a release
/// build, which does not count. The use of the face of a page is judged once (see
/// [`crate::PageIn::face`]): a test reads this before and after a read. It counts the
/// judgements alone, where [`crate::work_steps`] counts all the work of the engine.
pub fn page_face_calls() -> Option<u64> {
    #[cfg(debug_assertions)]
    {
        Some(FACE_CALLS.with(std::cell::Cell::get))
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

/// How a page uses its monospaced face.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Face {
    /// For code: its lines all in the face are code blocks, its runs in lines of text are
    /// code spans.
    Code,
    /// For data (a print run, a form): the face is read as any other.
    Data,
    /// Neither proven: its lines all in the face are kept as laid out, its runs in lines of
    /// text stay plain text of their paragraph, and no pair or table is read in either.
    Unsure,
}

/// The use of the monospaced face of a page (see [`page_face`]): how it is used, its
/// preformatted blocks (on a page of any use, the listings that go on from or onto another
/// page as code), and on an unsure page the runs of lines all in the face, each run as its
/// ids, that are kept as laid out.
#[derive(Debug, Clone, PartialEq)]
pub struct PageFace {
    pub face: Face,
    pub blocks: Vec<Vec<u32>>,
    pub plain: Vec<Vec<u32>>,
}

/// The fewest words a line of text in another face holds to be a line of running text, and
/// the fewest such lines a page holds to have running text: six words and two lines. A
/// form's labels hold a few words each; a sentence that wraps holds more on two lines.
pub const RUNNING_WORDS: usize = 6;
pub const RUNNING_LINES: usize = 2;

/// How the page of `texts` (in the order of its places) uses its monospaced face; `None`
/// for a page without a run in the face.
///
/// - Code, when the page has text in another face, its monospaced text is set no larger than
///   that text ([`CODE_SIZE_TIE`]), and either at least [`BLOCKED_SHARE`] of its lines all in
///   the face stand in listings shaped as code, or, with no such line, a run of the face
///   stands inside running text (see [`in_text`]). Every listing not set as data is a block.
/// - Data, on the evidence of a print run: no text in another face, the face set larger than
///   it or than the text right around it ([`AROUND`]), a listing set as data (part of a wider
///   line, off the grid, rows of columns, flush right), a run of the face a cell gap from the
///   text of its line, or no running text ([`RUNNING_WORDS`], [`RUNNING_LINES`]).
/// - Unsure otherwise: the page has running text and monospaced text, and neither proof.
///
/// A listing that goes on from or onto another page as code (`edges`) is a block on a page
/// of any use.
///
/// The lines `running` names (the page's running headers and footers, by their line numbers,
/// see [`crate::file::RunningIndex::running_lines`]) are left out of the judgement: a form's
/// number set in the face at the foot of each page says nothing of the page's use of the face.
/// Their runs are judged as runs of another face, and a page whose only runs in the face stand
/// on them has no face. A host takes them out of the face for the rest of its read too (see
/// [`out_of_face`]).
pub fn page_face(
    texts: &[TextRun],
    per_line: &HashMap<u32, u32>,
    edges: Edges,
    running: &[u32],
) -> Option<PageFace> {
    #[cfg(debug_assertions)]
    FACE_CALLS.with(|c| c.set(c.get().saturating_add(1)));
    let texts = without_running(texts, running);
    let texts: &[TextRun] = &texts;
    if !texts.iter().any(|r| r.font_kind == FontKind::Monospace) {
        return None;
    }
    let ids: Vec<u32> = (0..texts.len() as u32).collect();
    let lines = lines_of(texts, &ids, Some(per_line));
    let found = runs(&lines);
    let ids_of = |k: usize, last: usize| -> Vec<u32> {
        lines[k..=last]
            .iter()
            .flat_map(|l| l.ids.iter().copied())
            .collect()
    };
    let goes_on = |members: &[usize]| {
        members.iter().any(|&m| {
            let n = number(texts, &lines[m]);
            n.is_some() && (n == edges.starts || n == edges.ends)
        })
    };
    let continued: Vec<Vec<u32>> = found
        .iter()
        .filter(|(.., m)| goes_on(m))
        .map(|&(k, last, _)| ids_of(k, last))
        .collect();
    let data = |continued: Vec<Vec<u32>>| PageFace {
        face: Face::Data,
        blocks: continued,
        plain: Vec::new(),
    };
    let body = body_size(texts.iter().filter(|r| r.font_kind != FontKind::Monospace));
    let mono = body_size(texts.iter().filter(|r| r.font_kind == FontKind::Monospace));
    let (Some(body), Some(mono)) = (body, mono) else {
        return Some(data(continued));
    };
    if mono > body * (1.0 + CODE_SIZE_TIE) {
        return Some(data(continued));
    }
    // The listings shaped as code (indented on the grid of the face, see `is_block`) must
    // hold at least BLOCKED_SHARE of the page's lines in the face: on a print run the face
    // sets addresses, values and rows that stand alone, and few of them look indented.
    let (mut shaped, mut all, mut set_as_data) = (0usize, 0usize, false);
    let (mut blocks, mut plain) = (Vec::new(), Vec::new());
    for (k, last, members) in &found {
        let inked: Vec<&Line> = members.iter().map(|&m| &lines[m]).collect();
        all += inked.len();
        let on = goes_on(members);
        if on || is_block(&inked) {
            shaped += inked.len();
        }
        if on || !is_data(&inked) {
            blocks.push(ids_of(*k, *last));
        } else {
            set_as_data = true;
        }
        if !on {
            plain.push(ids_of(*k, *last));
        }
    }
    let (spans, apart) = in_text(texts);
    let code = if all == 0 {
        spans
    } else {
        shaped as f32 >= BLOCKED_SHARE * all as f32
    };
    if code {
        return Some(PageFace {
            face: Face::Code,
            blocks,
            plain: Vec::new(),
        });
    }
    if set_as_data || (apart && !spans) || !running_text(texts) || larger_than_around(texts) {
        return Some(data(continued));
    }
    Some(PageFace {
        face: Face::Unsure,
        blocks: continued,
        plain,
    })
}

/// The use of the monospaced face of `page`, judged once: the host's judgement
/// ([`crate::PageIn::face`]) where it gave one, else [`page_face`] of its runs in the order of
/// their places (see [`crate::RunOrder`]), named by the ids of `page`. `per_line` is
/// [`crate::extract::table::texted_per_line`] of its runs. This is the one place that
/// judges a page: the segmentation asks it once per page and keeps the answer for every other
/// part of the engine ([`crate::segment::Segments::face`]), and a host that judges the page
/// itself asks it on a page it has not judged yet.
///
/// A judgement that names a run the page does not have, or a page said to have no run in the
/// face that has one, was made on other runs than these: a bug of the host, not a page to read
/// around (debug builds stop on it).
pub fn judged(
    page: &crate::PageIn,
    per_line: &HashMap<u32, u32>,
    edges: Edges,
    running: &[u32],
) -> Option<PageFace> {
    match &page.face {
        crate::FaceIn::Unjudged => {
            // Judged on the runs in the order of their places, whatever order they come in,
            // and named by the ids of `page`.
            let Some(order) = crate::RunOrder::of(page) else {
                return page_face(&page.texts, per_line, edges, running);
            };
            let mut face = page_face(&order.page.texts, per_line, edges, running)?;
            for i in face.blocks.iter_mut().chain(&mut face.plain).flatten() {
                let b = order.back.get(*i as usize).copied();
                debug_assert!(b.is_some(), "the face names a run the page does not have");
                *i = b.unwrap_or(*i);
            }
            Some(face)
        }
        crate::FaceIn::NoFace => {
            debug_assert!(
                !page
                    .texts
                    .iter()
                    .any(|r| r.font_kind == FontKind::Monospace),
                "a page said to have no run in the face has one"
            );
            None
        }
        crate::FaceIn::Judged(face) => {
            debug_assert!(
                face.blocks
                    .iter()
                    .chain(&face.plain)
                    .flatten()
                    .all(|&i| (i as usize) < page.texts.len()),
                "the face of the page names a run it does not have"
            );
            Some(face.clone())
        }
    }
}

/// `texts` with the runs on the lines `running` names judged as runs of another face (see
/// [`page_face`]); borrowed when no run in the face stands on them.
fn without_running<'a>(texts: &'a [TextRun], running: &[u32]) -> std::borrow::Cow<'a, [TextRun]> {
    let on = |r: &TextRun| r.font_kind == FontKind::Monospace && running.contains(&r.line);
    if running.is_empty() || !texts.iter().any(on) {
        return std::borrow::Cow::Borrowed(texts);
    }
    work::add(texts.len() as u64);
    let mut owned = texts.to_vec();
    for r in owned.iter_mut().filter(|r| on(r)) {
        r.font_kind = FontKind::Unknown;
    }
    std::borrow::Cow::Owned(owned)
}

/// The runs of `texts` in the monospaced face that leave it once the page is judged (`face`,
/// from [`judged`] with the running lines `running`): the runs on the running lines, and on a
/// page whose face is the face of its data every run outside a listing that goes on over a
/// page break. A host that reads the page further by its runs takes these out of the face, so
/// that no later rule reads them as code.
pub fn out_of_face(face: Option<&PageFace>, texts: &[TextRun], running: &[u32]) -> Vec<u32> {
    let kept: std::collections::HashSet<u32> = match face {
        Some(f) if f.face == Face::Data => f.blocks.iter().flatten().copied().collect(),
        _ => std::collections::HashSet::new(),
    };
    let data = face.is_some_and(|f| f.face == Face::Data);
    texts
        .iter()
        .enumerate()
        .filter(|(i, r)| {
            r.font_kind == FontKind::Monospace
                && (running.contains(&r.line) || (data && !kept.contains(&(*i as u32))))
        })
        .map(|(i, _)| i as u32)
        .collect()
}

/// `page` as the engine reads it on: a page the host did not judge is judged once ([`judged`]
/// with its running lines `running` and the listings it shares with the pages around it,
/// `edges`), and the runs that leave the face with the judgement ([`out_of_face`]) are taken
/// out of it, so that no later step (the lines, the segmentation, the typers) reads them as
/// in the face; the judgement goes with the page ([`crate::FaceIn`]). This is what a host
/// that judges the page itself does with its own runs. A page the host judged is handed on as
/// it is.
///
/// Only `font_kind` is changed: a host must not put the face in a run's family key
/// ([`crate::TextRun::font`]). The engine compares those keys (a line of text against the
/// next, the cells of a grid), and a key with the face in it would still part a run that left
/// the face from the runs of its family.
pub fn judge_page<'a>(
    page: &'a crate::PageIn,
    edges: Edges,
    running: &[u32],
) -> std::borrow::Cow<'a, crate::PageIn> {
    if !matches!(page.face, crate::FaceIn::Unjudged) {
        return std::borrow::Cow::Borrowed(page);
    }
    let per_line = crate::extract::table::texted_per_line(&page.texts);
    let face = judged(page, &per_line, edges, running);
    let out = out_of_face(face.as_ref(), &page.texts, running);
    let mut judged_page = page.clone();
    for i in out {
        judged_page.texts[i as usize].font_kind = FontKind::Unknown;
    }
    judged_page.face = match face {
        Some(f) => crate::FaceIn::Judged(f),
        None => crate::FaceIn::NoFace,
    };
    std::borrow::Cow::Owned(judged_page)
}

/// How far over or under a run of the monospaced face text in another face stands to be the
/// text around it, in sizes of the run: three, the lines next to it and the line after those.
pub const AROUND: f32 = 3.0;

/// Whether a run of `texts` in a monospaced face is set larger than text in another face
/// right over or under it (within [`AROUND`] sizes, overlapping it across), or than another
/// run of the face on the line next to it: a print run's values under or over its smaller
/// labels. Code is set at the size of the text around it or smaller, in one size.
fn larger_than_around(texts: &[TextRun]) -> bool {
    // The lines of the page with ink, each with its runs by their left edge and, for each of
    // them, the furthest right end of a run up to it: the runs of a line that overlap a run
    // across are found by a search and a walk back while an end can still reach it. The runs
    // of the run's own line are never looked at.
    struct Row {
        lo: f32,
        hi: f32,
        line: u32,
        ids: Vec<u32>,
        reach: Vec<f32>,
    }
    let mut by_line: HashMap<u32, Vec<u32>> = HashMap::new();
    for (i, r) in texts.iter().enumerate() {
        if !r.text.trim().is_empty() && r.x.is_finite() && r.y.is_finite() && r.w.is_finite() {
            by_line.entry(r.line).or_default().push(i as u32);
        }
    }
    work::add(texts.len() as u64);
    let mut rows: Vec<Row> = by_line
        .into_iter()
        .map(|(line, mut ids)| {
            ids.sort_by(|&a, &b| texts[a as usize].x.total_cmp(&texts[b as usize].x));
            work::add(ids.len() as u64);
            let mut end = f32::MIN;
            let reach = ids
                .iter()
                .map(|&i| {
                    let r = &texts[i as usize];
                    end = end.max(r.x + r.w);
                    end
                })
                .collect();
            let ys = ids.iter().map(|&i| texts[i as usize].y);
            let lo = ys.clone().fold(f32::MAX, f32::min);
            let hi = ys.fold(f32::MIN, f32::max);
            Row {
                lo,
                hi,
                line,
                ids,
                reach,
            }
        })
        .collect();
    rows.sort_by(|a, b| a.lo.total_cmp(&b.lo).then(a.line.cmp(&b.line)));
    let spread = rows.iter().map(|r| r.hi - r.lo).fold(0.0f32, f32::max);
    texts
        .iter()
        .filter(|m| m.font_kind == FontKind::Monospace && !m.text.trim().is_empty())
        .any(|m| {
            let reach = AROUND * m.size.max(1.0);
            let from = rows.partition_point(|r| r.lo < m.y - reach - spread);
            let to = rows.partition_point(|r| r.lo <= m.y + reach);
            work::add(to.saturating_sub(from) as u64 + 1);
            rows.get(from..to).unwrap_or(&[]).iter().any(|row| {
                if row.line == m.line {
                    return false;
                }
                let before = row
                    .ids
                    .partition_point(|&i| texts[i as usize].x < m.x + m.w);
                let mut k = before;
                while k > 0 && row.reach[k - 1] > m.x {
                    k -= 1;
                    work::add(1);
                    let r = &texts[row.ids[k] as usize];
                    if r.x + r.w > m.x
                        && (r.y - m.y).abs() <= reach
                        && r.size * (1.0 + CODE_SIZE_TIE) < m.size
                    {
                        return true;
                    }
                }
                false
            })
        })
}

/// Whether the page of `texts` holds running text: at least [`RUNNING_LINES`] lines with
/// [`RUNNING_WORDS`] words or more in a face that is not monospaced.
fn running_text(texts: &[TextRun]) -> bool {
    let mut words: HashMap<u32, usize> = HashMap::new();
    for r in texts.iter().filter(|r| r.font_kind != FontKind::Monospace) {
        *words.entry(r.line).or_default() += r.text.split_whitespace().count();
    }
    words.values().filter(|n| **n >= RUNNING_WORDS).count() >= RUNNING_LINES
}

/// How far a run in a monospaced face may stand from the text in another face beside it on
/// its line to be code in that text, in sizes of the text: one. A word space is about a third
/// of a size; the gap between the cells of a form, or a label and the value it prints, is
/// several.
pub const SPAN_GAP: f32 = 1.0;

/// Whether a run of `texts` in a monospaced face stands inside running text (see
/// [`spans_of`]), and whether a run of the face stands on a line with text in another face but
/// further than that from it: a value a cell gap from its label.
fn in_text(texts: &[TextRun]) -> (bool, bool) {
    let near = spans_of(texts);
    (near.contains(&Some(true)), near.contains(&Some(false)))
}

/// For each run of `texts`, by id: for a run with ink in a monospaced face on a line with text
/// in another face, whether it stands inside that text, a code span: on its baseline (within
/// [`CODE_SIZE_TIE`] of its size), no larger than it, and within [`SPAN_GAP`] of it on one
/// side. `None` for every other run. Only the nearest run in another face on each side is
/// looked at (the runs of a line by their left edge): text further off is further than the
/// nearest, so the work is the sort of each line.
pub fn spans_of(texts: &[TextRun]) -> Vec<Option<bool>> {
    let mut out = vec![None; texts.len()];
    let mut by_line: HashMap<u32, Vec<u32>> = HashMap::new();
    for (i, r) in texts.iter().enumerate() {
        if !r.text.trim().is_empty() {
            by_line.entry(r.line).or_default().push(i as u32);
        }
    }
    work::add(texts.len() as u64);
    for ids in by_line.values_mut() {
        if !ids
            .iter()
            .any(|&i| texts[i as usize].font_kind == FontKind::Monospace)
        {
            continue;
        }
        ids.sort_by(|&a, &b| texts[a as usize].x.total_cmp(&texts[b as usize].x));
        work::add(ids.len() as u64);
        // The nearest run in another face before each place of the line, and after it.
        let other = |i: &u32| texts[*i as usize].font_kind != FontKind::Monospace;
        let mut before: Vec<Option<u32>> = Vec::with_capacity(ids.len());
        let mut last = None;
        for i in ids.iter() {
            before.push(last);
            if other(i) {
                last = Some(*i);
            }
        }
        let mut after: Vec<Option<u32>> = vec![None; ids.len()];
        let mut next = None;
        for (k, i) in ids.iter().enumerate().rev() {
            after[k] = next;
            if other(i) {
                next = Some(*i);
            }
        }
        if last.is_none() {
            continue;
        }
        for (k, &i) in ids.iter().enumerate() {
            let code = &texts[i as usize];
            if code.font_kind != FontKind::Monospace {
                continue;
            }
            let (c0, c1) = (code.x, code.x + code.w);
            let near = [before[k], after[k]].into_iter().flatten().any(|t| {
                let t = &texts[t as usize];
                let size = t.size.max(1.0);
                let gap = (t.x - c1).max(c0 - (t.x + t.w));
                code.size <= t.size * (1.0 + CODE_SIZE_TIE)
                    && (code.y - t.y).abs() <= CODE_SIZE_TIE * size
                    && gap <= SPAN_GAP * size
            });
            out[i as usize] = Some(near);
        }
    }
    out
}

/// Whether `text` is mostly figures: more digits than letters. Such a run in a monospaced face
/// is a number, an amount or a date (a value a form prints), not code.
pub fn mostly_figures(text: &str) -> bool {
    let digits = text.chars().filter(char::is_ascii_digit).count();
    let letters = text.chars().filter(|c| c.is_alphabetic()).count();
    digits > letters
}

/// For each run of `texts`, by id, whether it is a code span in the text of its line, by the
/// page's one judgement of its face (`face`, see [`judged`]; `None` where no span is read).
/// A span is judged as a whole: a stretch is the runs of the monospaced face that follow each
/// other on a line (by their left edge) with no run of another face with ink between them, a
/// run of white space in the face included. It is a code span when the face is code, its first
/// and last ink stand inside the text of the line (the nearest run of another face before it or
/// after it on its baseline, no larger, within [`SPAN_GAP`] of that ink, as [`spans_of`] judges
/// one run) and its text is no figure ([`mostly_figures`]). Every run of the stretch takes its
/// answer, so a span drawn in one run or cut into more (a bold word in it, a kerning cut, a link
/// edge) reads the same. On a page whose face is data or unsure no run is a code span: a value
/// of a print run, or code whose use is not proven, stays plain text of its paragraph. `texts`
/// are runs of one page, whole lines or the lines of one block of a host; a host writes the
/// inlines of a block from this answer and judges no span itself.
pub fn code_spans(face: Option<Face>, texts: &[TextRun]) -> Vec<bool> {
    let mut out = vec![false; texts.len()];
    if face != Some(Face::Code) {
        return out;
    }
    let mono = |i: u32| texts[i as usize].font_kind == FontKind::Monospace;
    let inked = |i: u32| !texts[i as usize].text.trim().is_empty();
    let mut by_line: HashMap<u32, Vec<u32>> = HashMap::new();
    for (i, r) in texts.iter().enumerate() {
        if r.font_kind == FontKind::Monospace || !r.text.trim().is_empty() {
            by_line.entry(r.line).or_default().push(i as u32);
        }
    }
    work::add(texts.len() as u64);
    for ids in by_line.values_mut() {
        if !ids.iter().any(|&i| mono(i)) || ids.iter().all(|&i| mono(i)) {
            continue;
        }
        // In place order; runs at one place keep their ids' order.
        ids.sort_by(|&a, &b| {
            texts[a as usize]
                .x
                .total_cmp(&texts[b as usize].x)
                .then(a.cmp(&b))
        });
        work::add(ids.len() as u64);
        let mut k = 0;
        while k < ids.len() {
            if !mono(ids[k]) {
                k += 1;
                continue;
            }
            let start = k;
            while k < ids.len() && mono(ids[k]) {
                k += 1;
            }
            let stretch = &ids[start..k];
            let ink: Vec<&TextRun> = stretch
                .iter()
                .filter(|&&i| inked(i))
                .map(|&i| &texts[i as usize])
                .collect();
            let (Some(first), Some(last)) = (ink.first(), ink.last()) else {
                continue;
            };
            let text: String = stretch
                .iter()
                .map(|&i| texts[i as usize].text.as_str())
                .collect();
            let (c0, c1) = (
                first.x,
                ink.iter().map(|r| r.x + r.w).fold(f32::MIN, f32::max),
            );
            // The nearest text of another face before and after the stretch.
            let before = ids[..start].last().map(|&i| (&texts[i as usize], *first));
            let after = ids.get(k).map(|&i| (&texts[i as usize], *last));
            let near = [before, after].into_iter().flatten().any(|(t, code)| {
                let size = t.size.max(1.0);
                let gap = (t.x - c1).max(c0 - (t.x + t.w));
                code.size <= t.size * (1.0 + CODE_SIZE_TIE)
                    && (code.y - t.y).abs() <= CODE_SIZE_TIE * size
                    && gap <= SPAN_GAP * size
            });
            if near && !mostly_figures(&text) {
                for &i in stretch {
                    out[i as usize] = true;
                }
            }
        }
    }
    out
}

/// For each run of the page of `texts`, by id, whether it is code that no pair or table rule
/// reads, by the page's one judgement of its face (`face`, see [`judged`]; its ids are the ids
/// of `texts`, which may stand in any order):
///
/// - on a page of any use, the runs of a listing that goes on over a page break as code;
/// - on a page whose face is code, the runs of its listings and of its lines all in the face
///   that are not set as data; on an unsure page, the runs of its lines all in the face;
/// - on a page whose face is code or unsure, every run of a line on which a run of the face
///   stands inside running text (a code span, see [`spans_of`]): the line holds code, and a
///   pair or a row read in it would part the code.
///
/// A run of the face a cell gap from the text of its line is no code here (a value of a form,
/// a cell of a table), nor are lines set as data (rows of columns, amounts flush right). No
/// run of a line that stands in a grid of drawn lines (`grids`, the frames of the page's grids
/// of two cells or more) is code here: the grid is structure the page states, its text is the
/// text of its cells, and a line of it taken away would leave a row empty.
pub fn code_text(face: Option<&PageFace>, texts: &[TextRun], grids: &[crate::Bounds]) -> Vec<bool> {
    let mut out = vec![false; texts.len()];
    let Some(face) = face else {
        return out;
    };
    for &i in face.blocks.iter().chain(&face.plain).flatten() {
        if let Some(slot) = out.get_mut(i as usize) {
            *slot = true;
        }
    }
    if face.face != Face::Data {
        let lines: std::collections::HashSet<u32> = spans_of(texts)
            .iter()
            .zip(texts)
            .filter(|(near, _)| **near == Some(true))
            .map(|(_, r)| r.line)
            .collect();
        if !lines.is_empty() {
            for (slot, r) in out.iter_mut().zip(texts) {
                *slot |= lines.contains(&r.line);
            }
        }
    }
    let gridded = lines_in(texts, &out, grids);
    if !gridded.is_empty() {
        for (slot, r) in out.iter_mut().zip(texts) {
            if gridded.contains(&r.line) {
                *slot = false;
            }
        }
    }
    out
}

/// The line numbers of the runs of `texts` marked in `marked` whose middle stands in one of
/// the frames `grids`. The marked runs are put in order of their middle's height once, and
/// each frame looks up those in its height: the work is the frames and the marked runs that
/// stand in them, not every run against every frame.
fn lines_in(
    texts: &[TextRun],
    marked: &[bool],
    grids: &[crate::Bounds],
) -> std::collections::HashSet<u32> {
    let mut found = std::collections::HashSet::new();
    if grids.is_empty() {
        return found;
    }
    let middle = |r: &TextRun| (r.x + r.w / 2.0, r.y + r.h / 2.0);
    let mut at: Vec<(f32, f32, u32)> = texts
        .iter()
        .zip(marked)
        .filter(|(_, m)| **m)
        .map(|(r, _)| {
            let (x, y) = middle(r);
            (y, x, r.line)
        })
        .filter(|(y, x, _)| y.is_finite() && x.is_finite())
        .collect();
    at.sort_by(|a, b| a.0.total_cmp(&b.0));
    work::add(at.len() as u64 + grids.len() as u64);
    for g in grids {
        let lo = at.partition_point(|p| p.0 < g.y0.min(g.y1));
        let hi = at.partition_point(|p| p.0 <= g.y0.max(g.y1));
        work::add(hi.saturating_sub(lo) as u64);
        for &(_, x, line) in at.get(lo..hi).unwrap_or(&[]) {
            if x >= g.x0.min(g.x1) && x <= g.x0.max(g.x1) {
                found.insert(line);
            }
        }
    }
    found
}

/// The size most ink characters of `runs` are set in, to a tenth of a point, if any has ink.
fn body_size<'a>(runs: impl Iterator<Item = &'a TextRun>) -> Option<f32> {
    let mut by: HashMap<i64, usize> = HashMap::new();
    for r in runs {
        let n = ink(&r.text);
        if n > 0 {
            *by.entry((r.size * 10.0).round() as i64).or_default() += n;
        }
    }
    by.into_iter()
        // `Reverse`, not a negation: a negative or infinite size has the least tenth of a
        // point, which a negation would overflow.
        .max_by_key(|&(size, n)| (n, std::cmp::Reverse(size)))
        .map(|(size, _)| size as f32 / 10.0)
}

/// The mark of a run kept as laid out on an unsure page (see [`block_of_runs`]): its run of
/// lines' index plus this.
pub const PLAIN: u32 = 1 << 30;

/// The block of each run of a page of `runs` runs, by its id, by the page's one judgement of
/// its face (`face`, see [`judged`]): the index of its preformatted block; on an unsure page,
/// for a run of a line all in the face kept as laid out, [`PLAIN`] plus the index of its run
/// of lines; `u32::MAX` for a run in neither. Each block and each run of lines is kept whole:
/// no cut parts it and no text rule reads it.
pub fn block_of_runs(face: Option<&PageFace>, runs: usize) -> Vec<u32> {
    let mut of = vec![u32::MAX; runs];
    let Some(face) = face else {
        return of;
    };
    let marked = face
        .blocks
        .iter()
        .enumerate()
        .map(|(k, b)| (k as u32, b))
        .chain(
            face.plain
                .iter()
                .enumerate()
                .map(|(k, b)| (PLAIN + k as u32, b)),
        );
    for (mark, b) in marked {
        for &i in b {
            if let Some(slot) = of.get_mut(i as usize) {
                *slot = mark;
            }
        }
    }
    of
}

/// The most blanks one stretch of white space in a line of a block is written as, before its
/// first piece or between two pieces: 256 characters. Code is indented a few levels of two to
/// eight characters, and a line of code is rarely more than 120 characters wide; a piece that
/// stands further right than that is a place the page draws, not an indent, and blanks for it
/// would make the block grow with the width of the page instead of with its text.
pub const MAX_PAD: usize = 256;

/// The lines of a preformatted block as written: each line's text with the white space at
/// its start and between its runs in characters of the face, counted from the block's left
/// edge, at most [`MAX_PAD`] blanks each. A run in another face in a line is put at its place
/// in the same way. Where a step between two lines is a blank line (see [`BLANK_STEP`]), one
/// empty line stands. `ids` are the block's runs in reading order.
pub fn block_text(texts: &[TextRun], ids: &[u32]) -> Vec<String> {
    block_lines(texts, ids)
        .into_iter()
        .map(|pieces| {
            let mut out = String::new();
            for (blanks, text) in pieces {
                out.extend(std::iter::repeat_n(' ', blanks));
                out.push_str(text);
            }
            out
        })
        .collect()
}

/// The bytes of the lines of [`block_text`] joined by line breaks, without building them: what
/// the host charges against its bound of text before it builds the block.
pub fn block_size(texts: &[TextRun], ids: &[u32]) -> usize {
    let lines = block_lines(texts, ids);
    let breaks = lines.len().saturating_sub(1);
    lines
        .iter()
        .flatten()
        .map(|(blanks, text)| blanks + text.len())
        .sum::<usize>()
        + breaks
}

/// The lines of [`block_text`], each as its pieces: the blanks before a piece and its text.
fn block_lines<'t>(texts: &'t [TextRun], ids: &[u32]) -> Vec<Vec<(usize, &'t str)>> {
    let lines: Vec<Line> = lines_of(texts, ids, None)
        .into_iter()
        .filter(|l| l.inked)
        .collect();
    let mut advances: Vec<f32> = lines.iter().filter_map(|l| l.advance).collect();
    advances.sort_by(f32::total_cmp);
    let each = advances.get(advances.len() / 2).copied().unwrap_or(0.0);
    let mut steps: Vec<f32> = lines.windows(2).map(|w| w[0].y - w[1].y).collect();
    steps.sort_by(f32::total_cmp);
    let pitch = steps.get(steps.len() / 2).copied().unwrap_or(0.0);
    let left = lines.iter().map(|l| l.start).fold(f32::MAX, f32::min);
    let col = |x: f32| -> usize {
        if each > 0.0 {
            ((x - left) / each).round().max(0.0) as usize
        } else {
            0
        }
    };
    let mut out: Vec<Vec<(usize, &str)>> = Vec::with_capacity(lines.len());
    for (k, l) in lines.iter().enumerate() {
        if k > 0 && pitch > 0.0 && lines[k - 1].y - l.y > BLANK_STEP * pitch {
            out.push(Vec::new());
        }
        out.push(line_pieces(texts, l, each, &col));
    }
    out
}

/// The pieces of one line of a block: its runs at their columns (see [`block_text`]), each
/// with the blanks before it.
fn line_pieces<'t>(
    texts: &'t [TextRun],
    l: &Line,
    each: f32,
    col: &dyn Fn(f32) -> usize,
) -> Vec<(usize, &'t str)> {
    let mut runs: Vec<&TextRun> = l
        .ids
        .iter()
        .filter_map(|&i| texts.get(i as usize))
        .collect();
    runs.sort_by(|a, b| a.x.total_cmp(&b.x));
    let mut out = Vec::with_capacity(runs.len());
    let mut at = 0usize;
    for r in runs {
        let Some((start, _)) = ink_span(r, Some(each)) else {
            continue;
        };
        let text = r.text.trim();
        let want = col(start);
        let mut blanks = 0;
        if want > at {
            blanks = (want - at).min(MAX_PAD);
            at = want;
        } else if !out.is_empty() && r.text.starts_with(' ') {
            blanks = 1;
            at += 1;
        }
        out.push((blanks, text));
        at += text.chars().count();
    }
    out
}
