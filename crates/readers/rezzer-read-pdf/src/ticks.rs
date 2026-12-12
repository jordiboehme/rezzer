// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Check boxes drawn on a page and the marks in them. The engine finds the boxes and reads
//! their state from the ink in them (see `layoutregions::segment::ticks`); this module gives it
//! what only a PDF knows (the strokes the page draws, the glyphs of a tick, the fill of a
//! box) and puts the state into the text at the box's place: a placeholder glyph on the
//! baseline of the box's line, which the layout reads with the text beside it. Where the runs
//! become the inlines and pieces of the model, each placeholder becomes a run that carries the
//! box's state ([`rezzer_model::Mark`]).

use layoutregions::Bounds;
use layoutregions::segment::ticks::{self, Label, Tick};
use rezzer_model::{Inline, Mark, SpatialSpan};

use crate::text::{Gl, Note, Texts};

/// The placeholders of a box in the text of a run, one per state: noncharacters, which the text
/// of a file never brings in (see [`crate::marks::is_placeholder`]).
pub(crate) const CHECKED: char = '\u{FDE0}';
pub(crate) const UNCHECKED: char = '\u{FDE1}';
pub(crate) const UNSURE: char = '\u{FDE2}';

/// The state a placeholder stands for.
pub(crate) fn mark_of(c: char) -> Option<Mark> {
    match c {
        CHECKED => Some(Mark::Checked),
        UNCHECKED => Some(Mark::Unchecked),
        UNSURE => Some(Mark::Unsure),
        _ => None,
    }
}

fn placeholder(t: Tick) -> char {
    match t {
        Tick::Checked => CHECKED,
        Tick::Unchecked => UNCHECKED,
        Tick::Unsure => UNSURE,
    }
}

/// Whether `text` is the text of a glyph that ticks a box: a cross (`X`, `x`) or a check or
/// ballot mark (U+2713, U+2714, U+2717, U+2718).
pub(crate) fn is_tick(text: &str) -> bool {
    let mut chars = text.chars();
    matches!(
        (chars.next(), chars.next()),
        (
            Some('X' | 'x' | '\u{2713}' | '\u{2714}' | '\u{2717}' | '\u{2718}'),
            None
        )
    )
}

/// The check and ballot marks of the font ZapfDingbats by their advance in thousandths of the
/// size, from its font metrics (Adobe's AFM of the font, as hayro-font carries it): `3` (a19,
/// 755) is U+2713, `4` (a20, 846) U+2714, `7` (a23, 571) U+2717 and `8` (a24, 677) U+2718. No
/// other glyph of the font has one of these advances. The interpreter maps no glyph of the
/// font to text and gives no character code, so the advance is what tells them.
const DINGBAT_TICKS: [(f32, char); 4] = [
    (755.0, '\u{2713}'),
    (846.0, '\u{2714}'),
    (571.0, '\u{2717}'),
    (677.0, '\u{2718}'),
];

/// The tick a glyph of ZapfDingbats without a mapping stands for, from its advance `adv` at
/// `size` (both in points): one of [`DINGBAT_TICKS`] within half a thousandth.
pub(crate) fn dingbat_tick(adv: Option<f32>, size: f32) -> Option<char> {
    let per_mille = adv? / size.max(f32::EPSILON) * 1000.0;
    DINGBAT_TICKS
        .iter()
        .find(|(w, _)| (per_mille - w).abs() <= 0.5)
        .map(|(_, c)| *c)
}

/// Whether the font named `name` (its base name, lower case, without a subset prefix) is
/// ZapfDingbats.
pub(crate) fn is_dingbats(name: &str) -> bool {
    name.contains("zapfdingbats") || name == "dingbats"
}

