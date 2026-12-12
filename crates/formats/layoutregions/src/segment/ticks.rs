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

/// What a piece of ink is, as the host tells it: straight strokes, whose drawing the engine
/// reads (see [`check_boxes`]), tick glyphs, and the rest. The fills of a box (its ground, and
/// a dark square on it) the host reads itself: only it knows their colours and the order they
/// are painted in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum InkKind {
    /// One straight stroke from `(x0, y0)` to `(x1, y1)`: a piece of a cross, a slash or a
    /// check mark, or of a hatching, an icon or the box's own frame. The strokes in a box
    /// prove a tick only together, by their shape.
    Stroke([f32; 4]),
    /// A glyph of a cross or a check mark.
    Glyph,
    /// Any other ink (a curve, a closed shape, a polygon fill): it may be an icon, a ring or
    /// an edge of the box's drawing, so it proves no tick. Inside the box it is ink of no tick
    /// shape (see [`TickBox::other`]); along the frame (see [`HUG`]) it is no mark.
    Other,
}

/// A piece of ink of the page that may tick a box: its bounds and its kind.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ink {
    pub b: Bounds,
    pub kind: InkKind,
}

impl Ink {
    /// The straight stroke from `(x0, y0)` to `(x1, y1)`.
    pub fn stroke(x0: f32, y0: f32, x1: f32, y1: f32) -> Ink {
        Ink {
            b: Bounds {
                x0: x0.min(x1),
                y0: y0.min(y1),
                x1: x0.max(x1),
                y1: y0.max(y1),
            },
            kind: InkKind::Stroke([x0, y0, x1, y1]),
        }
    }
}

