// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Check boxes and the marks in them. A box for one mark (see
//! [`super::drawn::glyph_boxes_found`]) that is about square and about as high as the text
//! beside it is a check box; ink a host found on the page (strokes, a tick glyph) whose most
//! part lies inside it is its mark. A box carries [`Tick::Checked`], [`Tick::Unchecked`] or
//! [`Tick::Unsure`] when its ink lies only partly inside.
//!
//! The host says where a box's state goes in its text; this module only reads the drawing.

use std::collections::HashMap;

use crate::region::Bounds;
use crate::work;

/// The state of a check box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tick {
    Checked,
    Unchecked,
    /// Ink lies partly inside the box: the box may be ticked, or the ink may be something
    /// drawn beside it.
    Unsure,
}

/// A check box found on a page: its bounds, its state, and the marks (indices into the
/// `marks` handed in) that made the state.
#[derive(Debug, Clone, PartialEq)]
pub struct TickBox {
    pub bounds: Bounds,
    pub tick: Tick,
    pub marks: Vec<usize>,
}

/// A box drawn inside another, each side within this many body text sizes of the other's,
/// is the same box drawn twice (a frame and its fill a quarter point inside it, as forms draw
/// their check boxes): it is one box, the outer one. Relative, so that the form printed larger
/// or smaller nests the same; a box of its own inside a box (a box in a cell) is smaller by
/// at least a line of text, four times this.
pub const NEST: f32 = 0.25;

/// A check box is about square: its long side is at most this many times its short side. A
/// box for a mark that is longer (a field for a short value, a cell of a comb field drawn
/// wide) holds a character, not a tick.
pub const SQUARE: f32 = 1.25;

/// A check box is at least this many body text sizes high and wide (the forms draw them 0.8
/// to 0.9 sizes): a smaller square (a square bullet, a dot of a dotted rule) is set at about
/// the height of a small letter, half a size, and is no box to tick.
pub const MIN_SIDE: f32 = 0.6;

/// Boxes whose facing sides are this close (in body text sizes) and that share at least half
/// their height or width are the cells of one comb field (a box a character): a character in
/// such a cell is a value, not a tick, and its cells are no check boxes. Check boxes of a row
/// of options stand a label apart.
pub const COMB_GAP: f32 = 0.25;

/// Ink is the mark of a box when at least this share of its area lies inside the box: most
/// of it, so a tick drawn a little over the frame still counts.
pub const INSIDE: f32 = 0.75;

/// Ink with less than this share of its area inside a box is ink beside the box, not its mark
/// (a label that touches the frame). Between this and [`INSIDE`] the box is [`Tick::Unsure`]:
/// a value near a limit lowers the certainty instead of flipping the state.
pub const BESIDE: f32 = 0.25;

/// Ink more than this many times the box's longer side high or wide is a drawing over the
/// box (a frame, a background), not its mark.
pub const MARK_MOST: f32 = 1.5;

/// Boxes one page looks at; past them the rest are not read as check boxes, and the host
/// says so.
pub const MAX_TICK_BOXES: usize = 4_096;

