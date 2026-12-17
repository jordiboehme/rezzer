// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The values of form fields in the page text. A flattened field draws its value as text in
//! `/Tx` marked content, inside the box of its form XObject: that box is the field's (see
//! [`flat_boxes`]). A live widget's value is not drawn by the page content (its appearance is
//! an annotation, which the text reader does not draw): it is written into the page's glyphs
//! at its box from the field's value (see [`widget_values`]), once. A check box or an option
//! button is handed to the check box reader with its state (see [`crate::ticks`]).
//!
//! The text in a field's box is its value: it is never a heading, and the layout pairs it
//! with the label printed for it (see `tables::field_values`).

use layoutregions::Bounds;

use layoutregions::segment::ticks::LABEL_REACH;

use crate::text::{FieldBox, Gl, Note, PageWidget, Shows, Texts};

/// The share of a one-line field's height a viewer sets its text in when `/DA` sets the size
/// to automatic (0): the text fills the box less its border and padding. Viewers differ (a box
/// of 14 points shows 9 to 11 point text). The size places the value and is the size of its
/// run; no label is paired by it (the engine pairs by the boxes alone).
pub(crate) const AUTO_SHARE: f32 = 0.7;

/// The pitch of the lines of a multi-line field as a share of its text size, as viewers set
/// them (1.15 to 1.2).
pub(crate) const LEADING: f32 = 1.2;

/// How far inside its box a viewer starts a field's text: the default border of one point
/// and the padding of one point that viewers draw inside it. In points, as the spec sets the
/// default border width in points, whatever the size of the text.
pub(crate) const INSET: f32 = 2.0;

/// The middle of the ink of a glyph: half its advance along the baseline (half its size when
/// the font gives none, as the check box reader takes it), a quarter of its size above it.
fn middle(g: &Gl) -> (f32, f32) {
    let w = g.adv.unwrap_or(0.5 * g.size).max(0.0);
    (g.x + g.dx * 0.5 * w, g.y + g.dy * 0.5 * w + 0.25 * g.size)
}

fn holds(b: &[f32; 4], (x, y): (f32, f32)) -> bool {
    x >= b[0] && x <= b[2] && y >= b[1] && y <= b[3]
}

/// The ink box of the glyphs `glyphs`, from a fifth of a size under the baseline to four
/// fifths over it.
fn ink(glyphs: &[Gl]) -> Option<[f32; 4]> {
    glyphs
        .iter()
        .filter(|g| !g.invisible && g.len > 0)
        .map(|g| {
            let w = g.adv.unwrap_or(0.5 * g.size).max(0.0);
            [g.x, g.y - 0.2 * g.size, g.x + w, g.y + 0.8 * g.size]
        })
        .reduce(|a, b| {
            [
                a[0].min(b[0]),
                a[1].min(b[1]),
                a[2].max(b[2]),
                a[3].max(b[3]),
            ]
        })
}

/// The boxes of the values flattened fields drew: for each `/Tx` sequence that drew glyphs,
/// the clip it opened in (the form XObject's box), when that clip holds the sequence's glyphs
/// and no other glyph of the page; else the ink of its glyphs. A clip that holds other text
/// (a clip of the page, or of a block of text) is no field's box.
pub(crate) fn flat_boxes(
    glyphs: &[Gl],
    tx: &[(Option<[f32; 4]>, std::ops::Range<usize>)],
) -> Vec<FieldBox> {
    let mut out = Vec::new();
    for (clip, range) in tx {
        let Some(own) = glyphs.get(range.clone()) else {
            continue;
        };
        let Some(inked) = ink(own) else {
            continue;
        };
        let fits = clip.filter(|c| {
            own.iter().all(|g| holds(c, middle(g)))
                && glyphs.iter().enumerate().all(|(k, g)| {
                    range.contains(&k) || g.invisible || g.len == 0 || !holds(c, middle(g))
                })
        });
        out.push(FieldBox {
            b: fits.unwrap_or(inked),
            field: None,
            empty: false,
            mark: false,
        });
    }
    out
}

/// A glyph that carries a whole line of a widget's value, its text at `start..start + len`.
fn value_glyph(start: u32, len: u32, x: f32, y: f32, size: f32, adv: f32) -> Gl {
    Gl {
        start,
        len,
        x,
        y,
        dx: 1.0,
        dy: 0.0,
        size,
        adv: Some(adv),
        bold: false,
        italic: false,
        family: 0,
        mcid: None,
        invisible: false,
        layer: None,
        vertical: false,
        joined: false,
        head: true,
        actual: None,
        link: None,
    }
}

