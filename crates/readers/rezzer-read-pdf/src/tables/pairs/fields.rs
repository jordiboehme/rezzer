// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The values of form fields with the labels printed for them: the runs in the box of a
//! field's value (see [`crate::text::FieldBox`]) are its value, and the engine finds the label
//! the page prints for it (see [`layoutregions::extract::pairs::fields`]). Fields with a label
//! and a value read as tables of two columns, the fields that follow each other with no other
//! text between them in one table. A field without a clear label keeps its value where it
//! stands; a field without a value keeps its label in the text, and the form lists the label.
//!
//! A value a flattener drew without marking it as a field's is read as one when the page draws
//! its field: a line under it, or a box of one line around it, that runs clearly past the
//! value (see [`drawn_field`]), and the label the box owns under or over it is smaller than
//! the value and alone on its line (an underlined heading over a caption is no field: its
//! rule ends with its text). The page must hold two such fields at least: one alone is no
//! form.

use layoutregions::extract::pairs::fields::{
    ACROSS_SHARE, DESCENT, FieldBox as EngineBox, Piece, Side, Went, field_labels_owned,
};
use layoutregions::file::HEADING_RATIO;
use layoutregions::segment::ticks::LABEL_REACH;

use super::*;
use crate::tables::{Rule, RuleKind};
use crate::text::FieldBox;

/// What [`field_values`] reads on a page: its tables, and the printed label of each widget's
/// field it found (by the field's index in the form).
#[derive(Debug, Default)]
pub(crate) struct FieldRead {
    pub tables: Vec<Planned>,
    pub labels: Vec<(u32, String)>,
    /// The check box fields whose claimed label (see `ticks::BoxLabel`) went to a text field,
    /// or to neither of two fields as near: they keep no label.
    pub lost: Vec<u32>,
}

/// How far, in sizes of the value, the line or box of a field drawn on the page runs past the
/// value it holds: a field is drawn for a value longer than the one written in it, while an
/// underline ends with its text.
pub(crate) const RUNS_PAST: f32 = 2.0;

/// How far under the baseline of a value, in its sizes, the line of its field stands at most:
/// within its descent and the padding a form draws under it.
pub(crate) const LINE_UNDER: f32 = 0.5;

/// How high a box drawn around a value may be, in sizes of the value, to be the box of one
/// line of a field.
pub(crate) const ONE_LINE: f32 = 3.0;

/// How near to the edge of a field's box, in shares of its height, a line the page draws is
/// that edge: a quarter. A form draws the line of a field on the edge of its box, a little in
/// or out for the width of the line and the padding; a line a quarter of the height in is in
/// what the box holds, not on its edge.
pub(crate) const EDGE_SHARE: f32 = 0.25;

/// The level lines the page draws, each `(x0, x1, y)`, by `y`: a level line, and the top and
/// the bottom of a box.
fn level_edges(rules: &[Rule]) -> Vec<(f32, f32, f32)> {
    let mut out: Vec<(f32, f32, f32)> = Vec::new();
    for u in rules {
        match u.kind {
            RuleKind::Rect | RuleKind::MarkBox => {
                out.push((u.x0, u.x1, u.y0));
                out.push((u.x0, u.x1, u.y1));
            }
            _ if u.x1 - u.x0 > u.y1 - u.y0 => out.push((u.x0, u.x1, (u.y0 + u.y1) / 2.0)),
            _ => {}
        }
    }
    out.sort_by(|a, b| a.2.total_cmp(&b.2));
    out
}

/// What the page shows of the field box `b` (see [`EngineBox`]): its edges where the page
/// draws a line on them ([`EDGE_SHARE`], across most of the box), else the ink of its value
/// `ink`, and only else the box.
fn shown(b: &[f32; 4], ink: Option<[f32; 4]>, edges: &[(f32, f32, f32)]) -> [f32; 4] {
    let tol = EDGE_SHARE * (b[3] - b[1]);
    let w = b[2] - b[0];
    let edge = |y: f32| {
        let lo = edges.partition_point(|e| e.2 < y - tol);
        let hi = edges.partition_point(|e| e.2 <= y + tol);
        crate::work::add((hi - lo) as u64);
        edges[lo..hi]
            .iter()
            .filter(|e| (e.1.min(b[2]) - e.0.max(b[0])) >= ACROSS_SHARE * w)
            .map(|e| e.2)
            .min_by(|a, c| (a - y).abs().total_cmp(&(c - y).abs()))
    };
    let y0 = edge(b[1]).or(ink.map(|i| i[1])).unwrap_or(b[1]);
    let y1 = edge(b[3]).or(ink.map(|i| i[3])).unwrap_or(b[3]);
    if y1 > y0 { [b[0], y0, b[2], y1] } else { *b }
}