/// The check boxes among `boxes` (the boxes for one mark of a page, as found) at the body
/// text size `body`, each with the state `marks` (the ink a host found on the page) give it,
/// in the order of their places (top to bottom, then left to right). And whether boxes past
/// [`MAX_TICK_BOXES`] were left out.
///
/// The work grows with the boxes and the marks: the marks are looked up by the square of the
/// largest box they may belong to.
pub fn check_boxes(boxes: &[Bounds], body: f32, marks: &[Bounds]) -> (Vec<TickBox>, bool) {
    if body <= 0.0 || boxes.is_empty() {
        return (Vec::new(), false);
    }
    work::add(boxes.len() as u64);
    // Only boxes of the shape and size of a check box count against the bound: a page of many
    // small squares (a dot plot) has no check box to leave out.
    let fits = |b: &&Bounds| {
        let (w, h) = (b.x1 - b.x0, b.y1 - b.y0);
        let (short_side, long_side) = (w.min(h), w.max(h));
        long_side <= SQUARE * short_side && short_side >= MIN_SIDE * body
    };
    let mut boxes: Vec<Bounds> = boxes.iter().filter(fits).copied().collect();
    let short = boxes.len() > MAX_TICK_BOXES;
    boxes.truncate(MAX_TICK_BOXES);
    // Larger first, so an outer box is kept before the boxes nested in it.
    boxes.sort_by(|a, b| {
        area(b)
            .total_cmp(&area(a))
            .then(a.x0.total_cmp(&b.x0))
            .then(a.y0.total_cmp(&b.y0))
    });
    let nest = NEST * body;
    let mut kept: Vec<Bounds> = Vec::new();
    // The kept boxes by the square of the largest box they can be, for the nest and comb looks.
    let reach = (super::drawn::GLYPH_BOX * body).max(f32::EPSILON);
    let square = |v: f32| (v / reach).floor() as i64;
    let mut by_square: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    let near = |by_square: &HashMap<(i64, i64), Vec<usize>>, b: &Bounds| -> Vec<usize> {
        let (i, j) = (square(b.x0), square(b.y0));
        let mut out = Vec::new();
        for di in -1..=1 {
            for dj in -1..=1 {
                if let Some(v) = by_square.get(&(i + di, j + dj)) {
                    work::add(v.len() as u64);
                    out.extend(v.iter().copied());
                }
            }
        }
        out
    };
    for b in boxes {
        let nested = near(&by_square, &b).into_iter().any(|k| {
            let o = &kept[k];
            b.x0 >= o.x0 - nest * 0.1
                && b.y0 >= o.y0 - nest * 0.1
                && b.x1 <= o.x1 + nest * 0.1
                && b.y1 <= o.y1 + nest * 0.1
                && b.x0 - o.x0 <= nest
                && b.y0 - o.y0 <= nest
                && o.x1 - b.x1 <= nest
                && o.y1 - b.y1 <= nest
        });
        // A box inside a kept box, nested or smaller, is drawn in it: the fill or the mark of
        // that box (a square filled inside it), no box of its own.
        let inside = near(&by_square, &b).into_iter().any(|k| {
            let o = &kept[k];
            b.x0 >= o.x0 && b.y0 >= o.y0 && b.x1 <= o.x1 && b.y1 <= o.y1
        });
        if nested || inside {
            continue;
        }
        by_square
            .entry((square(b.x0), square(b.y0)))
            .or_default()
            .push(kept.len());
        kept.push(b);
    }
    // Cells of a comb field: a box with a neighbour close beside it, sharing half its side.
    let gap = COMB_GAP * body;
    let comb: Vec<bool> = kept
        .iter()
        .enumerate()
        .map(|(k, b)| {
            near(&by_square, b).into_iter().any(|o| {
                if o == k {
                    return false;
                }
                let o = &kept[o];
                let across = overlap(b.y0, b.y1, o.y0, o.y1)
                    >= 0.5 * (b.y1 - b.y0).min(o.y1 - o.y0)
                    && (o.x0 - b.x1).abs().min((b.x0 - o.x1).abs()) <= gap;
                let down = overlap(b.x0, b.x1, o.x0, o.x1) >= 0.5 * (b.x1 - b.x0).min(o.x1 - o.x0)
                    && (o.y0 - b.y1).abs().min((b.y0 - o.y1).abs()) <= gap;
                across || down
            })
        })
        .collect();
    // The marks by the square they start in; a mark of a box starts at most one square left
    // of or below the box (it is at most [`MARK_MOST`] boxes wide, and a box at most a square).
    let mut marks_at: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    for (k, m) in marks.iter().enumerate() {
        if m.x1 - m.x0 > MARK_MOST * reach || m.y1 - m.y0 > MARK_MOST * reach {
            continue;
        }
        marks_at
            .entry((square(m.x0), square(m.y0)))
            .or_default()
            .push(k);
    }
    work::add(marks.len() as u64);
    let mut out = Vec::new();
    for (k, b) in kept.into_iter().enumerate() {
        let (w, h) = (b.x1 - b.x0, b.y1 - b.y0);
        let (short_side, long_side) = (w.min(h), w.max(h));
        if comb[k] || long_side > SQUARE * short_side || short_side < MIN_SIDE * body {
            continue;
        }
        let (i, j) = (square(b.x0), square(b.y0));
        let mut tick = Tick::Unchecked;
        let mut used = Vec::new();
        for di in -2..=1 {
            for dj in -2..=1 {
                let Some(list) = marks_at.get(&(i + di, j + dj)) else {
                    continue;
                };
                work::add(list.len() as u64);
                for &m in list {
                    let mk = &marks[m];
                    if mk.x1 - mk.x0 > MARK_MOST * long_side
                        || mk.y1 - mk.y0 > MARK_MOST * long_side
                    {
                        continue;
                    }
                    let share = inside_share(mk, &b);
                    if share >= INSIDE {
                        used.push(m);
                        if tick == Tick::Unchecked {
                            tick = Tick::Checked;
                        }
                    } else if share >= BESIDE {
                        used.push(m);
                        tick = Tick::Unsure;
                    }
                }
            }
        }
        used.sort_unstable();
        out.push(TickBox {
            bounds: b,
            tick,
            marks: used,
        });
    }
    out.sort_by(|a, b| {
        b.bounds
            .y1
            .total_cmp(&a.bounds.y1)
            .then(a.bounds.x0.total_cmp(&b.bounds.x0))
    });
    (out, short)
}