/// How a viewer sets a field's value in its box: [`AUTO_SHARE`], [`LEADING`] and [`INSET`],
/// given to [`place_lines`] so that a test can move each.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Placing {
    pub auto_share: f32,
    pub leading: f32,
    pub inset: f32,
}

/// How the reader places values: as viewers do.
pub(crate) const PLACING: Placing = Placing {
    auto_share: AUTO_SHARE,
    leading: LEADING,
    inset: INSET,
};

/// The size and the baselines of the lines of a value of `lines` lines in the box `b`: the
/// size `/DA` sets, or the box's share of `auto_share` split over its lines; one line stands
/// in the middle of the box, more stand from its top down (`inset` under it) at `leading`.
pub(crate) fn place_lines(
    b: &[f32; 4],
    lines: usize,
    size: Option<f32>,
    how: Placing,
) -> (f32, Vec<f32>) {
    let h = (b[3] - b[1]).max(0.0);
    let n = lines.max(1);
    let size = size
        .filter(|s| *s > 0.0)
        .unwrap_or(how.auto_share * h / n as f32)
        .max(0.1);
    if n == 1 {
        let cap = crate::ticks::CAP * size;
        return (size, vec![b[1] + (h - cap).max(0.0) / 2.0]);
    }
    let first = b[3] - how.inset - crate::ticks::CAP * size;
    (
        size,
        (0..n)
            .map(|k| first - k as f32 * how.leading * size)
            .collect(),
    )
}

/// The lines of the page's text near the box `b` (within [`LABEL_REACH`] of their size of
/// it): each line's glyphs, by their baseline, left to right.
fn lines_near<'a>(glyphs: &'a [Gl], b: &[f32; 4]) -> Vec<Vec<&'a Gl>> {
    let mut near: Vec<&Gl> = glyphs
        .iter()
        .filter(|g| !g.invisible && g.len > 0 && g.dy == 0.0)
        .filter(|g| {
            let r = LABEL_REACH * g.size;
            let (x, y) = middle(g);
            holds(&[b[0] - r, b[1] - r, b[2] + r, b[3] + r], (x, y))
        })
        .collect();
    near.sort_by(|a, c| c.y.total_cmp(&a.y).then(a.x.total_cmp(&c.x)));
    let mut lines: Vec<Vec<&Gl>> = Vec::new();
    for g in near {
        match lines.last_mut() {
            Some(l) if (l[0].y - g.y).abs() <= 0.2 * g.size => l.push(g),
            _ => lines.push(vec![g]),
        }
    }
    for l in &mut lines {
        l.sort_by(|a, c| a.x.total_cmp(&c.x));
    }
    lines
}

/// The text of `glyphs` without white space, and with its white space kept (each run of it
/// one space): what a value is compared with, and what a note quotes.
fn texts_of(glyphs: &[&Gl], texts: &Texts<'_>) -> (String, String) {
    let all: String = glyphs.iter().map(|g| texts.of(g)).collect();
    let bare = all.chars().filter(|c| !c.is_whitespace()).collect();
    let spaced = all.split_whitespace().collect::<Vec<_>>().join(" ");
    (bare, spaced)
}

/// A page as [`widget_values`] takes it: its number, and the corner of its visible box in user
/// space.
pub(crate) struct WidgetPage {
    pub n: u32,
    pub origin: (f32, f32),
}

/// A form's check box or option button on the page, for the check box reader: its box, its
/// state (`None` when its value and its look disagree), and its field when the field has this
/// one box (the label of one option of a group is no label of the group).
pub(crate) type KnownBox = (Bounds, Option<bool>, Option<u32>);