/// What the page shows of each of the field boxes `boxes` (see [`shown`]) among the page's
/// drawn lines and boxes `rules`, the ink of the value of each box given by `ink`: the boxes
/// the check box reader weighs a name over or under a box against, as the field pass does.
pub(crate) fn shown_boxes(
    boxes: &[[f32; 4]],
    ink: impl Fn(&[f32; 4]) -> Option<[f32; 4]>,
    rules: &[Rule],
) -> Vec<[f32; 4]> {
    let edges = level_edges(rules);
    boxes.iter().map(|b| shown(b, ink(b), &edges)).collect()
}

/// The middle of a run's ink, as the boxes of the page take it.
fn middle(r: &Run) -> (f32, f32) {
    (r.x + r.w.max(0.0) / 2.0, r.y + 0.25 * r.size)
}

fn holds(b: &[f32; 4], (x, y): (f32, f32)) -> bool {
    x >= b[0] && x <= b[2] && y >= b[1] && y <= b[3]
}

/// The box of the field the page draws for the run `r`, among the page's `rules`: a line
/// under it within [`LINE_UNDER`] of its size, or a box of one line ([`ONE_LINE`]) around
/// it, either running [`RUNS_PAST`] sizes past it.
pub(crate) fn drawn_field(r: &Run, rules: &[Rule]) -> Option<(usize, [f32; 4])> {
    // Only the line of a field is looked at, or its box when the box holds the run alone
    // (see the caller); the rest of the page's drawing is no evidence.
    let (x0, x1, s) = (r.x, r.x + r.w.max(0.0), r.size.max(f32::EPSILON));
    let wide =
        |a: f32, b: f32| a <= x0 + 0.1 * s && b >= x1 - 0.1 * s && b - a >= x1 - x0 + RUNS_PAST * s;
    rules.iter().enumerate().find_map(|(k, u)| match u.kind {
        RuleKind::Line | RuleKind::Rect if u.y1 - u.y0 <= 0.2 * s => {
            let y = (u.y0 + u.y1) / 2.0;
            (y <= r.y && r.y - y <= LINE_UNDER * s && wide(u.x0, u.x1))
                .then_some((k, [u.x0, y, u.x1, r.y + s]))
        }
        RuleKind::Rect => {
            let h = u.y1 - u.y0;
            (h >= s
                && h <= ONE_LINE * s
                && r.y - 0.2 * s >= u.y0
                && r.y + 0.8 * s <= u.y1
                && wide(u.x0, u.x1))
            .then_some((k, [u.x0, u.y0, u.x1, u.y1]))
        }
        _ => None,
    })
}

/// A field box of the read: its box, its field in the form, and whether only the drawing of
/// the page gives it (it must earn its label, see the module).
struct Known {
    b: [f32; 4],
    field: Option<u32>,
    drawn: bool,
    /// A widget without a value: never paired (see [`FieldBox::empty`]).
    empty: bool,
    /// A check box or an option button (see [`FieldBox::mark`]).
    mark: bool,
}

/// The order the paired fields are read in: the boxes in rows (taken from the top down, a box
/// joins the row when its height overlaps the height the row reaches over), the rows top
/// down, each left to right. A total order: the rows are made first, then sorted.
fn reading_order(boxes: &[[f32; 4]]) -> Vec<usize> {
    let mut by_top: Vec<usize> = (0..boxes.len()).collect();
    by_top.sort_by(|&a, &b| {
        boxes[b][3]
            .total_cmp(&boxes[a][3])
            .then(boxes[a][0].total_cmp(&boxes[b][0]))
            .then(a.cmp(&b))
    });
    let mut rows: Vec<Vec<usize>> = Vec::new();
    // The height each row reaches over so far.
    let mut reach: Option<(f32, f32)> = None;
    for k in by_top {
        let b = &boxes[k];
        let joins = reach.is_some_and(|(lo, hi)| lo.max(b[1]) < hi.min(b[3]));
        match rows.last_mut() {
            Some(row) if joins => {
                row.push(k);
                reach = reach.map(|(lo, hi)| (lo.min(b[1]), hi.max(b[3])));
            }
            _ => {
                rows.push(vec![k]);
                reach = Some((b[1], b[3]));
            }
        }
    }
    rows.into_iter()
        .flat_map(|mut row| {
            row.sort_by(|&a, &b| boxes[a][0].total_cmp(&boxes[b][0]).then(a.cmp(&b)));
            row
        })
        .collect()
}