/// A check box found on a page: its bounds, its state, and the marks (indices into the
/// `marks` handed in) that made the state.
#[derive(Debug, Clone, PartialEq)]
pub struct TickBox {
    pub bounds: Bounds,
    pub tick: Tick,
    pub marks: Vec<usize>,
    /// The box holds ink of no tick shape (an icon, a curve, strokes that draw no cross, check
    /// or slash): its state is [`Tick::Unsure`], and the square may be no check box at all.
    /// The host keeps it only among other boxes of its set (see [`option_sets`]).
    pub other: bool,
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

/// A stroke is slanted when its shorter extent is at least this share of its longer one
/// (about 14 degrees off the axes): the strokes of a cross, a slash or a check mark are. A
/// stroke along an axis is a piece of a frame, a plus or a minus sign or an arrow head, which
/// tick no box.
pub const SLANT: f32 = 0.25;

/// The strokes of a tick span at least this share of the box's side across and up: the forms'
/// crosses span 0.55 to 0.7, a check mark two thirds. A small sign in the middle of a box (a
/// dot of strokes, a short dash) is ink of no tick shape.
pub const SPAN: f32 = 0.45;

/// A stroke along an axis that runs at least this share of the box's side, near a side (within
/// [`NEST`], as a box drawn twice), is the frame drawn again or a bevel: no ink in the box. A
/// shorter piece near a side (an arrow head in a corner) is ink.
pub const FRAME_RUN: f32 = 0.5;

/// Strokes whose ends lie this share of the box's side apart meet: the two legs of a check
/// mark, or two pieces of one stroke.
pub const MEET: f32 = 0.1;

/// Strokes whose directions differ by less than this sine (about 6 degrees) are parallel.
pub const PARALLEL: f32 = 0.1;

/// This many parallel strokes in a box are a hatching: a shade, no mark.
pub const HATCH: usize = 3;

/// Two strokes of a cross cross within this share of the box's side of its middle (across and
/// up): a cross drawn in the box, also a little off its middle, marks it; two strokes crossing
/// near a corner or an edge draw something else (a corner sign, a K).
pub const MIDDLE: f32 = 0.3;

/// The short leg of a check mark is at most this share of the long one: the forms draw it at
/// half to two thirds. Two legs of about one length meeting low are a V, the sign of a list
/// that opens, no tick.
pub const LEG: f32 = 0.85;

/// Strokes one box takes for the look at their shape; a box with more is ink of no tick shape.
/// A tick has two or three strokes, a hatching a dozen.
pub const MAX_LINES: usize = 64;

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
        let mut other = false;
        let mut used = Vec::new();
        let mut lines: Vec<([f32; 4], usize)> = Vec::new();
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
                    match kind {
                        InkKind::Other => {
                            // A ring, a bevel or an inner edge along the frame is the box's
                            // own drawing; any other shape in it proves no tick.
                            let hug = HUG * short_side;
                            let hugs = (mk.x0 - b.x0).abs() <= hug
                                && (mk.y0 - b.y0).abs() <= hug
                                && (b.x1 - mk.x1).abs() <= hug
                                && (b.y1 - mk.y1).abs() <= hug;
                            if !hugs && share >= BESIDE {
                                used.push(m);
                                other = true;
                            }
                        }
                        InkKind::Stroke(line) => {
                            if share >= BESIDE {
                                lines.push((line, m));
                            }
                        }
                        InkKind::Glyph => {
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
            }
        }
        match drawn(&mut lines, &b, nest, again) {
            Drawn::Nothing => {}
            Drawn::Tick(share) => {
                used.extend(lines.iter().map(|l| l.1));
                if share < INSIDE {
                    tick = Tick::Unsure;
                } else if tick == Tick::Unchecked {
                    tick = Tick::Checked;
                }
            }
            Drawn::Other => {
                used.extend(lines.iter().map(|l| l.1));
                other = true;
            }
        }
        if other {
            tick = Tick::Unsure;
        }
        used.sort_unstable();
        used.dedup();
        out.push(TickBox {
            bounds: b,
            tick,
            marks: used,
            other,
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

/// What the straight strokes in a box draw (see [`drawn`]).
#[derive(Debug, Clone, Copy, PartialEq)]
enum Drawn {
    /// No stroke, or only the box's own frame and a hatching.
    Nothing,
    /// A cross, a check mark or a slash, with the share of its ink inside the box.
    Tick(f32),
    /// Strokes of no tick shape: an arrow, a plus, a polyline.
    Other,
}

/// What the strokes `lines` (each with its index among the marks) draw in the box `b`, the
/// frame drawn again within `nest` of its sides. Strokes of the frame and of a hatching (see
/// [`HATCH`]) are dropped from `lines`; pieces of one stroke (on one line within `again`, see
/// [`AGAIN`], their ends within [`MEET`]) are one. What is left is a tick
/// when it is one slanted stroke (see [`SLANT`]), two that cross near the middle (see
/// [`MIDDLE`]) or two that meet at their lowest point with the short leg on the left (see
/// [`LEG`]), and spans the box (see [`SPAN`]).
fn drawn(lines: &mut Vec<([f32; 4], usize)>, b: &Bounds, nest: f32, again: f32) -> Drawn {
    let side = (b.x1 - b.x0).min(b.y1 - b.y0);
    let slanted = |l: &[f32; 4]| {
        let (dx, dy) = ((l[2] - l[0]).abs(), (l[3] - l[1]).abs());
        dx.min(dy) >= SLANT * dx.max(dy)
    };
    // The frame drawn again, a bevel, an inner edge: along an axis, near a side, most of it.
    let frame = |l: &[f32; 4]| {
        let (dx, dy) = ((l[2] - l[0]).abs(), (l[3] - l[1]).abs());
        if slanted(l) {
            return false;
        }
        let near = |a: f32, s: f32| (a - s).abs() <= nest;
        if dx >= dy {
            let y = (l[1] + l[3]) / 2.0;
            dx >= FRAME_RUN * side && (near(y, b.y0) || near(y, b.y1))
        } else {
            let x = (l[0] + l[2]) / 2.0;
            dy >= FRAME_RUN * side && (near(x, b.x0) || near(x, b.x1))
        }
    };
    lines.retain(|l| !frame(&l.0));
    if lines.is_empty() {
        return Drawn::Nothing;
    }
    if lines.len() > MAX_LINES {
        return Drawn::Other;
    }
    work::add((lines.len() * lines.len()) as u64);
    let meet = MEET * side;
    let len = |l: &[f32; 4]| (l[2] - l[0]).hypot(l[3] - l[1]).max(f32::EPSILON);
    // The sine between two strokes, and the distance of a point from the line of a stroke.
    let sine = |a: &[f32; 4], c: &[f32; 4]| {
        ((a[2] - a[0]) * (c[3] - c[1]) - (a[3] - a[1]) * (c[2] - c[0])).abs() / (len(a) * len(c))
    };
    let off = |l: &[f32; 4], x: f32, y: f32| {
        ((l[2] - l[0]) * (y - l[1]) - (l[3] - l[1]) * (x - l[0])).abs() / len(l)
    };
    // Pieces of one stroke (a stroke drawn in parts, or drawn twice): parallel, on one line
    // within half a hairline (the strokes of a hatching stand apart), touching or overlapping. They become one stroke from end to end.
    let mut pieces: Vec<[f32; 4]> = lines.iter().map(|l| l.0).collect();
    let mut k = 0;
    while k < pieces.len() {
        let mut joined = false;
        for o in k + 1..pieces.len() {
            let (a, c) = (pieces[k], pieces[o]);
            if sine(&a, &c) > PARALLEL || off(&a, c[0], c[1]) > again || off(&a, c[2], c[3]) > again
            {
                continue;
            }
            // Along the stroke `a`: where each end of `c` lies.
            let (ux, uy) = ((a[2] - a[0]) / len(&a), (a[3] - a[1]) / len(&a));
            let at = |x: f32, y: f32| (x - a[0]) * ux + (y - a[1]) * uy;
            let (c0, c1) = (at(c[0], c[1]), at(c[2], c[3]));
            if c0.min(c1) > len(&a) + meet || c0.max(c1) < -meet {
                continue;
            }
            let ends = [
                (0.0, a[0], a[1]),
                (len(&a), a[2], a[3]),
                (c0, c[0], c[1]),
                (c1, c[2], c[3]),
            ];
            let lo = ends
                .iter()
                .min_by(|p, q| p.0.total_cmp(&q.0))
                .copied()
                .unwrap_or(ends[0]);
            let hi = ends
                .iter()
                .max_by(|p, q| p.0.total_cmp(&q.0))
                .copied()
                .unwrap_or(ends[1]);
            pieces[k] = [lo.1, lo.2, hi.1, hi.2];
            pieces.swap_remove(o);
            joined = true;
            break;
        }
        if !joined {
            k += 1;
        }
    }
    // A hatching: strokes with at least HATCH - 1 others parallel to them.
    let hatched: Vec<bool> = pieces
        .iter()
        .map(|a| pieces.iter().filter(|c| sine(a, c) <= PARALLEL).count() >= HATCH)
        .collect();
    let mut hatch = hatched.iter();
    pieces.retain(|_| !hatch.next().copied().unwrap_or(false));
    if pieces.is_empty() {
        return Drawn::Nothing;
    }
    // The extent of what is left: it must span the box, and its share inside says how sure.
    let ext = Bounds {
        x0: pieces
            .iter()
            .map(|l| l[0].min(l[2]))
            .fold(f32::MAX, f32::min),
        y0: pieces
            .iter()
            .map(|l| l[1].min(l[3]))
            .fold(f32::MAX, f32::min),
        x1: pieces
            .iter()
            .map(|l| l[0].max(l[2]))
            .fold(f32::MIN, f32::max),
        y1: pieces
            .iter()
            .map(|l| l[1].max(l[3]))
            .fold(f32::MIN, f32::max),
    };
    let spans = ext.x1 - ext.x0 >= SPAN * side && ext.y1 - ext.y0 >= SPAN * side;
    let shape = spans
        && pieces.iter().all(slanted)
        && match pieces.as_slice() {
            [_] => true,
            [a, c] => crosses(a, c, b) || check(a, c, meet),
            _ => false,
        };
    if shape {
        Drawn::Tick(inside_share(&ext, b))
    } else {
        Drawn::Other
    }
}

/// Whether the strokes `a` and `c` cross each other within [`MIDDLE`] of the middle of `b`.
fn crosses(a: &[f32; 4], c: &[f32; 4], b: &Bounds) -> bool {
    let (rx, ry) = (a[2] - a[0], a[3] - a[1]);
    let (sx, sy) = (c[2] - c[0], c[3] - c[1]);
    let den = rx * sy - ry * sx;
    if den.abs() <= f32::EPSILON {
        return false;
    }
    let (qx, qy) = (c[0] - a[0], c[1] - a[1]);
    let t = (qx * sy - qy * sx) / den;
    let u = (qx * ry - qy * rx) / den;
    if !(0.0..=1.0).contains(&t) || !(0.0..=1.0).contains(&u) {
        return false;
    }
    let (x, y) = (a[0] + t * rx, a[1] + t * ry);
    let side = (b.x1 - b.x0).min(b.y1 - b.y0);
    let (cx, cy) = ((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0);
    (x - cx).abs() <= MIDDLE * side && (y - cy).abs() <= MIDDLE * side
}

/// Whether the strokes `a` and `c` are a check mark: they meet (ends within `meet`) at the
/// lowest point of both, one leg goes up to the left and one up to the right, and the left one
/// is the short one (see [`LEG`]).
fn check(a: &[f32; 4], c: &[f32; 4], meet: f32) -> bool {
    let ends = |l: &[f32; 4]| [((l[0], l[1]), (l[2], l[3])), ((l[2], l[3]), (l[0], l[1]))];
    for (p, q) in ends(a) {
        for (r, s) in ends(c) {
            // `p` and `r` the ends that meet, `q` and `s` the free ends.
            if (p.0 - r.0).hypot(p.1 - r.1) > meet {
                continue;
            }
            let (jx, jy) = ((p.0 + r.0) / 2.0, (p.1 + r.1) / 2.0);
            if q.1 <= jy || s.1 <= jy {
                continue;
            }
            let ((lx, ly), (rx, ry)) = if q.0 < s.0 { (q, s) } else { (s, q) };
            if lx >= jx || rx <= jx {
                continue;
            }
            let left = (lx - jx).hypot(ly - jy);
            let right = (rx - jx).hypot(ry - jy);
            return left <= LEG * right;
        }
    }
    false
}

/// Boxes of one size in a column whose gaps are at most this many body text sizes are one
/// set of options: a column of options stands a line or two apart (a line is about 1.2
/// sizes). A box farther down the column is of another part of the page. Boxes on one row are
/// one set at any distance (options of a line stand a label apart).
pub const LINK: f32 = 3.0;

/// The sets of options among `boxes` at the body size `body`: for each box the index of the
/// first box of its set. A set is the boxes of one size (within [`NEST`]) on one row, or down
/// one column with gaps of at most [`LINK`]. A host reads a box by its set: a filled square is
/// a ticked box where its set holds an empty box, and a bullet in a set of filled squares; a
/// square with ink of no tick shape is a box only among other boxes.
///
/// Each box is linked to the next boxes along its row and down its column (up to eight, the
/// boxes of a row of options with other sizes between), so the work grows with the boxes.
pub fn option_sets(boxes: &[Bounds], body: f32) -> Vec<usize> {
    let n = boxes.len();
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
    (0..n).map(|k| root(&mut set, k)).collect()
}

/// Whether the boxes `boxes` of one set of options (see [`option_sets`]) are aligned at the
/// body size `body`: all on one row (each shares half its height with the first), or all down
/// one column (each shares half its width with the first) at an even pitch, the steps from one
/// box to the next within [`NEST`] of each other (as a box drawn again). A list of bullets set
/// over a box of their size at another step, or boxes of a grid, are not one row or column of
/// options.
pub fn aligned(boxes: &[Bounds], body: f32) -> bool {
    let Some(first) = boxes.first() else {
        return false;
    };
    let half = |a0: f32, a1: f32, b0: f32, b1: f32| {
        overlap(a0, a1, b0, b1) >= 0.5 * (a1 - a0).min(b1 - b0)
    };
    if boxes.iter().all(|b| half(b.y0, b.y1, first.y0, first.y1)) {
        return true;
    }
    if !boxes.iter().all(|b| half(b.x0, b.x1, first.x0, first.x1)) {
        return false;
    }
    let mut ys: Vec<f32> = boxes.iter().map(|b| b.y0).collect();
    ys.sort_by(f32::total_cmp);
    let steps: Vec<f32> = ys.windows(2).map(|w| w[1] - w[0]).collect();
    let (lo, hi) = steps
        .iter()
        .fold((f32::MAX, f32::MIN), |(lo, hi), s| (lo.min(*s), hi.max(*s)));
    steps.is_empty() || hi - lo <= NEST * body
}

/// Which boxes of one aligned set of options (see [`aligned`]) a fill may tick, `empty`
/// telling which boxes of the set stand empty. On one row every box may: a filled box beside
/// an empty one on its line is one choice of a pair. Down a column only a box with an empty
/// box of the set above it may: square bullets set over a column of option boxes at the same
/// pitch look like the first options filled in, so a filled square above every empty box is
/// read unsure, not ticked.
pub fn fill_ticks(boxes: &[Bounds], empty: &[bool]) -> Vec<bool> {
    let Some(first) = boxes.first() else {
        return Vec::new();
    };
    let row = boxes.iter().all(|b| {
        overlap(b.y0, b.y1, first.y0, first.y1) >= 0.5 * (b.y1 - b.y0).min(first.y1 - first.y0)
    });
    if row {
        return vec![true; boxes.len()];
    }
    // The middle of the highest empty box: a box whose middle stands under it has an empty
    // box above it.
    let mid = |b: &Bounds| (b.y0 + b.y1) / 2.0;
    let top = boxes
        .iter()
        .zip(empty)
        .filter(|(_, e)| **e)
        .map(|(b, _)| mid(b))
        .fold(f32::MIN, f32::max);
    boxes.iter().map(|b| mid(b) < top).collect()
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
    /// In a row of options or a column of them at an even step (see [`aligned`]): the box's
    /// own text stands right over it, as forms set the names of small boxes in small type
    /// above them (see [`labels_over_or_under`]).
    Over,
    /// The same with the box's own text right under it.
    Under,
    /// No text names the box.
    None,
}

/// Text this many body sizes or less from a box on its line is its label (the forms set it
/// a third to two thirds of a size away, 2 to 6 points at 9 points). Farther text on the line
/// is another option's or a row head. Relative, so that the form at another scale pairs
/// the same.
pub const LABEL_REACH: f32 = 2.0;

/// Glyphs of one line stand in one phrase when the gap between them is at most this share of
/// their size: words stand a space apart (about a quarter of a size), and the names of two
/// boxes or the heads of two columns stand farther apart than two spaces. A text over a box
/// whose phrase reaches over the next box is no name of the box alone.
pub const WORD_GAP: f32 = 0.6;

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

/// Gives a label over or under to boxes that have none beside them (see [`labels_and_heads`]):
/// `sides` and `heads` as that gives them, `texts` the bounds of the page's glyphs and
/// `touched` the boxes a drawn line meets (see [`touched`]). A set of options (see
/// [`option_sets`]) of two boxes or more that is aligned (see [`aligned`]) names its boxes by
/// their own texts over them, or else under them, when each box of it without a label beside
/// it has one and no line meets it: the nearest text on that side within [`LABEL_REACH`] that
/// overlaps the box across, whose phrase (see [`WORD_GAP`]) reaches over no other box of the
/// set, that has no box between, and whose phrase has no other box within the reach on its
/// other side (a text names one box only: a text between two rows of boxes names none).
/// Such a box gets [`Label::Over`] or [`Label::Under`], and its head is that text. A label
/// beside a box keeps it. The markers of a chart, met by the line of their series, and a lone
/// square under a heading are no such set.
///
/// The texts are looked up by the column of the reach they stand in, so the work grows with
/// the texts and the boxes.
pub fn labels_over_or_under(
    boxes: &[Bounds],
    texts: &[Bounds],
    body: f32,
    sides: &mut [Labelled],
    heads: &mut [Option<usize>],
    touched: &[bool],
) {
    if !sides.iter().any(|s| s.0 == Label::None) {
        return;
    }
    let reach = (LABEL_REACH * body).max(f32::EPSILON);
    let cell = |v: f32| (v / reach).floor() as i64;
    let mut cols: HashMap<i64, Vec<usize>> = HashMap::new();
    for (k, t) in texts.iter().enumerate() {
        for c in cell(t.x0)..=cell(t.x1).min(cell(t.x0).saturating_add(4)) {
            cols.entry(c).or_default().push(k);
        }
    }
    let mut box_cols: HashMap<i64, Vec<usize>> = HashMap::new();
    for (k, b) in boxes.iter().enumerate() {
        for c in cell(b.x0)..=cell(b.x1).min(cell(b.x0).saturating_add(4)) {
            box_cols.entry(c).or_default().push(k);
        }
    }
    work::add(texts.len() as u64 + boxes.len() as u64);
    let across = |a: &Bounds, b: &Bounds| overlap(a.x0, a.x1, b.x0, b.x1) > 0.0;
    // The gap from the box `b` to the bounds `t` on the side `over` (above it or under it),
    // when `t` stands on that side.
    let gap = |b: &Bounds, t: &Bounds, over: bool| {
        let d = if over { t.y0 - b.y1 } else { b.y0 - t.y1 };
        (d >= 0.0).then_some(d)
    };
    // The texts by the row of the reach they stand in, for the phrase of a text.
    let mut rows: HashMap<i64, Vec<usize>> = HashMap::new();
    for (k, t) in texts.iter().enumerate() {
        for r in cell(t.y0)..=cell(t.y1).min(cell(t.y0).saturating_add(4)) {
            rows.entry(r).or_default().push(k);
        }
    }
    // The left and right end of the phrase of the text `t`: its neighbours on its line within
    // [`WORD_GAP`] of its height, one after the other.
    let span = |t: usize| -> (f32, f32) {
        let first = &texts[t];
        let h = (first.y1 - first.y0).max(f32::EPSILON);
        let on = |o: &Bounds| overlap(o.y0, o.y1, first.y0, first.y1) >= 0.5 * h.min(o.y1 - o.y0);
        let mut line: Vec<usize> = (cell(first.y0)..=cell(first.y1))
            .filter_map(|r| rows.get(&r))
            .flatten()
            .copied()
            .filter(|&o| on(&texts[o]))
            .collect();
        work::add(line.len() as u64);
        line.sort_by(|&a, &c| texts[a].x0.total_cmp(&texts[c].x0).then(a.cmp(&c)));
        line.dedup();
        let g = WORD_GAP * h;
        let (mut x0, mut x1) = (first.x0, first.x1);
        let at = line.iter().position(|&o| o == t).unwrap_or(0);
        // Right of the text: each next glyph that starts within the gap of the end so far.
        for &o in &line[at..] {
            if texts[o].x0 > x1 + g {
                break;
            }
            x1 = x1.max(texts[o].x1);
        }
        // Left of it: each glyph before that ends within the gap of the start so far.
        for &o in line[..at].iter().rev() {
            if texts[o].x1 < x0 - g {
                break;
            }
            x0 = x0.min(texts[o].x0);
        }
        (x0, x1)
    };
    // The nearest text on the side `over` of box `k` within the reach that overlaps it across,
    // when no box stands nearer on that side across it and no other box near it on its other
    // side.
    let own = |k: usize, over: bool| -> Option<usize> {
        let b = &boxes[k];
        let near = |list: &HashMap<i64, Vec<usize>>, of: &[Bounds], skip: Option<usize>| {
            (cell(b.x0)..=cell(b.x1))
                .filter_map(|c| list.get(&c))
                .flatten()
                .copied()
                .filter(|&o| Some(o) != skip)
                .filter_map(|o| {
                    work::add(1);
                    let t = &of[o];
                    gap(b, t, over)
                        .filter(|d| *d <= reach && across(b, t))
                        .map(|d| (d, o))
                })
                .min_by(|a, c| a.0.total_cmp(&c.0).then(a.1.cmp(&c.1)))
        };
        let text = near(&cols, texts, None)?;
        if near(&box_cols, boxes, Some(k)).is_some_and(|other| other.0 <= text.0) {
            return None;
        }
        // A text names one box only. One that stands within the reach of another box on its
        // other side (the name under a box of the row before, or over a box of the row after)
        // may be the name of either: it names none, and the set falls back to no names.
        let (x0, x1) = span(text.1);
        let t = &texts[text.1];
        let (lo, hi) = (cell(x0), cell(x1).min(cell(x0).saturating_add(64)));
        let shared = (lo..=hi)
            .filter_map(|c| box_cols.get(&c))
            .flatten()
            .any(|&o| {
                work::add(1);
                o != k
                    && overlap(boxes[o].x0, boxes[o].x1, x0, x1) > 0.0
                    && gap(t, &boxes[o], over).is_some_and(|d| d <= reach)
            });
        (!shared).then_some(text.1)
    };
    // Whether the phrase of the text `t` (its neighbours on its line within [`WORD_GAP`] of
    // their size, one after the other) reaches across one of the boxes `others`. The phrase
    // grows only until it does, so the work is the glyphs between a box and the next.
    let reaches = |t: usize, others: &[usize]| {
        let first = &texts[t];
        let h = (first.y1 - first.y0).max(f32::EPSILON);
        let on = |o: &Bounds| overlap(o.y0, o.y1, first.y0, first.y1) >= 0.5 * h.min(o.y1 - o.y0);
        let (mut x0, mut x1) = (first.x0, first.x1);
        loop {
            if others
                .iter()
                .any(|&o| overlap(boxes[o].x0, boxes[o].x1, x0, x1) > 0.0)
            {
                return true;
            }
            let g = WORD_GAP * h;
            let (mut lo, mut hi) = (x0, x1);
            for c in cell(x0 - g)..=cell(x1 + g) {
                for &o in cols.get(&c).map_or(&[][..], |v| v.as_slice()) {
                    work::add(1);
                    let ob = &texts[o];
                    if on(ob) && ob.x1 >= x0 - g && ob.x0 <= x1 + g {
                        lo = lo.min(ob.x0);
                        hi = hi.max(ob.x1);
                    }
                }
            }
            if lo >= x0 && hi <= x1 {
                return false;
            }
            (x0, x1) = (lo, hi);
        }
    };
    let sets = option_sets(boxes, body);
    let mut members: HashMap<usize, Vec<usize>> = HashMap::new();
    for (k, set) in sets.iter().enumerate() {
        members.entry(*set).or_default().push(k);
    }
    let mut roots: Vec<usize> = members.keys().copied().collect();
    roots.sort_unstable();
    for root in roots {
        let list = &members[&root];
        let open: Vec<usize> = list
            .iter()
            .copied()
            .filter(|&k| sides[k].0 == Label::None)
            .collect();
        if list.len() < 2 || open.is_empty() || open.iter().any(|&k| touched[k]) {
            continue;
        }
        let bounds: Vec<Bounds> = list.iter().map(|&k| boxes[k]).collect();
        if !aligned(&bounds, body) {
            continue;
        }
        for (over, label) in [(true, Label::Over), (false, Label::Under)] {
            let found: Vec<Option<usize>> = open.iter().map(|&k| own(k, over)).collect();
            // Each its own text: one whose phrase reaches over no other box of the set.
            let mine = open.iter().zip(&found).all(|(&k, t)| {
                t.is_some_and(|t| {
                    let others: Vec<usize> = list.iter().copied().filter(|&o| o != k).collect();
                    !reaches(t, &others)
                })
            });
            if open.len() >= 2 && mine {
                for (&k, t) in open.iter().zip(found) {
                    sides[k].0 = label;
                    heads[k] = t;
                }
                break;
            }
        }
    }
}

/// Which of `boxes` a drawn line meets: a straight stroke among `strokes` (each from one end
/// to the other) that ends outside the box and passes within [`MIDDLE`] of its side of its
/// middle. The line of a chart's series runs through the middles of its markers or ends in
/// them; the frame of a box, a rule under it and the strokes of a tick inside it do not.
///
/// Each stroke is cut to the area of the boxes, and the boxes are looked up by the square of
/// the reach their middle stands in, at each reach along the stroke: the work grows with the
/// boxes, the strokes and the reaches the strokes run over the boxes' area.
pub fn touched(boxes: &[Bounds], strokes: &[[f32; 4]], body: f32) -> Vec<bool> {
    let mut out = vec![false; boxes.len()];
    if boxes.is_empty() {
        return out;
    }
    let reach = (LABEL_REACH * body).max(1.0);
    let square = |x: f32, y: f32| ((x / reach).floor() as i64, (y / reach).floor() as i64);
    let mid = |b: &Bounds| ((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0);
    let mut at: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    let mut area = boxes[0];
    for (k, b) in boxes.iter().enumerate() {
        let (x, y) = mid(b);
        at.entry(square(x, y)).or_default().push(k);
        area = Bounds {
            x0: area.x0.min(b.x0),
            y0: area.y0.min(b.y0),
            x1: area.x1.max(b.x1),
            y1: area.y1.max(b.y1),
        };
    }
    work::add(boxes.len() as u64 + strokes.len() as u64);
    let again = AGAIN * body;
    for &line in strokes {
        let [x0, y0, x1, y1] = line;
        let Some((f0, f1)) = clip(line, &area) else {
            continue;
        };
        let (dx, dy) = (x1 - x0, y1 - y0);
        let steps = ((f1 - f0) * dx.hypot(dy) / reach).ceil().max(0.0) as usize;
        let mut seen: std::collections::HashSet<(i64, i64)> = Default::default();
        for s in 0..=steps {
            let f = f0 + (f1 - f0) * s as f32 / steps.max(1) as f32;
            let (i, j) = square(x0 + f * dx, y0 + f * dy);
            work::add(1);
            for c in (-1..=1).flat_map(|di| (-1..=1).map(move |dj| (i + di, j + dj))) {
                if !seen.insert(c) {
                    continue;
                }
                let Some(list) = at.get(&c) else {
                    continue;
                };
                work::add(list.len() as u64);
                for &k in list {
                    let b = &boxes[k];
                    let outside = |x: f32, y: f32| {
                        x < b.x0 - again || x > b.x1 + again || y < b.y0 - again || y > b.y1 + again
                    };
                    let (cx, cy) = mid(b);
                    let side = (b.x1 - b.x0).min(b.y1 - b.y0);
                    if (outside(x0, y0) || outside(x1, y1))
                        && distance_to_segment(cx, cy, line) <= MIDDLE * side
                    {
                        out[k] = true;
                    }
                }
            }
        }
    }
    out
}

/// Which of `boxes` have a text among `texts` within [`LABEL_REACH`] on any side (over, under
/// or beside, at the body size `body`): a square that may be a check box whose label is not
/// read. The texts are looked up by the square of the reach they start in.
pub fn text_near(boxes: &[Bounds], texts: &[Bounds], body: f32) -> Vec<bool> {
    let reach = (LABEL_REACH * body).max(f32::EPSILON);
    let cell = |v: f32| (v / reach).floor() as i64;
    let mut at: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    for (k, t) in texts.iter().enumerate() {
        at.entry((cell(t.x0), cell(t.y0))).or_default().push(k);
    }
    work::add(texts.len() as u64 + boxes.len() as u64);
    // The texts are glyphs, each smaller than a reach: one that reaches into the area around
    // the box starts in it or in the square before it.
    boxes
        .iter()
        .map(|b| {
            let (x0, y0, x1, y1) = (b.x0 - reach, b.y0 - reach, b.x1 + reach, b.y1 + reach);
            (cell(x0) - 1..=cell(x1)).any(|i| {
                (cell(y0) - 1..=cell(y1)).any(|j| {
                    at.get(&(i, j)).is_some_and(|list| {
                        work::add(list.len() as u64);
                        list.iter().any(|&t| {
                            let t = &texts[t];
                            t.x0 <= x1 && t.x1 >= x0 && t.y0 <= y1 && t.y1 >= y0
                        })
                    })
                })
            })
        })
        .collect()
}

/// The part of the segment `l` (from one end to the other) inside `area`, as the shares of
/// its way from the first end where it comes in and goes out; `None` when it misses it.
fn clip([x0, y0, x1, y1]: [f32; 4], area: &Bounds) -> Option<(f32, f32)> {
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for (p, q) in [
        (x0 - x1, x0 - area.x0),
        (x1 - x0, area.x1 - x0),
        (y0 - y1, y0 - area.y0),
        (y1 - y0, area.y1 - y0),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else if p < 0.0 {
            lo = lo.max(q / p);
        } else {
            hi = hi.min(q / p);
        }
    }
    (lo <= hi).then_some((lo, hi))
}

/// The distance of the point `(x, y)` from the segment `l` (from one end to the other).
fn distance_to_segment(x: f32, y: f32, [x0, y0, x1, y1]: [f32; 4]) -> f32 {
    let (dx, dy) = (x1 - x0, y1 - y0);
    let len2 = dx * dx + dy * dy;
    let f = if len2 > 0.0 {
        (((x - x0) * dx + (y - y0) * dy) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (x - (x0 + f * dx)).hypot(y - (y0 + f * dy))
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

    /// `marks` as crosses: two strokes from corner to corner of each.
    fn strokes(marks: &[Bounds]) -> Vec<Ink> {
        marks
            .iter()
            .flat_map(|b| {
                [
                    Ink::stroke(b.x0, b.y0, b.x1, b.y1),
                    Ink::stroke(b.x0, b.y1, b.x1, b.y0),
                ]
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
        assert_eq!(
            ticks_at(5.0, &[eight(), far], &[b(101.0, 101.0, 107.0, 107.0)]),
            [Tick::Checked]
        );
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

    /// The sets of options: a row of boxes of one size is one set at any gap; a box of another
    /// size on the row is not of it; bullets down a column are one set, an empty box 54 points
    /// under the last is another; [`LINK`] both ways for a column.
    #[test]
    fn boxes_of_one_size_on_a_row_or_down_a_column_are_a_set() {
        let at = |x: f32, y: f32| b(x, y, x + 8.0, y + 8.0);
        let row = [
            at(60.0, 650.0),
            at(160.0, 650.0),
            at(260.0, 650.0),
            b(360.0, 650.0, 372.0, 662.0),
        ];
        assert_eq!(option_sets(&row, 9.0), [0, 0, 0, 3]);
        let list = [
            at(60.0, 690.0),
            at(60.0, 676.0),
            at(60.0, 662.0),
            at(60.0, 600.0),
        ];
        assert_eq!(option_sets(&list, 9.0), [0, 0, 0, 3]);
        // A column of options: gaps of 26.9 points (under 3 sizes, 27) are one set, 27.1 not.
        let column = |gap: f32| {
            [
                at(60.0, 700.0),
                at(60.0, 692.0 - gap),
                at(60.0, 684.0 - 2.0 * gap),
            ]
        };
        assert_eq!(option_sets(&column(26.9), 9.0), [0, 0, 0]);
        assert_eq!(option_sets(&column(27.1), 9.0), [0, 1, 2]);
    }

    /// [`aligned`] both ways: a row at any gaps; a column whose steps differ by 2 points (under
    /// 0.25 sizes, 2.25) is even, by 2.5 points not; a grid is neither.
    #[test]
    fn a_set_of_options_is_one_row_or_an_even_column() {
        let at = |x: f32, y: f32| b(x, y, x + 8.0, y + 8.0);
        assert!(aligned(
            &[at(60.0, 650.0), at(100.0, 650.0), at(300.0, 650.5)],
            9.0
        ));
        let column = |jog: f32| [at(60.0, 700.0), at(60.0, 686.0), at(60.0, 672.0 - jog)];
        assert!(aligned(&column(2.0), 9.0));
        assert!(!aligned(&column(2.5), 9.0));
        let grid = [at(60.0, 700.0), at(100.0, 700.0), at(60.0, 686.0)];
        assert!(!aligned(&grid, 9.0));
    }

    /// [`labels_over_or_under`] both ways, on a row of three 8 point boxes 60 points apart at
    /// body size 9 (reach 18): each with its own word over it reads [`Label::Over`], under it
    /// [`Label::Under`]; a word 17.9 points over each is in reach, 18.1 not; one box without a
    /// word, a word over two boxes, a line through one box, a lone box and a label beside keep
    /// the labels as they were.
    #[test]
    fn a_set_of_boxes_takes_its_own_texts_over_or_under_it() {
        let row: Vec<Bounds> = (0..3)
            .map(|k| {
                b(
                    100.0 + 60.0 * k as f32,
                    100.0,
                    108.0 + 60.0 * k as f32,
                    108.0,
                )
            })
            .collect();
        let word = |x: f32, y0: f32| b(x - 4.0, y0, x + 12.0, y0 + 5.0);
        let run = |boxes: &[Bounds], texts: &[Bounds], touched: &[bool]| {
            let (mut sides, mut heads) = labels_and_heads(boxes, texts, 9.0);
            labels_over_or_under(boxes, texts, 9.0, &mut sides, &mut heads, touched);
            (sides.iter().map(|s| s.0).collect::<Vec<_>>(), heads)
        };
        let free = [false; 3];
        let over: Vec<Bounds> = (0..3)
            .map(|k| word(100.0 + 60.0 * k as f32, 110.0))
            .collect();
        let (sides, heads) = run(&row, &over, &free);
        assert_eq!(sides, [Label::Over; 3]);
        assert_eq!(heads, [Some(0), Some(1), Some(2)]);
        let under: Vec<Bounds> = (0..3)
            .map(|k| word(100.0 + 60.0 * k as f32, 92.0))
            .collect();
        assert_eq!(run(&row, &under, &free).0, [Label::Under; 3]);
        let at = |gap: f32| -> Vec<Bounds> {
            (0..3)
                .map(|k| word(100.0 + 60.0 * k as f32, 108.0 + gap))
                .collect()
        };
        assert_eq!(run(&row, &at(17.9), &free).0, [Label::Over; 3]);
        assert_eq!(run(&row, &at(18.1), &free).0, [Label::None; 3]);
        assert_eq!(run(&row, &over[..2], &free).0, [Label::None; 3]);
        let wide = [over[0], over[1], b(150.0, 110.0, 230.0, 115.0)];
        assert_eq!(run(&row, &wide, &free).0, [Label::None; 3]);
        // The words over the first two boxes one phrase: a gap of 2.9 points between them at
        // a height of 5 (under WORD_GAP 0.6, 3) joins them, 3.1 not.
        let joined = |gap: f32| {
            let mut t = over.clone();
            t.push(b(172.0 + gap, 110.0, 225.0, 115.0));
            run(&row, &t, &free).0
        };
        assert_eq!(joined(2.9), [Label::None; 3]);
        assert_eq!(joined(3.1), [Label::Over; 3]);
        assert_eq!(run(&row, &over, &[false, true, false]).0, [Label::None; 3]);
        assert_eq!(run(&row[..1], &over[..1], &free[..1]).0, [Label::None]);
        // A label right of the first box keeps it. The text of its line is the row head of the
        // other two, which the grid names by their heads first.
        let mut beside = over.clone();
        beside[0] = b(111.0, 100.5, 140.0, 107.5);
        assert_eq!(
            run(&row, &beside, &free).0,
            [Label::Right, Label::Heads, Label::Heads]
        );
    }

    /// A text names one box only: the words over a row of boxes name them when the nearest box
    /// over the words (a second row, shifted so that it makes no column with the first) stands
    /// 18.1 points over them (reach 18 at size 9), and name none at 17.9, where they may be the
    /// names under that row as well. The words then name no box of either row.
    #[test]
    fn a_text_within_the_reach_of_a_box_on_its_other_side_names_none() {
        let row = |x: f32, y: f32| -> Vec<Bounds> {
            (0..3)
                .map(|k| b(x + 60.0 * k as f32, y, x + 8.0 + 60.0 * k as f32, y + 8.0))
                .collect()
        };
        let words: Vec<Bounds> = (0..3)
            .map(|k| {
                b(
                    96.0 + 60.0 * k as f32,
                    110.0,
                    112.0 + 60.0 * k as f32,
                    115.0,
                )
            })
            .collect();
        for (gap, named) in [(18.1f32, true), (17.9, false)] {
            let mut boxes = row(100.0, 100.0);
            boxes.extend(row(106.0, 115.0 + gap));
            let (mut sides, mut heads) = labels_and_heads(&boxes, &words, 9.0);
            let free = [false; 6];
            labels_over_or_under(&boxes, &words, 9.0, &mut sides, &mut heads, &free);
            let sides: Vec<Label> = sides.iter().map(|s| s.0).collect();
            let want = if named { Label::Over } else { Label::None };
            assert_eq!(sides[..3], [want; 3], "gap {gap}");
            assert_eq!(sides[3..], [Label::None; 3], "gap {gap}");
        }
    }

    /// [`touched`] both ways: a line from outside through a box's middle meets it, also one that
    /// ends in its middle; a line 0.29 of the side from the middle meets it, 0.31 not (MIDDLE
    /// 0.3); a cross inside the box, its frame and a rule under it do not.
    #[test]
    fn a_line_that_runs_through_or_ends_in_a_box_meets_it() {
        let boxes = [b(100.0, 100.0, 108.0, 108.0)];
        let meets = |l: [f32; 4]| touched(&boxes, &[l], 9.0)[0];
        assert!(meets([80.0, 90.0, 130.0, 120.0]));
        assert!(meets([80.0, 104.0, 104.0, 104.0]));
        assert!(meets([80.0, 104.0 + 0.29 * 8.0, 130.0, 104.0 + 0.29 * 8.0]));
        assert!(!meets([
            80.0,
            104.0 + 0.31 * 8.0,
            130.0,
            104.0 + 0.31 * 8.0
        ]));
        assert!(!meets([101.6, 101.6, 106.4, 106.4]));
        assert!(!meets([100.0, 100.0, 108.0, 100.0]));
        assert!(!meets([90.0, 99.0, 130.0, 99.0]));
        // A long line far from the box, and a page wide one through it.
        assert!(!meets([0.0, 500.0, 600.0, 500.0]));
        assert!(meets([0.0, 0.0, 600.0, 600.0]));
    }

    /// [`text_near`] both ways: a text 17.9 points from a box (reach 18 at size 9) on any side
    /// is near, 18.1 not.
    #[test]
    fn a_text_within_the_reach_on_any_side_is_near() {
        let boxes = [b(100.0, 100.0, 108.0, 108.0)];
        let near = |t: Bounds| text_near(&boxes, &[t], 9.0)[0];
        for gap in [17.9f32, 18.1] {
            let want = gap < 18.0;
            assert_eq!(near(b(108.0 + gap, 100.0, 120.0 + gap, 108.0)), want);
            assert_eq!(near(b(90.0 - gap, 100.0, 100.0 - gap, 108.0)), want);
            assert_eq!(near(b(100.0, 108.0 + gap, 108.0, 115.0 + gap)), want);
            assert_eq!(near(b(100.0, 93.0 - gap, 108.0, 100.0 - gap)), want);
        }
    }

    /// [`fill_ticks`] both ways: on a row a fill ticks any box, before the empty one or after
    /// it; down a column only a box under an empty one, not one over every empty box.
    #[test]
    fn a_fill_ticks_a_box_of_a_column_only_under_an_empty_one() {
        let at = |x: f32, y: f32| b(x, y, x + 8.0, y + 8.0);
        let row = [at(60.0, 650.0), at(110.0, 650.0)];
        assert_eq!(fill_ticks(&row, &[false, true]), [true, true]);
        assert_eq!(fill_ticks(&row, &[true, false]), [true, true]);
        let column = [
            at(60.0, 700.0),
            at(60.0, 687.0),
            at(60.0, 674.0),
            at(60.0, 661.0),
        ];
        assert_eq!(
            fill_ticks(&column, &[false, false, true, true]),
            [false, false, false, true]
        );
        assert_eq!(
            fill_ticks(&column, &[true, false, true, false]),
            [false, true, true, true]
        );
        assert_eq!(fill_ticks(&column, &[false; 4]), [false; 4]);
    }

    /// The state of the 8 point box at (100, 100) at body size 9 with the strokes `lines`, and
    /// whether it holds ink of no tick shape.
    fn drawn_in(lines: &[[f32; 4]]) -> (Tick, bool) {
        let ink: Vec<Ink> = lines
            .iter()
            .map(|l| Ink::stroke(l[0], l[1], l[2], l[3]))
            .collect();
        let found = check_boxes(&[eight()], 9.0, &ink).0;
        (found[0].tick, found[0].other)
    }

    const TICKED: (Tick, bool) = (Tick::Checked, false);
    const EMPTY: (Tick, bool) = (Tick::Unchecked, false);
    const OTHER: (Tick, bool) = (Tick::Unsure, true);

    /// One slanted stroke, a cross and a check mark are ticks, also drawn in pieces or twice;
    /// an arrow (a stroke with a head of two short lines), a plus, a V and a polyline are not.
    #[test]
    fn the_strokes_in_a_box_tick_it_by_their_shape() {
        assert_eq!(drawn_in(&[[101.0, 101.0, 107.0, 107.0]]), TICKED);
        assert_eq!(
            drawn_in(&[[101.0, 101.0, 107.0, 107.0], [101.0, 107.0, 107.0, 101.0]]),
            TICKED
        );
        // A cross of four pieces from its middle, and one drawn twice.
        assert_eq!(
            drawn_in(&[
                [104.0, 104.0, 101.0, 101.0],
                [104.0, 104.0, 107.0, 107.0],
                [104.0, 104.0, 101.0, 107.0],
                [104.0, 104.0, 107.0, 101.0],
            ]),
            TICKED
        );
        assert_eq!(
            drawn_in(&[
                [101.0, 101.0, 107.0, 107.0],
                [101.0, 107.0, 107.0, 101.0],
                [107.0, 107.0, 101.0, 101.0],
            ]),
            TICKED
        );
        let check = [[101.6, 104.0, 103.2, 101.6], [103.2, 101.6, 106.8, 107.2]];
        assert_eq!(drawn_in(&check), TICKED);
        // The same check mirrored: the short leg on the right is no check mark.
        let m = |x: f32| 208.0 - x;
        let mirrored = [
            [m(101.6), 104.0, m(103.2), 101.6],
            [m(103.2), 101.6, m(106.8), 107.2],
        ];
        assert_eq!(drawn_in(&mirrored), OTHER);
        let arrow = [
            [101.0, 101.0, 107.0, 107.0],
            [104.0, 107.0, 107.0, 107.0],
            [107.0, 107.0, 107.0, 104.0],
        ];
        assert_eq!(drawn_in(&arrow), OTHER);
        let plus = [[104.0, 101.5, 104.0, 106.5], [101.5, 104.0, 106.5, 104.0]];
        assert_eq!(drawn_in(&plus), OTHER);
        let zigzag = [
            [101.0, 101.0, 103.0, 107.0],
            [103.0, 107.0, 105.0, 101.0],
            [105.0, 101.0, 107.0, 107.0],
        ];
        assert_eq!(drawn_in(&zigzag), OTHER);
        assert_eq!(drawn_in(&[]), EMPTY);
    }

    /// [`SLANT`] both ways: a cross of strokes 0.26 off the axes is a cross; 0.24 off, a plus
    /// turned a little.
    #[test]
    fn the_strokes_of_a_tick_are_slanted() {
        let cross = |r: f32| {
            [
                [101.0, 104.0 - 3.0 * r, 107.0, 104.0 + 3.0 * r],
                [104.0 + 3.0 * r, 101.0, 104.0 - 3.0 * r, 107.0],
            ]
        };
        assert_eq!(drawn_in(&cross(0.26)), TICKED);
        assert_eq!(drawn_in(&cross(0.24)), OTHER);
    }

    /// [`SPAN`] both ways: a cross 0.46 of the side across is a tick, 0.44 a small sign.
    #[test]
    fn a_tick_spans_the_box() {
        let cross = |share: f32| {
            let h = 4.0 * share;
            [
                [104.0 - h, 104.0 - h, 104.0 + h, 104.0 + h],
                [104.0 - h, 104.0 + h, 104.0 + h, 104.0 - h],
            ]
        };
        assert_eq!(drawn_in(&cross(0.46)), TICKED);
        assert_eq!(drawn_in(&cross(0.44)), OTHER);
    }

    /// [`FRAME_RUN`] both ways: a line along the bottom half a point in, over 0.51 of the side,
    /// is the frame drawn again; over 0.49 it is a piece of ink beside a cross.
    #[test]
    fn a_line_along_a_side_is_the_frame() {
        let with = |run: f32| {
            [
                [101.0, 101.0, 107.0, 107.0],
                [101.0, 107.0, 107.0, 101.0],
                [101.0, 100.5, 101.0 + 8.0 * run, 100.5],
            ]
        };
        assert_eq!(drawn_in(&with(0.51)), TICKED);
        assert_eq!(drawn_in(&with(0.49)), OTHER);
        // The frame alone, drawn again inside: no ink.
        assert_eq!(
            drawn_in(&[
                [100.5, 100.5, 107.5, 100.5],
                [107.5, 100.5, 107.5, 107.5],
                [107.5, 107.5, 100.5, 107.5],
                [100.5, 107.5, 100.5, 100.5],
            ]),
            EMPTY
        );
    }

    /// [`MEET`] both ways: the legs of a check mark 0.7 points apart (under 0.8 of 8) meet,
    /// 0.9 points apart they do not; the pieces of a slash the same.
    #[test]
    fn strokes_meet_when_their_ends_are_close() {
        let check = |gap: f32| {
            [
                [101.6, 104.0, 103.2, 101.6],
                [103.2 + gap, 101.6, 106.8, 107.2],
            ]
        };
        assert_eq!(drawn_in(&check(0.7)), TICKED);
        assert_eq!(drawn_in(&check(0.9)), OTHER);
        let slash = |gap: f32| {
            let g = gap / std::f32::consts::SQRT_2;
            [
                [101.0, 101.0, 104.0, 104.0],
                [104.0 + g, 104.0 + g, 107.0, 107.0],
            ]
        };
        assert_eq!(drawn_in(&slash(0.7)), TICKED);
        assert_eq!(drawn_in(&slash(0.9)), OTHER);
    }

    /// [`HATCH`] and [`PARALLEL`] both ways: three parallel strokes are a hatching, no ink; two
    /// are ink of no tick shape, and so are three when one is turned by a sine of 0.12 (0.08
    /// still is a hatching). A cross over a hatching ticks the box.
    #[test]
    fn parallel_strokes_are_a_hatching() {
        let line = |c: f32, sine: f32| {
            let cos = (1.0 - sine * sine).sqrt();
            // Along the rising diagonal turned by `sine`, through (104 + c, 104 - c).
            let r = std::f32::consts::FRAC_1_SQRT_2;
            let (ux, uy) = ((cos - sine) * r, (cos + sine) * r);
            let (mx, my) = (104.0 + c, 104.0 - c);
            [mx - 2.5 * ux, my - 2.5 * uy, mx + 2.5 * ux, my + 2.5 * uy]
        };
        let hatch = |turn: f32| [line(-1.5, 0.0), line(0.0, 0.0), line(1.5, turn)];
        assert_eq!(drawn_in(&hatch(0.0)), EMPTY);
        assert_eq!(drawn_in(&hatch(0.08)), EMPTY);
        assert_eq!(drawn_in(&hatch(0.12)), OTHER);
        assert_eq!(drawn_in(&hatch(0.0)[..2]), OTHER);
        let mut crossed = hatch(0.0).to_vec();
        crossed.extend([[101.0, 107.0, 107.0, 101.0], [101.5, 101.0, 106.5, 107.0]]);
        assert_eq!(drawn_in(&crossed), TICKED);
    }

    /// [`MIDDLE`] both ways: a cross whose strokes cross 2.3 points right of the box's middle
    /// (under 0.3 of 8) is a cross; 2.5 points right, a sign at the edge.
    #[test]
    fn a_cross_crosses_near_the_middle() {
        let cross = |d: f32| {
            let (x0, x1) = (104.0 + d - 1.9, 104.0 + d + 1.9);
            [[x0, 102.1, x1, 105.9], [x0, 105.9, x1, 102.1]]
        };
        assert_eq!(drawn_in(&cross(2.3)), TICKED);
        assert_eq!(drawn_in(&cross(2.5)), OTHER);
    }

    /// [`LEG`] both ways: a check mark whose short leg is 0.84 of the long one is one; at 0.86
    /// its legs are about even, a V.
    #[test]
    fn a_check_mark_has_a_short_leg() {
        let check = |ratio: f32| {
            let short = ratio * 4.0f32.hypot(6.5);
            let (ux, uy) = (-1.0 / 5.0f32.sqrt(), 2.0 / 5.0f32.sqrt());
            [
                [103.5 + short * ux, 101.0 + short * uy, 103.5, 101.0],
                [103.5, 101.0, 107.5, 107.5],
            ]
        };
        assert_eq!(drawn_in(&check(0.84)), TICKED);
        assert_eq!(drawn_in(&check(0.86)), OTHER);
    }

    /// [`MAX_LINES`] both ways: 64 short level dashes are a hatching; 65 are past the look.
    #[test]
    fn many_strokes_in_a_box_are_no_tick() {
        let dashes = |n: usize| -> Vec<[f32; 4]> {
            (0..n)
                .map(|k| {
                    let (row, col) = ((k / 4) as f32, (k % 4) as f32);
                    let (x, y) = (100.8 + 1.8 * col, 101.0 + 0.3 * row);
                    [x, y, x + 0.5, y]
                })
                .collect()
        };
        assert_eq!(drawn_in(&dashes(64)), EMPTY);
        assert_eq!(drawn_in(&dashes(65)), OTHER);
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
