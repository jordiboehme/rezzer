// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The printed labels of form fields whose boxes the host knows (the box of a widget, the box
//! a flattened field drew its value in). A form prints the label of a field under its box,
//! over it, or left of it on its line. Which side the page uses is read from the page itself:
//! the side on which more boxes have a text of their own (a support count), so that the label
//! under one box is not taken for the label over the box below it. A text names one box only,
//! a label is one short line, and when it is not clear which box a text names, the box has no
//! label: a wrong label is a wrong read.

use crate::region::Bounds;
use crate::segment::ticks::{LABEL_REACH, WORD_GAP};
use crate::work;

use super::{LABEL_CHARS, LABEL_WORDS};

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
}

/// Where the label of a field stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Under,
    Over,
    Left,
}

/// A field's box and the size of the value in it (`0` when it shows none).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FieldBox {
    pub b: Bounds,
    pub value: f32,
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

/// The gap from the box `b` to the bounds `t` on the side `side`, when `t` stands there.
fn gap(b: &Bounds, t: &Bounds, side: Side) -> Option<f32> {
    let d = match side {
        Side::Under => b.y0 - t.y1,
        Side::Over => t.y0 - b.y1,
        Side::Left => b.x0 - t.x1,
    };
    (d >= 0.0).then_some(d)
}