/// Where the label of a check box stands (see [`labels`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Label {
    /// Text right of the box on its line: the label a form sets after its box.
    Right,
    /// Text left of the box on its line, none right of it.
    Left,
    /// In a grid of options: the box shares a row or a column with another box, and its row
    /// head stands left of it on its line or its column head above it.
    Heads,
    /// No text names the box.
    None,
}

/// Text this many body sizes or less from a box on its line is its label (the forms set it
/// a third to two thirds of a size away, 2 to 6 points at 9 points). Farther text on the line
/// is another option's or a row head. Relative, so that the form at another scale pairs
/// the same.
pub const LABEL_REACH: f32 = 2.0;

/// Where the label of each of `boxes` (check boxes, as [`check_boxes`] gives them) stands among
/// `texts` (the bounds of the page's glyphs) at the body size `body`: right of it on its line
/// within [`LABEL_REACH`], else left of it within that reach, else its row or column head in a
/// grid of boxes, else none. With each, the text nearest to the box on its line (left or
/// right, at any distance), when there is one: the host sets the box on that text's baseline.
///
/// A text is on the line of a box when it shares half the height of the lower of the two.
/// The texts are looked up by the row and the column of the square of [`LABEL_REACH`] they
/// stand in, so the work grows with the texts and the boxes.
pub fn labels(boxes: &[Bounds], texts: &[Bounds], body: f32) -> Vec<(Label, Option<usize>)> {
    let reach = (LABEL_REACH * body).max(f32::EPSILON);
    let cell = |v: f32| (v / reach).floor() as i64;
    let mut rows: HashMap<i64, Vec<usize>> = HashMap::new();
    let mut cols: HashMap<i64, Vec<usize>> = HashMap::new();
    for (k, t) in texts.iter().enumerate() {
        for r in cell(t.y0)..=cell(t.y1).min(cell(t.y0).saturating_add(4)) {
            rows.entry(r).or_default().push(k);
        }
        for c in cell(t.x0)..=cell(t.x1).min(cell(t.x0).saturating_add(4)) {
            cols.entry(c).or_default().push(k);
        }
    }
    work::add(texts.len() as u64 + boxes.len() as u64);
    let on_line = |b: &Bounds, t: &Bounds| {
        overlap(b.y0, b.y1, t.y0, t.y1) >= 0.5 * (b.y1 - b.y0).min(t.y1 - t.y0)
    };
    // Texts that may share the line of `b`, each once.
    let line_texts = |b: &Bounds| -> Vec<usize> {
        let mut v: Vec<usize> = (cell(b.y0)..=cell(b.y1))
            .filter_map(|r| rows.get(&r))
            .flatten()
            .copied()
            .collect();
        work::add(v.len() as u64);
        v.sort_unstable();
        v.dedup();
        v.retain(|&k| on_line(b, &texts[k]));
        v
    };
    // A box has a column head when a text stands above it within the reach, or a box of its
    // column does that has one: the head of a column of a grid stands over its first row only.
    // A text far above the box (the heading of a part of the page) is no head of it.
    let mut top_first: Vec<usize> = (0..boxes.len()).collect();
    top_first.sort_by(|&a, &b| boxes[b].y1.total_cmp(&boxes[a].y1));
    let mut col_heads = vec![false; boxes.len()];
    for (i, &k) in top_first.iter().enumerate() {
        let b = &boxes[k];
        let below = |t: &Bounds| t.y0 >= b.y1 && t.y0 - b.y1 <= reach;
        let direct = (cell(b.x0)..=cell(b.x1))
            .filter_map(|c| cols.get(&c))
            .flatten()
            .any(|&t| {
                work::add(1);
                let t = &texts[t];
                below(t) && overlap(b.x0, b.x1, t.x0, t.x1) > 0.0
            });
        work::add(i as u64);
        col_heads[k] = direct
            || top_first[..i].iter().any(|&o| {
                let ob = &boxes[o];
                col_heads[o]
                    && below(ob)
                    && overlap(b.x0, b.x1, ob.x0, ob.x1) >= 0.5 * (b.x1 - b.x0).min(ob.x1 - ob.x0)
            });
    }
    // First the label beside each box: `None` in the first place when it has none, with the
    // nearest text of its line and whether a text stands left of it.
    let beside: Vec<(Option<Label>, Option<usize>, bool)> = boxes
        .iter()
        .map(|b| {
            let line = line_texts(b);
            let half = 0.5 * (b.x1 - b.x0);
            // The distance of a text on the line from the box, right of it or left of it.
            let right_of = |t: &Bounds| (t.x0 >= b.x1 - half).then(|| (t.x0 - b.x1).max(0.0));
            let left_of = |t: &Bounds| (t.x1 <= b.x0 + half).then(|| (b.x0 - t.x1).max(0.0));
            let nearest = |side: &dyn Fn(&Bounds) -> Option<f32>| {
                line.iter()
                    .filter_map(|&t| side(&texts[t]).map(|d| (d, t)))
                    .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
            };
            let (right, left) = (nearest(&right_of), nearest(&left_of));
            let near = match (right, left) {
                (Some(r), Some(l)) => Some(if r.0 <= l.0 { r.1 } else { l.1 }),
                (r, l) => r.or(l).map(|n| n.1),
            };
            if let Some(r) = right.filter(|r| r.0 <= reach) {
                return (Some(Label::Right), Some(r.1), left.is_some());
            }
            if let Some(l) = left.filter(|l| l.0 <= reach) {
                return (Some(Label::Left), Some(l.1), true);
            }
            (None, near, left.is_some())
        })
        .collect();
    // Then the grids: a box without a label beside it, with another such box on its line or in
    // its column, a row head left of it and a column head over it. A box labelled beside it is
    // an option of its own and makes no grid with its neighbour.
    beside
        .iter()
        .enumerate()
        .map(|(k, &(label, near, row_head))| {
            if let Some(label) = label {
                return (label, near);
            }
            let b = &boxes[k];
            work::add(boxes.len() as u64);
            let in_grid = boxes.iter().enumerate().any(|(o, ob)| {
                o != k
                    && beside[o].0.is_none()
                    && (on_line(b, ob)
                        || overlap(b.x0, b.x1, ob.x0, ob.x1)
                            >= 0.5 * (b.x1 - b.x0).min(ob.x1 - ob.x0))
            });
            if in_grid && row_head && col_heads[k] {
                (Label::Heads, near)
            } else {
                (Label::None, near)
            }
        })
        .collect()
}