/// Writes the value of each text or choice widget of the page into `glyphs` and `text` at its
/// box (`shown` in user space, moved by the page's `origin` into the visible page box), when
/// the page does not show it there already; the boxes go to `fields`, also of a widget without
/// a value (its printed label is still its). What the page prints:
///
/// - the value, in the box or on a line within the label reach of it (a flattener that moved
///   it a little): it is written once, and the box reaches over that line;
/// - text over the line the value is set on, all of it in the top of the box: a label printed
///   inside the box. The box under it is the field's, and the label pairs with it;
/// - other text in the box: both are kept, with a note that names the field.
///
/// A password field's value is never written: `(hidden)` stands for it, unless the page
/// prints something in its box. The check boxes and option buttons are given back with their
/// state, for the check box reader; one whose value and look disagree is unsure, with a note.
pub(crate) fn widget_values(
    page: WidgetPage,
    shown: &[PageWidget],
    glyphs: &mut Vec<Gl>,
    text: &mut String,
    actuals: &[std::rc::Rc<str>],
    fields: &mut Vec<FieldBox>,
    notes: &mut Vec<Note>,
) -> Vec<KnownBox> {
    let WidgetPage {
        n,
        origin: (ox, oy),
    } = page;
    let mut marks = Vec::new();
    let mut added: Vec<Gl> = Vec::new();
    for w in shown {
        let mut b = [
            w.rect[0] - ox,
            w.rect[1] - oy,
            w.rect[2] - ox,
            w.rect[3] - oy,
        ];
        let lines = match &w.shows {
            Shows::Mark(on) => {
                if on.is_none() {
                    notes.push(Note::Uncertain(format!(
                        "the form field {} on page {n} is checked by its value and not by its \
                         look, or the other way round: its box is written as unsure",
                        crate::objects::quote(&w.name)
                    )));
                }
                // A check box is a field too: a text nearer to it names no other field.
                fields.push(FieldBox {
                    b,
                    field: None,
                    empty: true,
                    mark: true,
                });
                marks.push((
                    Bounds {
                        x0: b[0],
                        y0: b[1],
                        x1: b[2],
                        y1: b[3],
                    },
                    *on,
                    (!w.group).then_some(w.field),
                ));
                continue;
            }
            Shows::Text(lines) => lines,
        };
        let lines: Vec<&String> = lines.iter().filter(|l| !l.trim().is_empty()).collect();
        let value: String = lines
            .iter()
            .flat_map(|l| l.chars())
            .filter(|c| !c.is_whitespace())
            .collect();
        let texts = Texts { text, actuals };
        let inside: Vec<&Gl> = glyphs
            .iter()
            .filter(|g| !g.invisible && g.len > 0 && holds(&b, middle(g)))
            .collect();
        let (page, spaced) = texts_of(&inside, &texts);
        if value.is_empty() {
            fields.push(FieldBox {
                b,
                field: Some(w.field),
                empty: true,
                mark: false,
            });
            continue;
        }
        if page == value {
            fields.push(FieldBox {
                b,
                field: Some(w.field),
                empty: false,
                mark: false,
            });
            continue;
        }
        // The value printed on a line near the box: once, the box reaching over it. Only when
        // no other field could own the line as its label (it stands within the reach of no
        // other field's box); else both are kept, with a note.
        let mut twin = None;
        if !w.secret
            && let Some(line) = lines_near(glyphs, &b)
                .into_iter()
                .find(|l| texts_of(l, &texts).0 == value)
            && let Some(i) = ink(&line.iter().map(|g| **g).collect::<Vec<_>>())
        {
            let reach = LABEL_REACH * line.iter().map(|g| g.size).fold(0.0f32, f32::max);
            let near = |o: &[f32; 4]| {
                o[0] - reach < i[2]
                    && o[2] + reach > i[0]
                    && o[1] - reach < i[3]
                    && o[3] + reach > i[1]
            };
            let other = shown
                .iter()
                .filter(|o| !std::ptr::eq(*o, w))
                .map(|o| {
                    [
                        o.rect[0] - ox,
                        o.rect[1] - oy,
                        o.rect[2] - ox,
                        o.rect[3] - oy,
                    ]
                })
                .chain(fields.iter().map(|f| f.b))
                .any(|o| near(&o));
            let grown = [
                b[0].min(i[0]),
                b[1].min(i[1]),
                b[2].max(i[2]),
                b[3].max(i[3]),
            ];
            // Only when the box reaches over no other text of the page.
            let clear = glyphs.iter().all(|g| {
                g.invisible
                    || g.len == 0
                    || holds(&b, middle(g))
                    || line.iter().any(|l| std::ptr::eq(*l, g))
                    || !holds(&grown, middle(g))
            });
            if other {
                twin = Some(texts_of(&line, &texts).1);
            } else if clear {
                fields.push(FieldBox {
                    b: grown,
                    field: Some(w.field),
                    empty: false,
                    mark: false,
                });
                continue;
            }
        }
        if let Some(twin) = twin {
            notes.push(Note::Uncertain(format!(
                "the form field {} on page {n} holds {}, and the page prints {} just outside its \
                 box, as near to another field: both are kept",
                crate::objects::quote(&w.name),
                crate::objects::quote(
                    &lines.iter().map(|l| l.trim()).collect::<Vec<_>>().join(" ")
                ),
                crate::objects::quote(&twin)
            )));
        }
        let (size, baselines) = place_lines(&b, lines.len(), w.size, PLACING);
        if !page.is_empty() {
            let top = baselines.first().copied().unwrap_or(b[1]) + crate::ticks::CAP * size;
            let over = ink(&inside.iter().map(|g| **g).collect::<Vec<_>>())
                .filter(|i| i[1] >= top && i[3] <= b[3] + 0.5);
            match over {
                // A label inside the box: the box under it is the field's.
                Some(i) => b[3] = i[1],
                None if w.secret => {
                    fields.push(FieldBox {
                        b,
                        field: Some(w.field),
                        empty: false,
                        mark: false,
                    });
                    continue;
                }
                None => notes.push(Note::Uncertain(format!(
                    "the form field {} on page {n} holds {}, and the page prints {} in its box: \
                     both are kept",
                    crate::objects::quote(&w.name),
                    crate::objects::quote(
                        &lines.iter().map(|l| l.trim()).collect::<Vec<_>>().join(" ")
                    ),
                    crate::objects::quote(&spaced)
                ))),
            }
        }
        fields.push(FieldBox {
            b,
            field: Some(w.field),
            empty: false,
            mark: false,
        });
        for (line, y) in lines.iter().zip(baselines) {
            let start = u32::try_from(text.len()).unwrap_or(u32::MAX);
            text.push_str(line.trim());
            let len = u32::try_from(text.len()).unwrap_or(u32::MAX) - start;
            // Half a size a character, as the reader takes a glyph whose font gives no
            // advance.
            let adv = 0.5 * size * line.trim().chars().count() as f32;
            added.push(value_glyph(start, len, b[0] + INSET, y, size, adv));
        }
    }
    glyphs.extend(added);
    marks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_line_stands_in_the_middle_of_its_box() {
        let (size, ys) = place_lines(&[0.0, 100.0, 200.0, 114.0], 1, None, PLACING);
        assert!((size - AUTO_SHARE * 14.0).abs() < 1e-4);
        assert_eq!(ys.len(), 1);
        let cap = crate::ticks::CAP * size;
        assert!((ys[0] - 100.0 - (14.0 - cap) / 2.0).abs() < 1e-4);
        // The size `/DA` sets wins.
        let (size, _) = place_lines(&[0.0, 100.0, 200.0, 114.0], 1, Some(11.0), PLACING);
        assert_eq!(size, 11.0);
    }

    /// Each of [`AUTO_SHARE`], [`LEADING`] and [`INSET`] moved up and down moves the lines of
    /// a value of two lines: a larger share a larger size, a larger leading a wider step, a
    /// larger inset the first line lower.
    #[test]
    fn the_placing_constants_move_the_lines_both_ways() {
        let b = [0.0, 100.0, 200.0, 128.0];
        let at = |how: Placing| place_lines(&b, 2, None, how);
        let (size, ys) = at(PLACING);
        assert!((ys[0] - ys[1] - LEADING * size).abs() < 1e-4);
        assert!(ys[0] < 128.0 - INSET && ys[1] > 100.0);
        for d in [-0.1f32, 0.1] {
            let (s2, _) = at(Placing {
                auto_share: AUTO_SHARE + d,
                ..PLACING
            });
            assert_eq!(s2 > size, d > 0.0);
            let (_, y2) = at(Placing {
                leading: LEADING + d,
                ..PLACING
            });
            assert_eq!(y2[0] - y2[1] > ys[0] - ys[1], d > 0.0);
            let (_, y3) = at(Placing {
                inset: INSET + 10.0 * d,
                ..PLACING
            });
            assert_eq!(y3[0] < ys[0], d > 0.0);
        }
    }
}
