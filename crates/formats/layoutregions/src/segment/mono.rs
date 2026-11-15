// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Blocks of preformatted text: lines set in a monospaced face, one under the other, indented
//! on the grid of the face's characters (code, a configuration file, a terminal session).
//! Their lines and the white space at their start are meaning, so the block is kept whole
//! before the whitespace cut and the style steps, and no pair, table or list is read in it.
//!
//! Lines in a monospaced face alone are no block: a print run sets labels and values, an
//! address and the rows of a table in one too. The evidence is the indentation: lines that
//! start one or more characters right of the block's left edge, on the grid of the face, and
//! no columns. A print run aligns columns with wide white space inside its lines, or sets
//! them apart as runs of their own on one line, and sets amounts flush right; code indents
//! its lines, puts one blank between its words and ends its lines where they end.

use std::collections::HashMap;

use crate::input::{FontKind, TextRun};
use crate::work;

/// The least share of a line's ink characters set in a monospaced face for the line to be a
/// line of a block. A line of code may hold a character the face lacks, set in another face;
/// a line of text with a long call in it still has its words around the call, more than a
/// tenth of its characters.
pub const MONO_LINE_SHARE: f32 = 0.9;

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

/// The widest white space inside a line of a block, in characters, before it is a column
/// gap: two blanks. Code puts one blank between its words; a print run pads its columns.
pub const WIDE_GAP: f32 = 2.5;

/// The most lines of a block with a column gap ([`WIDE_GAP`]), as a share of its lines. A
/// comment aligned after a statement is a column gap in code too, on some of its lines; a
/// table set in the face has one on every row.
pub const GAPPED_SHARE: f32 = 0.25;

/// The most lines of a block that end in the column most of its lines end in, as a share of
/// its lines. Lines that start in other columns and end in one are set flush right (a
/// column of amounts), not indented. Lines of code end where their text ends: the share of
/// one end column is small, and half of them in one is no code.
pub const FLUSH_RIGHT_SHARE: f32 = 0.5;

/// How far the baseline of the next line of a block may stand under the one before it, in
/// text sizes: two lines at the pitch of code (about 1.2 sizes) with a blank line between
/// them, and a little more. Further apart the lines are two blocks.
pub const FOLLOW: f32 = 2.8;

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
    /// The line has a column gap ([`WIDE_GAP`]).
    gapped: bool,
    /// The line is set in a monospaced face (see [`MONO_LINE_SHARE`]); a line with no ink
    /// has no face and goes with the block around it.
    mono: bool,
    inked: bool,
    /// Every run with text of its line on the page is among the runs looked at: the line is
    /// whole, not a column of a wider line.
    whole: bool,
}

/// The advance of one character of a run in a monospaced face: its width over its
/// characters.
pub fn advance(r: &TextRun) -> Option<f32> {
    let n = r.text.chars().count();
    (r.font_kind == FontKind::Monospace && n > 0 && r.w > 0.0).then(|| r.w / n as f32)
}

