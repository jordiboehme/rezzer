// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The printed labels of form fields whose boxes the host knows (the box of a widget, the box
//! a flattened field drew its value in). A form prints the label of a field under its box,
//! over it, or left of it on its line.
//!
//! Each text first goes to the one box it is nearest to, within the label reach (see
//! [`field_labels`]): a text as near to two boxes names neither, and a box never takes a text
//! that is nearer to another box. Only when a box owns a text under it and a text over it, as
//! near as each other, does the side most boxes of the page own a text on break the tie. What a label is not: a heading
//! (set as the page sets its headings, or bold where the labels near the boxes are mostly
//! regular), a line without letters (a row of values, leader dots), a line wider
//! than its box by a clear share, a text that stands mostly beside the box rather than over or
//! under it. When it is not clear which box a text names, the box has no label: a wrong label
//! is a wrong read.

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

/// A text under or over a box at least this many times as wide as the box is a line of its
/// own (an instruction, a sentence), not the label of the box.
pub const WIDE_SHARE: f32 = 1.5;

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
}

/// Where the label of a field stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Under,
    Over,
    Left,
}

/// A field's box.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FieldBox {
    pub b: Bounds,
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
    out.sort_unstable();
    out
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
/// count). Of the boxes it may name, it names the nearest,
/// when no other box is as near (within [`TIE_SHARE`] of its size). A box that owns a text
/// under it and one over it takes the nearer one, when it is clearly nearer, else the one on
/// the side more boxes of the page own a text on. A box that owns no text under or over it
/// takes the text it owns left of it.
pub fn field_labels(fields: &[FieldBox], pieces: &[Piece]) -> Vec<Option<(Side, Vec<usize>)>> {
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
        let last = ids.last().copied().unwrap_or(t);
        phrases.push(Phrase {
            b: span(&sorted, &ids),
            colon: sorted[last].colon,
            ids,
            size,
            bold,
        });
    }
    // The boxes a phrase may name, each with the side and the distance.
    let reaches = |p: &Phrase, k: usize, side: Side| -> Option<f32> {
        let b = &fields[k].b;
        let d = gap(b, &p.b, side)?;
        let reach = LABEL_REACH * p.size;
        let ok = match side {
            Side::Left => on_line(&p.b, b) && (d <= reach || p.colon),
            _ => {
                d <= reach
                    && across(b, &p.b) >= ACROSS_SHARE
                    && p.b.x1 - p.b.x0 < WIDE_SHARE * (b.x1 - b.x0)
            }
        };
        if !ok {
            return None;
        }
        // Another box nearer on that side, across the text, stands between.
        let between = fields.iter().enumerate().any(|(o, f)| {
            o != k
                && gap(b, &f.b, side).is_some_and(|e| e < d)
                && match side {
                    Side::Left => overlap(f.b.y0, f.b.y1, p.b.y0, p.b.y1) > 0.0,
                    _ => overlap(f.b.x0, f.b.x1, p.b.x0, p.b.x1) > 0.0,
                }
        });
        // A text that reaches over another box names none.
        let over_box = fields.iter().enumerate().any(|(o, f)| {
            o != k
                && overlap(f.b.x0, f.b.x1, p.b.x0, p.b.x1) > 0.0
                && overlap(f.b.y0, f.b.y1, p.b.y0, p.b.y1) > 0.0
        });
        (!between && !over_box).then_some(d)
    };
    // What each box owns: on each side, the nearest phrase and its distance.
    let mut owns: Vec<[Option<(usize, f32)>; 3]> = vec![[None; 3]; fields.len()];
    let slot = |side: Side| match side {
        Side::Under => 0,
        Side::Over => 1,
        Side::Left => 2,
    };
    let reach_max = phrases.iter().map(|p| p.size).fold(0.0f32, f32::max) * LABEL_REACH;
    // The boxes each phrase may name.
    let mut nears: Vec<Vec<(f32, usize, Side)>> = Vec::with_capacity(phrases.len());
    for p in &phrases {
        let mut near: Vec<(f32, usize, Side)> = Vec::new();
        for (k, f) in fields.iter().enumerate() {
            // Only boxes near the phrase on some side can take it (a left label may stand far).
            if f.b.y0 > p.b.y1 + reach_max || f.b.y1 < p.b.y0 - reach_max {
                continue;
            }
            work::add(1);
            for side in [Side::Under, Side::Over, Side::Left] {
                if let Some(d) = reaches(p, k, side) {
                    near.push((d, k, side));
                }
            }
        }
        near.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        nears.push(near);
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
    for (n, (p, near)) in phrases.iter().zip(&nears).enumerate() {
        if titles_bold && p.bold {
            continue;
        }
        let Some(&(d, k, side)) = near.first() else {
            continue;
        };
        let tie = near
            .iter()
            .any(|&(e, o, _)| o != k && e - d <= TIE_SHARE * p.size);
        if tie {
            continue;
        }
        let s = &mut owns[k][slot(side)];
        if s.is_none_or(|(_, e)| d < e) {
            *s = Some((n, d));
        }
    }
    // The side most boxes own a text on.
    let under = owns.iter().filter(|o| o[0].is_some()).count();
    let over = owns.iter().filter(|o| o[1].is_some()).count();
    let found: Vec<Option<(Side, Vec<usize>)>> = owns
        .iter()
        .map(|o| {
            let pick = match (o[0], o[1]) {
                (Some(u), None) => Some((Side::Under, u.0)),
                (None, Some(v)) => Some((Side::Over, v.0)),
                // The nearer one; only when both are as near, the side of the page.
                (Some(u), Some(v)) => {
                    let tie = TIE_SHARE * phrases[u.0].size.max(phrases[v.0].size);
                    if (u.1 - v.1).abs() > tie {
                        Some(if u.1 < v.1 {
                            (Side::Under, u.0)
                        } else {
                            (Side::Over, v.0)
                        })
                    } else if under > over {
                        Some((Side::Under, u.0))
                    } else if over > under {
                        Some((Side::Over, v.0))
                    } else {
                        None
                    }
                }
                (None, None) => o[2].map(|l| (Side::Left, l.0)),
            };
            pick.map(|(side, n)| (side, phrases[n].ids.iter().map(|&i| order[i]).collect()))
        })
        .collect();
    found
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
        }
    }

    fn field(x0: f32, y0: f32, x1: f32, y1: f32) -> FieldBox {
        FieldBox {
            b: b(x0, y0, x1, y1),
        }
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
}
