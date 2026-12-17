// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The lines of the cells of one table row. A cell's lines stay lines
//! of their own unless there is positive evidence that a line wraps into the next: then they are
//! joined, as one text. A timetable's stop cell lists the departure's stop over the arrival's,
//! beside a time cell with the departure's time over the arrival's: read with spaces, the two
//! stops make one long name and the times lose their stops; kept as lines, each stop stays on
//! the line of its time. A line break inside a wrapped sentence costs a reader nothing; a space
//! between two values loses which value is which. So only a wrap joins.
//!
//! A writer breaks a line early only to start a new value, and text that runs on goes on in a
//! small letter or after a hyphen. So a line wraps when it is full (the next line's first word
//! would not have fit after it within its column) and the text goes on (a hyphen at its end, a
//! small letter at the start of the next). A link or a URL that goes on across the line end
//! wraps too: one target is one text.
//!
//! A cell whose first line stands where a line of another cell of its row starts after a kept
//! break keeps that place: a value on the second line of a row of two-line cells stands after an
//! empty first line, so it stays with the second line of the cells beside it (a platform of the
//! arrival, never shifted onto the departure).
//!
//! One rule for every table of a page, given by the tag tree, read from drawn rules or from lines
//! without rules: the reader asks [`cell_lines`] for each row before it writes it. No row is
//! parted into rows; no value moves to another row.

use crate::line::LineRun;
use crate::segment::drawn::Line;

/// A line of one cell stands on a line of another when their baselines are at most this share
/// of the larger size apart: half a line, so no line can stand on two.
const PAIR_NEAR: f32 = 0.5;

/// A word space is about this share of the size of its text.
const SPACE: f32 = 0.25;

/// Two runs of a line with at most this share of their size between them are one word.
const TOUCH: f32 = 0.15;

/// How a link goes on from the last run of a line to the first run of the next, as the reader
/// knows it (the engine's lines know no links).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunsOn {
    /// No link holds both runs.
    Apart,
    /// One link holds both, its text in words: the lines join with a space.
    Words,
    /// One link holds both and its text is its address going on: the lines join with nothing
    /// between them.
    Address,
}

/// How a line of a cell meets the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Meets {
    /// The next line stays a line of its own.
    Break,
    /// The line wraps: the next goes on after a space (or right after a hyphen of a word).
    Wrap,
    /// A link holds both lines, its text in words: the next goes on after a space.
    Tied,
    /// A word goes on: the line is full and ends in a hyphen after a letter, and the next opens
    /// with a letter. Half a word is no value, whatever the lines beside it do.
    Word,
    /// An address goes on: the next goes on with nothing between them.
    Glue,
}

/// One line of a cell: its baseline, its larger size, where its ink ends, its text, the width
/// of its first word, and its first and last run with text (by their place in the cell).
#[derive(Debug, Clone)]
struct CellLine {
    y: f32,
    size: f32,
    x1: f32,
    text: String,
    first_word: f32,
    first: usize,
    last: usize,
}

/// The lines of the runs of one cell, in the order of the runs, and for each run the index of
/// its line. A line is a stretch of runs on one line of the page (`page` and `line`), as the
/// reader joins them: a run of white space goes with the line before it.
fn lines_of<R: LineRun>(runs: &[R]) -> (Vec<CellLine>, Vec<usize>) {
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut of_run = Vec::with_capacity(runs.len());
    let mut at: Option<(u32, u32)> = None;
    for (i, r) in runs.iter().enumerate() {
        if !r.text().trim().is_empty() {
            if at != Some((r.page(), r.line())) {
                groups.push(Vec::new());
                at = Some((r.page(), r.line()));
            }
            if let Some(g) = groups.last_mut() {
                g.push(i);
            }
        }
        of_run.push(groups.len().saturating_sub(1));
    }
    let lines = groups
        .iter()
        .map(|g| {
            let mut by_x = g.clone();
            by_x.sort_by(|&a, &b| runs[a].x().total_cmp(&runs[b].x()));
            let size = g.iter().map(|&i| runs[i].size()).fold(1.0, f32::max);
            // The text of the line, a space between runs that stand apart; the width of its
            // first word, which may go on over runs that touch.
            let mut text = String::new();
            let mut first_word = 0.0f32;
            let mut in_word = true;
            let mut end = f32::MIN;
            for &i in &by_x {
                let r = &runs[i];
                let t = r.text();
                let apart = end > f32::MIN && r.x() - end > TOUCH * size;
                if apart && !text.ends_with(char::is_whitespace) {
                    text.push(' ');
                }
                if in_word {
                    let lead = if text.is_empty() { t.trim_start() } else { t };
                    if apart || lead.starts_with(char::is_whitespace) {
                        in_word = false;
                    } else {
                        let chars = lead.chars().count().max(1) as f32;
                        let word = lead.chars().take_while(|c| !c.is_whitespace()).count() as f32;
                        if text.is_empty() {
                            first_word = r.w() * word / chars;
                        } else {
                            first_word = r.x() - runs[by_x[0]].x() + r.w() * word / chars;
                        }
                        in_word = word == chars;
                    }
                }
                text.push_str(if text.is_empty() { t.trim_start() } else { t });
                end = end.max(r.x() + r.w());
            }
            CellLine {
                y: runs[g[0]].y(),
                size,
                x1: end,
                text: text.trim_end().to_string(),
                first_word,
                first: g[0],
                last: g[g.len() - 1],
            }
        })
        .collect();
    (lines, of_run)
}

/// Whether a word is an address with its scheme (`https://...`).
fn address(word: &str) -> bool {
    word.split_once("://")
        .is_some_and(|(scheme, rest)| !rest.is_empty() && scheme.chars().all(char::is_alphanumeric))
}

/// The marks of the path and the query of an address.
const ADDRESS_MARKS: [char; 9] = ['/', '-', '_', '?', '&', '=', '#', '%', '.'];

/// Whether `word`, the first word of a line under an address, goes on as the path of that
/// address: only characters an address may hold, no `@` (an e-mail address is a value of its
/// own) and no scheme (another address), a mark of a path at its start or inside it, and a
/// letter: a date, a phone number or an amount (`12.03.2020`, `030-123456`) is a value. A dot
/// or a comma at its end is the sentence's (`Tel.`), so a plain word is no path.
fn path_part(word: &str) -> bool {
    let allowed = |c: char| c.is_ascii_alphanumeric() || "-._~:/?#[]!$&'()*+,;=%".contains(c);
    let core = word.trim_end_matches(['.', ',', ';', ':', ')']);
    !word.is_empty()
        && word.chars().all(allowed)
        && !word.contains("://")
        && core.contains(ADDRESS_MARKS)
        && core.chars().any(|c| c.is_ascii_alphabetic())
}