/// Where the ink of a run starts and ends: its white space at either end counted in its own
/// characters' advance.
fn ink_span(r: &TextRun) -> Option<(f32, f32)> {
    let n = r.text.chars().count();
    if n == 0 || r.text.trim().is_empty() {
        return None;
    }
    let each = r.w / n as f32;
    let lead = r.text.chars().take_while(|c| c.is_whitespace()).count();
    let tail = r
        .text
        .chars()
        .rev()
        .take_while(|c| c.is_whitespace())
        .count();
    Some((r.x + lead as f32 * each, r.x + r.w - tail as f32 * each))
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
            let mut advances: Vec<f32> = runs.iter().filter_map(|r| advance(r)).collect();
            advances.sort_by(f32::total_cmp);
            let advance = advances.get(advances.len() / 2).copied();
            let spans: Vec<(f32, f32)> = runs.iter().filter_map(|r| ink_span(r)).collect();
            let each = advance.unwrap_or(0.0);
            // A gap between two runs, or blanks inside one run, of WIDE_GAP characters.
            let between = spans
                .windows(2)
                .any(|w| each > 0.0 && w[1].0 - w[0].1 >= WIDE_GAP * each);
            let inside = runs.iter().any(|r| {
                let blanks = WIDE_GAP.ceil() as usize;
                r.text.trim().contains(&" ".repeat(blanks))
            });
            let size = runs.iter().map(|r| r.size).fold(0.0, f32::max);
            let texted = runs.iter().filter(|r| !r.text.trim().is_empty()).count();
            let whole = match (per_line, runs.first()) {
                (Some(per), Some(r)) => per.get(&r.line).is_none_or(|n| *n as usize == texted),
                _ => true,
            };
            Line {
                whole,
                y: runs.first().map_or(0.0, |r| r.y),
                size,
                start: spans.iter().map(|s| s.0).fold(f32::MAX, f32::min),
                end: spans.iter().map(|s| s.1).fold(f32::MIN, f32::max),
                advance,
                gapped: between || inside,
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
/// most [`GAPPED_SHARE`] of them with a column gap and at most [`FLUSH_RIGHT_SHARE`] of them
/// ending in one column.
fn is_block(block: &[&Line]) -> bool {
    if block.len() < MIN_BLOCK_LINES || block.iter().any(|l| !l.whole) {
        return false;
    }
    let mut advances: Vec<f32> = block.iter().filter_map(|l| l.advance).collect();
    advances.sort_by(f32::total_cmp);
    let Some(&each) = advances.get(advances.len() / 2) else {
        return false;
    };
    if each <= 0.0 {
        return false;
    }
    let left = block.iter().map(|l| l.start).fold(f32::MAX, f32::min);
    let mut indented = 0;
    for l in block {
        let cells = (l.start - left) / each;
        if (cells - cells.round()).abs() > GRID_TIE {
            return false;
        }
        if cells.round() >= 1.0 {
            indented += 1;
        }
    }
    let gapped = block.iter().filter(|l| l.gapped).count();
    // The end column most lines end in, and how many end there.
    let mut ends: Vec<i64> = block
        .iter()
        .map(|l| ((l.end - left) / each).round() as i64)
        .collect();
    ends.sort_unstable();
    let flush = ends
        .chunk_by(|a, b| a == b)
        .map(<[i64]>::len)
        .max()
        .unwrap_or(0);
    let n = block.len() as f32;
    indented >= MIN_INDENTED
        && gapped as f32 <= GAPPED_SHARE * n
        && (flush as f32) <= FLUSH_RIGHT_SHARE * n
}

/// The preformatted blocks among the runs `ids` (in reading order), each as its run ids in
/// that order. A block is a run of consecutive lines in a monospaced face (see
/// [`MONO_LINE_SHARE`]), each under the one before it by at most [`FOLLOW`] text sizes and
/// overlapping it across, that [`is_block`] says is one. Lines with no ink inside a block are
/// part of it. Every other run is in no block. `per_line` counts the runs with text of each
/// line of the page ([`crate::extract::table::texted_per_line`]): a line of `ids` that is
/// part of a wider line of the page (a column of a print run) is no line of a block.
pub fn mono_blocks(texts: &[TextRun], ids: &[u32], per_line: &HashMap<u32, u32>) -> Vec<Vec<u32>> {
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
    let mut k = 0;
    while k < lines.len() {
        if !(lines[k].mono) {
            k += 1;
            continue;
        }
        // The run of lines from k: mono lines that follow each other, blank lines between.
        let mut members = vec![k];
        let mut last = k;
        let mut j = k + 1;
        while j < lines.len() {
            let (a, b) = (&lines[last], &lines[j]);
            if !b.inked {
                j += 1;
                continue;
            }
            let size = a.size.max(b.size).max(1.0);
            let step = a.y - b.y;
            let follows = b.mono
                && step > 0.0
                && step <= FOLLOW * size
                && b.start < a.end.max(lines[k].end)
                && b.end > lines[k].start.min(a.start);
            if !follows {
                break;
            }
            members.push(j);
            last = j;
            j += 1;
        }
        let inked: Vec<&Line> = members.iter().map(|&m| &lines[m]).collect();
        if is_block(&inked) {
            // The blank lines between its first and its last line are the block's.
            let ids: Vec<u32> = lines[k..=last]
                .iter()
                .flat_map(|l| l.ids.iter().copied())
                .collect();
            out.push(ids);
            k = last + 1;
        } else {
            k += 1;
        }
    }
    out
}

/// The lines of a preformatted block as written: each line's text with the white space at
/// its start and between its runs in characters of the face, counted from the block's left
/// edge. A run in another face in a line is put at its place in the same way. Lines with no
/// ink are empty lines. `ids` are the block's runs in reading order.
pub fn block_text(texts: &[TextRun], ids: &[u32]) -> Vec<String> {
    let lines = lines_of(texts, ids, None);
    let mut advances: Vec<f32> = lines.iter().filter_map(|l| l.advance).collect();
    advances.sort_by(f32::total_cmp);
    let each = advances.get(advances.len() / 2).copied().unwrap_or(0.0);
    let left = lines
        .iter()
        .filter(|l| l.inked)
        .map(|l| l.start)
        .fold(f32::MAX, f32::min);
    let col = |x: f32| -> usize {
        if each > 0.0 {
            ((x - left) / each).round().max(0.0) as usize
        } else {
            0
        }
    };
    lines
        .iter()
        .map(|l| {
            if !l.inked {
                return String::new();
            }
            let mut runs: Vec<&TextRun> = l
                .ids
                .iter()
                .filter_map(|&i| texts.get(i as usize))
                .collect();
            runs.sort_by(|a, b| a.x.total_cmp(&b.x));
            let mut out = String::new();
            let mut at = 0usize;
            for r in runs {
                let Some((start, _)) = ink_span(r) else {
                    continue;
                };
                let text = r.text.trim();
                let want = col(start);
                if want > at {
                    out.push_str(&" ".repeat(want - at));
                    at = want;
                } else if !out.is_empty() && !out.ends_with(' ') && r.text.starts_with(' ') {
                    out.push(' ');
                    at += 1;
                }
                out.push_str(text);
                at += text.chars().count();
            }
            out
        })
        .collect()
}
