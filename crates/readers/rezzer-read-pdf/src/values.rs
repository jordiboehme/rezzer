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

use crate::text::{FieldBox, Gl, Note, PageWidget, Shows, Texts};

/// The share of a one-line field's height a viewer sets its text in when `/DA` sets the size
/// to automatic (0): the text fills the box less its border and padding. Viewers differ (a box
/// of 14 points shows 9 to 11 point text); the size only places the value and is never shown,
/// so a share of the box that is near what viewers show is enough.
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
        });
    }
    out
}

/// The text the page's glyphs show in `b`, without white space: what a widget's value is
/// compared with.
fn shown_in(glyphs: &[Gl], texts: &Texts<'_>, b: &[f32; 4]) -> String {
    glyphs
        .iter()
        .filter(|g| !g.invisible && holds(b, middle(g)))
        .flat_map(|g| texts.of(g).chars())
        .filter(|c| !c.is_whitespace())
        .collect()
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

/// The size and the baselines of the lines of a value of `lines` lines in the box `b`: the
/// size `/DA` sets, or the box's share of [`AUTO_SHARE`] split over its lines; one line stands
/// in the middle of the box, more stand from its top down at [`LEADING`].
pub(crate) fn place_lines(b: &[f32; 4], lines: usize, size: Option<f32>) -> (f32, Vec<f32>) {
    let h = (b[3] - b[1]).max(0.0);
    let n = lines.max(1);
    let size = size
        .filter(|s| *s > 0.0)
        .unwrap_or(AUTO_SHARE * h / n as f32)
        .max(0.1);
    if n == 1 {
        let cap = crate::ticks::CAP * size;
        return (size, vec![b[1] + (h - cap).max(0.0) / 2.0]);
    }
    let first = b[3] - INSET - crate::ticks::CAP * size;
    (
        size,
        (0..n).map(|k| first - k as f32 * LEADING * size).collect(),
    )
}

/// A page as [`widget_values`] takes it: its number, and the corner of its visible box in user
/// space.
pub(crate) struct WidgetPage {
    pub n: u32,
    pub origin: (f32, f32),
}

/// Writes the value of each text or choice widget of the page into `glyphs` and `text` at its
/// box (`shown` in user space, moved by the page's `origin` into the visible page box), when the page
/// does not show it there already; the boxes go to `fields`. A value the page shows otherwise
/// in the box is kept as both and said in `notes`. The check boxes and option buttons are
/// given back with their state, for the check box reader.
pub(crate) fn widget_values(
    page: WidgetPage,
    shown: &[PageWidget],
    glyphs: &mut Vec<Gl>,
    text: &mut String,
    actuals: &[std::rc::Rc<str>],
    fields: &mut Vec<FieldBox>,
    notes: &mut Vec<Note>,
) -> Vec<(Bounds, bool)> {
    let WidgetPage {
        n,
        origin: (ox, oy),
    } = page;
    let mut marks = Vec::new();
    let mut added: Vec<Gl> = Vec::new();
    for w in shown {
        let b = [
            w.rect[0] - ox,
            w.rect[1] - oy,
            w.rect[2] - ox,
            w.rect[3] - oy,
        ];
        let lines = match &w.shows {
            Shows::Mark(on) => {
                marks.push((
                    Bounds {
                        x0: b[0],
                        y0: b[1],
                        x1: b[2],
                        y1: b[3],
                    },
                    *on,
                ));
                continue;
            }
            Shows::Text(lines) => lines,
        };
        let value: String = lines
            .iter()
            .flat_map(|l| l.chars())
            .filter(|c| !c.is_whitespace())
            .collect();
        if value.is_empty() {
            continue;
        }
        let page = shown_in(glyphs, &Texts { text, actuals }, &b);
        fields.push(FieldBox {
            b,
            field: Some(w.field),
        });
        if page == value {
            continue;
        }
        if !page.is_empty() {
            notes.push(Note::Uncertain(format!(
                "the form field {} on page {n} holds {}, and the page prints {} in its box: \
                 both are kept",
                crate::objects::quote(&w.name),
                crate::objects::quote(&lines.join(" ")),
                crate::objects::quote(&page)
            )));
        }
        let lines: Vec<&String> = lines.iter().filter(|l| !l.trim().is_empty()).collect();
        let (size, baselines) = place_lines(&b, lines.len(), w.size);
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
        let (size, ys) = place_lines(&[0.0, 100.0, 200.0, 114.0], 1, None);
        assert!((size - AUTO_SHARE * 14.0).abs() < 1e-4);
        assert_eq!(ys.len(), 1);
        let cap = crate::ticks::CAP * size;
        assert!((ys[0] - 100.0 - (14.0 - cap) / 2.0).abs() < 1e-4);
        // The size `/DA` sets wins.
        let (size, _) = place_lines(&[0.0, 100.0, 200.0, 114.0], 1, Some(11.0));
        assert_eq!(size, 11.0);
    }

    /// A larger share sets a larger size and a smaller one a smaller size; the lines of a
    /// multi-line value stand at the leading, from the top down.
    #[test]
    fn the_auto_share_and_the_leading_move_the_lines() {
        let b = [0.0, 100.0, 200.0, 128.0];
        let (size, ys) = place_lines(&b, 2, None);
        assert!((size - AUTO_SHARE * 28.0 / 2.0).abs() < 1e-4);
        assert!(size > 0.6 * 28.0 / 2.0 && size < 0.8 * 28.0 / 2.0);
        assert!((ys[0] - ys[1] - LEADING * size).abs() < 1e-4);
        assert!(ys[0] - ys[1] > 1.1 * size && ys[0] - ys[1] < 1.3 * size);
        assert!(ys[0] < 128.0 - INSET && ys[1] > 100.0);
    }
}