/// How line `a` of a cell meets the next line `b`, by positive evidence only:
/// - a link holds the end of `a` and the start of `b` (`link`): one target is one text;
/// - `a` is full (the first word of `b` would not have fit after it within `limit`, where its
///   column ends) and the text goes on: `a` ends in an address and the first word of `b` goes on
///   as its path (see [`path_part`]; only that word is glued, the rest of `b` follows as it
///   stands), `a` ends in a hyphen, or `b` opens with a small letter.
///
/// A line with room left for the next word was ended by its writer: the next line is a value of
/// its own (a stop under a stop), whatever letter it opens with. A full line before a capital
/// stays a line too: that costs a reader a line break in a sentence, never a value.
fn meets(a: &CellLine, b: &CellLine, limit: f32, link: RunsOn) -> Meets {
    match link {
        RunsOn::Address => return Meets::Glue,
        RunsOn::Words => return Meets::Tied,
        RunsOn::Apart => {}
    }
    let full = a.x1 + SPACE * a.size + b.first_word > limit;
    if !full {
        return Meets::Break;
    }
    let last = a.text.split_whitespace().next_back().unwrap_or("");
    let next = b.text.split_whitespace().next().unwrap_or("");
    if address(last) && path_part(next) {
        return Meets::Glue;
    }
    let word = a
        .text
        .strip_suffix('-')
        .is_some_and(|rest| rest.ends_with(char::is_alphabetic))
        && b.text.starts_with(char::is_alphabetic);
    if word {
        return Meets::Word;
    }
    if a.text.ends_with('-') || b.text.starts_with(char::is_lowercase) {
        return Meets::Wrap;
    }
    Meets::Break
}

/// The empty lines before a cell `c` whose first line is `first`: the shown line its baseline
/// stands on in the other cells of its row (`several`: the cells of two lines or more), when
/// they say so clearly.
///
/// Each other cell with a later line on that baseline has a say: the number of breaks it keeps
/// over that line when the line starts after a kept break, or none when its lines are joined
/// across the baseline (it shows no line there). The value takes a place only when more than
/// half of those cells name the same one. When they disagree (a note at a closer line step, a
/// join in one cell over the line) there is no clear place, and the value stands in its cell
/// without one: empty lines that follow one cell would put it off the line of the others.
fn lead_of(
    first: &CellLine,
    c: usize,
    several: &[usize],
    lined: &[(Vec<CellLine>, Vec<usize>)],
    ends: &[Vec<Meets>],
) -> usize {
    let mut says: Vec<Option<usize>> = Vec::new();
    for &g in several {
        if g == c {
            continue;
        }
        let lines = &lined[g].0;
        let on = lines
            .iter()
            .position(|l| (l.y - first.y).abs() <= PAIR_NEAR * first.size.max(l.size));
        match on {
            Some(k) if k > 0 && ends[g][k - 1] == Meets::Break => says.push(Some(
                ends[g][..k].iter().filter(|m| **m == Meets::Break).count(),
            )),
            Some(k) if k > 0 => says.push(None),
            _ => {}
        }
    }
    says.iter()
        .flatten()
        .copied()
        .find(|n| 2 * says.iter().filter(|s| **s == Some(*n)).count() > says.len())
        .unwrap_or(0)
}

/// How one cell of a row is written (see [`cell_lines`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CellLines {
    /// Empty lines before its first line: the kept lines of the row over it.
    pub lead: usize,
    /// The runs (by their place in the cell's runs) that start a line after a line break; every
    /// other line goes on the line before it.
    pub broken: Vec<usize>,
    /// The runs that start a line going on right after the line before it, with no space: an
    /// address that runs on.
    pub glued: Vec<usize>,
    /// Empty lines between two lines of the cell: each run (by its place in the cell's runs)
    /// that starts a line after a break, with the count of empty lines before it (see
    /// [`slot_lines`]).
    pub gaps: Vec<(usize, usize)>,
}

/// Whether a refused table candidate is kept as laid out, by its own rows (`candidate_rows`:
/// for each row band, the filled cells of the band, as [`cell_lines`] writes them): a band
/// holds a cell of several kept lines beside a cell of one. Read as text, the lines of such
/// cells are interleaved: the first line of the tall cell, then the short cells, then the rest
/// of the tall cell. Kept as laid out, each cell stands in its column. The lines counted are
/// the kept ones (a line break, or a line glued on), not the lines on the page: a paragraph
/// that wraps in its column joins its lines and is one line, so prose beside a box keeps its
/// paragraphs. A candidate whose cells all keep one line, or whose bands hold one cell each,
/// reads as text without loss.
pub fn kept_as_laid_out(candidate_rows: &[Vec<CellLines>]) -> bool {
    let kept = |c: &CellLines| 1 + c.broken.len() + c.glued.len();
    candidate_rows
        .iter()
        .any(|row| row.iter().any(|c| kept(c) >= 2) && row.iter().any(|c| kept(c) == 1))
}

/// The stacks of a band of lines (`band`: its runs, by their place in `runs`), the cells of a
/// band without dividers as they stand on the page: each stack its runs, top to bottom and
/// left to right. A line's runs make pieces where they stand
/// [`crate::extract::spatial::SPATIAL_PIECE_GAP`] character advances or more apart (the pieces
/// of the text kept as laid out, so the cells are what that output shows; the advance is the
/// median over the band's runs). A piece goes on the stack of the piece over it on the line
/// before when that piece is the only one over it and stands over no other piece of its line;
/// else it starts a stack. The order is the order the stacks start in. Runs off the line's
/// axis and runs without text are left out.
pub fn stacks<R: LineRun>(runs: &[R], band: &[usize]) -> Vec<Vec<usize>> {
    let inked: Vec<usize> = band
        .iter()
        .copied()
        .filter(|&i| {
            runs.get(i)
                .is_some_and(|r| !r.text().trim().is_empty() && !r.off_axis())
        })
        .collect();
    let mut advances: Vec<f32> = inked
        .iter()
        .map(|&i| runs[i].w() / runs[i].text().chars().count().max(1) as f32)
        .filter(|a| a.is_finite() && *a > 0.0)
        .collect();
    advances.sort_by(f32::total_cmp);
    let Some(&adv) = advances.get(advances.len() / 2) else {
        return Vec::new();
    };
    let gap = crate::extract::spatial::SPATIAL_PIECE_GAP * adv;
    // The lines, top to bottom, each its runs.
    let mut by_line: Vec<((u32, u32), f32, Vec<usize>)> = Vec::new();
    for &i in &inked {
        let r = &runs[i];
        let key = (r.page(), r.line());
        match by_line.iter_mut().find(|l| l.0 == key) {
            Some(l) => {
                l.1 = l.1.max(r.y());
                l.2.push(i);
            }
            None => by_line.push((key, r.y(), vec![i])),
        }
    }
    by_line.sort_by(|a, b| a.0.0.cmp(&b.0.0).then(b.1.total_cmp(&a.1)));
    let over = |a: (f32, f32), b: (f32, f32)| a.0 < b.1 && b.0 < a.1;
    let mut out: Vec<Vec<usize>> = Vec::new();
    // The pieces of the line before: their x range and their stack.
    let mut open: Vec<((f32, f32), usize)> = Vec::new();
    for (_, _, mut ids) in by_line {
        ids.sort_by(|&a, &b| runs[a].x().total_cmp(&runs[b].x()));
        let mut pieces: Vec<((f32, f32), Vec<usize>)> = Vec::new();
        for i in ids {
            let (x0, x1) = (runs[i].x(), runs[i].x() + runs[i].w().max(0.0));
            match pieces.last_mut() {
                Some((p, members)) if x0 - p.1 < gap => {
                    p.1 = p.1.max(x1);
                    members.push(i);
                }
                _ => pieces.push(((x0, x1), vec![i])),
            }
        }
        let mut next = Vec::with_capacity(pieces.len());
        for (at, members) in &pieces {
            let mut above = open.iter().filter(|(o, _)| over(*o, *at));
            let goes_on = match (above.next(), above.next()) {
                (Some(&(o, s)), None)
                    if pieces.iter().filter(|(q, _)| over(o, *q)).count() == 1 =>
                {
                    Some(s)
                }
                _ => None,
            };
            let s = goes_on.unwrap_or_else(|| {
                out.push(Vec::new());
                out.len() - 1
            });
            out[s].extend(members);
            next.push((*at, s));
        }
        open = next;
    }
    out
}

