// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The printed labels of form fields whose boxes the host knows (the box of a widget, the box
//! a flattened field drew its value in). A form prints the label of a field under its box,
//! over it, or left of it on its line.
//!
//! Distances are taken to what the page shows of a field (see [`FieldBox`]): its drawn edges,
//! else the ink of its value. Each text goes to the one box it is nearest to, within the label
//! reach (see [`field_labels`]), when it is clearly nearer ([`CLEAR_SHARE`]). When it is not,
//! the page decides: the fields that own a text beyond doubt show on which side of their
//! boxes the page prints its labels, and at what gap (a support count of fields). A text near two boxes goes to the one on that
//! side at that gap; the less clear the support, the smaller the margin it may overrule (a
//! soft ramp). With no support, a text clearly nearer to one box still goes to it, and a text
//! as near to two boxes names neither. What a label is not: a heading (set as the page sets
//! its headings, or bold where the labels near the boxes are mostly regular), a line without
//! letters (a row of values, leader dots), a line wider than its box by a clear share, a text
//! that stands mostly beside the box rather than over or under it, the title at the start of a
//! row of check boxes (it names the row), or a title not aligned with a box or over two boxes
//! when the box has an aligned label of its own on the page's side. When it is not clear which
//! box a text names, the box has no label: a wrong label is a wrong read.

use crate::file::{HEADING_PLAIN_RATIO, HEADING_RATIO};
use crate::region::Bounds;
use crate::segment::ticks::{LABEL_REACH, WORD_GAP};
use crate::work;

use super::{LABEL_CHARS, LABEL_WORDS};

/// The share of a label's width (or of its box's, when the box is narrower) that must stand
/// over or under the box for the label to be the box's: most of it. A label that stands
/// mostly in the gap between two boxes, or touches a box only at its edge, names none.
pub const ACROSS_SHARE: f32 = 0.75;

/// Two distances from a text to two boxes are equal when they differ by at most this share of
/// the text's size: the text is as near to both, and names neither.
pub const TIE_SHARE: f32 = 0.25;

/// A text is clearly nearer to one box than to another when the gaps differ by at least this
/// share of its size: half a size, twice the [`TIE_SHARE`], the descent of a line and the
/// padding over a value. A smaller margin is left to the page's support (see the module).
pub const CLEAR_SHARE: f32 = 0.5;

/// A text under or over a box at least this many times as wide as the box is a line of its
/// own (an instruction, a sentence), not the label of the box.
pub const WIDE_SHARE: f32 = 1.5;

/// Two rows of a form stand in one column when their label edges, their box edges and the
/// rise of the label against its box each differ by less than this share of the text's size:
/// half a size, the slack of hand-placed boxes and of labels set in one face. Up to the
/// [`TIE_SHARE`] a difference is no difference; from there to this share it lowers the support
/// of the row step by step (a soft ramp), so a row a little out of line counts as part of a
/// row; see [`column_support`].
pub const ALIGN_SHARE: f32 = 0.5;

/// One piece of text that may be a label: the ink box of a run that stands in no field's box,
/// its size, and what its text holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Piece {
    pub b: Bounds,
    pub size: f32,
    pub bold: bool,
    pub chars: usize,
    pub words: usize,
    /// Its text ends in a colon.
    pub colon: bool,
    /// Its text holds no letters: an amount, a number, a date, or leader dots and signs.
    pub numeric: bool,
    /// A box that claims the piece as its label by another reading (a check box whose label
    /// stands beside it, see `segment::ticks`): the box's index and the gap to it. The piece
    /// still names one box only: the nearer of that box and the boxes it may name here.
    pub claim: Option<(usize, f32)>,
    /// The key of its text ([`text_key`]): two pieces of one text have one key; 0 when the
    /// host gives none, which makes no two pieces the same.
    pub key: u64,
}

/// The key of a text for [`Piece::key`]: of its words, so that spacing makes no difference
/// (FNV-1a, never 0).
pub fn text_key(text: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for (k, w) in text.split_whitespace().enumerate() {
        if k > 0 {
            h = (h ^ u64::from(b' ')).wrapping_mul(0x0100_0000_01b3);
        }
        for b in w.bytes() {
            h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    h.max(1)
}

/// Where a piece went (see [`field_labels_owned`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Went {
    /// No box weighed it: it is no label here (a heading, a long line, a title), or no box
    /// is near it.
    Free,
    /// To the box of this index.
    Box(usize),
    /// Two boxes stood as near: it went to neither.
    Neither,
}

/// The label of a field: the side it stands on and its pieces, or `None`.
pub type Label = Option<(Side, Vec<usize>)>;

/// Where the label of a field stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Under,
    Over,
    Left,
    /// Right of its box on its line: only by the support of its column (see
    /// [`column_support`]).
    Right,
}

/// A field's box: what the page shows of it. Its edges are the ones the page draws (a box
/// around it, a line under it), else the ink of its value, and only else the box the file
/// gives (the box of a widget is drawn by no one: forms place it close to the label over it).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FieldBox {
    pub b: Bounds,
    /// A check box or an option button: its texts name it, and a text field takes none of them.
    pub mark: bool,
}

fn overlap(a0: f32, a1: f32, b0: f32, b1: f32) -> f32 {
    (a1.min(b1) - a0.max(b0)).max(0.0)
}

/// Whether two pieces stand on one line: they share half the height of the lower one.
fn on_line(a: &Bounds, b: &Bounds) -> bool {
    let h = (a.y1 - a.y0).min(b.y1 - b.y0).max(f32::EPSILON);
    overlap(a.y0, a.y1, b.y0, b.y1) >= 0.5 * h
}

/// The phrase of piece `t` among `pieces` (sorted by `y0`): its neighbours on its line within
/// [`WORD_GAP`] of its size, one after the other, left to right.
fn phrase(pieces: &[Piece], t: usize) -> Vec<usize> {
    let first = &pieces[t].b;
    let h = (first.y1 - first.y0).max(f32::EPSILON);
    let lo = pieces.partition_point(|p| p.b.y0 < first.y0 - h);
    let hi = pieces.partition_point(|p| p.b.y0 <= first.y1);
    let mut line: Vec<usize> = (lo..hi).filter(|&o| on_line(&pieces[o].b, first)).collect();
    work::add(line.len() as u64);
    line.sort_by(|&a, &c| pieces[a].b.x0.total_cmp(&pieces[c].b.x0).then(a.cmp(&c)));
    let at = line.iter().position(|&o| o == t).unwrap_or(0);
    let g = WORD_GAP * pieces[t].size.max(f32::EPSILON);
    let (mut x0, mut x1) = (first.x0, first.x1);
    let mut out = vec![t];
    for &o in &line[at + 1..] {
        if pieces[o].b.x0 > x1 + g {
            break;
        }
        x1 = x1.max(pieces[o].b.x1);
        out.push(o);
    }
    for &o in line[..at].iter().rev() {
        if pieces[o].b.x1 < x0 - g {
            break;
        }
        x0 = x0.min(pieces[o].b.x0);
        out.insert(0, o);
    }
    // A raised marker right after a piece of the phrase is the phrase's (a footnote number
    // after a label): set high, it may share too little of the line's height for `on_line`.
    let top = pieces.partition_point(|p| p.b.y0 <= first.y1 + h);
    let mut marks: Vec<usize> = Vec::new();
    for m in lo..top {
        if !out.contains(&m) && out.iter().any(|&w| mark_after(&pieces[m], &pieces[w])) {
            marks.push(m);
        }
    }
    work::add(((top - lo) * out.len()) as u64);
    out.extend(marks);
    out.sort_unstable();
    out
}

/// How far under its baseline a piece's lower edge stands, as a share of its size: the readers
/// make the lower edge of a label piece a fifth of the size under the baseline (the descent
/// of a common face). A piece that is laid out otherwise only moves the raised test by the
/// difference of the two descents.
pub const DESCENT: f32 = 0.2;

/// Whether the piece `m` is a raised marker right after the piece `w`: one word of one or two
/// characters, raised against `w` by the engine's test (see [`super::raised_place`]), and it
/// starts where `w` ends, closer than a space (see [`crate::line::TOUCH`]). A piece carries no
/// baseline: its lower edge stands [`DESCENT`] of its size under it (as the readers make the
/// pieces), so the baseline is taken back from the lower edge.
fn mark_after(m: &Piece, w: &Piece) -> bool {
    let base = |p: &Piece| p.b.y0 + DESCENT * p.size;
    m.words == 1
        && (1..=2).contains(&m.chars)
        && super::raised_place(m.size, base(m), w.size, base(w))
        && m.b.x0 > w.b.x0
        && (m.b.x0 - w.b.x1).abs() <= crate::line::TOUCH * w.size
}

/// The piece whose colon says the phrase `ids` (of `pieces`) ends with one: its last piece left
/// to right that is no raised marker of the piece before it (a label's colon stands before its
/// footnote number).
fn colon_end(pieces: &[Piece], ids: &[usize]) -> Option<usize> {
    let mut order = ids.to_vec();
    order.sort_by(|&a, &b| pieces[a].b.x0.total_cmp(&pieces[b].b.x0).then(a.cmp(&b)));
    let mut end = order.first().copied();
    for w in order.windows(2) {
        if !mark_after(&pieces[w[1]], &pieces[w[0]]) {
            end = Some(w[1]);
        }
    }
    end
}

fn span(pieces: &[Piece], ids: &[usize]) -> Bounds {
    ids.iter()
        .map(|&i| pieces[i].b)
        .reduce(|a, b| Bounds {
            x0: a.x0.min(b.x0),
            y0: a.y0.min(b.y0),
            x1: a.x1.max(b.x1),
            y1: a.y1.max(b.y1),
        })
        .unwrap_or(Bounds {
            x0: 0.0,
            y0: 0.0,
            x1: 0.0,
            y1: 0.0,
        })
}