/// The label of each of `fields` among `pieces` (each piece's ink box; they are sorted by
/// their `y0` here and named by their index in the order given): the pieces of its label,
/// with the side it stands on, or `None` when no text is clearly its own.
///
/// For each box the nearest text under it and over it within [`LABEL_REACH`] of the text's
/// size, overlapping the box across, with no other box nearer on that side, is its text on
/// that side. The side of the page is the side on which more boxes have a text; a tie gives no
/// side. A box takes its text on the page's side, else the nearest text left of it on its
/// line that ends within the reach or in a colon. A label is the text's phrase (see
/// [`WORD_GAP`]): one line of at most [`LABEL_WORDS`] words and [`LABEL_CHARS`] characters, in
/// no larger type than the value and not bold where the value is not, that reaches across no
/// other box. A text that two boxes would take names neither; without a side of the page, a
/// text that is also the text of another box on its other side names neither.
pub fn field_labels(fields: &[FieldBox], pieces: &[Piece]) -> Vec<Option<(Side, Vec<usize>)>> {
    let mut order: Vec<usize> = (0..pieces.len()).collect();
    order.sort_by(|&a, &b| pieces[a].b.y0.total_cmp(&pieces[b].b.y0).then(a.cmp(&b)));
    let sorted: Vec<Piece> = order.iter().map(|&i| pieces[i]).collect();
    let tallest = sorted
        .iter()
        .map(|p| p.size)
        .fold(0.0f32, f32::max)
        .max(f32::EPSILON);
    let reach_max = LABEL_REACH * tallest;
    work::add(fields.len() as u64 + pieces.len() as u64);
    // The pieces whose `y0` lies within `lo..hi`.
    let window = |lo: f32, hi: f32| {
        let a = sorted.partition_point(|p| p.b.y0 < lo);
        let b = sorted.partition_point(|p| p.b.y0 <= hi);
        a..b
    };
    // The nearest text of box `k` on `side`, its phrase, when no other box stands nearer.
    let text_on = |k: usize, side: Side| -> Option<Vec<usize>> {
        let b = &fields[k].b;
        let range = window(b.y0 - 2.0 * reach_max, b.y1 + 2.0 * reach_max);
        work::add(range.len() as u64);
        let (d, t) = range
            .filter_map(|o| {
                let t = &sorted[o];
                let d = gap(b, &t.b, side)?;
                let ok = match side {
                    Side::Left => {
                        on_line(&t.b, b)
                            || (t.b.y0 >= b.y0 && t.b.y1 <= b.y1)
                            || (t.b.y0 + t.b.y1) / 2.0 > b.y0 && (t.b.y0 + t.b.y1) / 2.0 < b.y1
                    }
                    _ => overlap(t.b.x0, t.b.x1, b.x0, b.x1) > 0.0,
                };
                (ok && (side == Side::Left || d <= LABEL_REACH * t.size)).then_some((d, o))
            })
            .min_by(|a, c| a.0.total_cmp(&c.0).then(a.1.cmp(&c.1)))?;
        let ids = phrase(&sorted, t);
        let p = span(&sorted, &ids);
        // A box nearer on that side, across the text, is between.
        let between = fields.iter().enumerate().any(|(o, f)| {
            o != k
                && gap(b, &f.b, side).is_some_and(|e| e < d)
                && match side {
                    Side::Left => on_line(&f.b, &p) || overlap(f.b.y0, f.b.y1, p.y0, p.y1) > 0.0,
                    _ => overlap(f.b.x0, f.b.x1, p.x0, p.x1) > 0.0,
                }
        });
        if between {
            return None;
        }
        if side == Side::Left {
            let last = ids.last().copied()?;
            let near = d <= LABEL_REACH * sorted[t].size;
            if !near && !sorted[last].colon {
                return None;
            }
        }
        Some(ids)
    };
    // Whether a phrase may be the label of box `k`: one short line, in no larger type than
    // the value, not bold where the value is not, reaching across no other box of its line.
    let fits = |k: usize, ids: &[usize]| -> bool {
        let words: usize = ids.iter().map(|&i| sorted[i].words).sum();
        let chars: usize = ids.iter().map(|&i| sorted[i].chars).sum::<usize>() + ids.len();
        let value = fields[k].value;
        let p = span(&sorted, ids);
        (1..=LABEL_WORDS).contains(&words)
            && chars <= LABEL_CHARS + ids.len()
            && value > 0.0
            && ids.iter().all(|&i| sorted[i].size <= value + 0.25)
            && !ids
                .iter()
                .any(|&i| sorted[i].bold && sorted[i].size >= value)
            && !fields.iter().enumerate().any(|(o, f)| {
                o != k
                    && overlap(f.b.x0, f.b.x1, p.x0, p.x1) > 0.0
                    && overlap(f.b.y0, f.b.y1, p.y0, p.y1) > 0.0
            })
    };
    let under: Vec<Option<Vec<usize>>> = (0..fields.len())
        .map(|k| text_on(k, Side::Under).filter(|ids| fits(k, ids)))
        .collect();
    let over: Vec<Option<Vec<usize>>> = (0..fields.len())
        .map(|k| text_on(k, Side::Over).filter(|ids| fits(k, ids)))
        .collect();
    let count = |v: &[Option<Vec<usize>>]| v.iter().filter(|t| t.is_some()).count();
    let (u, o) = (count(&under), count(&over));
    let side = match u.cmp(&o) {
        std::cmp::Ordering::Greater => Some(Side::Under),
        std::cmp::Ordering::Less => Some(Side::Over),
        std::cmp::Ordering::Equal => None,
    };
    let mut found: Vec<Option<(Side, Vec<usize>)>> = (0..fields.len())
        .map(|k| match side {
            Some(Side::Under) => under[k].clone().map(|t| (Side::Under, t)),
            Some(Side::Over) => over[k].clone().map(|t| (Side::Over, t)),
            _ => {
                // No side of the page: a text the box has alone on one side, that no other box
                // has on its other side.
                match (&under[k], &over[k]) {
                    (Some(t), None) if !over.iter().flatten().any(|x| x == t) => {
                        Some((Side::Under, t.clone()))
                    }
                    (None, Some(t)) if !under.iter().flatten().any(|x| x == t) => {
                        Some((Side::Over, t.clone()))
                    }
                    _ => None,
                }
            }
        })
        .collect();
    // A box with no text on the page's side may have its label left of it, on its line.
    for (k, f) in found.iter_mut().enumerate() {
        let open = f.is_none() && under[k].is_none() && over[k].is_none();
        if open && let Some(t) = text_on(k, Side::Left).filter(|ids| fits(k, ids)) {
            *f = Some((Side::Left, t));
        }
    }
    // A text names one box only.
    let mut takers: std::collections::HashMap<usize, usize> = Default::default();
    for (_, ids) in found.iter().flatten() {
        for &i in ids {
            *takers.entry(i).or_default() += 1;
        }
    }
    for f in &mut found {
        if f.as_ref()
            .is_some_and(|(_, ids)| ids.iter().any(|i| takers[i] > 1))
        {
            *f = None;
        }
    }
    found
        .into_iter()
        .map(|f| f.map(|(s, ids)| (s, ids.into_iter().map(|i| order[i]).collect())))
        .collect()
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
        }
    }

    fn field(x0: f32, y0: f32, x1: f32, y1: f32) -> FieldBox {
        FieldBox {
            b: b(x0, y0, x1, y1),
            value: 11.0,
        }
    }

    /// Three boxes one under the other, each label under its box: the label under a box also
    /// stands over the box below it, and the side of the page decides.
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

    /// A text as near under one box as over the next names neither.
    #[test]
    fn a_text_between_two_boxes_names_neither() {
        let fields = [
            field(60.0, 670.0, 300.0, 684.0),
            field(60.0, 646.0, 300.0, 660.0),
        ];
        let found = field_labels(&fields, &[label(60.0, 90.0, 662.5, 7.0)]);
        assert_eq!(found, vec![None, None]);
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

    /// A line of the size of the value, bold, is no label (a heading over a box), and a text
    /// that reaches across the next box names none.
    #[test]
    fn a_heading_or_a_wide_line_is_no_label() {
        let fields = [field(60.0, 650.0, 200.0, 664.0)];
        let mut heading = label(60.0, 90.0, 667.0, 11.0);
        heading.bold = true;
        assert!(field_labels(&fields, &[heading])[0].is_none());
        let two = [
            field(60.0, 650.0, 200.0, 664.0),
            field(220.0, 650.0, 400.0, 664.0),
        ];
        let wide = label(60.0, 300.0, 642.0, 7.0);
        assert_eq!(field_labels(&two, &[wide]), vec![None, None]);
    }

    /// A label left of its box on its line, in reach or ending in a colon.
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