/// The bands of a grid's text (`ids`: its runs, by their place in `runs`) between drawn rules
/// that run across the text next to them (`hs`: the page's horizontal lines, joined): each band
/// the place of its bottom rule and its runs, top to bottom. A rule runs across where no line of
/// text stands on both sides of it (a run stands where the middle of its height is) and it
/// reaches over the ink of the nearest line above it and the nearest line below it, within one
/// character advance (the median over the text) at each end. A rule that parts the cells of a
/// header of several lines (under the first line of a title over two columns) leaves a
/// title of the header beside it, so the lines next to it reach past its ends, and it parts no
/// band. Runs off the line's axis and runs without text are placed only by their middle.
pub fn ruled_bands<R: LineRun>(runs: &[R], ids: &[usize], hs: &[Line]) -> Vec<(f32, Vec<usize>)> {
    let middle = |i: usize| runs[i].y() + runs[i].h().max(0.0) / 2.0;
    let inked: Vec<usize> = ids
        .iter()
        .copied()
        .filter(|&i| {
            runs.get(i)
                .is_some_and(|r| !r.text().trim().is_empty() && !r.off_axis())
        })
        .collect();
    let mut advances: Vec<f32> = inked
        .iter()
        .map(|&i| runs[i].w() / runs[i].text().chars().count().max(1) as f32)
        .filter(|a| a.is_finite() && *a > 0.0)
        .collect();
    advances.sort_by(f32::total_cmp);
    let Some(&adv) = advances.get(advances.len() / 2) else {
        return Vec::new();
    };
    // The lines of text: the middles of their runs, low and high, and the ends of their ink.
    let mut at_line: std::collections::HashMap<(u32, u32), usize> =
        std::collections::HashMap::new();
    let mut lines: Vec<[f32; 4]> = Vec::new();
    for &i in &inked {
        let r = &runs[i];
        let (m, x0, x1) = (middle(i), r.x(), r.x() + r.w().max(0.0));
        let k = *at_line.entry((r.page(), r.line())).or_insert_with(|| {
            lines.push([m, m, x0, x1]);
            lines.len() - 1
        });
        let l = &mut lines[k];
        *l = [l[0].min(m), l[1].max(m), l[2].min(x0), l[3].max(x1)];
    }
    let (Some(low), Some(high)) = (
        lines.iter().map(|l| l[0]).min_by(f32::total_cmp),
        lines.iter().map(|l| l[1]).max_by(f32::total_cmp),
    ) else {
        return Vec::new();
    };
    let mut across: Vec<f32> = hs
        .iter()
        .filter(|h| h.at > low && h.at < high)
        .filter(|h| {
            if lines.iter().any(|l| l[0] < h.at && l[1] > h.at) {
                return false;
            }
            let reaches = |l: &[f32; 4]| h.from <= l[2] + adv && h.to >= l[3] - adv;
            let above = lines
                .iter()
                .filter(|l| l[0] > h.at)
                .min_by(|a, b| a[0].total_cmp(&b[0]));
            let below = lines
                .iter()
                .filter(|l| l[1] < h.at)
                .max_by(|a, b| a[1].total_cmp(&b[1]));
            above.is_some_and(reaches) && below.is_some_and(reaches)
        })
        .map(|h| h.at)
        .collect();
    across.sort_by(|a, b| b.total_cmp(a));
    across.dedup();
    let has_ink = |i: usize| !runs[i].text().trim().is_empty() && !runs[i].off_axis();
    let mut bands = Vec::new();
    for pair in across.windows(2) {
        let (top, bottom) = (pair[0], pair[1]);
        let band: Vec<usize> = ids
            .iter()
            .copied()
            .filter(|&i| runs.get(i).is_some() && middle(i) < top && middle(i) > bottom)
            .collect();
        if band.iter().any(|&i| has_ink(i)) {
            bands.push((bottom, band));
        }
    }
    bands
}

/// Whether the stacks of a band (see [`stacks`]) read as prose, not as titles: the stacks that
/// read as prose hold most of the band's text (more than half of its characters). A stack reads
/// as prose when its lines run on like prose (the run-on rule of tables without rules,
/// `banded::run_on_rows`, the stack's lines a column) or a sentence ends inside it with more
/// text after it (see `grid::sentence_inside`). An item of a statement, a mark beside its
/// sentences, is prose; a row of titles or box labels in which some labels wrap beside short
/// ones is not. (The length rule of tables without rules is not asked: box labels of a form are
/// long and still titles.)
pub fn stacks_read_as_prose<R: LineRun>(runs: &[R], band: &[usize]) -> bool {
    let lines_of = |stack: &[usize]| -> Vec<String> {
        let mut lines: Vec<((u32, u32), Vec<usize>)> = Vec::new();
        for &i in stack {
            let key = (runs[i].page(), runs[i].line());
            match lines.iter_mut().find(|l| l.0 == key) {
                Some(l) => l.1.push(i),
                None => lines.push((key, vec![i])),
            }
        }
        lines
            .iter()
            .map(|(_, ids)| crate::extract::pairs::words(runs, ids))
            .collect()
    };
    let stacks: Vec<Vec<String>> = stacks(runs, band).iter().map(|s| lines_of(s)).collect();
    let whole: Vec<String> = stacks.iter().map(|lines| lines.join(" ")).collect();
    let runs_on = |lines: &[String]| {
        let column: Vec<Vec<String>> = lines.iter().map(|l| vec![l.clone()]).collect();
        !super::banded::run_on_rows(&column).is_empty()
    };
    let chars = |t: &str| t.chars().filter(|c| !c.is_whitespace()).count();
    let all: usize = whole.iter().map(|t| chars(t)).sum();
    let prose: usize = stacks
        .iter()
        .zip(&whole)
        .filter(|(lines, t)| runs_on(lines) || super::grid::sentence_inside(t))
        .map(|(_, t)| chars(t))
        .sum();
    2 * prose > all
}

/// The cells of a band without dividers (see [`stacks`]) as [`cell_lines`] writes them, each
/// within the right edge of its stack: the evidence of [`kept_as_laid_out`] for a band whose
/// cells only the layout shows.
pub fn stacked_cells<R: LineRun>(runs: &[R], band: &[usize]) -> Vec<CellLines> {
    let stacks: Vec<Vec<&R>> = stacks(runs, band)
        .into_iter()
        .map(|s| s.into_iter().map(|i| &runs[i]).collect())
        .collect();
    let limits: Vec<f32> = stacks
        .iter()
        .map(|s| {
            s.iter()
                .map(|r| r.x() + r.w().max(0.0))
                .fold(f32::MIN, f32::max)
        })
        .collect();
    let cells: Vec<&[&R]> = stacks.iter().map(Vec::as_slice).collect();
    cell_lines(&cells, &limits, &|_, _| RunsOn::Apart)
}