/// Reads the values of the page's form `fields` in `flow` with their printed labels (see the
/// module), among the page's drawn lines and boxes `rules`. The labels the check box reader
/// gave the page's check boxes (`claims`) compete for their text: one text names one field. With `infer`, the file's body
/// size, the fields the page draws are read too. The runs of the tables leave `flow`.
pub(crate) fn field_values(
    flow: &mut Flow,
    fields: &[FieldBox],
    claims: &[crate::ticks::BoxLabel],
    rules: &[Rule],
    infer: Option<f32>,
) -> FieldRead {
    let mut out = FieldRead::default();
    if flow.runs.is_empty() || (fields.is_empty() && infer.is_none()) {
        return out;
    }
    let edges = level_edges(rules);
    let usable = |r: &Run| !r.off_axis && inked(r);
    // One box for each field: a flattened value's box inside a widget's box (the page prints
    // what the widget holds) is the widget's.
    let mut boxes: Vec<Known> = Vec::with_capacity(fields.len());
    let inside = |a: &[f32; 4], b: &[f32; 4]| holds(b, ((a[0] + a[2]) / 2.0, (a[1] + a[3]) / 2.0));
    for (k, f) in fields.iter().enumerate() {
        let nested = f.field.is_none()
            && fields
                .iter()
                .enumerate()
                .any(|(o, g)| o != k && g.field.is_some() && inside(&f.b, &g.b));
        if !nested {
            boxes.push(Known {
                b: f.b,
                field: f.field,
                drawn: false,
                empty: f.empty,
                mark: f.mark,
            });
        }
    }
    // The fields the page draws around values no known box holds, each rule once: only for a
    // value set large enough to read as a heading, the wrong read this undoes.
    let mut used = std::collections::HashSet::new();
    let (rules, body) = match infer {
        Some(body) => (rules, body),
        None => (&[][..], f32::INFINITY),
    };
    for r in &flow.runs {
        // A value set bold is a title, not what a hand or a tool wrote into a field.
        if !usable(r)
            || r.bold
            || r.size < HEADING_RATIO * body
            || fields.iter().any(|f| holds(&f.b, middle(r)))
        {
            continue;
        }
        let Some((k, b)) = drawn_field(r, rules) else {
            continue;
        };
        // A box holds the value alone.
        let alone = flow
            .runs
            .iter()
            .filter(|o| usable(o) && holds(&b, middle(o)))
            .all(|o| (o.y - r.y).abs() <= 0.2 * r.size);
        if alone && used.insert(k) {
            boxes.push(Known {
                b,
                field: None,
                drawn: true,
                empty: false,
                mark: false,
            });
        }
    }
    if boxes.is_empty() {
        return out;
    }
    // Reads the labels of `boxes`: the value runs of each box, the label pieces and what the
    // engine found.
    let read = |boxes: &[Known]| {
        // The claim on a run: the check box (its place among `boxes`) whose label holds the
        // run's middle, the gap to it and the box's field.
        // A check box the page only draws is no field: it weighs after the boxes, by its
        // place among `drawn`.
        let drawn: Vec<[f32; 4]> = claims
            .iter()
            .filter_map(|c| c.claim.map(|c| c.2))
            .filter(|b| !boxes.iter().any(|f| f.mark && f.b == *b))
            .collect();
        let claim_of = |r: &Run| {
            claims.iter().find_map(|c| {
                let (ink, gap, b) = c.claim?;
                if !holds(&ink, middle(r)) {
                    return None;
                }
                let k = boxes
                    .iter()
                    .position(|f| f.mark && f.b == b)
                    .or_else(|| Some(boxes.len() + drawn.iter().position(|d| *d == b)?))?;
                Some((k, gap, c.field))
            })
        };
        let mut value: Vec<Vec<usize>> = vec![Vec::new(); boxes.len()];
        let mut in_field = vec![false; flow.runs.len()];
        for (i, r) in flow.runs.iter().enumerate() {
            if !usable(r) {
                continue;
            }
            if let Some(k) = boxes.iter().position(|f| holds(&f.b, middle(r))) {
                value[k].push(i);
                in_field[i] = true;
            }
        }
        let mut piece_of: Vec<usize> = Vec::new();
        // A run that holds a check box is the box's: its text is the box's label.
        let pieces: Vec<Piece> = flow
            .runs
            .iter()
            .enumerate()
            .filter(|(i, r)| {
                !in_field[*i] && usable(r) && !r.text.chars().any(crate::ticks::is_placeholder)
            })
            .map(|(i, r)| {
                piece_of.push(i);
                let t = r.text.trim();
                Piece {
                    b: layoutregions::Bounds {
                        x0: r.x,
                        y0: r.y - DESCENT * r.size,
                        x1: r.x + r.w.max(0.0),
                        y1: r.y + crate::ticks::CAP * r.size,
                    },
                    size: r.size,
                    bold: r.bold,
                    chars: t.chars().count(),
                    words: t.split_whitespace().count(),
                    colon: t.ends_with(':'),
                    numeric: !t.chars().any(char::is_alphabetic),
                    claim: claim_of(r).map(|(k, gap, _)| (k, gap)),
                    key: layoutregions::extract::pairs::fields::text_key(t),
                }
            })
            .collect();
        let engine: Vec<EngineBox> = boxes
            .iter()
            .zip(&value)
            .map(|(f, v)| {
                let ink = v
                    .iter()
                    .map(|&i| {
                        let r = &flow.runs[i];
                        [
                            r.x,
                            r.y - DESCENT * r.size,
                            r.x + r.w.max(0.0),
                            r.y + crate::ticks::CAP * r.size,
                        ]
                    })
                    .reduce(|a, b| {
                        [
                            a[0].min(b[0]),
                            a[1].min(b[1]),
                            a[2].max(b[2]),
                            a[3].max(b[3]),
                        ]
                    });
                let s = shown(&f.b, ink, &edges);
                EngineBox {
                    b: layoutregions::Bounds {
                        x0: s[0],
                        y0: s[1],
                        x1: s[2],
                        y1: s[3],
                    },
                    mark: f.mark,
                }
            })
            .collect();
        let mut engine = engine;
        engine.extend(drawn.iter().map(|b| EngineBox {
            b: layoutregions::Bounds {
                x0: b[0],
                y0: b[1],
                x1: b[2],
                y1: b[3],
            },
            mark: true,
        }));
        let (found, owner) = field_labels_owned(&engine, &pieces);
        let found: Vec<Option<(Side, Vec<usize>)>> = found
            .into_iter()
            .take(boxes.len())
            .map(|f| f.map(|(s, ids)| (s, ids.into_iter().map(|p| piece_of[p]).collect())))
            .collect();
        // The claimed fields whose text went to another box, or to neither of two as near.
        let mut lost: Vec<u32> = Vec::new();
        for (p, &i) in piece_of.iter().enumerate() {
            if let Some((k, _, Some(field))) = claim_of(&flow.runs[i])
                && owner[p] != Went::Box(k)
                && owner[p] != Went::Free
                && !lost.contains(&field)
            {
                lost.push(field);
            }
        }
        (value, found, lost)
    };
    let (mut value, mut found, mut lost) = read(&boxes);
    // A field only the drawing gives is one when it holds one line and owns a label smaller
    // than its value; else it is read again without it.
    let size_of = |ids: &[usize]| {
        ids.iter()
            .map(|&i| flow.runs[i].size)
            .fold(0.0f32, f32::max)
    };
    let one_line = |ids: &[usize]| {
        ids.windows(2)
            .all(|w| (flow.runs[w[0]].y - flow.runs[w[1]].y).abs() <= 0.2 * flow.runs[w[0]].size)
    };
    // The label stands alone on its line across the box: a part of a longer line is no label.
    let alone = |k: usize, l: &[usize]| {
        let (b, first) = (&boxes[k].b, &flow.runs[l[0]]);
        let reach = LABEL_REACH * first.size;
        !flow.runs.iter().enumerate().any(|(i, r)| {
            usable(r)
                && !l.contains(&i)
                && !value[k].contains(&i)
                && (r.y - first.y).abs() <= 0.2 * first.size
                && r.x < b[2] + reach
                && r.x + r.w > b[0] - reach
        })
    };
    let mut keep: Vec<bool> = boxes
        .iter()
        .enumerate()
        .map(|(k, f)| {
            !f.drawn
                || found[k].as_ref().is_some_and(|(side, l)| {
                    matches!(side, Side::Under | Side::Over)
                        && !value[k].is_empty()
                        && one_line(&value[k])
                        && size_of(&value[k]) >= HEADING_RATIO * size_of(l)
                        && alone(k, l)
                })
        })
        .collect();
    // A form draws more than one field: a single field the drawing alone gives is no form.
    let drawn_kept = boxes
        .iter()
        .zip(&keep)
        .filter(|(f, k)| f.drawn && **k)
        .count();
    if drawn_kept < 2 {
        for (k, f) in keep.iter_mut().zip(&boxes) {
            *k &= !f.drawn;
        }
    }
    if keep.iter().any(|k| !k) {
        let mut k = 0;
        boxes.retain(|_| {
            k += 1;
            keep[k - 1]
        });
        if boxes.is_empty() {
            return out;
        }
        (value, found, lost) = read(&boxes);
    }
    out.lost = lost;
    // The label of every widget's field, also of one without a value: the form lists it.
    for (k, f) in found.iter().enumerate() {
        if let (Some(field), Some((_, ids))) = (boxes[k].field, f) {
            let mut ids = ids.clone();
            ids.sort_unstable();
            out.labels.push((field, words(&flow.runs, &ids)));
        }
    }
    // The paired fields in reading order (see [`reading_order`]).
    let order = reading_order(&boxes.iter().map(|f| f.b).collect::<Vec<_>>());
    let paired: Vec<(usize, Field)> = order
        .into_iter()
        .filter_map(|k| {
            let (_, ids) = found[k].as_ref()?;
            if value[k].is_empty() || boxes[k].empty {
                return None;
            }
            let mut label = ids.clone();
            label.sort_unstable();
            Some((
                k,
                Field {
                    label,
                    value: value[k].clone(),
                },
            ))
        })
        .collect();
    if paired.is_empty() {
        return out;
    }
    // The fields that follow each other with no other text in the box around them go into
    // one table.
    let extent = |f: &Field| {
        let ids: Vec<usize> = f.label.iter().chain(&f.value).copied().collect();
        ids.iter()
            .map(|&i| {
                let r = &flow.runs[i];
                [r.x, r.y - 0.2 * r.size, r.x + r.w.max(0.0), r.y + r.size]
            })
            .reduce(|a, b| {
                [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[2].max(b[2]),
                    a[3].max(b[3]),
                ]
            })
    };
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut around: Option<[f32; 4]> = None;
    for (n, (k, f)) in paired.iter().enumerate() {
        let Some(e) = extent(f).map(|e| {
            let b = boxes[*k].b;
            [
                e[0].min(b[0]),
                e[1].min(b[1]),
                e[2].max(b[2]),
                e[3].max(b[3]),
            ]
        }) else {
            continue;
        };
        let joined = around.map(|a| {
            [
                a[0].min(e[0]),
                a[1].min(e[1]),
                a[2].max(e[2]),
                a[3].max(e[3]),
            ]
        });
        let own = |i: usize| {
            groups.last().is_some_and(|g| {
                g.iter()
                    .any(|&m| paired[m].1.label.contains(&i) || paired[m].1.value.contains(&i))
            }) || f.label.contains(&i)
                || f.value.contains(&i)
        };
        let clear = joined.is_some_and(|j| {
            !flow
                .runs
                .iter()
                .enumerate()
                .any(|(i, r)| usable(r) && !own(i) && holds(&j, middle(r)))
        });
        if clear && let Some(g) = groups.last_mut() {
            g.push(n);
            around = joined;
        } else {
            groups.push(vec![n]);
            around = Some(e);
        }
    }
    let mut target: Vec<Option<(usize, usize, usize)>> = vec![None; flow.runs.len()];
    for g in &groups {
        let list: Vec<&Field> = g.iter().map(|&n| &paired[n].1).collect();
        let top = g
            .iter()
            .map(|&n| boxes[paired[n].0].b[3])
            .fold(f32::MIN, f32::max);
        if let Some(p) = pairs_table(
            flow,
            &list,
            top,
            (crate::found::FIELD_FOUND_BY, Detector::FieldValues),
        ) {
            claim(&mut target, out.tables.len(), &list);
            out.tables.push(p);
        }
    }
    let picked: Vec<usize> = (0..flow.runs.len())
        .filter(|&i| target[i].is_some())
        .collect();
    let taken = flow.take(|i, _| target[i].is_some());
    for (taken, i) in taken.into_iter().zip(picked) {
        if let Some((t, r, c)) = target[i] {
            out.tables[t].rows[r][c].runs.push(taken.run);
            out.tables[t].ids.push(taken.id);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A value of 11 points from x 62, 50 points wide, its baseline at 653.
    fn value() -> Run {
        Run {
            page: 1,
            text: "Wexa Mill".into(),
            x: 62.0,
            y: 653.0,
            w: 50.0,
            h: 11.0,
            size: 11.0,
            bold: false,
            italic: false,
            family: 0,
            mcid: None,
            uri: None,
            line: 0,
            off_axis: false,
            note: false,
            gaps: crate::layout::Gaps::default(),
        }
    }

    fn line(x0: f32, x1: f32, y: f32) -> Rule {
        Rule {
            x0,
            y0: y,
            x1,
            y1: y,
            kind: RuleKind::Line,
        }
    }

    /// [`RUNS_PAST`] and [`LINE_UNDER`] both ways: a line under the value that runs past it
    /// by more than the share is its field, an underline that ends with the text is not, and
    /// a line farther under it than the share is not.
    #[test]
    fn a_field_line_runs_past_its_value() {
        let v = value();
        let past = |sizes: f32| line(60.0, 112.0 + sizes * 11.0, 650.0);
        assert!(drawn_field(&v, &[past(RUNS_PAST + 0.1)]).is_some());
        assert!(drawn_field(&v, &[past(RUNS_PAST - 0.3)]).is_none());
        let under = |sizes: f32| line(60.0, 300.0, 653.0 - sizes * 11.0);
        assert!(drawn_field(&v, &[under(LINE_UNDER - 0.1)]).is_some());
        assert!(drawn_field(&v, &[under(LINE_UNDER + 0.1)]).is_none());
    }

    /// [`ONE_LINE`] both ways: a box around the value a little lower than the share is its
    /// field, a higher one is a box of more than a line.
    #[test]
    fn a_field_box_holds_one_line() {
        let v = value();
        let boxed = |sizes: f32| Rule {
            x0: 60.0,
            y0: 648.0,
            x1: 300.0,
            y1: 648.0 + sizes * 11.0,
            kind: RuleKind::Rect,
        };
        assert!(drawn_field(&v, &[boxed(ONE_LINE - 0.1)]).is_some());
        assert!(drawn_field(&v, &[boxed(ONE_LINE + 0.1)]).is_none());
    }

    /// Staggered boxes (each a little higher than the one before) read row by row, left to
    /// right: the rows are made first, so the order is a total order.
    #[test]
    fn boxes_read_in_rows() {
        let row = |y: f32| -> Vec<[f32; 4]> {
            (0..4)
                .map(|c| {
                    let (x, y) = (40.0 + 130.0 * c as f32, y + 5.0 * c as f32);
                    [x, y, x + 120.0, y + 14.0]
                })
                .collect()
        };
        let mut boxes = row(600.0);
        boxes.extend(row(560.0));
        // The second row first, in another order: the reading does not depend on it.
        let mut shuffled: Vec<[f32; 4]> = boxes.iter().rev().copied().collect();
        shuffled.swap(1, 6);
        let names = |bs: &[[f32; 4]], order: Vec<usize>| -> Vec<[u32; 2]> {
            order
                .into_iter()
                .map(|k| [bs[k][0] as u32, bs[k][1] as u32])
                .collect()
        };
        let want = names(&boxes, (0..8).collect());
        assert_eq!(names(&boxes, reading_order(&boxes)), want);
        assert_eq!(names(&shuffled, reading_order(&shuffled)), want);
    }

    /// [`EDGE_SHARE`] both ways: a line a little less than the share of the box's height from
    /// its lower edge is that edge, one a little farther is not (the value's ink is then the
    /// lower edge); a line across less than most of the box is no edge of it; with no line and
    /// no ink, the box is what the page shows.
    #[test]
    fn a_line_on_the_edge_of_a_box_is_its_edge() {
        let b = [60.0, 650.0, 300.0, 664.0];
        let ink = Some([62.0, 652.0, 120.0, 661.0]);
        let tol = EDGE_SHARE * 14.0;
        let at = |dy: f32, x1: f32| shown(&b, ink, &level_edges(&[line(60.0, x1, 650.0 - dy)]));
        assert_eq!(
            at(tol - 0.2, 300.0),
            [60.0, 650.0 - tol + 0.2, 300.0, 661.0]
        );
        assert_eq!(at(tol + 0.2, 300.0), [60.0, 652.0, 300.0, 661.0]);
        let short = 60.0 + (ACROSS_SHARE - 0.05) * 240.0;
        assert_eq!(at(0.0, short), [60.0, 652.0, 300.0, 661.0]);
        assert_eq!(shown(&b, None, &[]), b);
    }
}