/// The gap from the box `b` to the bounds `t` on the side `side`, when `t` stands there: its
/// middle is beyond the box's edge on that side. A text whose ink reaches a little into the
/// box (a box drawn a little larger than its line) stands at no gap.
fn gap(b: &Bounds, t: &Bounds, side: Side) -> Option<f32> {
    let (my, mx) = ((t.y0 + t.y1) / 2.0, (t.x0 + t.x1) / 2.0);
    let (beyond, d) = match side {
        Side::Under => (my < b.y0, b.y0 - t.y1),
        Side::Over => (my > b.y1, t.y0 - b.y1),
        Side::Left => (mx < b.x0 && t.x1 <= b.x0 + 0.5 * (t.y1 - t.y0), b.x0 - t.x1),
        Side::Right => (mx > b.x1 && t.x0 >= b.x1 - 0.5 * (t.y1 - t.y0), t.x0 - b.x1),
    };
    beyond.then_some(d.max(0.0))
}

/// The share of `t` (or of `b`, when it is narrower) that stands across `b`.
fn across(b: &Bounds, t: &Bounds) -> f32 {
    let w = (t.x1 - t.x0).min(b.x1 - b.x0).max(f32::EPSILON);
    overlap(b.x0, b.x1, t.x0, t.x1) / w
}

/// The most common size of `pieces`, weighed by their characters: the size of the page's
/// body text, against which a heading is set larger.
fn body_size(pieces: &[Piece]) -> f32 {
    let mut sizes: Vec<(i32, usize)> = Vec::new();
    for p in pieces {
        let key = (p.size * 2.0).round() as i32;
        match sizes.iter_mut().find(|s| s.0 == key) {
            Some(s) => s.1 += p.chars,
            None => sizes.push((key, p.chars)),
        }
    }
    sizes
        .iter()
        .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))
        .map_or(0.0, |s| s.0 as f32 / 2.0)
}

/// One phrase that may be a label.
struct Phrase {
    ids: Vec<usize>,
    b: Bounds,
    size: f32,
    colon: bool,
    bold: bool,
    /// Its characters, the spaces between its pieces counted.
    chars: usize,
    /// The key of its text (see [`Piece::key`]): its pieces' keys in their order, or 0 when
    /// one of them has none.
    key: u64,
}

/// The label of each of `fields` among `pieces` (each piece's ink box; they are named by their
/// index in the order given): the pieces of its label, with the side it stands on, or `None`
/// when no text is clearly its own.
///
/// A phrase (pieces on one line, see [`WORD_GAP`]) of at most [`LABEL_WORDS`] words and
/// [`LABEL_CHARS`] characters that is no heading and holds letters may name a box: under or
/// over it within [`LABEL_REACH`] of its size, with [`ACROSS_SHARE`] of it across the box, no
/// wider than [`WIDE_SHARE`] times the box, with no other box between; or left of it on its
/// line, within the reach or ending in a colon. Where more of the texts near the boxes are set
/// regular than bold, a bold one is the title of a part of the form and names none (a support
/// count); the title at the start of a row of check boxes names no text field. Of the boxes it
/// may name, it names the one [`decide`] picks among the nearest and the nearest other box. A
/// box that owns a text under it and one over it takes its aligned label on the page's side
/// against a title (not aligned with it, or over two boxes of its row), else the one
/// [`decide`] picks. A box that owns no text under or over it takes the text it owns left of
/// it.
pub fn field_labels(fields: &[FieldBox], pieces: &[Piece]) -> Vec<Label> {
    field_labels_owned(fields, pieces).0
}

/// [`field_labels`], and for each piece where it went (before each box picks among the texts
/// it owns): a box that claims a piece (see [`Piece::claim`]) keeps it unless it went to
/// another box or to neither.
pub fn field_labels_owned(fields: &[FieldBox], pieces: &[Piece]) -> (Vec<Label>, Vec<Went>) {
    let mut order: Vec<usize> = (0..pieces.len()).collect();
    order.sort_by(|&a, &b| pieces[a].b.y0.total_cmp(&pieces[b].b.y0).then(a.cmp(&b)));
    let sorted: Vec<Piece> = order.iter().map(|&i| pieces[i]).collect();
    work::add(fields.len() as u64 + pieces.len() as u64);
    let body = body_size(&sorted);
    // The phrases that may be labels, each once.
    let mut seen = vec![false; sorted.len()];
    let mut phrases: Vec<Phrase> = Vec::new();
    for t in 0..sorted.len() {
        if seen[t] {
            continue;
        }
        let ids = phrase(&sorted, t);
        for &i in &ids {
            seen[i] = true;
        }
        let words: usize = ids.iter().map(|&i| sorted[i].words).sum();
        let chars: usize = ids.iter().map(|&i| sorted[i].chars).sum::<usize>() + ids.len() - 1;
        let size = ids.iter().map(|&i| sorted[i].size).fold(0.0f32, f32::max);
        let bold = ids.iter().any(|&i| sorted[i].bold);
        // Set as the page sets its headings (see `file::Levels`): a size larger than the body
        // by the heading ratio, led by bold ink unless larger still.
        let heading = body > 0.0
            && size >= HEADING_RATIO * body
            && (bold || size >= HEADING_PLAIN_RATIO * body);
        let numeric = ids.iter().all(|&i| sorted[i].numeric);
        if !(1..=LABEL_WORDS).contains(&words) || chars > LABEL_CHARS || heading || numeric {
            continue;
        }
        let last = colon_end(&sorted, &ids).unwrap_or(t);
        let key = ids.iter().try_fold(0xcbf2_9ce4_8422_2325u64, |h, &i| {
            let k = sorted[i].key;
            (k != 0).then(|| (h ^ k).wrapping_mul(0x0100_0000_01b3))
        });
        phrases.push(Phrase {
            b: span(&sorted, &ids),
            colon: sorted[last].colon,
            ids,
            size,
            bold,
            chars,
            key: key.map_or(0, |k| k.max(1)),
        });
    }
    // No other box stands between the phrase and box `k` on that side, at the gap `d`, and the
    // phrase reaches over no other box.
    let clear = |p: &Phrase, k: usize, side: Side, d: f32| -> bool {
        let b = &fields[k].b;
        // Another box nearer on that side, across the text, stands between.
        let between = fields.iter().enumerate().any(|(o, f)| {
            o != k
                && gap(b, &f.b, side).is_some_and(|e| e < d)
                && match side {
                    Side::Left | Side::Right => overlap(f.b.y0, f.b.y1, p.b.y0, p.b.y1) > 0.0,
                    _ => overlap(f.b.x0, f.b.x1, p.b.x0, p.b.x1) > 0.0,
                }
        });
        // A text that reaches over another box names none.
        let over_box = fields.iter().enumerate().any(|(o, f)| {
            o != k
                && overlap(f.b.x0, f.b.x1, p.b.x0, p.b.x1) > 0.0
                && overlap(f.b.y0, f.b.y1, p.b.y0, p.b.y1) > 0.0
        });
        !between && !over_box
    };
    // The boxes a phrase may name, each with the side and the distance.
    let reaches = |p: &Phrase, k: usize, side: Side| -> Option<f32> {
        let b = &fields[k].b;
        let d = gap(b, &p.b, side)?;
        let reach = LABEL_REACH * p.size;
        let ok = match side {
            Side::Left => on_line(&p.b, b) && (d <= reach || p.colon),
            // Only by its column (see `column_support`).
            Side::Right => false,
            _ => {
                d <= reach
                    && across(b, &p.b) >= ACROSS_SHARE
                    && p.b.x1 - p.b.x0 < WIDE_SHARE * (b.x1 - b.x0)
            }
        };
        (ok && clear(p, k, side, d)).then_some(d)
    };
    // What each box owns: on each side, the nearest phrase and its distance.
    let mut owns: Vec<[Option<(usize, f32)>; 3]> = vec![[None; 3]; fields.len()];
    let slot = |side: Side| match side {
        Side::Under => 0,
        Side::Over => 1,
        Side::Left | Side::Right => 2,
    };
    // The side of the text each box owns beside it.
    let mut beside: Vec<Side> = vec![Side::Left; fields.len()];
    let reach_max = phrases.iter().map(|p| p.size).fold(0.0f32, f32::max) * LABEL_REACH;
    // The boxes by their lower edge, and the highest box: the boxes whose height meets the
    // band `lo..hi` are found among those whose lower edge is in `lo - tallest..hi`.
    let mut by_y0: Vec<usize> = (0..fields.len()).collect();
    by_y0.sort_by(|&a, &b| fields[a].b.y0.total_cmp(&fields[b].b.y0).then(a.cmp(&b)));
    let tallest = fields
        .iter()
        .map(|f| f.b.y1 - f.b.y0)
        .fold(0.0f32, f32::max);
    let meets = |lo: f32, hi: f32| -> Vec<usize> {
        let from = by_y0.partition_point(|&k| fields[k].b.y0 < lo - tallest);
        let to = by_y0.partition_point(|&k| fields[k].b.y0 <= hi);
        work::add((to - from) as u64);
        by_y0[from..to.max(from)]
            .iter()
            .copied()
            .filter(|&k| fields[k].b.y1 >= lo)
            .collect()
    };
    // The boxes each phrase may name.
    let mut nears: Vec<Vec<(f32, usize, Side)>> = Vec::with_capacity(phrases.len());
    for p in &phrases {
        // Only boxes near the phrase on some side can take it (a left label may stand far).
        let close = meets(p.b.y0 - reach_max, p.b.y1 + reach_max);
        // The title at the start of a row of check boxes: the first box after it on its line
        // is a mark, with no other text between them, and more marks follow it on the line (a
        // row, not a column of boxes that only meets the line). It names that row, and no text
        // field.
        let after: Vec<&FieldBox> = close
            .iter()
            .map(|&k| &fields[k])
            .filter(|f| on_line(&p.b, &f.b) && f.b.x0 >= p.b.x1 - 0.5 * (p.b.y1 - p.b.y0))
            .collect();
        let heads_marks = after
            .iter()
            .min_by(|a, b| a.b.x0.total_cmp(&b.b.x0))
            .is_some_and(|f| {
                let h = (p.b.y1 - p.b.y0).max(f32::EPSILON);
                let lo = sorted.partition_point(|q| q.b.y0 < p.b.y0 - h);
                let hi = sorted.partition_point(|q| q.b.y0 <= p.b.y1);
                work::add((hi - lo) as u64);
                f.mark
                    && after.iter().filter(|g| g.mark).count() >= 2
                    && !sorted[lo..hi.max(lo)]
                        .iter()
                        .any(|q| on_line(&q.b, &p.b) && q.b.x0 >= p.b.x1 && q.b.x1 <= f.b.x0)
            });
        let mut near: Vec<(f32, usize, Side)> = Vec::new();
        for &k in &close {
            if heads_marks && !fields[k].mark {
                continue;
            }
            for side in [Side::Under, Side::Over, Side::Left] {
                if let Some(d) = reaches(p, k, side) {
                    near.push((d, k, side));
                }
            }
        }
        // A box that claims the text by another reading competes for it beside it, at the
        // gap of that reading when it is the nearer (a far line of a name over a box is as
        // near to it as the name is).
        if let Some((k, d)) = p.ids.iter().find_map(|&i| sorted[i].claim)
            && k < fields.len()
        {
            match near.iter_mut().find(|c| c.1 == k) {
                Some(c) => c.0 = c.0.min(d),
                None => near.push((d, k, Side::Left)),
            }
        }
        nears.push(near);
    }
    for near in &mut nears {
        near.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    }
    // A support count: where more of the texts near the boxes are set regular than bold, the
    // page sets its labels regular, and a bold one is a title of a part of the form.
    let near_boxes = |bold: bool| {
        phrases
            .iter()
            .zip(&nears)
            .filter(|(p, n)| p.bold == bold && !n.is_empty())
            .count()
    };
    let titles_bold = near_boxes(false) > near_boxes(true);
    let may = |p: &Phrase| !(titles_bold && p.bold);
    // The labels beside their boxes beyond the reach, without a colon: by their columns. A
    // phrase that names a box by the nearer rules keeps those: the column is the weaker cue
    // and only fills in what they leave. They come after the count above: they are never
    // bold, and a weak cue must not turn the page's bold labels into titles.
    // The boxes a nearer rule may name: a column label never takes their place.
    let mut named = vec![false; fields.len()];
    for near in &nears {
        for &(_, k, _) in near {
            named[k] = true;
        }
    }
    for (n, c) in column_labels(fields, &sorted, &phrases, &named, &meets, &clear) {
        if nears[n].is_empty() {
            nears[n].push(c);
        }
    }
    // The text fields that own a text beyond doubt (no other box may take it, or it is clearly
    // nearer to this one), on each side with the gap of the nearest: each field counts once
    // a side, however many texts stand there.
    let mut sure: Vec<[Option<f32>; 2]> = vec![[None; 2]; fields.len()];
    for (p, near) in phrases.iter().zip(&nears) {
        let Some(&(d, k, side)) = near.first() else {
            continue;
        };
        if !may(p) || fields[k].mark || matches!(side, Side::Left | Side::Right) {
            continue;
        }
        let other = near.iter().find(|c| c.1 != k);
        if other.is_none_or(|&(e, _, _)| e - d >= CLEAR_SHARE * p.size) {
            let s = &mut sure[k][slot(side)];
            *s = Some(s.map_or(d, |e| e.min(d)));
        }
    }
    let support = Support {
        under: sure.iter().filter_map(|s| s[0]).collect(),
        over: sure.iter().filter_map(|s| s[1]).collect(),
    };
    let page = support.side();
    let mut owner: Vec<Went> = vec![Went::Free; pieces.len()];
    for (n, (p, near)) in phrases.iter().zip(&nears).enumerate() {
        if !may(p) {
            continue;
        }
        let Some(&first) = near.first() else {
            continue;
        };
        let pick = match near.iter().find(|c| c.1 != first.1) {
            None => Some(first),
            // Between a check box and a text field the distance alone decides: the support
            // is the text fields'.
            Some(&second) => decide(
                (first.0, first.2),
                (second.0, second.2),
                p.size,
                page.filter(|_| !fields[first.1].mark && !fields[second.1].mark),
            )
            .map(|a| if a { first } else { second }),
        };
        for &i in &p.ids {
            owner[order[i]] = pick.map_or(Went::Neither, |c| Went::Box(c.1));
        }
        let Some((d, k, side)) = pick else {
            continue;
        };
        let s = &mut owns[k][slot(side)];
        if s.is_none_or(|(_, e)| d < e) {
            *s = Some((n, d));
            if slot(side) == 2 {
                beside[k] = side;
            }
        }
    }
    // A title not aligned with its box (neither its left edge nor its middle within reach), or
    // standing over another box of the row too.
    let plain = |n: usize, k: usize| {
        let (t, b, size) = (&phrases[n].b, &fields[k].b, phrases[n].size);
        let reach = LABEL_REACH * size;
        let aligned = (t.x0 - b.x0).abs() <= reach
            || ((t.x0 + t.x1) / 2.0 - (b.x0 + b.x1) / 2.0).abs() <= reach;
        let spans = meets(b.y0, b.y1).into_iter().any(|o| {
            let f = &fields[o].b;
            o != k
                && overlap(f.y0, f.y1, b.y0, b.y1) > 0.0
                && overlap(f.x0, f.x1, t.x0, t.x1) > TIE_SHARE * size
        });
        aligned && !spans
    };
    let found = owns
        .iter()
        .enumerate()
        .map(|(k, o)| {
            let pick = match (o[0], o[1]) {
                (Some(u), None) => Some((Side::Under, u.0)),
                (None, Some(v)) => Some((Side::Over, v.0)),
                (Some(u), Some(v)) => match (plain(u.0, k), plain(v.0, k), page.map(|s| s.0)) {
                    // The box's own label on the page's side wins against a title.
                    (true, false, Some(Side::Under)) => Some((Side::Under, u.0)),
                    (false, true, Some(Side::Over)) => Some((Side::Over, v.0)),
                    _ => {
                        let size = phrases[u.0].size.max(phrases[v.0].size);
                        let (a, b) = if u.1 <= v.1 {
                            ((u.1, Side::Under), (v.1, Side::Over))
                        } else {
                            ((v.1, Side::Over), (u.1, Side::Under))
                        };
                        decide(a, b, size, page).map(|first| {
                            let side = if first { a.1 } else { b.1 };
                            (side, if side == Side::Under { u.0 } else { v.0 })
                        })
                    }
                },
                (None, None) => o[2].map(|l| (beside[k], l.0)),
            };
            pick.map(|(side, n)| (side, phrases[n].ids.iter().map(|&i| order[i]).collect()))
        })
        .collect();
    (found, owner)
}