/// `list` with every placeholder of a box in its texts made a run of its own that carries the
/// box's state ([`Inline::check_box`]); the text after it, its label, keeps a space before it.
/// A placeholder inside a link stays out of the link's text.
pub(crate) fn inlines(list: Vec<Inline>) -> Vec<Inline> {
    let holds = |i: &Inline| match i {
        Inline::Text { text, .. } => text.chars().any(|c| mark_of(c).is_some()),
        Inline::Link { inlines, .. } => inlines.iter().any(|i| match i {
            Inline::Text { text, .. } => text.chars().any(|c| mark_of(c).is_some()),
            _ => false,
        }),
        _ => false,
    };
    if !list.iter().any(holds) {
        return list;
    }
    let mut out = Vec::with_capacity(list.len() + 2);
    for inline in list {
        match inline {
            Inline::Text {
                text,
                emphasis,
                strong,
                strike,
                mark: None,
            } if text.chars().any(|c| mark_of(c).is_some()) => {
                let piece = |t: String| Inline::Text {
                    text: t,
                    emphasis,
                    strong,
                    strike,
                    mark: None,
                };
                let mut rest = String::new();
                let mut after_box = false;
                for c in text.chars() {
                    if let Some(m) = mark_of(c) {
                        if !rest.is_empty() {
                            out.push(piece(std::mem::take(&mut rest)));
                        }
                        out.push(Inline::check_box(m));
                        after_box = true;
                        continue;
                    }
                    if after_box && !c.is_whitespace() {
                        rest.push(' ');
                    }
                    after_box = false;
                    rest.push(c);
                }
                if !rest.is_empty() {
                    out.push(piece(rest));
                }
            }
            Inline::Link {
                target,
                title,
                internal,
                wiki,
                inlines,
            } => {
                let mut inner = Vec::with_capacity(inlines.len());
                for i in inlines {
                    match i {
                        Inline::Text {
                            mut text,
                            emphasis,
                            strong,
                            strike,
                            mark,
                        } => {
                            text.retain(|c| mark_of(c).is_none());
                            inner.push(Inline::Text {
                                text,
                                emphasis,
                                strong,
                                strike,
                                mark,
                            });
                        }
                        other => inner.push(other),
                    }
                }
                out.push(Inline::Link {
                    target,
                    title,
                    internal,
                    wiki,
                    inlines: inner,
                });
            }
            other => out.push(other),
        }
    }
    out
}

/// The text of a piece of a line kept as laid out without the placeholders of boxes, and its
/// spans with a span without text for each box, at its place, that carries its state. A space
/// right after a box goes with it (the Markdown writes one there); the other spans move with
/// the text.
pub(crate) fn piece(text: &str, spans: Vec<SpatialSpan>) -> (String, Vec<SpatialSpan>) {
    if !text.chars().any(|c| mark_of(c).is_some()) {
        return (text.to_string(), spans);
    }
    // The new offset of each old character offset, and the boxes at their new offsets.
    let mut at: Vec<u32> = Vec::with_capacity(text.len() + 1);
    let mut out = String::with_capacity(text.len());
    let mut boxes: Vec<(u32, Mark)> = Vec::new();
    let mut n = 0u32;
    let mut after_box = false;
    for c in text.chars() {
        at.push(n);
        if let Some(m) = mark_of(c) {
            boxes.push((n, m));
            after_box = true;
            continue;
        }
        if after_box && c == ' ' {
            after_box = false;
            continue;
        }
        after_box = false;
        out.push(c);
        n += 1;
    }
    at.push(n);
    let moved = |k: u32| at.get(k as usize).copied().unwrap_or(n);
    let mut all: Vec<SpatialSpan> = spans
        .into_iter()
        .map(|s| SpatialSpan {
            start: moved(s.start),
            end: moved(s.end),
            ..s
        })
        .filter(|s| s.start < s.end)
        .collect();
    all.extend(boxes.into_iter().map(|(k, m)| SpatialSpan {
        start: k,
        end: k,
        mark: Some(m),
        ..SpatialSpan::default()
    }));
    all.sort_by_key(|s| (s.start, s.end));
    (out, all)
}

/// A rectangle a page fills, as the device sees it: its box and whether its fill is light
/// (see [`TickInput::fills`]).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Fill {
    pub b: [f32; 4],
    pub light: bool,
}

