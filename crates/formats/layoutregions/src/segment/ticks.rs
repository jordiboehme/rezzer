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

/// What a piece of ink is, as the host tells it: the kinds that prove a tick, and the rest.
/// The fills of a box (its ground, and a dark square on it) the host reads itself: only it
/// knows their colours and the order they are painted in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InkKind {
    /// Open straight strokes (a cross, a slash, a check mark drawn as a polyline).
    Stroke,
    /// A glyph of a cross or a check mark.
    Glyph,
    /// Any other ink (a curve, a closed shape, a polygon fill): it may be an icon, a ring or
    /// an edge of the box's drawing, so it proves no tick. Inside the box it makes it
    /// [`Tick::Unsure`] at most; along the frame (see [`HUG`]) it is no mark.
    Other,
}

/// A piece of ink of the page that may tick a box: its bounds and its kind.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ink {
    pub b: Bounds,
    pub kind: InkKind,
}

/// A check box found on a page: its bounds, its state, and the marks (indices into the
/// `marks` handed in) that made the state.
#[derive(Debug, Clone, PartialEq)]
pub struct TickBox {
    pub bounds: Bounds,
    pub tick: Tick,
    pub marks: Vec<usize>,
}

/// A box drawn around another, each side at most [`AGAIN`] outside it and this many body text
/// sizes inside it, is the same box drawn twice (a frame stroked a hair outside its fill, as
/// forms draw their check boxes): it is one box, the outer one. Relative, so that the form
/// printed larger or smaller nests the same. A box wholly inside a kept box is dropped in any
/// case (it is that box's fill or mark); this bound decides for a box that sticks out a hair.
pub const NEST: f32 = 0.25;

/// How far (in body text sizes) a box drawn again may stick out of the box it is drawn
/// around and still be the same box: half the width of a hairline stroke, which is about a
/// fortieth of a size. A box that sticks out more is drawn beside it.
pub const AGAIN: f32 = 0.025;