/// One label beside its box that only its column can make one (see [`column_labels`]).
struct Beside {
    n: usize,
    k: usize,
    side: Side,
    d: f32,
    size: f32,
    /// The left and right edges of the label and of its box.
    label: (f32, f32),
    boxed: (f32, f32),
    /// The middle of the label's height, and how far it stands over the middle of its box.
    y: f32,
    rise: f32,
}

/// How much row `o` supports row `c` as a row of its column, from 0 to 1: their label edges
/// (the left ones, or with `right_edges` the right ones), their box edges (the nearer pair)
/// and the rise of the label against its box each within [`ALIGN_SHARE`] of the size; a
/// difference up to the [`TIE_SHARE`] takes nothing off, one between the two shares takes off
/// its part of the way (a soft ramp). Two rows of one label or one box are no column.
fn column_weight(c: &Beside, o: &Beside, right_edges: bool) -> f32 {
    if o.n == c.n || o.k == c.k || o.side != c.side {
        return 0.0;
    }
    let size = c.size.max(o.size).max(f32::EPSILON);
    let ramp = |x: f32| {
        ((ALIGN_SHARE * size - x.abs()) / ((ALIGN_SHARE - TIE_SHARE) * size)).clamp(0.0, 1.0)
    };
    let label = if right_edges {
        c.label.1 - o.label.1
    } else {
        c.label.0 - o.label.0
    };
    let boxed = (c.boxed.0 - o.boxed.0)
        .abs()
        .min((c.boxed.1 - o.boxed.1).abs());
    ramp(label) * ramp(boxed) * ramp(c.rise - o.rise)
}

/// The support of each row of `rows` from the other rows of its column (see [`column_weight`]):
/// the larger of the sums by left label edges and by right label edges. A sum is taken only
/// as far as 1, the weight of one other row in line: a row with that much support stands in a
/// column of two rows or more. The rows near in each edge are found by a binary search, so a
/// page of many rows costs about its rows.
fn column_support(rows: &[Beside]) -> Vec<f32> {
    let mut out = vec![0.0f32; rows.len()];
    for right_edges in [false, true] {
        let edge = |r: &Beside| if right_edges { r.label.1 } else { r.label.0 };
        let mut by: Vec<usize> = (0..rows.len()).collect();
        by.sort_by(|&a, &b| edge(&rows[a]).total_cmp(&edge(&rows[b])).then(a.cmp(&b)));
        work::add(rows.len() as u64 * (usize::BITS - rows.len().leading_zeros()) as u64);
        let largest = rows.iter().map(|r| r.size).fold(0.0f32, f32::max);
        for (c, row) in rows.iter().enumerate() {
            let tol = ALIGN_SHARE * row.size.max(largest);
            let from = by.partition_point(|&o| edge(&rows[o]) < edge(row) - tol);
            let mut sum = 0.0f32;
            for &o in &by[from..] {
                if edge(&rows[o]) > edge(row) + tol || sum >= 1.0 {
                    break;
                }
                work::add(1);
                sum += column_weight(row, &rows[o], right_edges);
            }
            out[c] = out[c].max(sum.min(1.0));
        }
    }
    out
}