/// Fills one page keeps for the look at check boxes: a check box is filled at most twice (a
/// frame and its inside); past this many squares the rest count as not filled.
pub(crate) const MAX_FILLS: usize = 8_192;

/// What the look at the check boxes of a page needs.
pub(crate) struct TickInput<'a> {
    pub n: u32,
    /// The boxes for one mark the engine found, and the page's body size.
    pub boxes: &'a [Bounds],
    pub body: f32,
    /// The drawn paths of the page that are no rule (strokes, curves): the ink that may tick
    /// a box.
    pub shapes: &'a [[f32; 4]],
    /// The about square rectangles the page fills, in the order drawn: a box whose last
    /// fill inside it is dark is a filled square (a bullet), no box to tick.
    pub fills: &'a [Fill],
    /// The glyphs that may tick a box (see [`tick_glyphs`]), by their index in the glyphs.
    pub tick_glyphs: &'a [usize],
    /// The text runs are set upright: boxes are read only then.
    pub upright: bool,
    /// The boxes of the page's form field widgets: a drawn box under a widget is the field's,
    /// and the field's value, which the form lists, is its state. Its drawing says nothing.
    pub widgets: &'a [[f32; 4]],
}

/// The visible glyphs among `glyphs` that may tick a box: a cross or check mark ([`is_tick`])
/// that stands alone, no glyph with text right before or after it in the drawing within a
/// size of it on its baseline (a letter `x` of a word is no tick).
pub(crate) fn tick_glyphs(glyphs: &[Gl], texts: &Texts<'_>) -> Vec<usize> {
    let alone = |k: usize| {
        let g = &glyphs[k];
        let near = |o: &Gl| {
            !o.invisible
                && !texts.of(o).trim().is_empty()
                && (o.y - g.y).abs() <= 0.3 * g.size
                && (o.x - g.x).abs() <= g.size
        };
        !(k > 0 && near(&glyphs[k - 1])) && !glyphs.get(k + 1).is_some_and(near)
    };
    glyphs
        .iter()
        .enumerate()
        .filter(|(k, g)| !g.invisible && !g.vertical && is_tick(texts.of(g)) && alone(*k))
        .map(|(k, _)| k)
        .collect()
}

/// The place in the drawing for the glyph of the box `b`, which stands on the line of the text
/// glyph `near`: right after the glyph of that line that ends last left of the box, or right
/// before the first one right of it when none is left of it. So the box is read where it
/// stands in its line, also when the line is drawn in another order than it is read.
fn place_on_line(
    glyphs: &[Gl],
    line_of: &std::collections::HashMap<i64, Vec<usize>>,
    band: f32,
    near: usize,
    b: &Bounds,
) -> usize {
    let g = &glyphs[near];
    // The bands that may hold a glyph within 0.3 of its size of the baseline of `near`.
    let at = |y: f32| (y / band).floor() as i64;
    let on_line: Vec<usize> = (at(g.y - 0.3 * g.size)..=at(g.y + 0.3 * g.size))
        .filter_map(|r| line_of.get(&r))
        .flatten()
        .copied()
        .filter(|&k| (glyphs[k].y - g.y).abs() <= 0.3 * g.size)
        .collect();
    let half = 0.5 * (b.x1 - b.x0);
    let end = |o: &Gl| o.x + o.adv.unwrap_or(0.5 * o.size).max(0.0);
    let left = on_line
        .iter()
        .filter(|&&k| end(&glyphs[k]) <= b.x0 + half)
        .max_by(|&&a, &&c| end(&glyphs[a]).total_cmp(&end(&glyphs[c])).then(a.cmp(&c)));
    if let Some(&k) = left {
        return k + 1;
    }
    on_line
        .iter()
        .min_by(|&&a, &&c| glyphs[a].x.total_cmp(&glyphs[c].x).then(a.cmp(&c)))
        .copied()
        .unwrap_or(near)
}

/// The ink box of an upright glyph: its advance (half its size when the font gives none) from
/// its baseline to a cap height above it (0.72 of its size, as a cross or a check mark is set).
pub(crate) fn glyph_ink(g: &Gl) -> Bounds {
    let w = g.adv.unwrap_or(0.5 * g.size).max(0.0);
    Bounds {
        x0: g.x,
        y0: g.y,
        x1: g.x + w,
        y1: g.y + 0.72 * g.size,
    }
}