/// How the cells of a drawn row kept whole for want of evidence (see `ruled::anchor_rows`) are
/// written: by the row's line slots, or `None` when a run cannot be set on one slot for sure.
///
/// The runs on the base line make the slots, taken by baseline from the top (so the order of
/// the input does not matter): a run joins the open slot when its baseline lies within
/// [`SLOT_NEAR`] of the larger size of the two of the slot's median baseline, else it opens the
/// next. A raised or lowered run (a footnote reference) takes the slot of the base run before it
/// in its cell (or after it, when it comes first) and never opens one. Each run must then lie
/// within that window of its own slot's median and of no other; a run that lies near two
/// slots or none, a cell whose runs do not go down the slots in order, or a raised run without
/// a base run in its cell leaves the row unsure (`None`): the caller keeps it as laid out with a
/// note instead, so no value can land on another record's line.
///
/// Every line of a cell is a line of its own, and each cell keeps an empty line for each slot
/// it leaves empty before its first line and between two of its lines: a value on the second
/// line keeps an empty first line, never moving up beside the first record. Empty slots after a
/// cell's last line are not written.
pub fn slot_lines<R: LineRun>(cells: &[&[R]]) -> Option<Vec<CellLines>> {
    use crate::input::Shift;
    let near = |a: f32, b: f32| SLOT_NEAR * a.max(b);
    // The runs with text on the base line, from the top: (baseline, size, cell, place).
    let mut base: Vec<(f32, f32, usize, usize)> = cells
        .iter()
        .enumerate()
        .flat_map(|(c, cell)| {
            cell.iter()
                .enumerate()
                .filter(|(_, r)| !r.text().trim().is_empty() && r.shift() == Shift::Base)
                .map(move |(k, r)| (r.y(), r.size().max(1.0), c, k))
        })
        .collect();
    base.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.2.cmp(&b.2)).then(a.3.cmp(&b.3)));
    // The slots: their baselines and the largest size on each.
    let mut slots: Vec<(Vec<f32>, f32)> = Vec::new();
    let median = |ys: &[f32]| -> f32 {
        let mut v = ys.to_vec();
        v.sort_by(f32::total_cmp);
        let m = v.len() / 2;
        if v.len() % 2 == 1 {
            v[m]
        } else {
            (v[m - 1] + v[m]) / 2.0
        }
    };
    let mut slot: Vec<Vec<Option<usize>>> = cells.iter().map(|c| vec![None; c.len()]).collect();
    for &(y, size, c, k) in &base {
        let joins = slots
            .last()
            .is_some_and(|(ys, big)| (median(ys) - y).abs() <= near(size, *big));
        if !joins {
            slots.push((Vec::new(), size));
        }
        let last = slots.last_mut()?;
        last.0.push(y);
        last.1 = last.1.max(size);
        slot[c][k] = Some(slots.len() - 1);
    }
    // Each base run lies near its own slot's median and no other.
    let medians: Vec<(f32, f32)> = slots.iter().map(|(ys, big)| (median(ys), *big)).collect();
    for &(y, size, c, k) in &base {
        let own = slot[c][k]?;
        let mut hits = medians
            .iter()
            .enumerate()
            .filter(|(_, (m, big))| (m - y).abs() <= near(size, *big));
        if hits.next().map(|h| h.0) != Some(own) || hits.next().is_some() {
            return None;
        }
    }
    // A raised or lowered run takes the slot of the base run before it in its cell, or after it.
    for (c, cell) in cells.iter().enumerate() {
        for (k, r) in cell.iter().enumerate() {
            if r.text().trim().is_empty() || r.shift() == Shift::Base {
                continue;
            }
            let before = (0..k)
                .rev()
                .find_map(|j| slot[c][j].filter(|_| cell[j].shift() == Shift::Base));
            let after = (k + 1..cell.len())
                .find_map(|j| slot[c][j].filter(|_| cell[j].shift() == Shift::Base));
            slot[c][k] = Some(before.or(after)?);
        }
    }
    let mut out = Vec::with_capacity(cells.len());
    for of in &slot {
        let mut lines = CellLines::default();
        let mut prev: Option<usize> = None;
        for (k, s) in of.iter().enumerate() {
            let Some(s) = *s else {
                continue;
            };
            match prev {
                None => lines.lead = s,
                // The runs of a cell go down the slots in order, or the row is unsure.
                Some(p) if s < p => return None,
                Some(p) if s > p => {
                    lines.broken.push(k);
                    if s > p + 1 {
                        lines.gaps.push((k, s - p - 1));
                    }
                }
                Some(_) => {}
            }
            prev = Some(s);
        }
        out.push(lines);
    }
    Some(out)
}

/// Two baselines stand on one line slot when they lie at most this share of the larger size of
/// the two apart: the share the ruled reader's band lines use (`ruled::anchor_rows`), so a slot
/// is a line of the band as the cut would see it. Less than half a line, so two lines set solid
/// never share a slot; more than the jitter of one line's runs.
pub const SLOT_NEAR: f32 = 0.3;