/// The labels beside their boxes that only their columns make labels: a phrase on the line of
/// a box, left of it beyond the label reach with no colon, or right of it within that reach,
/// with no other box or text between. No such label is bold (a bold text beside a box is a
/// title) or a single glyph (one letter names nothing; a stack of them is a word set
/// upright). A box that a nearer rule names (`named`: a label near it, or one with a colon)
/// keeps that label, and a box with a row left of it takes no row right of it (the text right
/// of a box is its unit or a note on it when the label stands left). The same text in two
/// rows of one column right of the boxes (a unit, a sign) names neither; left of them it is a
/// label set twice (two address blocks).
///
/// One row alone says nothing: the row is a label only when the rows of its column support it
/// ([`column_support`] of 1, at least one other row in line), and only when each line of the
/// stack over and under it (each line across the last, no farther than the next supporting
/// row) that could be a label is a supported row too, of a box of its own (a line of a
/// paragraph or a list beside a column of fields: its lines come at the text's leading, and
/// not each of them is a row of its own box). A line that could be no label (a heading, a
/// bold title, a long line, a line across the boxes) ends the stack: it bounds the column.
/// The stack must hold another row: a row whose stack ends at once is alone, however well a
/// row far from it lines up (the same row on another copy of a form).
///
/// Each phrase with its box, the gap and the side. The rows are looked up by their height on
/// the page and each step of a walk is taken once, so the work grows with the rows (times
/// their logarithm), not with their square.
fn column_labels(
    fields: &[FieldBox],
    pieces: &[Piece],
    phrases: &[Phrase],
    named: &[bool],
    meets: &dyn Fn(f32, f32) -> Vec<usize>,
    clear: &dyn Fn(&Phrase, usize, Side, f32) -> bool,
) -> Vec<(usize, (f32, usize, Side))> {
    let mid = |b: &Bounds| (b.y0 + b.y1) / 2.0;
    // The pieces on the band `lo..hi` (`pieces` are sorted by their lower edge).
    let tallest = pieces
        .iter()
        .map(|q| q.b.y1 - q.b.y0)
        .fold(0.0f32, f32::max);
    let band_at = |lo: f32, hi: f32| {
        let from = pieces.partition_point(|q| q.b.y0 < lo - tallest);
        let to = pieces.partition_point(|q| q.b.y0 <= hi);
        work::add((to.max(from) - from) as u64);
        from..to.max(from)
    };
    let band = |lo: f32, hi: f32| &pieces[band_at(lo, hi)];
    // The pieces that may stand in a label: those of a phrase set plain. A bold line, a
    // heading, a long line or a number is none.
    let mut label_like = vec![false; pieces.len()];
    for p in phrases.iter().filter(|p| !p.bold) {
        for &i in &p.ids {
            label_like[i] = true;
        }
    }
    let mut rows: Vec<Beside> = Vec::new();
    for (n, p) in phrases.iter().enumerate() {
        if p.bold || p.chars < 2 {
            continue;
        }
        let reach = LABEL_REACH * p.size;
        for side in [Side::Left, Side::Right] {
            let best = meets(p.b.y0, p.b.y1)
                .into_iter()
                .filter(|&k| on_line(&p.b, &fields[k].b))
                .filter_map(|k| Some((gap(&fields[k].b, &p.b, side)?, k)))
                .filter(|&(d, _)| match side {
                    Side::Left => d > reach && !p.colon,
                    _ => d <= reach,
                })
                .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            let Some((d, k)) = best else {
                continue;
            };
            if named[k] {
                continue;
            }
            let b = &fields[k].b;
            let (lo, hi) = match side {
                Side::Left => (p.b.x1, b.x0),
                _ => (b.x1, p.b.x0),
            };
            let between = band(p.b.y0, p.b.y1).iter().any(|q| {
                let qm = (q.b.x0 + q.b.x1) / 2.0;
                on_line(&q.b, &p.b) && qm > lo && qm < hi
            });
            if between || !clear(p, k, side, d) {
                continue;
            }
            rows.push(Beside {
                n,
                k,
                side,
                d,
                size: p.size,
                label: (p.b.x0, p.b.x1),
                boxed: (b.x0, b.x1),
                y: mid(&p.b),
                rise: mid(&p.b) - mid(b),
            });
        }
    }
    // A box with a row left of it takes none right of it.
    let mut left_of = vec![false; fields.len()];
    for r in rows.iter().filter(|r| r.side == Side::Left) {
        left_of[r.k] = true;
    }
    rows.retain(|r| r.side == Side::Left || !left_of[r.k]);
    // The same text in two rows of one column right of the boxes names neither: a unit or a
    // sign set after each value. Left of the boxes the same text twice is a label set twice
    // (two address blocks with the same labels), and a unit there is no row (a box with a
    // row left of it takes none right of it, and a box a nearer text may name takes none).
    let mut by_key: std::collections::HashMap<u64, Vec<usize>> = std::collections::HashMap::new();
    for (c, r) in rows.iter().enumerate() {
        let key = phrases[r.n].key;
        if key != 0 && r.side == Side::Right {
            by_key.entry(key).or_default().push(c);
        }
    }
    let mut same = vec![false; rows.len()];
    for group in by_key.values().filter(|g| g.len() > 1) {
        work::add((group.len() * group.len()) as u64);
        for &a in group {
            same[a] = group.iter().any(|&o| {
                o != a
                    && (column_weight(&rows[a], &rows[o], false) > 0.0
                        || column_weight(&rows[a], &rows[o], true) > 0.0)
            });
        }
    }
    let mut keep = same.iter().map(|s| !s);
    rows.retain(|_| keep.next().unwrap_or(true));
    let support = column_support(&rows);
    // The rows by their height on the page.
    let mut by_y: Vec<usize> = (0..rows.len()).collect();
    by_y.sort_by(|&a, &b| rows[a].y.total_cmp(&rows[b].y).then(a.cmp(&b)));
    work::add(rows.len() as u64 * (usize::BITS - rows.len().leading_zeros()) as u64);
    let ys: Vec<f32> = by_y.iter().map(|&c| rows[c].y).collect();
    // The pitch of the column at each row: the nearest row in line with it, looked for
    // outward from the row by height, as far as the nearest found so far.
    let mut pitch = vec![f32::INFINITY; rows.len()];
    for (at, &c) in by_y.iter().enumerate() {
        let row = &rows[c];
        let in_line = |o: usize| {
            column_weight(row, &rows[o], false) > 0.0 || column_weight(row, &rows[o], true) > 0.0
        };
        for dir in [-1isize, 1] {
            let mut i = at as isize + dir;
            while i >= 0 && (i as usize) < by_y.len() {
                let o = by_y[i as usize];
                let dy = (rows[o].y - row.y).abs();
                if dy >= pitch[c] {
                    break;
                }
                work::add(1);
                if in_line(o) {
                    pitch[c] = dy;
                    break;
                }
                i += dir;
            }
        }
    }
    // The pitch of each phrase: the least of its rows'.
    let mut phrase_pitch = vec![f32::INFINITY; phrases.len()];
    for (c, r) in rows.iter().enumerate() {
        if support[c] >= 1.0 {
            phrase_pitch[r.n] = phrase_pitch[r.n].min(pitch[c]);
        }
    }
    // The supported rows whose labels stand on the line of `q`, by phrase and box: a text
    // there is part of those rows. Lines share half their height, so their middles stand
    // within the tallest piece of each other.
    let rows_on = |q: &Bounds| -> Vec<(usize, usize)> {
        let m = mid(q);
        let from = ys.partition_point(|&y| y < m - tallest);
        let to = ys.partition_point(|&y| y <= m + tallest);
        work::add((to.max(from) - from) as u64);
        by_y[from..to.max(from)]
            .iter()
            .filter(|&&c| support[c] >= 1.0 && on_line(q, &phrases[rows[c].n].b))
            .map(|&c| (rows[c].n, rows[c].k))
            .collect()
    };
    // One step of the walk from the label of phrase `n` over it (`up`) or under it: the
    // stack ends there (`Some(None)`), the label is a line of a text (`None`), or it goes on
    // at the label of another row (`Some(Some(m))`). The stack is looked at as far as the
    // pitch, with the slack of a tie (a line at the pitch is the next row or a line in its
    // place). A line that could be no label (a heading, a bold title, a long or numeric line,
    // a line across the boxes: a paragraph over the page) ends it as the column's boundary.
    // A line that could be a label but is no row, or one that takes a box of this line (two
    // lines of one box are two lines of one text), makes the label a line of a paragraph, a
    // list or a note.
    let step = |n: usize, up: bool| -> Option<Option<usize>> {
        let at = phrases[n].b;
        let own = rows_on(&at);
        let reach = phrase_pitch[n] + TIE_SHARE * phrases[n].size;
        let y = mid(&at);
        let next = band_at(y - reach, y + reach)
            .filter(|&i| {
                let q = &pieces[i];
                let d = mid(&q.b) - y;
                (if up { d > 0.0 } else { d < 0.0 })
                    && d.abs() <= reach
                    && !on_line(&q.b, &at)
                    && overlap(q.b.x0, q.b.x1, at.x0, at.x1) > 0.0
            })
            .min_by(|&a, &b| {
                (mid(&pieces[a].b) - y)
                    .abs()
                    .total_cmp(&(mid(&pieces[b].b) - y).abs())
                    .then(a.cmp(&b))
            });
        let Some(i) = next else {
            return Some(None);
        };
        let q = &pieces[i];
        let across = own
            .iter()
            .any(|&(_, k)| overlap(q.b.x0, q.b.x1, fields[k].b.x0, fields[k].b.x1) > 0.0);
        if !label_like[i] || across {
            return Some(None);
        }
        let there = rows_on(&q.b);
        if there.is_empty() || there.iter().any(|t| own.iter().any(|o| o.1 == t.1)) {
            return None;
        }
        Some(Some(there[0].0))
    };
    // Whether the walk from each phrase holds, each way: a step is taken once per phrase.
    let mut holds: [Vec<Option<bool>>; 2] = [vec![None; phrases.len()], vec![None; phrases.len()]];
    #[allow(clippy::type_complexity)]
    let mut first: [Vec<Option<Option<Option<usize>>>>; 2] =
        [vec![None; phrases.len()], vec![None; phrases.len()]];
    let mut walk = |n: usize, up: bool| -> (bool, bool) {
        let w = usize::from(up);
        let mut path = Vec::new();
        let mut at = n;
        let result = loop {
            if let Some(h) = holds[w][at] {
                break h;
            }
            let s = match first[w][at] {
                Some(s) => s,
                None => {
                    let s = step(at, up);
                    first[w][at] = Some(s);
                    s
                }
            };
            path.push(at);
            match s {
                None => break false,
                Some(None) => break true,
                Some(Some(m)) => at = m,
            }
        };
        for p in path {
            holds[w][p] = Some(result);
        }
        let linked = matches!(first[w][n], Some(Some(Some(_))));
        (result, linked)
    };
    let mut out = Vec::new();
    for (c, row) in rows.iter().enumerate() {
        if support[c] < 1.0 {
            continue;
        }
        let (up_ok, up_linked) = walk(row.n, true);
        let (down_ok, down_linked) = walk(row.n, false);
        if up_ok && down_ok && (up_linked || down_linked) {
            out.push((row.n, (row.d, row.k, row.side)));
        }
    }
    out
}