/// Reads the check boxes of a page and puts each into its glyphs: a glyph that ticks a box
/// becomes the box's placeholder, at the box's place, and an empty box gets a placeholder glyph
/// of its own. The text of the placeholders is added to `text`. What could not be read, and a
/// page whose boxes all stand empty, is said in `notes`.
pub(crate) fn read_page(
    input: &TickInput<'_>,
    glyphs: &mut Vec<Gl>,
    text: &mut String,
    actuals: &[std::rc::Rc<str>],
    notes: &mut Vec<Note>,
) {
    let n = input.n;
    // A box whose last fill inside it is dark is a filled square.
    let nest = ticks::NEST * input.body;
    let mut fills: Vec<(usize, &Fill)> = input.fills.iter().enumerate().collect();
    fills.sort_by(|a, b| a.1.b[0].total_cmp(&b.1.b[0]).then(a.0.cmp(&b.0)));
    let dark = |b: &Bounds| {
        let from = fills.partition_point(|f| f.1.b[0] < b.x0 - nest);
        fills[from..]
            .iter()
            .take_while(|f| f.1.b[0] <= b.x0 + nest)
            .filter(|f| {
                // The fill of this box: each side within the nest of the box's.
                let r = f.1.b;
                (r[1] - b.y0).abs() <= nest
                    && (r[2] - b.x1).abs() <= nest
                    && (r[3] - b.y1).abs() <= nest
            })
            .max_by_key(|f| f.0)
            .is_some_and(|f| !f.1.light)
    };
    // A box under a form field widget is the field's: the middle of one lies in the other.
    let in_widget = |b: &Bounds| {
        let (cx, cy) = ((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0);
        input.widgets.iter().any(|w| {
            let (wx, wy) = ((w[0] + w[2]) / 2.0, (w[1] + w[3]) / 2.0);
            (cx >= w[0] && cx <= w[2] && cy >= w[1] && cy <= w[3])
                || (wx >= b.x0 && wx <= b.x1 && wy >= b.y0 && wy <= b.y1)
        })
    };
    let (light, filled): (Vec<Bounds>, Vec<Bounds>) = input
        .boxes
        .iter()
        .filter(|b| !in_widget(b))
        .partition(|b| !dark(b));
    let mut boxes = light;
    boxes.extend(filled.iter().copied());
    let mut marks: Vec<Bounds> = input
        .shapes
        .iter()
        .map(|s| Bounds {
            x0: s[0],
            y0: s[1],
            x1: s[2],
            y1: s[3],
        })
        .collect();
    let shapes = marks.len();
    marks.extend(input.tick_glyphs.iter().map(|&k| glyph_ink(&glyphs[k])));
    let glyph_marks = shapes..marks.len();
    // A dark fill is ink too: a filled box is its own mark, and a square filled inside a box
    // ticks it.
    marks.extend(filled.iter().copied());
    marks.extend(input.fills.iter().filter(|f| !f.light).map(|f| Bounds {
        x0: f.b[0],
        y0: f.b[1],
        x1: f.b[2],
        y1: f.b[3],
    }));
    let (mut found, short) = ticks::check_boxes(&boxes, input.body, &marks);
    // A filled square the size of a check box of the page that is not filled (each side within
    // the nest) is that box filled in: a choice marked by filling its box, its fill its mark.
    // A filled square with no such box beside it is a bullet or a mark of the drawing.
    let is_filled = |b: &Bounds| filled.iter().any(|f| f == b);
    let mut sizes: Vec<(f32, f32)> = found
        .iter()
        .filter(|t| !is_filled(&t.bounds))
        .map(|t| (t.bounds.x1 - t.bounds.x0, t.bounds.y1 - t.bounds.y0))
        .collect();
    sizes.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    found.retain(|t| {
        let b = &t.bounds;
        if !is_filled(b) {
            return true;
        }
        let (w, h) = (b.x1 - b.x0, b.y1 - b.y0);
        let from = sizes.partition_point(|s| s.0 < w - nest);
        sizes[from..]
            .iter()
            .take_while(|s| s.0 <= w + nest)
            .any(|s| (s.1 - h).abs() <= nest)
    });
    if short {
        notes.push(Note::Limit(format!(
            "check boxes on page {n} past the first {} are not read as check boxes: the page \
             draws more boxes for a mark than are looked at",
            ticks::MAX_TICK_BOXES
        )));
    }
    if found.is_empty() {
        return;
    }
    if !input.upright {
        notes.push(Note::Unsupported(format!(
            "the {} check boxes on page {n} are not read: the text of the page is not set \
             upright",
            found.len()
        )));
        return;
    }
    // The glyphs that tick a box are no text beside it.
    let used: std::collections::HashSet<usize> = found
        .iter()
        .flat_map(|t| &t.marks)
        .filter(|&&m| glyph_marks.contains(&m))
        .map(|&m| input.tick_glyphs[m - shapes])
        .collect();
    let texts = Texts { text, actuals };
    let mut glyph_of: Vec<usize> = Vec::new();
    let ink: Vec<Bounds> = glyphs
        .iter()
        .enumerate()
        .filter(|(k, g)| !g.invisible && !used.contains(k) && !texts.of(g).trim().is_empty())
        .map(|(k, g)| {
            glyph_of.push(k);
            let w = g.adv.unwrap_or(0.5 * g.size).max(0.0);
            Bounds {
                x0: g.x,
                y0: g.y - 0.2 * g.size,
                x1: g.x + w,
                y1: g.y + 0.8 * g.size,
            }
        })
        .collect();
    let sides = ticks::labels(
        &found.iter().map(|t| t.bounds).collect::<Vec<_>>(),
        &ink,
        input.body,
    );
    drop(ink);
    // An empty square without a label is weak evidence of a check box: it may be an ornament,
    // a corner mark or a cell of a drawing. On a page where no box is ticked and no box has a
    // label, such squares are left as drawn: there is no choice on the page to read. Where
    // another box is ticked or labelled, the page is a form of choices and they are written.
    let choices = found
        .iter()
        .zip(&sides)
        .any(|(t, s)| t.tick != Tick::Unchecked || s.0 != Label::None);
    let (found, sides): (Vec<_>, Vec<_>) = found
        .into_iter()
        .zip(sides)
        .filter(|(t, s)| choices || t.tick != Tick::Unchecked || s.0 != Label::None)
        .unzip();
    if found.is_empty() {
        return;
    }
    let unlabelled = sides.iter().filter(|s| s.0 == Label::None).count();
    let empty = found.iter().all(|t| t.tick == Tick::Unchecked);
    // The glyph of each box, with the place in the drawing it goes to. A box with its label
    // beside it stands at the label's edge without a width of its own (right before the label's
    // first glyph, or right after the last one when the label stands left of it), so it is
    // read with its label and the runs keep the bounds they have without it: a table of
    // options keeps its columns. A box of a grid of options (row and column heads) is the
    // content of its cell: it stands where it is drawn, as wide as it is, so the grid keeps a
    // column for it. Any other box stands at its left edge without a width, on the baseline of
    // the text of its line when there is one: a run as wide as the box would join or part the
    // runs of its line where the drawing does not (a value set beside it in a data layer).
    // The text glyphs by the band of the page they stand in, a band as high as the body text,
    // so the glyphs of the line of a box are found without a look at all glyphs.
    let band = input.body.max(1.0);
    let mut line_of: std::collections::HashMap<i64, Vec<usize>> = Default::default();
    for &k in &glyph_of {
        line_of
            .entry((glyphs[k].y / band).floor() as i64)
            .or_default()
            .push(k);
    }
    let mut added: Vec<(usize, Gl)> = Vec::new();
    for (t, (side, near)) in found.iter().zip(&sides) {
        let b = t.bounds;
        let near = near.map(|k| glyph_of[k]);
        let (x, adv, y, size, mcid, at) = match (side, near.map(|k| (k, &glyphs[k]))) {
            (Label::Right, Some((k, g))) => (g.x, 0.0, g.y, g.size, g.mcid, k),
            (Label::Left, Some((k, g))) => {
                let end = g.x + g.adv.unwrap_or(0.5 * g.size).max(0.0);
                (end, 0.0, g.y, g.size, g.mcid, k + 1)
            }
            (side, Some((k, g))) => {
                let at = place_on_line(glyphs, &line_of, band, k, &b);
                let adv = if *side == Label::Heads {
                    b.x1 - b.x0
                } else {
                    0.0
                };
                (b.x0, adv, g.y, g.size, g.mcid, at)
            }
            (_, None) => (b.x0, 0.0, b.y0, input.body, None, glyphs.len()),
        };
        let start = text.len() as u32;
        text.push(placeholder(t.tick));
        let len = text.len() as u32 - start;
        // A glyph that ticks the box is no text of its own: the box's glyph says it.
        for &m in t.marks.iter().filter(|&&m| glyph_marks.contains(&m)) {
            let k = input.tick_glyphs[m - shapes];
            glyphs[k].len = 0;
            glyphs[k].actual = None;
        }
        added.push((
            at,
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
                mcid,
                invisible: false,
                layer: None,
                vertical: false,
                joined: false,
                head: true,
                actual: None,
                link: None,
            },
        ));
    }
    // From the last place to the first, so each place still names the glyph it was taken at.
    added.sort_by_key(|a| std::cmp::Reverse(a.0));
    for (at, g) in added {
        glyphs.insert(at.min(glyphs.len()), g);
    }
    if unlabelled > 0 {
        notes.push(Note::Uncertain(if unlabelled == 1 {
            format!(
                "a check box on page {n} has no label beside it: its state is written where it \
                 stands"
            )
        } else {
            format!(
                "{unlabelled} check boxes on page {n} have no label beside them: their states are \
                 written where they stand"
            )
        }));
    }
    if empty {
        let count = found.len();
        let what = if count == 1 {
            "a check box".to_string()
        } else {
            format!("{count} check boxes")
        };
        notes.push(Note::Uncertain(format!(
            "page {n} draws {what} and no mark in any: a choice marked in another way (a \
             filled box, a stamp, a form field) is not read"
        )));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_placeholder_becomes_a_run_with_its_state() {
        let got = inlines(vec![Inline::plain(format!(
            "Plan {UNCHECKED} Wexa {CHECKED}Vorn"
        ))]);
        assert_eq!(
            got,
            [
                Inline::plain("Plan "),
                Inline::check_box(Mark::Unchecked),
                Inline::plain(" Wexa "),
                Inline::check_box(Mark::Checked),
                Inline::plain(" Vorn"),
            ]
        );
    }

    #[test]
    fn a_placeholder_in_a_piece_becomes_a_span_without_text() {
        let (text, spans) = piece(&format!("{UNSURE} Wexa {CHECKED}"), Vec::new());
        assert_eq!(text, "Wexa ");
        assert_eq!(
            spans
                .iter()
                .map(|s| (s.start, s.end, s.mark))
                .collect::<Vec<_>>(),
            [(0, 0, Some(Mark::Unsure)), (5, 5, Some(Mark::Checked))]
        );
    }

    /// The advances of the four tick glyphs of ZapfDingbats, and one a thousandth off.
    #[test]
    fn dingbat_ticks_by_their_advance() {
        assert_eq!(dingbat_tick(Some(8.46), 10.0), Some('\u{2714}'));
        assert_eq!(dingbat_tick(Some(6.77), 10.0), Some('\u{2718}'));
        assert_eq!(dingbat_tick(Some(7.55), 10.0), Some('\u{2713}'));
        assert_eq!(dingbat_tick(Some(5.71), 10.0), Some('\u{2717}'));
        assert_eq!(dingbat_tick(Some(8.47), 10.0), None);
        assert_eq!(dingbat_tick(None, 10.0), None);
    }
}