fn area(b: &Bounds) -> f32 {
    (b.x1 - b.x0).max(0.0) * (b.y1 - b.y0).max(0.0)
}

/// The length the ranges `a0..a1` and `b0..b1` share.
fn overlap(a0: f32, a1: f32, b0: f32, b1: f32) -> f32 {
    (a1.min(b1) - a0.max(b0)).max(0.0)
}

/// The share of the ink `m` that lies inside the box `b`: of its area, or for ink without an
/// area (a straight stroke along an axis) of its length.
fn inside_share(m: &Bounds, b: &Bounds) -> f32 {
    let (w, h) = (m.x1 - m.x0, m.y1 - m.y0);
    let (sx, sy) = (
        overlap(m.x0, m.x1, b.x0, b.x1),
        overlap(m.y0, m.y1, b.y0, b.y1),
    );
    let along = |s: f32, len: f32, lo: f32, hi: f32, at: f32| {
        if len > 0.0 {
            s / len
        } else if at >= lo && at <= hi {
            1.0
        } else {
            0.0
        }
    };
    along(sx, w, b.x0, b.x1, m.x0) * along(sy, h, b.y0, b.y1, m.y0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(x0: f32, y0: f32, x1: f32, y1: f32) -> Bounds {
        Bounds { x0, y0, x1, y1 }
    }

    /// The states of the check boxes of `boxes` with `marks` at body size 9.
    fn ticks(boxes: &[Bounds], marks: &[Bounds]) -> Vec<Tick> {
        check_boxes(boxes, 9.0, marks)
            .0
            .into_iter()
            .map(|t| t.tick)
            .collect()
    }

    /// The states of the check boxes of `boxes` with `marks` at body size `body`.
    fn ticks_at(body: f32, boxes: &[Bounds], marks: &[Bounds]) -> Vec<Tick> {
        check_boxes(boxes, body, marks)
            .0
            .into_iter()
            .map(|t| t.tick)
            .collect()
    }

    /// A box of 8 points at (100, 100).
    fn eight() -> Bounds {
        b(100.0, 100.0, 108.0, 108.0)
    }

    #[test]
    fn a_cross_inside_is_a_tick_and_none_is_no_tick() {
        assert_eq!(
            ticks(&[eight()], &[b(101.5, 101.5, 106.5, 106.5)]),
            [Tick::Checked]
        );
        assert_eq!(ticks(&[eight()], &[]), [Tick::Unchecked]);
    }

    /// [`INSIDE`] and [`BESIDE`] both ways: a cross moved right by a share of its width.
    #[test]
    fn the_share_inside_moves_the_state_both_ways() {
        let cross = |shift: f32| b(101.0 + shift, 101.0, 107.0 + shift, 107.0);
        // 7 of 6 points inside: all of it.
        assert_eq!(ticks(&[eight()], &[cross(0.0)]), [Tick::Checked]);
        // 0.8 inside (6 - 1.2 of 6): over INSIDE.
        assert_eq!(ticks(&[eight()], &[cross(2.2)]), [Tick::Checked]);
        // 0.7 inside: under INSIDE, over BESIDE.
        assert_eq!(ticks(&[eight()], &[cross(2.8)]), [Tick::Unsure]);
        // 0.3 inside: still over BESIDE.
        assert_eq!(ticks(&[eight()], &[cross(5.2)]), [Tick::Unsure]);
        // 0.2 inside: under BESIDE, ink beside the box.
        assert_eq!(ticks(&[eight()], &[cross(5.8)]), [Tick::Unchecked]);
    }

    /// [`NEST`] both ways: a frame and its fill a quarter point inside are one box; a box a
    /// line of text inside another is a box of its own (and then neither is square enough
    /// to matter: only the count of boxes is looked at).
    #[test]
    fn a_box_drawn_twice_is_one_box() {
        let inner = b(100.25, 100.25, 107.75, 107.75);
        assert_eq!(ticks(&[eight(), inner], &[]), [Tick::Unchecked]);
        // 2 points in on each side at 9 points: past 0.25 sizes (2.25) on no side, one box.
        let near = b(102.0, 102.0, 106.0, 106.0);
        assert_eq!(check_boxes(&[eight(), near], 9.0, &[]).0.len(), 1);
        // A frame drawn again a fifth of a point larger on one side: still one box.
        let again = b(100.0, 100.0, 108.2, 108.0);
        assert_eq!(check_boxes(&[eight(), again], 9.0, &[]).0.len(), 1);
        // A box 3 points over (past 0.25 sizes) and out of it: a box of its own.
        let over = b(103.0, 100.0, 111.0, 108.0);
        assert_eq!(check_boxes(&[eight(), over], 9.0, &[]).0.len(), 2);
        // A box inside it, past the nest, is its mark (see
        // `a_box_inside_a_box_is_no_box_of_its_own`).
        let far = b(102.5, 102.5, 105.5, 105.5);
        assert_eq!(ticks_at(5.0, &[eight(), far], &[far]), [Tick::Checked]);
    }

    /// A smaller box drawn inside a box (a square filled in it) is no box of its own.
    #[test]
    fn a_box_inside_a_box_is_no_box_of_its_own() {
        let inner = b(102.5, 102.5, 105.5, 105.5);
        assert_eq!(check_boxes(&[eight(), inner], 5.0, &[]).0.len(), 1);
        // Beside it, it is one.
        let beside = b(120.0, 100.0, 123.0, 103.0);
        assert_eq!(check_boxes(&[eight(), beside], 5.0, &[]).0.len(), 2);
    }

    /// [`SQUARE`] both ways.
    #[test]
    fn a_check_box_is_about_square() {
        assert_eq!(ticks(&[b(100.0, 100.0, 109.9, 108.0)], &[]).len(), 1);
        assert_eq!(ticks(&[b(100.0, 100.0, 110.1, 108.0)], &[]).len(), 0);
    }

    /// [`MIN_SIDE`] both ways: 0.6 sizes at 9 points are 5.4 points.
    #[test]
    fn a_square_bullet_is_no_check_box() {
        assert_eq!(ticks(&[b(100.0, 100.0, 105.5, 105.5)], &[]).len(), 1);
        assert_eq!(ticks(&[b(100.0, 100.0, 105.3, 105.3)], &[]).len(), 0);
    }

    /// [`COMB_GAP`] both ways: cells of a comb field are no check boxes, boxes a label apart
    /// are.
    #[test]
    fn the_cells_of_a_comb_field_are_no_check_boxes() {
        let at = |x: f32| b(x, 100.0, x + 8.0, 108.0);
        // Touching, and 2 points apart (under 2.25): a comb.
        assert!(ticks(&[at(100.0), at(108.0), at(116.0)], &[]).is_empty());
        assert!(ticks(&[at(100.0), at(110.0)], &[]).is_empty());
        // 2.5 points apart: two check boxes.
        assert_eq!(ticks(&[at(100.0), at(110.5)], &[]).len(), 2);
        // A cell of a comb holding an X is no ticked box.
        assert!(ticks(&[at(100.0), at(108.0)], &[b(101.0, 101.0, 107.0, 107.0)]).is_empty());
    }

    /// [`MARK_MOST`] both ways: ink over the box that is much larger than it is no mark.
    #[test]
    fn a_drawing_over_the_box_is_no_mark() {
        // 11.9 points high over an 8 point box: under 1.5 times, a large tick.
        assert_eq!(
            ticks(&[eight()], &[b(101.0, 98.0, 107.0, 109.9)]),
            [Tick::Unsure]
        );
        // 12.1 points: a drawing over the box.
        assert_eq!(
            ticks(&[eight()], &[b(101.0, 98.0, 107.0, 110.1)]),
            [Tick::Unchecked]
        );
    }

    /// The read is the same at half and at twice the size, the body size with it.
    #[test]
    fn the_read_keeps_at_another_scale() {
        for s in [0.5f32, 2.0] {
            let sc = |v: &Bounds| b(v.x0 * s, v.y0 * s, v.x1 * s, v.y1 * s);
            let boxes = [sc(&eight()), sc(&b(200.0, 100.0, 208.0, 108.0))];
            let marks = [sc(&b(101.5, 101.5, 106.5, 106.5))];
            let got: Vec<Tick> = check_boxes(&boxes, 9.0 * s, &marks)
                .0
                .into_iter()
                .map(|t| t.tick)
                .collect();
            assert_eq!(got, [Tick::Checked, Tick::Unchecked], "scale {s}");
        }
    }

    /// [`LABEL_REACH`] both ways, right and left of a box, and the heads of a grid.
    #[test]
    fn a_box_takes_the_text_beside_it_or_its_heads() {
        let text = |x0: f32, x1: f32, y0: f32| b(x0, y0, x1, y0 + 7.0);
        let sides = |boxes: &[Bounds], texts: &[Bounds]| -> Vec<Label> {
            labels(boxes, texts, 9.0).into_iter().map(|l| l.0).collect()
        };
        // Right, 17.9 points away at 9 points (under 18), and the text is the nearest.
        assert_eq!(
            labels(&[eight()], &[text(125.9, 160.0, 100.0)], 9.0),
            [(Label::Right, Some(0))]
        );
        // 18.1 points away: too far for a label, but still the text of its line.
        assert_eq!(
            labels(&[eight()], &[text(126.1, 160.0, 100.0)], 9.0),
            [(Label::None, Some(0))]
        );
        // Left within reach, none right.
        assert_eq!(sides(&[eight()], &[text(60.0, 85.0, 100.0)]), [Label::Left]);
        // Above the line: no label.
        assert_eq!(
            sides(&[eight()], &[text(110.0, 160.0, 120.0)]),
            [Label::None]
        );
        // A grid of two rows of two boxes: row heads far left, column heads over the first row
        // (4 points above it, in reach of 18). Each box has a row head and a column head,
        // through the box above it for the second row: heads.
        let grid = [
            eight(),
            b(200.0, 100.0, 208.0, 108.0),
            b(100.0, 80.0, 108.0, 88.0),
            b(200.0, 80.0, 208.0, 88.0),
        ];
        let heads = |above: f32| {
            vec![
                text(20.0, 50.0, 100.0),
                text(20.0, 50.0, 80.0),
                text(95.0, 115.0, 108.0 + above),
                text(195.0, 215.0, 108.0 + above),
            ]
        };
        assert_eq!(sides(&grid, &heads(4.0)), [Label::Heads; 4]);
        // The column heads 19 points above the first row, past the reach: they head a part of
        // the page, not the columns, and the boxes have no labels.
        assert_eq!(sides(&grid, &heads(19.0)), [Label::None; 4]);
        // Two boxes on a line, the second labelled by the text right of it, a text far left of
        // the first and one just over it: the second is an option of its own, so the first is
        // in no grid and has no label.
        let pair = [eight(), b(140.0, 100.0, 148.0, 108.0)];
        assert_eq!(
            sides(
                &pair,
                &[
                    text(20.0, 50.0, 100.0),
                    text(152.0, 180.0, 100.0),
                    text(95.0, 115.0, 112.0)
                ]
            ),
            [Label::None, Label::Right]
        );
        // Row heads alone: no grid of options.
        assert_eq!(sides(&grid, &heads(4.0)[..2]), [Label::None; 4]);
    }

    /// Past [`MAX_TICK_BOXES`] the rest are left out and the look says so.
    #[test]
    fn many_boxes_are_bounded() {
        let boxes: Vec<Bounds> = (0..MAX_TICK_BOXES + 1)
            .map(|k| {
                let (x, y) = ((k % 50) as f32 * 20.0, (k / 50) as f32 * 20.0);
                b(x, y, x + 8.0, y + 8.0)
            })
            .collect();
        let (found, short) = check_boxes(&boxes, 9.0, &[]);
        assert!(short);
        assert_eq!(found.len(), MAX_TICK_BOXES);
    }
}