/// What the text fields that own a text beyond doubt show about the page: for each such field,
/// the gap of its text, of those under their boxes and of those over them.
#[derive(Debug, Default)]
struct Support {
    under: Vec<f32>,
    over: Vec<f32>,
}

impl Support {
    /// The side more of them stand on, the share that stands there, and their middle gap; `None`
    /// when as many stand on each side (none at all included).
    fn side(&self) -> Option<(Side, f32, f32)> {
        let (side, gaps) = match self.under.len().cmp(&self.over.len()) {
            std::cmp::Ordering::Greater => (Side::Under, &self.under),
            std::cmp::Ordering::Less => (Side::Over, &self.over),
            std::cmp::Ordering::Equal => return None,
        };
        let mut sorted = gaps.clone();
        sorted.sort_by(f32::total_cmp);
        let share = gaps.len() as f32 / (self.under.len() + self.over.len()) as f32;
        Some((side, share, sorted[sorted.len() / 2]))
    }
}

/// Which of two places a text of `size` may stand at (a gap and a side, `a` the nearer) is its
/// place: `Some(true)` for `a`, `Some(false)` for `b`, `None` when it is not clear.
///
/// A place [`CLEAR_SHARE`] nearer wins. Else the page's support (see [`Support::side`]) decides:
/// a place on its side at its gap (as near as it, within [`TIE_SHARE`]) wins when it is the nearer, and as
/// the farther one when the share of the support is at least half plus half the margin's part
/// of the clear share: a soft ramp, from any majority at no margin to all of the support at a
/// margin near the clear share. A place the support does not reach leaves the text unsure.
/// Without support, the nearer place wins when it is nearer by more than [`TIE_SHARE`].
fn decide(
    a: (f32, Side),
    b: (f32, Side),
    size: f32,
    page: Option<(Side, f32, f32)>,
) -> Option<bool> {
    let size = size.max(f32::EPSILON);
    let margin = (b.0 - a.0) / size;
    if margin >= CLEAR_SHARE {
        return Some(true);
    }
    if let Some((side, share, gap)) = page {
        let steady = |c: (f32, Side)| c.1 == side && (c.0 - gap).abs() <= TIE_SHARE * size;
        match (steady(a), steady(b)) {
            (true, false) => return Some(true),
            (false, true) => return (share >= 0.5 + 0.5 * margin / CLEAR_SHARE).then_some(false),
            _ => {}
        }
    }
    (margin > TIE_SHARE).then_some(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(x0: f32, y0: f32, x1: f32, y1: f32) -> Bounds {
        Bounds { x0, y0, x1, y1 }
    }

    /// A label of `size` with its baseline at `y` from `x0` to `x1`.
    fn label(x0: f32, x1: f32, y: f32, size: f32) -> Piece {
        Piece {
            b: b(x0, y - 0.2 * size, x1, y + 0.72 * size),
            size,
            bold: false,
            chars: 6,
            words: 1,
            colon: false,
            numeric: false,
            claim: None,
            key: 0,
        }
    }

    fn field(x0: f32, y0: f32, x1: f32, y1: f32) -> FieldBox {
        FieldBox {
            b: b(x0, y0, x1, y1),
            mark: false,
        }
    }

    /// A label `Tally:` of 7 points left of its box at 100, ending at 80, with a marker of
    /// `size` raised `rise` (shares of 7 points) right after its colon.
    fn marked_label(size: f32, rise: f32) -> Vec<Piece> {
        let mut l = label(40.0, 80.0, 693.0, 7.0);
        l.colon = true;
        let s = size * 7.0;
        let mut m = label(80.0, 80.0 + 0.55 * s, 693.0 + rise * 7.0, s);
        (m.chars, m.numeric) = (1, true);
        vec![l, m]
    }

    /// A raised marker after a label's colon is a part of the label: the colon still says it
    /// is a label (it may stand far from its box), and the box names both pieces, at a rise
    /// that keeps the marker on the label's line and at one that does not.
    #[test]
    fn a_raised_marker_after_a_colon_stays_with_its_label() {
        let fields = [field(100.0, 690.0, 300.0, 704.0)];
        for (size, rise) in [(0.6, 0.35), (0.6, 0.7), (0.5, 0.68)] {
            let found = field_labels(&fields, &marked_label(size, rise));
            assert_eq!(found, vec![Some((Side::Left, vec![0, 1]))], "{size} {rise}");
        }
    }

    /// The marker's shares both ways ([`super::super::MARK_SIZE`] and
    /// [`super::super::MARK_RISE`], by the baselines taken back from the lower edges, see
    /// [`DESCENT`]): a number as large as the label is no marker of it, and neither is a small
    /// number raised by less than the share.
    #[test]
    fn a_number_as_large_as_the_label_is_no_marker() {
        let p = marked_label(0.6, 0.35);
        assert!(mark_after(&p[1], &p[0]));
        let p = marked_label(super::super::MARK_SIZE + 0.05, 0.35);
        assert!(!mark_after(&p[1], &p[0]));
        // Raised just over the share by its baseline, then just under it.
        let edge = |rise: f32| {
            let p = marked_label(0.6, rise);
            mark_after(&p[1], &p[0])
        };
        assert!(edge(super::super::MARK_RISE + 0.02));
        assert!(!edge(super::super::MARK_RISE - 0.02));
    }

    /// Three boxes one under the other, each label under its box: the label under a box also
    /// stands over the box below it, but nearer to its own.
    #[test]
    fn stacked_boxes_take_the_labels_under_them() {
        let fields: Vec<FieldBox> = (0..3)
            .map(|k| {
                let y = 680.0 - 30.0 * k as f32;
                field(60.0, y, 300.0, y + 14.0)
            })
            .collect();
        let pieces: Vec<Piece> = (0..3)
            .map(|k| label(60.0, 90.0, 672.0 - 30.0 * k as f32, 7.0))
            .collect();
        let found = field_labels(&fields, &pieces);
        for (k, f) in found.iter().enumerate() {
            assert_eq!(f.as_ref(), Some(&(Side::Under, vec![k])), "{found:?}");
        }
    }

    /// A text as near under one box as over the next names neither; [`TIE_SHARE`] both ways.
    #[test]
    fn a_text_between_two_boxes_names_neither() {
        let fields = [
            field(60.0, 670.0, 300.0, 684.0),
            field(60.0, 646.0, 300.0, 660.0),
        ];
        // At 663.18 the ink (1.4 under the baseline, 5.04 over it) stands 1.78 points from
        // each box.
        let at = |shift: f32| label(60.0, 90.0, 663.18 + shift, 7.0);
        assert_eq!(field_labels(&fields, &[at(0.0)]), vec![None, None]);
        // Nearer to the upper box by a little less than the tie share, then a little more.
        let small = (TIE_SHARE * 7.0 - 0.4) / 2.0;
        assert_eq!(field_labels(&fields, &[at(small)]), vec![None, None]);
        let clear = (TIE_SHARE * 7.0 + 0.4) / 2.0;
        assert_eq!(
            field_labels(&fields, &[at(clear)]),
            vec![Some((Side::Under, vec![0])), None]
        );
    }

    /// The reach is [`LABEL_REACH`] sizes of the label: a label just inside it names the box,
    /// one just past it does not.
    #[test]
    fn the_reach_moves_both_ways() {
        let fields = [field(60.0, 650.0, 300.0, 664.0)];
        let at = |gap: f32| label(60.0, 90.0, 650.0 - gap - 0.72 * 7.0, 7.0);
        let inside = LABEL_REACH * 7.0 - 0.5;
        let past = LABEL_REACH * 7.0 + 0.5;
        assert!(field_labels(&fields, &[at(inside)])[0].is_some());
        assert!(field_labels(&fields, &[at(past)])[0].is_none());
    }

    /// A line set as a heading (larger than the body, bold) is no label; the same size not bold
    /// is one, and so is a bold label of the body size.
    #[test]
    fn a_heading_is_no_label() {
        let fields = [field(60.0, 650.0, 200.0, 664.0)];
        let body: Vec<Piece> = (0..3)
            .map(|k| Piece {
                chars: 40,
                ..label(60.0, 200.0, 750.0 - 12.0 * k as f32, 7.0)
            })
            .collect();
        let with = |p: Piece| {
            let mut all = body.clone();
            all.push(p);
            field_labels(&fields, &all)[0].clone()
        };
        let heading = Piece {
            bold: true,
            ..label(60.0, 110.0, 667.0, 9.0)
        };
        assert_eq!(with(heading), None);
        assert!(with(label(60.0, 110.0, 667.0, 9.0)).is_some());
        let bold = Piece {
            bold: true,
            ..label(60.0, 110.0, 667.0, 7.0)
        };
        assert!(with(bold).is_some());
    }

    /// A bold text under a box is a title where the other labels near the boxes are regular,
    /// and a label where most of them are bold too.
    #[test]
    fn a_bold_text_among_regular_labels_is_a_title() {
        let fields: Vec<FieldBox> = (0..3)
            .map(|k| {
                field(
                    60.0 + 200.0 * k as f32,
                    650.0,
                    240.0 + 200.0 * k as f32,
                    664.0,
                )
            })
            .collect();
        let pieces = |bold: [bool; 3]| -> Vec<Piece> {
            (0..3)
                .map(|k| Piece {
                    bold: bold[k],
                    ..label(
                        60.0 + 200.0 * k as f32,
                        120.0 + 200.0 * k as f32,
                        642.0,
                        7.0,
                    )
                })
                .collect()
        };
        let found = field_labels(&fields, &pieces([false, false, true]));
        assert!(found[0].is_some() && found[1].is_some() && found[2].is_none());
        let found = field_labels(&fields, &pieces([true, true, false]));
        assert!(found.iter().all(Option::is_some), "{found:?}");
    }

    /// A line of only numbers (a row of values) is no label.
    #[test]
    fn a_row_of_values_is_no_label() {
        let fields = [field(60.0, 650.0, 300.0, 664.0)];
        let row = Piece {
            numeric: true,
            ..label(60.0, 140.0, 642.0, 7.0)
        };
        assert_eq!(field_labels(&fields, &[row])[0], None);
        assert!(field_labels(&fields, &[label(60.0, 140.0, 642.0, 7.0)])[0].is_some());
    }

    /// A text that reaches across the next box names none.
    #[test]
    fn a_text_over_two_boxes_names_neither() {
        let two = [
            field(60.0, 650.0, 200.0, 664.0),
            field(220.0, 650.0, 400.0, 664.0),
        ];
        let wide = label(60.0, 300.0, 642.0, 7.0);
        assert_eq!(field_labels(&two, &[wide]), vec![None, None]);
    }

    /// [`WIDE_SHARE`] both ways: a line under a box a little wider than it is its label, one
    /// more than the share wider is not.
    #[test]
    fn a_line_much_wider_than_its_box_is_no_label() {
        let fields = [field(100.0, 650.0, 140.0, 664.0)];
        let w = |share: f32| label(100.0, 100.0 + share * 40.0, 642.0, 7.0);
        assert!(field_labels(&fields, &[w(WIDE_SHARE - 0.1)])[0].is_some());
        assert!(field_labels(&fields, &[w(WIDE_SHARE + 0.1)])[0].is_none());
    }

    /// [`ACROSS_SHARE`] both ways: a label under the gap between two boxes of a row, mostly
    /// across the first box, names it; one that stands more in the gap names neither.
    #[test]
    fn a_label_in_the_gap_names_neither() {
        let fields = [
            field(60.0, 650.0, 200.0, 664.0),
            field(220.0, 650.0, 360.0, 664.0),
        ];
        let at = |share: f32| label(200.0 - share * 20.0, 220.0 - share * 20.0, 642.0, 7.0);
        assert_eq!(
            field_labels(&fields, &[at(ACROSS_SHARE + 0.05)])[0],
            Some((Side::Under, vec![0]))
        );
        assert_eq!(
            field_labels(&fields, &[at(ACROSS_SHARE - 0.05)]),
            vec![None, None]
        );
        // A hairline over the edge.
        assert_eq!(field_labels(&fields, &[at(0.05)]), vec![None, None]);
    }

    /// Labels over their boxes, the first missing, a line under the last box: each text goes
    /// to the box it is nearest to, and the line under the last box does not move the labels.
    #[test]
    fn each_text_goes_to_its_nearest_box() {
        let fields: Vec<FieldBox> = (0..3)
            .map(|k| {
                let y = 680.0 - 30.0 * k as f32;
                field(60.0, y, 300.0, y + 14.0)
            })
            .collect();
        let pieces = [
            label(60.0, 90.0, 650.0 + 16.0, 7.0),
            label(60.0, 90.0, 620.0 + 16.0, 7.0),
            label(60.0, 90.0, 611.0, 7.0),
        ];
        let found = field_labels(&fields, &pieces);
        assert_eq!(found[0], None);
        assert_eq!(found[1], Some((Side::Over, vec![0])));
        assert_eq!(found[2], Some((Side::Over, vec![1])));
    }

    /// A label left of its box on its line, in reach or ending in a colon; a box with a text
    /// of its own over it takes that one.
    #[test]
    fn a_label_left_on_the_line() {
        let fields = [field(120.0, 650.0, 300.0, 664.0)];
        let near = label(100.0, 115.0, 653.0, 7.0);
        assert_eq!(
            field_labels(&fields, &[near])[0],
            Some((Side::Left, vec![0]))
        );
        let far = label(40.0, 70.0, 653.0, 7.0);
        assert!(field_labels(&fields, &[far])[0].is_none());
        let colon = Piece { colon: true, ..far };
        assert_eq!(
            field_labels(&fields, &[colon])[0],
            Some((Side::Left, vec![0]))
        );
    }
    /// `rows` labels of 7 points from x 40 to 80 without colons, one every `pitch` points from
    /// 693 down, each on the line of a box from 200 (moved right by `shift` for each row after
    /// the first) to 400; with `right`, the boxes stand left (40 to 200) and the labels right
    /// of them from 203, within the label reach.
    fn column(rows: usize, pitch: f32, shift: f32, right: bool) -> (Vec<FieldBox>, Vec<Piece>) {
        let mut fields = Vec::new();
        let mut pieces = Vec::new();
        for r in 0..rows {
            let y = 693.0 - pitch * r as f32;
            let dx = if r == 0 { 0.0 } else { shift };
            if right {
                fields.push(field(40.0 + dx, y - 3.0, 200.0 + dx, y + 8.0));
                pieces.push(label(203.0, 243.0, y, 7.0));
            } else {
                fields.push(field(200.0 + dx, y - 3.0, 400.0 + dx, y + 8.0));
                pieces.push(label(40.0, 80.0, y, 7.0));
            }
        }
        (fields, pieces)
    }

    /// Labels without a colon far left of their boxes, or right of them, pair when their
    /// column supports them: two rows or more with the label column and the box column in
    /// line. One row alone pairs with nothing.
    #[test]
    fn labels_beside_far_boxes_pair_by_their_column() {
        for right in [false, true] {
            let side = if right { Side::Right } else { Side::Left };
            for rows in [2, 3, 7] {
                let (fields, pieces) = column(rows, 20.0, 0.0, right);
                let found = field_labels(&fields, &pieces);
                for (k, f) in found.iter().enumerate() {
                    assert_eq!(f, &Some((side, vec![k])), "{right} {rows}");
                }
            }
            let (fields, pieces) = column(1, 20.0, 0.0, right);
            assert_eq!(field_labels(&fields, &pieces), vec![None], "{right}");
        }
    }

    /// [`ALIGN_SHARE`] both ways, with the flat part up to [`TIE_SHARE`]: boxes out of line
    /// by less than the tie share are in line; by more than the align share they are no
    /// column; in between a row supports its column by a part, so two rows are not enough and
    /// more rows are (a support count on a soft ramp).
    #[test]
    fn a_column_holds_within_the_align_share() {
        let all = |rows: usize, shift: f32| {
            let (fields, pieces) = column(rows, 20.0, shift * 7.0, false);
            field_labels(&fields, &pieces).iter().all(Option::is_some)
        };
        assert!(all(2, TIE_SHARE - 0.05));
        assert!(!all(2, ALIGN_SHARE + 0.05));
        let part = (TIE_SHARE + ALIGN_SHARE) / 2.0;
        assert!(!all(2, part));
        assert!(all(5, part));
    }

    /// A bold text is a title, never a label by its column; and the lines of a paragraph
    /// beside a column of boxes are no labels: its lines stand closer than the rows of the
    /// boxes, and the lines between them stand on the line of no box.
    #[test]
    fn titles_and_paragraph_lines_are_no_column_labels() {
        let (fields, mut pieces) = column(3, 20.0, 0.0, false);
        for p in &mut pieces {
            p.bold = true;
        }
        assert!(field_labels(&fields, &pieces).iter().all(Option::is_none));
        // A paragraph of lines 8.4 points apart from 693, boxes every 25.2 points: every
        // third line meets a box.
        let fields: Vec<FieldBox> = (0..3)
            .map(|r| {
                let y = 693.0 - 25.2 * r as f32;
                field(200.0, y - 3.0, 400.0, y + 8.0)
            })
            .collect();
        let pieces: Vec<Piece> = (0..9)
            .map(|r| label(40.0, 80.0, 693.0 - 8.4 * r as f32, 7.0))
            .collect();
        assert!(field_labels(&fields, &pieces).iter().all(Option::is_none));
    }

    /// A line next to a column of rows, nearer than the pitch, that could be no label (a bold
    /// heading over it, a line across the boxes under it) bounds the column: the rows still
    /// pair. A short plain line in the label column without a box there is a line of the
    /// labels' text: the rows next to it pair with nothing.
    #[test]
    fn a_heading_or_a_line_across_bounds_a_column() {
        let pitch = 20.0;
        let (fields, rows) = column(3, pitch, 0.0, false);
        let near = 0.9 * pitch;
        let mut heading = label(40.0, 90.0, 693.0 + near, 7.0);
        heading.bold = true;
        let mut across = label(37.0, 420.0, 693.0 - 2.0 * pitch - near, 7.0);
        across.chars = 90;
        across.words = 16;
        for extra in [vec![heading], vec![across], vec![heading, across]] {
            let mut pieces = rows.clone();
            pieces.extend(extra.iter().copied());
            let found = field_labels(&fields, &pieces);
            assert!(found.iter().all(Option::is_some), "{extra:?}: {found:?}");
        }
        let mut plain = heading;
        plain.bold = false;
        let mut pieces = rows.clone();
        pieces.push(plain);
        let found = field_labels(&fields, &pieces);
        assert_eq!(found[0], None, "{found:?}");
    }

    /// Two rows in line but far apart, each bounded by bold titles over and under it (the
    /// same row on two copies of one form): their stacks hold no other row, so they are no
    /// column and pair with nothing. Moved near (one pitch apart, no title between), the same
    /// rows pair.
    #[test]
    fn rows_in_line_far_apart_are_no_column() {
        for apart in [200.0f32, 20.0] {
            let (fields, mut pieces) = column(2, apart, 0.0, false);
            if apart > 50.0 {
                for y in [693.0 + 12.0, 693.0 - 12.0, 493.0 + 12.0, 493.0 - 12.0] {
                    let mut t = label(40.0, 90.0, y, 7.0);
                    t.bold = true;
                    pieces.push(t);
                }
            }
            let found = field_labels(&fields, &pieces);
            let paired = found.iter().all(Option::is_some);
            assert_eq!(paired, apart < 50.0, "{apart}: {found:?}");
        }
    }

    /// `text` as a piece of 7 points from `x0` to `x1` on the baseline `y`, keyed by its text.
    fn named(text: &str, x0: f32, x1: f32, y: f32) -> Piece {
        Piece {
            chars: text.chars().count(),
            words: text.split_whitespace().count(),
            colon: text.ends_with(':'),
            key: text_key(text),
            ..label(x0, x1, y, 7.0)
        }
    }

    /// Four rows of boxes from 200 to 300, each with a unit right of it at 306 (the same two
    /// letters on every row, or with `mixed` another unit on each) and a label left of it from
    /// `x0` to `x1`, with a colon or not.
    fn units(x0: f32, x1: f32, colon: bool, mixed: bool) -> (Vec<FieldBox>, Vec<Piece>) {
        let names = [
            "Bins of the yard",
            "Carts of the gate",
            "Sacks of the mill",
            "Bales of hay",
        ];
        let mut fields = Vec::new();
        let mut pieces = Vec::new();
        for (r, name) in names.iter().enumerate() {
            let y = 693.0 - 20.0 * r as f32;
            fields.push(field(200.0, y - 3.0, 300.0, y + 8.0));
            let text = if colon {
                format!("{name}:")
            } else {
                name.to_string()
            };
            pieces.push(named(&text, x0, x1, y));
            let unit = if mixed {
                ["kg", "lb", "EUR", "pcs"][r]
            } else {
                "kg"
            };
            pieces.push(named(unit, 306.0, 318.0, y));
        }
        (fields, pieces)
    }

    /// A unit right of every box of a column names no box: the label left of the box keeps
    /// it, near or far, with a colon or without, and a colon label 10 points away too, the
    /// units alike or each another. With no label left of the boxes, the unit (the same text
    /// on every row) names nothing either.
    #[test]
    fn a_unit_column_right_of_the_boxes_names_no_box() {
        for (x0, x1, colon) in [
            (40.0, 80.0, false),
            (40.0, 80.0, true),
            (150.0, 196.0, true),
            (130.0, 190.0, true),
            (150.0, 196.0, false),
        ] {
            for mixed in [false, true] {
                let (fields, pieces) = units(x0, x1, colon, mixed);
                let found = field_labels(&fields, &pieces);
                for (k, f) in found.iter().enumerate() {
                    let want = Some((Side::Left, vec![2 * k]));
                    assert_eq!(f, &want, "{x0} {colon} {mixed}: {found:?}");
                }
            }
        }
        let (fields, pieces) = units(40.0, 80.0, false, false);
        let alone: Vec<Piece> = pieces.into_iter().filter(|p| p.b.x0 > 300.0).collect();
        let found = field_labels(&fields, &alone);
        assert!(found.iter().all(Option::is_none), "{found:?}");
    }

    /// Two address blocks in one column, the same three labels in each (no colons, far left
    /// of their boxes), the second block one pitch and a half under the first, or right under
    /// it: each label names its own box. The same text on two rows names nothing only right of
    /// the boxes (a unit); left of them it is a label set twice.
    #[test]
    fn two_blocks_with_the_same_labels_pair_each_row() {
        for gap in [30.0f32, 20.0] {
            let mut fields = Vec::new();
            let mut pieces = Vec::new();
            let mut y = 693.0;
            for block in 0..2 {
                if block == 1 {
                    y -= gap - 20.0;
                }
                for name in ["Name", "Street", "Town"] {
                    fields.push(field(200.0, y - 3.0, 400.0, y + 8.0));
                    pieces.push(named(name, 40.0, 70.0, y));
                    y -= 20.0;
                }
            }
            let found = field_labels(&fields, &pieces);
            for (k, f) in found.iter().enumerate() {
                assert_eq!(f, &Some((Side::Left, vec![k])), "{gap}: {found:?}");
            }
        }
    }

    /// A text right of a box names it by its column only within the label reach, as a text
    /// left of it does by the near rule: a column of labels right of the boxes at half a size
    /// pairs, the same column three reaches away does not.
    #[test]
    fn a_right_column_label_stands_within_the_reach() {
        for (gap, pairs) in [(0.5f32, true), (3.0 * LABEL_REACH, false)] {
            let names = ["Bins of the yard", "Carts of the gate", "Sacks of the mill"];
            let mut fields = Vec::new();
            let mut pieces = Vec::new();
            for (r, name) in names.iter().enumerate() {
                let y = 693.0 - 20.0 * r as f32;
                fields.push(field(40.0, y - 3.0, 200.0, y + 8.0));
                let x0 = 200.0 + gap * 7.0;
                pieces.push(named(name, x0, x0 + 60.0, y));
            }
            let found = field_labels(&fields, &pieces);
            assert_eq!(found.iter().all(Option::is_some), pairs, "{gap}: {found:?}");
            assert!(
                found.iter().flatten().all(|l| l.0 == Side::Right),
                "{found:?}"
            );
        }
    }

    /// Bold labels near their boxes keep them when a larger column of plain labels without
    /// colons stands elsewhere on the page: the column labels come after the count of bold
    /// labels and cannot turn the bold ones into titles (a form whose month rows are set
    /// bold beside their boxes, with a block of plain rows lower on the page).
    #[test]
    fn bold_near_labels_keep_their_boxes_beside_a_plain_column() {
        let mut fields = Vec::new();
        let mut pieces = Vec::new();
        for (r, name) in ["Month one", "Month two", "Month three"].iter().enumerate() {
            let y = 693.0 - 20.0 * r as f32;
            fields.push(field(100.0, y - 3.0, 200.0, y + 8.0));
            pieces.push(Piece {
                bold: true,
                ..named(name, 40.0, 92.0, y)
            });
        }
        for (r, name) in ["Lane", "Town", "Shed", "Gate", "Yard"].iter().enumerate() {
            let y = 500.0 - 20.0 * r as f32;
            fields.push(field(200.0, y - 3.0, 400.0, y + 8.0));
            pieces.push(named(&format!("{name} of the mill"), 40.0, 100.0, y));
        }
        let found = field_labels(&fields, &pieces);
        for k in 0..3 {
            assert_eq!(found[k], Some((Side::Left, vec![k])), "{found:?}");
        }
        assert!(found[3..].iter().all(Option::is_some), "{found:?}");
    }

    /// Single letters stacked at their own leading beside a stack of touching boxes on the
    /// same pitch (a word set upright beside a column of fields, as "Code" beside the boxes of
    /// a tax form) name no box: one letter is no label, at several sizes and leadings.
    #[test]
    fn stacked_single_letters_name_no_box() {
        for (size, lead) in [(7.0f32, 9.0f32), (9.0, 11.0), (6.0, 6.5)] {
            let fields: Vec<FieldBox> = (0..6)
                .map(|r| {
                    let y = 693.0 - lead * r as f32;
                    field(
                        200.0,
                        y - 0.5 * (lead - size),
                        300.0,
                        y + 0.5 * (lead + size),
                    )
                })
                .collect();
            let pieces: Vec<Piece> = "CODEAB"
                .chars()
                .enumerate()
                .map(|(r, c)| Piece {
                    size,
                    ..named(
                        &c.to_string(),
                        40.0,
                        40.0 + 0.7 * size,
                        693.0 - lead * r as f32,
                    )
                })
                .collect();
            let found = field_labels(&fields, &pieces);
            assert!(
                found.iter().all(Option::is_none),
                "{size} {lead}: {found:?}"
            );
        }
    }

    /// The column rule costs work in about the rows, not their square or cube: a column of 800
    /// rows takes less than 40 times the steps of one of 50 (16 times the rows; a log factor
    /// and the sort leave room, a square would be 256 times).
    #[test]
    fn a_long_column_costs_work_in_its_rows() {
        let steps = |rows: usize| {
            let (fields, pieces) = column(rows, 20.0, 0.0, false);
            let before = crate::work::work_steps();
            let found = field_labels(&fields, &pieces);
            let after = crate::work::work_steps();
            assert!(found.iter().all(Option::is_some), "{rows}");
            after.zip(before).map(|(a, b)| a - b)
        };
        if let (Some(small), Some(large)) = (steps(50), steps(800)) {
            assert!(large < 40 * small, "{small} {large}");
        }
    }

    /// A small change that keeps the meaning keeps the read of a column: the labels split
    /// into two pieces each, the page scaled by 1.7 and shifted, at four and seven rows.
    #[test]
    fn a_column_reads_the_same_split_scaled_and_shifted() {
        for rows in [4, 7] {
            let (fields, pieces) = column(rows, 20.0, 0.0, false);
            let want = field_labels(&fields, &pieces);
            let split: Vec<Piece> = pieces
                .iter()
                .flat_map(|p| {
                    let m = (p.b.x0 + p.b.x1) / 2.0;
                    [
                        Piece {
                            b: Bounds { x1: m - 1.0, ..p.b },
                            ..*p
                        },
                        Piece {
                            b: Bounds { x0: m + 1.0, ..p.b },
                            ..*p
                        },
                    ]
                })
                .collect();
            let got = field_labels(&fields, &split);
            let sides = |l: &[Label]| {
                l.iter()
                    .map(|f| f.as_ref().map(|x| x.0))
                    .collect::<Vec<_>>()
            };
            assert_eq!(sides(&got), sides(&want), "split {rows}");
            let move_b = |b: &Bounds| Bounds {
                x0: 1.7 * b.x0 + 13.0,
                y0: 1.7 * b.y0 - 400.0,
                x1: 1.7 * b.x1 + 13.0,
                y1: 1.7 * b.y1 - 400.0,
            };
            let fields2: Vec<FieldBox> = fields
                .iter()
                .map(|f| FieldBox {
                    b: move_b(&f.b),
                    ..*f
                })
                .collect();
            let pieces2: Vec<Piece> = pieces
                .iter()
                .map(|p| Piece {
                    b: move_b(&p.b),
                    size: 1.7 * p.size,
                    ..*p
                })
                .collect();
            assert_eq!(field_labels(&fields2, &pieces2), want, "scaled {rows}");
        }
    }

    /// A side note wrapped into short lines at its leading, beside a stack of tall boxes that
    /// touch each other: each line stands on some box, and a few lines may even be set alike
    /// against theirs, but the note is one text and names no box (the shape of a note beside
    /// a table of fields). The walk over the lines finds the lines that are no row.
    #[test]
    fn a_wrapped_note_beside_stacked_boxes_names_none() {
        for (size, lead, tall) in [(9.0f32, 1.1f32, 1.6f32), (7.0, 1.2, 1.4), (12.0, 1.15, 2.0)] {
            let fields: Vec<FieldBox> = (0..5)
                .map(|r| {
                    let y1 = 700.0 - tall * size * r as f32;
                    field(200.0, y1 - tall * size, 400.0, y1)
                })
                .collect();
            let pieces: Vec<Piece> = (0..7)
                .map(|r| {
                    label(
                        40.0,
                        70.0 + 9.0 * (r % 3) as f32,
                        690.0 - lead * size * r as f32,
                        size,
                    )
                })
                .collect();
            let found = field_labels(&fields, &pieces);
            assert!(
                found.iter().all(Option::is_none),
                "{size} {lead} {tall}: {found:?}"
            );
        }
    }

    /// Two boxes far to the right, each with a text over it at `gap`: the page prints its
    /// labels over the boxes. And, with `under`, as many boxes with a text under them.
    fn support(over: usize, under: usize, gap: f32) -> (Vec<FieldBox>, Vec<Piece>) {
        let (mut fields, mut pieces) = (Vec::new(), Vec::new());
        for k in 0..over + under {
            let y = 680.0 - 40.0 * k as f32;
            fields.push(field(400.0, y, 540.0, y + 14.0));
            pieces.push(if k < over {
                label(400.0, 430.0, y + 14.0 + gap + 1.4, 7.0)
            } else {
                label(400.0, 430.0, y - gap - 5.04, 7.0)
            });
        }
        (fields, pieces)
    }

    /// Box `A` over box `B`, a text between them `gap` over `B` and `gap - margin` under `A`,
    /// with the page's support: which box the text names.
    fn between(
        over: usize,
        under: usize,
        gap: f32,
        margin: f32,
    ) -> Vec<Option<(Side, Vec<usize>)>> {
        let (mut fields, mut pieces) = support(over, under, gap);
        let b_top = 600.0;
        let t0 = b_top + gap;
        let t1 = t0 + 6.44;
        let a_y0 = t1 + gap - margin;
        fields.push(field(60.0, a_y0, 300.0, a_y0 + 14.0));
        fields.push(field(60.0, b_top - 14.0, 300.0, b_top));
        pieces.push(label(60.0, 90.0, t0 + 1.4, 7.0));
        let n = fields.len();
        field_labels(&fields, &pieces)[n - 2..].to_vec()
    }

    /// [`CLEAR_SHARE`] both ways: against the support of the page, a text clearly nearer to
    /// one box names it, one nearer by less goes to the box on the page's side at its gap.
    #[test]
    fn a_clear_margin_wins_against_the_support() {
        let p = 2;
        let clear = between(2, 0, 6.0, (CLEAR_SHARE + 0.05) * 7.0);
        assert_eq!(clear[0], Some((Side::Under, vec![p])), "{clear:?}");
        assert_eq!(clear[1], None);
        let small = between(2, 0, 6.0, (CLEAR_SHARE - 0.05) * 7.0);
        assert_eq!(small[0], None, "{small:?}");
        assert_eq!(small[1], Some((Side::Over, vec![p])));
    }

    /// The ramp: with three of four texts over their boxes (a share of 0.75), the side of the
    /// page overrules a margin of 0.2 sizes (it needs 0.7), and not one of 0.3 (it needs 0.8):
    /// the text names neither.
    #[test]
    fn a_larger_margin_needs_more_support() {
        let p = 4;
        let small = between(3, 1, 6.0, 0.2 * 7.0);
        assert_eq!(small[1], Some((Side::Over, vec![p])), "{small:?}");
        let larger = between(3, 1, 6.0, 0.3 * 7.0);
        assert_eq!(larger, vec![None, None], "{larger:?}");
    }

    /// The title at the start of a row of check boxes names no text field over it; the same
    /// text with no check box after it does, and so does a text with another text between it
    /// and the boxes on its line (they are another column's), or with one box after it only
    /// (a column of boxes that meets its line).
    #[test]
    fn the_title_of_a_row_of_marks_names_no_text_field() {
        let text = field(60.0, 680.0, 300.0, 694.0);
        let mark = |x: f32| FieldBox {
            b: b(x, 668.0, x + 10.0, 678.0),
            mark: true,
        };
        let title = label(62.0, 90.0, 671.0, 7.0);
        let row = [text, mark(130.0), mark(150.0)];
        assert_eq!(field_labels(&row, &[title])[0], None);
        assert_eq!(
            field_labels(&[text], &[title])[0],
            Some((Side::Under, vec![0]))
        );
        let other = label(100.0, 120.0, 671.0, 7.0);
        assert_eq!(
            field_labels(&row, &[title, other])[0],
            Some((Side::Under, vec![0]))
        );
        assert_eq!(
            field_labels(&[text, mark(130.0)], &[title])[0],
            Some((Side::Under, vec![0]))
        );
    }

    /// A box with a title just over it and its own label under it, on a page that prints its
    /// labels under the boxes: the title, aligned with the box within the reach, is nearer and
    /// names it; just past the reach (neither its left edge nor its middle aligned), the own
    /// label wins.
    #[test]
    fn a_title_not_aligned_gives_way_to_the_own_label() {
        let (mut fields, mut pieces) = support(0, 2, 3.0);
        fields.push(field(60.0, 600.0, 400.0, 614.0));
        pieces.push(label(60.0, 90.0, 600.0 - 7.0 - 5.04, 7.0));
        let reach = LABEL_REACH * 7.0;
        let with = |x0: f32| {
            let mut all = pieces.clone();
            all.push(label(x0, x0 + 30.0, 614.0 + 0.5 + 1.4, 7.0));
            field_labels(&fields, &all)[2].clone()
        };
        assert_eq!(with(60.0 + reach - 0.5), Some((Side::Over, vec![3])));
        assert_eq!(with(60.0 + reach + 0.5), Some((Side::Under, vec![2])));
    }

    /// A field with many texts under it counts once in the support: two fields with a label
    /// over them outweigh one field with three texts under it, and a label just over its box,
    /// as near under the box above, goes to its own box (the shape of a form of boxed fields
    /// with a stack of option names under one field).
    #[test]
    fn each_field_counts_once_in_the_support() {
        let fields = [
            field(60.0, 674.0, 300.0, 686.0),
            field(60.0, 650.0, 300.0, 662.0),
            field(400.0, 674.0, 540.0, 686.0),
            field(400.0, 600.0, 540.0, 612.0),
        ];
        let mut pieces = vec![
            label(60.0, 90.0, 690.0, 7.0),
            label(60.0, 90.0, 666.0, 7.0),
            label(400.0, 430.0, 690.0, 7.0),
        ];
        for x in [400.0, 440.0, 480.0] {
            pieces.push(label(x, x + 20.0, 592.96, 7.0));
        }
        let found = field_labels(&fields, &pieces);
        assert_eq!(found[1], Some((Side::Over, vec![1])), "{found:?}");
        assert_eq!(found[0], Some((Side::Over, vec![0])), "{found:?}");
    }

    /// A text the page's side would take only at another gap than the page's labels stand at
    /// (more than [`TIE_SHARE`] off) is not supported: the nearer place wins by distance.
    #[test]
    fn a_place_at_another_gap_is_not_supported() {
        let fields = [
            field(79.0, 606.0, 266.0, 624.0),
            field(79.0, 576.0, 223.0, 594.0),
            field(400.0, 606.0, 540.0, 624.0),
            field(400.0, 576.0, 540.0, 594.0),
        ];
        // At 6 points the ink stands 1.2 under the baseline and 4.32 over it.
        let pieces = [
            label(82.0, 92.0, 599.7, 6.0),
            label(400.0, 430.0, 624.0 + 1.73 + 1.2, 6.0),
            label(400.0, 430.0, 594.0 + 1.73 + 1.2, 6.0),
        ];
        let found = field_labels(&fields, &pieces);
        assert_eq!(found[0], Some((Side::Under, vec![0])), "{found:?}");
        assert_eq!(found[1], None, "{found:?}");
    }

    /// A text a check box claims (its label beside it) and a text field may name goes to the
    /// nearer of the two; as near to both, to neither.
    #[test]
    fn a_claimed_text_goes_to_the_nearer_field() {
        let fields = [
            field(60.0, 680.0, 300.0, 694.0),
            FieldBox {
                b: b(200.0, 668.0, 208.0, 676.0),
                mark: true,
            },
        ];
        // The text stands 5.96 under the text field.
        let with = |gap: f32| {
            let p = Piece {
                claim: Some((1, gap)),
                ..label(211.0, 240.0, 669.0, 7.0)
            };
            field_labels_owned(&fields, &[p])
        };
        let (found, owner) = with(3.0);
        assert_eq!((found[0].clone(), owner[0]), (None, Went::Box(1)));
        let (found, owner) = with(10.0);
        assert_eq!(found[0], Some((Side::Under, vec![0])));
        assert_eq!(owner[0], Went::Box(0));
        let (found, owner) = with(5.96);
        assert_eq!((found[0].clone(), owner[0]), (None, Went::Neither));
    }

    /// A check box that reaches a text over it by its own gap and claims it by another reading
    /// (a far line of its name) competes at the nearer of the two gaps.
    #[test]
    fn a_claim_nearer_than_the_box_counts() {
        let fields = [
            field(60.0, 680.0, 300.0, 694.0),
            FieldBox {
                b: b(200.0, 660.0, 208.0, 668.0),
                mark: true,
            },
        ];
        // The text stands 4.0 over the check box and 3.4 under the text field: as near to both.
        let with = |claim: Option<f32>| {
            let p = Piece {
                claim: claim.map(|d| (1, d)),
                ..label(201.0, 207.0, 673.0, 5.0)
            };
            field_labels_owned(&fields, &[p]).1[0]
        };
        assert_eq!(with(None), Went::Neither);
        assert_eq!(with(Some(1.0)), Went::Box(1));
        assert_eq!(with(Some(6.0)), Went::Neither);
    }
}