/// Ink that is not a stroke or a tick glyph (a curve, a closed shape) whose box lies
/// with every side within this share of the box's side from the box's frame hugs the frame: an
/// inner edge, a ring or a bevel of the box's drawing, no mark. A mark drawn in a box keeps
/// clear of the frame by more than a tenth of the side.
pub const HUG: f32 = 0.1;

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
pub fn check_boxes(boxes: &[Bounds], body: f32, marks: &[Ink]) -> (Vec<TickBox>, bool) {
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
    let again = AGAIN * body;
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
            b.x0 >= o.x0 - again
                && b.y0 >= o.y0 - again
                && b.x1 <= o.x1 + again
                && b.y1 <= o.y1 + again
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
        let m = &m.b;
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
                    let Ink { b: mk, kind } = marks[m];
                    if mk.x1 - mk.x0 > MARK_MOST * long_side
                        || mk.y1 - mk.y0 > MARK_MOST * long_side
                    {
                        continue;
                    }
                    let share = inside_share(&mk, &b);
                    if kind == InkKind::Other {
                        // A ring, a bevel or an inner edge along the frame is the box's own
                        // drawing; any other shape in it proves no tick.
                        let hug = HUG * short_side;
                        let hugs = (mk.x0 - b.x0).abs() <= hug
                            && (mk.y0 - b.y0).abs() <= hug
                            && (b.x1 - mk.x1).abs() <= hug
                            && (b.y1 - mk.y1).abs() <= hug;
                        if !hugs && share >= BESIDE {
                            used.push(m);
                            tick = Tick::Unsure;
                        }
                        continue;
                    }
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

/// Boxes of one size in a column whose gaps are at most this many body text sizes are one
/// set of options: a column of options stands a line or two apart (a line is about 1.2
/// sizes). A box farther down the column is of another part of the page. Boxes on one row are
/// one set at any distance (options of a line stand a label apart).
pub const LINK: f32 = 3.0;

/// Which of the filled squares among `boxes` (`filled` says which are filled, in a dark
/// colour) are boxes ticked by filling them, at the body size `body`. A filled square is a
/// ticked box only within a set of options of its size (on its row, or down its column within
/// [`LINK`]) in which the filled ones are fewer than the others: a row or a column of squares
/// that are mostly filled is a list of bullets or a scale of dots, and a lone filled square is
/// a bullet. One empty box of the size elsewhere on the page turns no bullet into a box.
///
/// Each box is linked to the next boxes along its row and down its column (up to eight, the
/// boxes of a row of options with other sizes between), so the work grows with the boxes.
pub fn filled_ticks(boxes: &[Bounds], filled: &[bool], body: f32) -> Vec<bool> {
    let n = boxes.len();
    if !filled.iter().any(|f| *f) {
        return vec![false; n];
    }
    let nest = NEST * body;
    let same_size = |a: &Bounds, b: &Bounds| {
        ((a.x1 - a.x0) - (b.x1 - b.x0)).abs() <= nest
            && ((a.y1 - a.y0) - (b.y1 - b.y0)).abs() <= nest
    };
    let linked = |a: &Bounds, b: &Bounds| {
        let row = overlap(a.y0, a.y1, b.y0, b.y1) >= 0.5 * (a.y1 - a.y0).min(b.y1 - b.y0);
        let column = overlap(a.x0, a.x1, b.x0, b.x1) >= 0.5 * (a.x1 - a.x0).min(b.x1 - b.x0)
            && (a.y0 - b.y1).max(b.y0 - a.y1) <= LINK * body;
        same_size(a, b) && (row || column)
    };
    let mut set: Vec<usize> = (0..n).collect();
    let root = |set: &mut Vec<usize>, mut k: usize| {
        while set[k] != k {
            set[k] = set[set[k]];
            k = set[k];
        }
        k
    };
    // A box links to the next box of its size along its row and down its column: the boxes by
    // the band of their middle, each band in order along it.
    let band = (LINK * body).max(f32::EPSILON);
    let mid = |b: &Bounds| ((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0);
    let mut rows: HashMap<i64, Vec<usize>> = HashMap::new();
    let mut cols: HashMap<i64, Vec<usize>> = HashMap::new();
    for (k, b) in boxes.iter().enumerate() {
        let (x, y) = mid(b);
        rows.entry((y / band).floor() as i64).or_default().push(k);
        cols.entry((x / band).floor() as i64).or_default().push(k);
    }
    work::add(n as u64);
    for (lists, along) in [(&rows, true), (&cols, false)] {
        for &key in lists.keys() {
            // The band and its neighbour above, so that boxes near a band's edge meet.
            let mut list: Vec<usize> = (key..=key + 1)
                .filter_map(|r| lists.get(&r))
                .flatten()
                .copied()
                .collect();
            let at = |k: &usize| {
                if along {
                    mid(&boxes[*k]).0
                } else {
                    mid(&boxes[*k]).1
                }
            };
            list.sort_by(|a, b| at(a).total_cmp(&at(b)).then(a.cmp(b)));
            work::add(list.len() as u64);
            // Each box with the next ones until one of its size is linked.
            for (i, &a) in list.iter().enumerate() {
                for &b in list[i + 1..].iter().take(8) {
                    work::add(1);
                    if linked(&boxes[a], &boxes[b]) {
                        let (ra, rb) = (root(&mut set, a), root(&mut set, b));
                        set[ra.max(rb)] = ra.min(rb);
                        break;
                    }
                }
            }
        }
    }
    let mut count: HashMap<usize, (usize, usize)> = HashMap::new();
    for (k, &full) in filled.iter().enumerate().take(n) {
        let r = root(&mut set, k);
        let c = count.entry(r).or_default();
        c.0 += 1;
        if full {
            c.1 += 1;
        }
    }
    (0..n)
        .map(|k| {
            let (all, full) = count[&root(&mut set, k)];
            filled[k] && 2 * full < all
        })
        .collect()
}

/// The label of a box (see [`labels`]): where it stands, and the text of its line nearest to
/// the box.
pub type Labelled = (Label, Option<usize>);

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
    labels_and_heads(boxes, texts, body).0
}

/// [`labels`], and for each box the text that heads its column in a grid of options (the
/// nearest text over the box within [`LABEL_REACH`], or the head of the box over it in its
/// column), by its index in `texts`: the name of a box with [`Label::Heads`].
pub fn labels_and_heads(
    boxes: &[Bounds],
    texts: &[Bounds],
    body: f32,
) -> (Vec<Labelled>, Vec<Option<usize>>) {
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
    let mut col_heads: Vec<Option<usize>> = vec![None; boxes.len()];
    // The boxes looked at so far, by the column of the reach they stand in.
    let mut done: HashMap<i64, Vec<usize>> = HashMap::new();
    for &k in &top_first {
        let b = &boxes[k];
        let below = |t: &Bounds| t.y0 >= b.y1 && t.y0 - b.y1 <= reach;
        // The nearest text over the box, the lowest one first.
        let direct = (cell(b.x0)..=cell(b.x1))
            .filter_map(|c| cols.get(&c))
            .flatten()
            .filter(|&&t| {
                work::add(1);
                let t = &texts[t];
                below(t) && overlap(b.x0, b.x1, t.x0, t.x1) > 0.0
            })
            .min_by(|&&a, &&c| texts[a].y0.total_cmp(&texts[c].y0).then(a.cmp(&c)))
            .copied();
        // The head of the nearest box over it in its column, within the reach: the boxes
        // looked at so far are higher, the last of a column the lowest.
        let mut chained = None;
        for c in cell(b.x0)..=cell(b.x1) {
            for &o in done.get(&c).map_or(&[][..], |v| v.as_slice()).iter().rev() {
                work::add(1);
                let ob = &boxes[o];
                if ob.y0 - b.y1 > reach {
                    break;
                }
                if below(ob)
                    && overlap(b.x0, b.x1, ob.x0, ob.x1) >= 0.5 * (b.x1 - b.x0).min(ob.x1 - ob.x0)
                    && col_heads[o].is_some()
                {
                    chained = col_heads[o];
                    break;
                }
            }
            if chained.is_some() {
                break;
            }
        }
        col_heads[k] = direct.or(chained);
        for c in cell(b.x0)..=cell(b.x1).min(cell(b.x0).saturating_add(4)) {
            done.entry(c).or_default().push(k);
        }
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
    let sides = beside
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
            if in_grid && row_head && col_heads[k].is_some() {
                (Label::Heads, near)
            } else {
                (Label::None, near)
            }
        })
        .collect();
    (sides, col_heads)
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

    /// `marks` as strokes.
    fn strokes(marks: &[Bounds]) -> Vec<Ink> {
        marks
            .iter()
            .map(|&b| Ink {
                b,
                kind: InkKind::Stroke,
            })
            .collect()
    }

    /// The states of the check boxes of `boxes` with the strokes `marks` at body size 9.
    fn ticks(boxes: &[Bounds], marks: &[Bounds]) -> Vec<Tick> {
        check_boxes(boxes, 9.0, &strokes(marks))
            .0
            .into_iter()
            .map(|t| t.tick)
            .collect()
    }

    /// The states of the check boxes of `boxes` with `marks` at body size `body`.
    fn ticks_at(body: f32, boxes: &[Bounds], marks: &[Bounds]) -> Vec<Tick> {
        check_boxes(boxes, body, &strokes(marks))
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
        // A box larger on every side holds the box: one box, the larger.
        let again = b(100.0, 100.0, 108.2, 108.0);
        assert_eq!(check_boxes(&[eight(), again], 9.0, &[]).0.len(), 1);
        // AGAIN both ways: a box a point inside on three sides that sticks out 0.2 points on
        // the fourth (under 0.225 at 9 points) is the box drawn again; 0.3 points out, it is
        // drawn beside it.
        let stick = |out: f32| b(100.0 - out, 101.0, 107.0, 107.0);
        assert_eq!(check_boxes(&[eight(), stick(0.2)], 9.0, &[]).0.len(), 1);
        assert_eq!(check_boxes(&[eight(), stick(0.3)], 9.0, &[]).0.len(), 2);
        // NEST both ways for a box that sticks out a hair on one side: 2 points in on the
        // top and right (under 2.25) is the same box, 2.5 points in is another.
        let poke = |inset: f32| b(99.9, 100.0, 108.0 - inset, 108.0 - inset);
        assert_eq!(check_boxes(&[eight(), poke(2.0)], 9.0, &[]).0.len(), 1);
        assert_eq!(check_boxes(&[eight(), poke(2.5)], 9.0, &[]).0.len(), 2);
        // A box 3 points over (past 0.25 sizes) and out of it: a box of its own.
        let over = b(103.0, 100.0, 111.0, 108.0);
        assert_eq!(check_boxes(&[eight(), over], 9.0, &[]).0.len(), 2);
        // A box inside it, past the nest, is its mark (see
        // `a_box_inside_a_box_is_no_box_of_its_own`).
        let far = b(102.5, 102.5, 105.5, 105.5);
        assert_eq!(ticks_at(5.0, &[eight(), far], &[far]), [Tick::Checked]);
    }

    /// Ink of another kind than a stroke, a glyph or a fill: along the frame (each side within
    /// [`HUG`] of the side, 0.8 points of 8) it is the box's drawing and no mark; in the box
    /// it makes it unsure, never checked. Both ways.
    #[test]
    fn other_ink_is_unsure_and_ink_along_the_frame_no_mark() {
        let other = |b: Bounds| {
            [Ink {
                b,
                kind: InkKind::Other,
            }]
        };
        let got = |m: &[Ink]| -> Vec<Tick> {
            check_boxes(&[eight()], 9.0, m)
                .0
                .into_iter()
                .map(|t| t.tick)
                .collect()
        };
        assert_eq!(
            got(&other(b(100.7, 100.7, 107.3, 107.3))),
            [Tick::Unchecked]
        );
        assert_eq!(got(&other(b(100.9, 100.9, 107.1, 107.1))), [Tick::Unsure]);
        assert_eq!(got(&other(b(101.5, 101.5, 106.5, 106.5))), [Tick::Unsure]);
        assert_eq!(
            got(&strokes(&[b(101.5, 101.5, 106.5, 106.5)])),
            [Tick::Checked]
        );
    }

    /// A filled square is a ticked box only in a set of options of its size where fewer are
    /// filled: one of four on a row is; bullets down a column are not, also with an empty box
    /// further down; [`LINK`] both ways for a column.
    #[test]
    fn a_filled_square_is_a_tick_only_among_empty_boxes() {
        let at = |x: f32, y: f32| b(x, y, x + 8.0, y + 8.0);
        let row = [
            at(60.0, 650.0),
            at(160.0, 650.0),
            at(260.0, 650.0),
            at(360.0, 650.0),
        ];
        assert_eq!(
            filled_ticks(&row, &[false, true, false, false], 9.0),
            [false, true, false, false]
        );
        // Two of four filled: not fewer than the others.
        assert_eq!(
            filled_ticks(&row, &[true, true, false, false], 9.0),
            [false; 4]
        );
        // Bullets down a column, an empty box 54 points under the last.
        let list = [
            at(60.0, 690.0),
            at(60.0, 676.0),
            at(60.0, 662.0),
            at(60.0, 600.0),
        ];
        assert_eq!(
            filled_ticks(&list, &[true, true, true, false], 9.0),
            [false; 4]
        );
        // A column of options: gaps of 26.9 points (under 3 sizes, 27) are one set, 27.1 not.
        let column = |gap: f32| {
            [
                at(60.0, 700.0),
                at(60.0, 692.0 - gap),
                at(60.0, 684.0 - 2.0 * gap),
            ]
        };
        assert_eq!(
            filled_ticks(&column(26.9), &[false, true, false], 9.0),
            [false, true, false]
        );
        assert_eq!(
            filled_ticks(&column(27.1), &[false, true, false], 9.0),
            [false; 3]
        );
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
            let got: Vec<Tick> = check_boxes(&boxes, 9.0 * s, &strokes(&marks))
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
        // A text over the right half of the box and on: right of it. One that starts in its
        // left half is no text beside it (half a box both ways).
        assert_eq!(
            sides(&[eight()], &[text(104.1, 140.0, 100.0)]),
            [Label::Right]
        );
        assert_eq!(
            sides(&[eight()], &[text(103.9, 140.0, 100.0)]),
            [Label::None]
        );
        // The column heads name each box of a grid; the second row by the box over it.
        let (_, named) = labels_and_heads(&grid, &heads(4.0), 9.0);
        assert_eq!(named, [Some(2), Some(3), Some(2), Some(3)]);
        // A box of the second row moved right by 4.1 points shares less than half its width
        // with the box over it: not in its column, and no head comes down to it. 3.9 points:
        // it is.
        let moved = |dx: f32| {
            let mut g = grid;
            g[2] = b(100.0 + dx, 80.0, 108.0 + dx, 88.0);
            labels_and_heads(&g, &heads(4.0), 9.0).1[2]
        };
        assert_eq!(moved(3.9), Some(2));
        assert_eq!(moved(4.1), None);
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