/// How the cells of one table row (each its runs, in reading order) are written: each cell's
/// lines stay lines of their own unless one wraps into the next (see [`meets`]; `limits` holds
/// where each cell's column ends, `link` how a link goes on from one run of a cell to another).
///
/// A line that starts where another cell of the row starts a kept line stays a line, so the
/// lines of the row's cells stay side by side. A link or an address that goes on is never cut.
///
/// A cell whose first line stands on a later line of other cells of its row begins with an
/// empty line for each break they keep over it, when they agree on that number (see
/// [`lead_of`]): a one-line value on the second line of a row of two-line cells keeps its line.
/// The lines counted are the ones shown, so a wrap over the value's line moves nothing; and a
/// value beside a line in the middle of a wrapped text has no line to keep.
pub fn cell_lines<R: LineRun>(
    cells: &[&[R]],
    limits: &[f32],
    link: &dyn Fn(&R, &R) -> RunsOn,
) -> Vec<CellLines> {
    let lined: Vec<(Vec<CellLine>, Vec<usize>)> = cells.iter().map(|c| lines_of(c)).collect();
    // For each cell, how each of its lines meets the next, by the cell's own evidence.
    let mut ends: Vec<Vec<Meets>> = lined
        .iter()
        .enumerate()
        .map(|(c, (lines, _))| {
            let limit = limits.get(c).copied().unwrap_or(f32::MAX);
            lines
                .windows(2)
                .map(|w| {
                    let on = link(&cells[c][w[0].last], &cells[c][w[1].first]);
                    meets(&w[0], &w[1], limit, on)
                })
                .collect()
        })
        .collect();
    // The row's lines: the baselines a cell starts a kept line on, from the top. A line of
    // another cell that starts on one stays a line too, whatever its own evidence: in a narrow
    // column of values each line is full (`ab 08:15` over `an 09:40` beside a stop over a
    // stop), and a line kept beside a line joined would lose which value stands with which.
    let mut row_lines: Vec<(f32, f32)> = (0..cells.len())
        .flat_map(|c| {
            let lines = &lined[c].0;
            ends[c]
                .iter()
                .enumerate()
                .filter(|(_, m)| **m == Meets::Break)
                .map(move |(k, _)| (lines[k + 1].y, lines[k + 1].size))
        })
        .collect();
    row_lines.sort_by(|a, b| b.0.total_cmp(&a.0));
    if !row_lines.is_empty() {
        for (c, (lines, _)) in lined.iter().enumerate() {
            for k in 0..ends[c].len() {
                if ends[c][k] != Meets::Wrap {
                    continue;
                }
                let l = &lines[k + 1];
                let at = row_lines.partition_point(|r| r.0 > l.y);
                let on = |r: Option<&(f32, f32)>| {
                    r.is_some_and(|r| (r.0 - l.y).abs() <= PAIR_NEAR * r.1.max(l.size))
                };
                if on(row_lines.get(at)) || on(at.checked_sub(1).and_then(|i| row_lines.get(i))) {
                    ends[c][k] = Meets::Break;
                }
            }
        }
    }
    let several: Vec<usize> = (0..cells.len())
        .filter(|&c| lined[c].0.len() >= 2)
        .collect();
    (0..cells.len())
        .map(|c| {
            let (lines, of_run) = &lined[c];
            let Some(first) = lines.first() else {
                return CellLines::default();
            };
            let lead = lead_of(first, c, &several, &lined, &ends);
            let mut seen = vec![false; lines.len()];
            let mut broken = Vec::new();
            let mut glued = Vec::new();
            for (k, &l) in of_run.iter().enumerate() {
                if l > 0 && !seen[l] && lines[l].first == k {
                    match ends[c][l - 1] {
                        Meets::Break => broken.push(k),
                        Meets::Glue => glued.push(k),
                        Meets::Wrap | Meets::Tied | Meets::Word => {}
                    }
                    seen[l] = true;
                }
            }
            CellLines {
                lead,
                broken,
                glued,
                gaps: Vec::new(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{FontKind, Shift, TextRun};

    /// A run of 5 points a letter at size 10, its line told by its baseline.
    fn run(text: &str, x: f32, y: f32) -> TextRun {
        TextRun {
            text: text.into(),
            x,
            y,
            w: 5.0 * text.chars().count() as f32,
            h: 10.0,
            size: 10.0,
            bold: false,
            italic: false,
            font: 0,
            font_kind: FontKind::Proportional,
            color: None,
            shift: Shift::Base,
            line: (1000.0 - y) as u32,
            off_axis: false,
            gaps: Vec::new(),
        }
    }

    fn apart(_: &TextRun, _: &TextRun) -> RunsOn {
        RunsOn::Apart
    }

    /// Whether the runs of one band without dividers are kept as laid out, by their stacks.
    fn kept(runs: &[TextRun]) -> bool {
        let band: Vec<usize> = (0..runs.len()).collect();
        kept_as_laid_out(&[stacked_cells(runs, &band)])
    }

    /// Titles of two lines beside a title of one line, in one band without dividers: each
    /// title is a stack of its own, the tall ones keep their line breaks (the second line
    /// opens with a capital), so the band is kept as laid out. With every title on one line,
    /// or with the second lines taken away, nothing is kept: the evidence moves both ways.
    #[test]
    fn titles_of_two_lines_beside_one_line_are_kept_as_laid_out() {
        let tall = [
            run("Plim", 40.0, 700.0),
            run("Brack date", 120.0, 700.0),
            run("Gorm", 120.0, 690.0),
            run("Wex size", 220.0, 700.0),
            run("Tolt", 220.0, 690.0),
        ];
        assert!(kept(&tall));
        let flat = [
            run("Plim", 40.0, 700.0),
            run("Brack date Gorm", 120.0, 700.0),
            run("Wex size Tolt", 220.0, 700.0),
        ];
        assert!(!kept(&flat));
        assert!(!kept(&tall[..1]));
        // All titles of two lines: no title of one line beside them.
        let all_tall = [
            &tall[1..],
            &[run("Plim", 40.0, 700.0), run("Zarn", 40.0, 690.0)],
        ]
        .concat();
        assert!(!kept(&all_tall));
    }

    /// A paragraph that wraps in its column beside a box of one glyph: its lines are full and
    /// the next goes on with a small letter, so they join into one kept line and nothing is
    /// kept as laid out. The same lines with room left at their ends break, and are kept.
    #[test]
    fn prose_beside_a_box_keeps_its_paragraphs() {
        let prose = [
            run("X", 40.0, 700.0),
            run("Lorem ipsum dolor sit amet", 80.0, 700.0),
            run("consectetur adipiscing elit", 80.0, 690.0),
        ];
        assert!(!kept(&prose));
        let short = [
            run("X", 40.0, 700.0),
            run("Lorem ipsum", 80.0, 700.0),
            run("Consectetur adipiscing elit", 80.0, 690.0),
        ];
        assert!(kept(&short));
    }

    /// The stacks of a band: a piece goes on the stack over it only when it is the only piece
    /// under that one; two pieces under one piece start stacks of their own.
    #[test]
    fn a_stack_goes_on_under_one_piece_only() {
        let runs = [
            run("Plim plam", 40.0, 700.0),
            run("Gorm", 40.0, 690.0),
            run("Wex", 80.0, 690.0),
            run("Tolt", 40.0, 680.0),
        ];
        let band: Vec<usize> = (0..runs.len()).collect();
        assert_eq!(stacks(&runs, &band), vec![vec![0], vec![1, 3], vec![2]]);
    }

    /// A rule across the text parts bands; a rule under the first line of the titles over a
    /// few columns only, beside a title of one line that reaches past its ends, parts none; a
    /// rule that a line of text stands on both sides of parts none.
    #[test]
    fn ruled_bands_part_at_rules_across_the_text_only() {
        let line = |at: f32, from: f32, to: f32| Line { at, from, to };
        let mut runs = vec![
            run("Glorp the plim", 40.0, 720.0),
            run("Plim", 120.0, 700.0),
            run("Plom", 180.0, 700.0),
            run("Name of gorm", 40.0, 690.0),
            run("Kind", 120.0, 690.0),
            run("Kind", 180.0, 690.0),
            run("Zarn", 120.0, 650.0),
        ];
        let texts = |runs: &[TextRun], hs: &[Line]| -> Vec<Vec<String>> {
            let ids: Vec<usize> = (0..runs.len()).collect();
            ruled_bands(runs, &ids, hs)
                .iter()
                .map(|(_, b)| b.iter().map(|&i| runs[i].text.clone()).collect())
                .collect()
        };
        let across = [line(715.0, 30.0, 300.0), line(660.0, 30.0, 300.0)];
        let ids: Vec<usize> = (0..runs.len()).collect();
        let bands = ruled_bands(&runs, &ids, &across);
        assert_eq!(bands.len(), 1);
        assert_eq!(bands[0].0, 660.0);
        assert_eq!(
            texts(&runs, &across),
            [["Plim", "Plom", "Name of gorm", "Kind", "Kind"]]
        );
        // The rule under the first line of titles stops short of the title at the left.
        let short = [across[0], line(697.0, 110.0, 300.0), across[1]];
        assert_eq!(texts(&runs, &short).len(), 1);
        // Drawn over the whole width, it parts the titles.
        let whole = [across[0], line(697.0, 30.0, 300.0), across[1]];
        assert_eq!(texts(&runs, &whole).len(), 2);
        // A run of the line of the title at the left stands over that rule: it parts nothing.
        let mut tall = run("Credo", 240.0, 698.0);
        tall.line = runs[3].line;
        runs.push(tall);
        assert_eq!(texts(&runs, &whole).len(), 1);
    }

    fn of(cells: &[&[TextRun]], limits: &[f32]) -> Vec<(usize, Vec<usize>)> {
        cell_lines(cells, limits, &apart)
            .into_iter()
            .map(|c| (c.lead, c.broken))
            .collect()
    }

    /// A row written by its line slots: each cell keeps an empty line for a slot it leaves
    /// empty before its first line and between two of its lines; two runs on one slot are one
    /// line.
    #[test]
    fn slots_keep_empty_lines_before_and_between_lines() {
        let names = [
            run("Pin", 40.0, 100.0),
            run("Nail", 40.0, 88.0),
            run("Tack", 40.0, 76.0),
        ];
        let late = [run("8,00", 200.0, 88.0)];
        let holed = [run("7,00", 300.0, 100.0), run("9,00", 300.0, 76.0)];
        let one = [run("Lorem", 400.0, 100.0), run("ipsum", 430.0, 100.4)];
        let cells: [&[TextRun]; 4] = [&names, &late, &holed, &one];
        let got: Vec<Slotted> = slots_of(&cells);
        assert_eq!(
            got,
            [
                (0, vec![1, 2], vec![]),
                (1, vec![], vec![]),
                (0, vec![1], vec![(1, 1)]),
                (0, vec![], vec![]),
            ]
        );
    }

    /// A cell's lead, broken runs and gaps (see [`slot_lines`]).
    type Slotted = (usize, Vec<usize>, Vec<(usize, usize)>);

    /// The slots of the runs of `cells`, by cell, in [`slot_lines`]'s terms.
    fn slots_of(cells: &[&[TextRun]]) -> Vec<Slotted> {
        slot_lines(cells)
            .expect("sure slots")
            .into_iter()
            .map(|c| (c.lead, c.broken, c.gaps))
            .collect()
    }

    /// J1: a price 2.5 points under its line beside a sum 4.5 points under the first line, which
    /// opens a slot of its own. The price never moves to the sum's slot.
    #[test]
    fn a_run_keeps_the_slot_it_joined() {
        let names = [run("Pin", 40.0, 100.0), run("Nail", 40.0, 88.0)];
        let sum = [run("5,00", 300.0, 95.5)];
        let plain = [run("7,00", 200.0, 100.0), run("8,00", 200.0, 88.0)];
        let jittered = [run("7,00", 200.0, 97.5), run("8,00", 200.0, 88.0)];
        let a = slots_of(&[&names, &plain, &sum]);
        assert_eq!(a[1], (0, vec![1], vec![(1, 1)]));
        // With the jitter the price lies near the slot of the sum too: the row is unsure and
        // kept as laid out, or it reads as without the jitter; never with the price moved.
        if let Some(b) = slot_lines(&[&names[..], &jittered[..], &sum[..]]) {
            let b: Vec<Slotted> = b.into_iter().map(|c| (c.lead, c.broken, c.gaps)).collect();
            assert_eq!(a, b);
        }
    }

    /// A run of `text` in the size `size`, raised off its line when `raised`.
    fn sized(text: &str, x: f32, y: f32, size: f32, raised: bool) -> TextRun {
        let mut r = run(text, x, y);
        r.size = size;
        r.h = size;
        if raised {
            r.shift = Shift::Raised;
        }
        r
    }

    /// [`SLOT_NEAR`] moved both ways: two baselines 2.9 points apart in the size 10 share a
    /// slot, 3.1 points apart they do not (each then lies near its own slot only).
    #[test]
    fn two_baselines_share_a_slot_within_the_share_of_their_size() {
        assert_eq!(SLOT_NEAR, 0.3);
        let name = [run("Pin", 40.0, 100.0)];
        let near = [run("7,00", 200.0, 97.1)];
        let far = [run("7,00", 200.0, 96.9)];
        assert_eq!(
            slots_of(&[&name, &near]),
            [(0, vec![], vec![]), (0, vec![], vec![])]
        );
        assert_eq!(
            slots_of(&[&name, &far]),
            [(0, vec![], vec![]), (1, vec![], vec![])]
        );
    }

    /// U1: a footnote reference raised 2.5 points over a name takes the name's slot and opens
    /// none, so a price 1 point under the line stays on it, as without the reference.
    #[test]
    fn a_raised_run_takes_its_base_runs_slot() {
        let plain = [run("Pin", 40.0, 100.0), run("Nail", 40.0, 88.0)];
        let marked = [
            run("Pin", 40.0, 100.0),
            sized("1", 56.0, 102.5, 6.0, true),
            run("Nail", 40.0, 88.0),
        ];
        let price = [run("7,00", 200.0, 99.0), run("8,00", 200.0, 88.0)];
        let without = slots_of(&[&plain, &price]);
        let with = slots_of(&[&marked, &price]);
        assert_eq!(without[1], with[1]);
        assert_eq!(with[0], (0, vec![2], vec![]));
        // The same mark on the base line (not known as raised) is a run of its line too.
        let unknown = [
            run("Pin", 40.0, 100.0),
            sized("1", 56.0, 102.5, 6.0, false),
            run("Nail", 40.0, 88.0),
        ];
        assert_eq!(slots_of(&[&unknown, &price])[1], without[1]);
    }

    /// U2: the slots do not hang on the order of the input runs; a cell whose runs come bottom
    /// first cannot be written down its slots, so the row is unsure (`None`), never read with
    /// a value on another line.
    #[test]
    fn the_order_of_the_input_does_not_move_a_slot() {
        let names = [run("Pin", 40.0, 100.0), run("Nail", 40.0, 88.0)];
        let down = [run("7,00", 200.0, 100.0), run("8,00", 200.0, 88.0)];
        let up = [run("8,00", 200.0, 88.0), run("7,00", 200.0, 100.0)];
        assert_eq!(slots_of(&[&names, &down])[1], (0, vec![1], vec![]));
        assert!(slot_lines(&[&names[..], &up[..]]).is_none());
        // The slots of the names are the same whatever order the cells come in.
        let a = slots_of(&[&names, &down]);
        let b = slots_of(&[&down, &names]);
        assert_eq!(a[0], b[1]);
    }

    /// A run that lies near two slots, or a cell of a raised run alone, leaves the row unsure.
    #[test]
    fn a_run_between_two_slots_leaves_the_row_unsure() {
        let names = [run("Pin", 40.0, 100.0), run("Nail", 40.0, 95.0)];
        let between = [run("7,00", 200.0, 97.5)];
        assert!(slot_lines(&[&names[..], &between[..]]).is_none());
        let alone = [sized("1", 200.0, 102.5, 6.0, true)];
        assert!(slot_lines(&[&names[..1], &alone[..]]).is_none());
    }

    /// Metamorphic: a small jitter of every baseline (up to a tenth of the size, each run its
    /// own), in mixed sizes and with a raised reference, never moves a run to another slot: the
    /// read stays, or the row falls to unsure, never to other slots.
    #[test]
    fn small_jitter_keeps_every_slot() {
        let rows: [[&str; 3]; 3] = [
            ["Pin", "7,00", ""],
            ["Nail", "", "8,00"],
            ["Tack", "9,00", "9,00"],
        ];
        let build = |jitter: &dyn Fn(usize, usize) -> f32| -> Vec<Vec<TextRun>> {
            (0..3)
                .map(|c| {
                    let mut cell: Vec<TextRun> = rows
                        .iter()
                        .enumerate()
                        .filter(|(_, r)| !r[c].is_empty())
                        .map(|(l, r)| {
                            // The sum column in a larger size.
                            let size = if c == 2 { 12.0 } else { 10.0 };
                            sized(
                                r[c],
                                40.0 + 100.0 * c as f32,
                                100.0 - 14.0 * l as f32 + jitter(l, c),
                                size,
                                false,
                            )
                        })
                        .collect();
                    if c == 0 {
                        cell.insert(1, sized("2", 58.0, 103.0 + jitter(9, c), 6.0, true));
                    }
                    cell
                })
                .collect()
        };
        let still = build(&|_, _| 0.0);
        let still: Vec<&[TextRun]> = still.iter().map(Vec::as_slice).collect();
        let want = slots_of(&still);
        for seed in 0..64u32 {
            let shake = move |l: usize, c: usize| {
                let h = (seed.wrapping_mul(2_654_435_761) ^ (l as u32 * 97 + c as u32 * 31))
                    .wrapping_mul(40_503)
                    % 2001;
                h as f32 / 1000.0 - 1.0
            };
            let moved = build(&shake);
            let moved: Vec<&[TextRun]> = moved.iter().map(Vec::as_slice).collect();
            if let Some(got) = slot_lines(&moved) {
                let got: Vec<Slotted> = got
                    .into_iter()
                    .map(|c| (c.lead, c.broken, c.gaps))
                    .collect();
                assert_eq!(got, want, "seed {seed}");
            }
        }
    }

    /// A timetable row: the stops and the times keep their lines; a platform on the second line
    /// stands after an empty first line.
    #[test]
    fn lines_of_values_stay_lines_and_a_value_keeps_its_line() {
        let stops = [
            run("Musterstadt Hbf", 40.0, 100.0),
            run("Beispielheim", 40.0, 88.0),
        ];
        let times = [run("ab 08:15", 210.0, 100.0), run("an 09:40", 210.0, 88.0)];
        let platform = [run("4", 270.0, 88.0)];
        let train = [run("RE 4711", 290.0, 100.0)];
        let out = of(
            &[&stops[..], &times[..], &platform[..], &train[..]],
            &[210.0, 270.0, 290.0, 330.0],
        );
        assert_eq!(out, [(0, vec![1]), (0, vec![1]), (1, vec![]), (0, vec![])]);
    }

    /// Values that open with a small letter stay apart while their lines have room left: a
    /// named stop over a named stop, a named time with its platform over the next.
    #[test]
    fn named_values_with_room_left_stay_apart() {
        let stops = [
            run("ab Musterstadt Hbf", 40.0, 100.0),
            run("an Beispielheim", 40.0, 88.0),
        ];
        let times = [
            run("ab 08:15 Gleis 4", 210.0, 100.0),
            run("an 09:40 Gleis 5", 210.0, 88.0),
        ];
        let spans = [
            run("ca. 3 Std.", 330.0, 100.0),
            run("ca. 5 Std.", 330.0, 88.0),
        ];
        let out = of(
            &[&stops[..], &times[..], &spans[..]],
            &[210.0, 330.0, 420.0],
        );
        assert_eq!(out, [(0, vec![1]), (0, vec![1]), (0, vec![1])]);
    }

    /// A full line joins the next when the text goes on: in a small letter, or after a hyphen.
    #[test]
    fn a_full_line_that_goes_on_joins() {
        let small = [
            run("Wartung der Anlage im ganzen", 40.0, 100.0),
            run("und im Keller", 40.0, 88.0),
        ];
        let hyphen = [
            run("Wartung der Heizungs-", 200.0, 100.0),
            run("Anlage", 200.0, 88.0),
        ];
        let out = of(&[&small[..], &hyphen[..]], &[190.0, 310.0]);
        assert_eq!(out, [(0, vec![]), (0, vec![])]);
    }

    /// In a narrow column each line of a list of values is full, and a value may open with a
    /// small letter: beside a cell that keeps its lines, a line on the same baseline stays a
    /// line. Alone, it has only the evidence of a wrap.
    #[test]
    fn a_line_beside_a_kept_line_stays_a_line() {
        let stops = [
            run("Musterstadt Hbf", 40.0, 100.0),
            run("Beispielheim", 40.0, 88.0),
        ];
        let times = [run("ab 08:15", 210.0, 100.0), run("an 09:40", 210.0, 88.0)];
        let platform = [run("4", 255.0, 88.0)];
        let out = of(
            &[&stops[..], &times[..], &platform[..]],
            &[210.0, 255.0, 280.0],
        );
        assert_eq!(out, [(0, vec![1]), (0, vec![1]), (1, vec![])]);
        assert_eq!(of(&[&times[..]], &[255.0]), [(0, vec![])]);
        // A word that goes on after a hyphen is no value of its own: it joins beside kept lines.
        let title = [run("Leistungs-", 300.0, 100.0), run("datum", 300.0, 88.0)];
        let unit = [run("Steuer", 360.0, 100.0), run("Euro", 360.0, 88.0)];
        let out = of(&[&title[..], &unit[..]], &[355.0, 480.0]);
        assert_eq!(out, [(0, vec![]), (0, vec![1])]);
    }

    /// One cue alone joins nothing: a full line before a capital stays a line (a break in a
    /// sentence costs no value), and so does a short line before a small letter or after a
    /// hyphen (the writer ended it).
    #[test]
    fn a_full_line_or_a_cue_alone_keeps_the_break() {
        let full = [
            run("Bitte Nummer bereithalten, Ref.-Nr.", 340.0, 100.0),
            run("123456789012", 340.0, 88.0),
        ];
        let capital = [
            run("Leitung der Abteilung", 40.0, 100.0),
            run("Musterstadt", 40.0, 88.0),
        ];
        let small = [run("Schraube M8", 40.0, 76.0), run("verzinkt", 40.0, 64.0)];
        let hyphen = [run("Nord-", 40.0, 52.0), run("Seite", 40.0, 40.0)];
        assert_eq!(of(&[&full[..]], &[520.0]), [(0, vec![1])]);
        assert_eq!(of(&[&capital[..]], &[150.0]), [(0, vec![1])]);
        assert_eq!(of(&[&small[..]], &[200.0]), [(0, vec![1])]);
        assert_eq!(of(&[&hyphen[..]], &[200.0]), [(0, vec![1])]);
    }

    /// A link that goes on across a line end is one text: its address is glued, its words are
    /// joined; an address without a link goes on when its line is full and broken at a mark.
    #[test]
    fn a_link_or_an_address_that_goes_on_joins() {
        let linked = [
            run("https://example.org/muster-", 40.0, 100.0),
            run("Seite.pdf", 40.0, 88.0),
        ];
        let out = cell_lines(&[&linked[..]], &[400.0], &|_, _| RunsOn::Address);
        assert_eq!(
            (out[0].broken.clone(), out[0].glued.clone()),
            (vec![], vec![1])
        );
        let out = cell_lines(&[&linked[..]], &[400.0], &|_, _| RunsOn::Words);
        assert_eq!(
            (out[0].broken.clone(), out[0].glued.clone()),
            (vec![], vec![])
        );
        let plain = [
            run("Siehe https://example.org/muster/", 40.0, 100.0),
            run("Seite.pdf", 40.0, 88.0),
        ];
        let out = cell_lines(&[&plain[..]], &[210.0], &apart);
        assert_eq!(
            (out[0].broken.clone(), out[0].glued.clone()),
            (vec![], vec![1])
        );
        // With room left the address ended: the next line is a line of its own.
        let out = cell_lines(&[&plain[..]], &[400.0], &apart);
        assert_eq!(
            (out[0].broken.clone(), out[0].glued.clone()),
            (vec![1], vec![])
        );
    }

    /// The empty lines before a value are the kept lines over it, not the lines as set: a stop
    /// that wraps over the arrival's line does not move the platform down.
    #[test]
    fn a_wrap_over_a_paired_line_moves_nothing() {
        let stops = [
            run("Musterstadt Hbf, Nord-", 40.0, 100.0),
            run("seite", 40.0, 88.0),
            run("Beispielheim", 40.0, 76.0),
        ];
        let platform = [run("4", 260.0, 76.0)];
        let out = of(&[&stops[..], &platform[..]], &[150.0, 280.0]);
        assert_eq!(out, [(0, vec![2]), (1, vec![])]);
    }

    /// The other cells do not agree on the value's line: no empty lines. A note that keeps
    /// more lines over the arrival than the stops and the times is outvoted; with the stops
    /// alone against it there is no clear place.
    #[test]
    fn a_value_takes_the_line_most_cells_name() {
        // A join in the stop cell where the note keeps a break.
        let stops = [
            run("Musterstadt Hbf, Nord-", 40.0, 100.0),
            run("seite", 40.0, 88.0),
            run("Beispielheim", 40.0, 76.0),
        ];
        let times = [run("ab 08:15", 170.0, 100.0), run("an 09:40", 170.0, 76.0)];
        let note = [
            run("Fahrrad", 300.0, 100.0),
            run("Mitnahme", 300.0, 88.0),
            run("Gleiswechsel", 300.0, 76.0),
        ];
        let platform = [run("4", 260.0, 76.0)];
        let limits = [150.0, 260.0, 300.0, 420.0];
        let out = of(&[&stops[..], &times[..], &platform[..], &note[..]], &limits);
        assert_eq!(out[2], (1, vec![]));
        let out = of(
            &[&stops[..], &platform[..], &note[..]],
            &[150.0, 300.0, 420.0],
        );
        assert_eq!(out[1], (0, vec![]));
        // A note at a closer line step: its third line stands near the arrival's baseline.
        let stops = [
            run("Musterstadt Hbf", 40.0, 100.0),
            run("Beispielheim", 40.0, 84.0),
        ];
        let times = [run("ab 08:15", 170.0, 100.0), run("an 09:40", 170.0, 84.0)];
        let small = [
            run("Fahrrad", 300.0, 100.0),
            run("Mitnahme", 300.0, 92.0),
            run("Gleiswechsel", 300.0, 84.0),
        ];
        let platform = [run("4", 260.0, 84.0)];
        let out = of(
            &[&stops[..], &times[..], &platform[..], &small[..]],
            &limits,
        );
        assert_eq!(out[2], (1, vec![]));
        let out = of(
            &[&stops[..], &platform[..], &small[..]],
            &[150.0, 300.0, 420.0],
        );
        assert_eq!(out[1], (0, vec![]));
        // The mirror: a note with a join over the arrival shows fewer lines than three stops
        // over three times.
        let stops = [
            run("Musterstadt Hbf", 40.0, 100.0),
            run("Probedorf", 40.0, 88.0),
            run("Beispielheim", 40.0, 76.0),
        ];
        let times = [
            run("ab 08:15", 170.0, 100.0),
            run("an 09:05", 170.0, 88.0),
            run("an 09:40", 170.0, 76.0),
        ];
        let note = [
            run("Fahrrad nur an der Mitnah-", 300.0, 100.0),
            run("me", 300.0, 88.0),
            run("Gleiswechsel", 300.0, 76.0),
        ];
        let platform = [run("4", 260.0, 76.0)];
        let out = of(
            &[&stops[..], &times[..], &platform[..], &note[..]],
            &[150.0, 260.0, 300.0, 430.0],
        );
        assert_eq!(out[2], (2, vec![]));
        assert_eq!(out[3], (0, vec![2]));
    }

    /// An address without a link goes on only when the next line's first word is a part of its
    /// path. A value that opens the next line is no path: a named number, an e-mail address, a
    /// plain word. Only the path's word is glued.
    #[test]
    fn an_address_goes_on_only_with_its_path() {
        let read = |second: &str| {
            let cell = [
                run("Web: https://www.example.org/", 40.0, 100.0),
                run(second, 40.0, 88.0),
            ];
            let out = cell_lines(&[&cell[..]], &[190.0], &apart);
            (out[0].broken.clone(), out[0].glued.clone())
        };
        assert_eq!(read("Tel. 0123 456"), (vec![1], vec![]));
        // An e-mail address is never glued; it opens in a small letter under a full line, so
        // the wrap test joins it with a space, as any text that goes on.
        assert_eq!(read("info@example.org"), (vec![], vec![]));
        assert_eq!(read("Info@example.org"), (vec![1], vec![]));
        assert_eq!(read("Musterstadt"), (vec![1], vec![]));
        // A date, a phone number or an amount has no letter: it is a value, never a path.
        assert_eq!(read("12.03.2020"), (vec![1], vec![]));
        assert_eq!(read("030-123456"), (vec![1], vec![]));
        assert_eq!(read("1.677,21"), (vec![1], vec![]));
        assert_eq!(read("muster/seite.pdf und mehr"), (vec![], vec![1]));
    }

    /// A value beside wrapped text has no line to keep: beside a paragraph that wraps (centred
    /// on its second line), and beside a line in the middle of a wrap of a text that keeps a
    /// break elsewhere.
    #[test]
    fn a_value_beside_wrapped_text_takes_no_empty_line() {
        let text = [
            run("Wartung der Heizungsanlage und", 40.0, 100.0),
            run("im Haus Musterweg 1", 40.0, 88.0),
        ];
        let amount = [run("250,00", 300.0, 88.0)];
        assert_eq!(
            of(&[&text[..], &amount[..]], &[190.0, 330.0]),
            [(0, vec![]), (0, vec![])]
        );
        let text = [
            run("Leitung der Abteilung in der", 40.0, 100.0),
            run("Musterstadt mit ihren vielen", 40.0, 88.0),
            run("und guten Leuten", 40.0, 76.0),
        ];
        let date = [run("12-10-2020", 300.0, 76.0)];
        assert_eq!(
            of(&[&text[..], &date[..]], &[190.0, 360.0]),
            [(0, vec![1]), (0, vec![])]
        );
    }
}
