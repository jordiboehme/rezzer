// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The values of form fields with the labels printed for them: the runs in the box of a
//! field's value (see [`crate::text::FieldBox`]) are its value, and the engine finds the label
//! the page prints for it (see [`layoutregions::extract::pairs::fields`]). Fields with a label
//! read as tables of two columns, the fields that follow each other with no other text between
//! them in one table. A field without a clear label keeps its value where it stands.

use layoutregions::extract::pairs::fields::{FieldBox as EngineBox, Piece, field_labels};

use super::*;
use crate::text::FieldBox;

/// What [`field_values`] reads on a page: its tables, and the printed label of each widget's
/// field it found (by the field's index in the form).
#[derive(Debug, Default)]
pub(crate) struct FieldRead {
    pub tables: Vec<Planned>,
    pub labels: Vec<(u32, String)>,
}

/// The middle of a run's ink, as the boxes of the page take it.
fn middle(r: &Run) -> (f32, f32) {
    (r.x + r.w.max(0.0) / 2.0, r.y + 0.25 * r.size)
}

fn holds(b: &[f32; 4], (x, y): (f32, f32)) -> bool {
    x >= b[0] && x <= b[2] && y >= b[1] && y <= b[3]
}

/// Reads the values of the page's form `fields` in `flow` with their printed labels (see the
/// module). The runs of the tables leave `flow`.
pub(crate) fn field_values(flow: &mut Flow, fields: &[FieldBox]) -> FieldRead {
    let mut out = FieldRead::default();
    if fields.is_empty() || flow.runs.is_empty() {
        return out;
    }
    let usable = |r: &Run| !r.off_axis && inked(r);
    // The runs of each field's value: the first box that holds a run's middle.
    let mut value: Vec<Vec<usize>> = vec![Vec::new(); fields.len()];
    let mut in_field = vec![false; flow.runs.len()];
    for (i, r) in flow.runs.iter().enumerate() {
        if !usable(r) {
            continue;
        }
        if let Some(k) = fields.iter().position(|f| holds(&f.b, middle(r))) {
            value[k].push(i);
            in_field[i] = true;
        }
    }
    // Every other run with ink may be a label.
    let mut piece_of: Vec<usize> = Vec::new();
    let pieces: Vec<Piece> = flow
        .runs
        .iter()
        .enumerate()
        .filter(|(i, r)| !in_field[*i] && usable(r))
        .map(|(i, r)| {
            piece_of.push(i);
            let t = r.text.trim();
            Piece {
                b: layoutregions::Bounds {
                    x0: r.x,
                    y0: r.y - 0.2 * r.size,
                    x1: r.x + r.w.max(0.0),
                    y1: r.y + crate::ticks::CAP * r.size,
                },
                size: r.size,
                bold: r.bold,
                chars: t.chars().count(),
                words: t.split_whitespace().count(),
                colon: t.ends_with(':'),
            }
        })
        .collect();
    let boxes: Vec<EngineBox> = fields
        .iter()
        .zip(&value)
        .map(|(f, v)| EngineBox {
            b: layoutregions::Bounds {
                x0: f.b[0],
                y0: f.b[1],
                x1: f.b[2],
                y1: f.b[3],
            },
            value: v.iter().map(|&i| flow.runs[i].size).fold(0.0f32, f32::max),
        })
        .collect();
    let found = field_labels(&boxes, &pieces);
    // The paired fields in reading order: top down, the boxes of one row left to right.
    let mut paired: Vec<(usize, Field)> = found
        .into_iter()
        .enumerate()
        .filter_map(|(k, f)| {
            let (_, ids) = f?;
            if value[k].is_empty() {
                return None;
            }
            let mut label: Vec<usize> = ids.into_iter().map(|p| piece_of[p]).collect();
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
    paired.sort_by(|a, b| {
        let (p, q) = (&fields[a.0].b, &fields[b.0].b);
        let same_row = p[1].max(q[1]) < p[3].min(q[3]);
        if same_row {
            p[0].total_cmp(&q[0])
        } else {
            q[3].total_cmp(&p[3])
        }
    });
    for (k, f) in &paired {
        if let Some(field) = fields[*k].field {
            out.labels.push((field, words(&flow.runs, &f.label)));
        }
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
            let b = fields[*k].b;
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
            .map(|&n| fields[paired[n].0].b[3])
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
