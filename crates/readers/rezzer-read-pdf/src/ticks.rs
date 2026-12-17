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
/// The next three are the same states of a box that has no label.
pub(crate) const CHECKED: char = '\u{FDE0}';
pub(crate) const UNCHECKED: char = '\u{FDE1}';
pub(crate) const UNSURE: char = '\u{FDE2}';
const CHECKED_ALONE: char = '\u{FDE3}';
const UNCHECKED_ALONE: char = '\u{FDE4}';
const UNSURE_ALONE: char = '\u{FDE5}';

/// The state a placeholder stands for.
pub(crate) fn mark_of(c: char) -> Option<Mark> {
    match c {
        CHECKED | CHECKED_ALONE => Some(Mark::Checked),
        UNCHECKED | UNCHECKED_ALONE => Some(Mark::Unchecked),
        UNSURE | UNSURE_ALONE => Some(Mark::Unsure),
        _ => None,
    }
}

/// Whether the placeholder `c` stands for a box without a label.
fn alone(c: char) -> bool {
    matches!(c, CHECKED_ALONE | UNCHECKED_ALONE | UNSURE_ALONE)
}

/// Whether `c` is the placeholder of a check box (see [`placeholder`]).
pub(crate) fn is_placeholder(c: char) -> bool {
    ('\u{FDE0}'..='\u{FDE5}').contains(&c)
}

fn placeholder(t: Tick, labelled: bool) -> char {
    match (t, labelled) {
        (Tick::Checked, true) => CHECKED,
        (Tick::Unchecked, true) => UNCHECKED,
        (Tick::Unsure, true) => UNSURE,
        (Tick::Checked, false) => CHECKED_ALONE,
        (Tick::Unchecked, false) => UNCHECKED_ALONE,
        (Tick::Unsure, false) => UNSURE_ALONE,
    }
}

/// The run of the box the placeholder `c` stands for.
fn check_box_of(c: char) -> Option<Inline> {
    let m = mark_of(c)?;
    Some(if alone(c) {
        Inline::check_box_without_label(m)
    } else {
        Inline::check_box(m)
    })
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
                no_label: _,
            } if text.chars().any(|c| mark_of(c).is_some()) => {
                let piece = |t: String| Inline::Text {
                    text: t,
                    emphasis,
                    strong,
                    strike,
                    mark: None,
                    no_label: false,
                };
                let mut rest = String::new();
                let mut after_box = false;
                for c in text.chars() {
                    if let Some(run) = check_box_of(c) {
                        if !rest.is_empty() {
                            out.push(piece(std::mem::take(&mut rest)));
                        }
                        out.push(run);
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
                            no_label: _,
                        } => {
                            text.retain(|c| mark_of(c).is_none());
                            inner.push(Inline::Text {
                                text,
                                emphasis,
                                strong,
                                strike,
                                mark,
                                no_label: false,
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
    let mut boxes: Vec<(u32, Mark, bool)> = Vec::new();
    let mut n = 0u32;
    let mut after_box = false;
    for c in text.chars() {
        at.push(n);
        if let Some(m) = mark_of(c) {
            boxes.push((n, m, alone(c)));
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
    all.extend(boxes.into_iter().map(|(k, m, no_label)| SpatialSpan {
        start: k,
        end: k,
        mark: Some(m),
        no_label,
        ..SpatialSpan::default()
    }));
    all.sort_by_key(|s| (s.start, s.end));
    (out, all)
}

/// The rows of a table with each check box that its column's header names (the box run, then
/// the head's text, which is the header's text) written with its state alone: the header of
/// the column names it already. `header_rows` rows lead; with none, the first row is the head
/// of the table as Markdown writes it, unless it holds a box. Only a name equal to the head's
/// text goes.
pub(crate) fn unname_by_heads(rows: &mut [Vec<rezzer_model::Cell>], header_rows: usize) {
    if rows.is_empty() {
        return;
    }
    let last = header_rows.saturating_sub(1);
    let header_rows = header_rows.max(1);
    // A head holds no box: a first row of boxes is a row of options, not the head.
    let boxed = |c: &rezzer_model::Cell| {
        c.inlines
            .iter()
            .any(|i| matches!(i, Inline::Text { mark: Some(_), .. }))
    };
    if rows[last].iter().any(boxed) {
        return;
    }
    // The text of the header of each column, by the column the cell starts in.
    let mut heads: Vec<String> = Vec::new();
    for c in &rows[last] {
        heads.push(rezzer_model::plain_text(&c.inlines).trim().to_string());
        for _ in 1..c.col_span {
            heads.push(String::new());
        }
    }
    for row in rows.iter_mut().skip(header_rows) {
        let mut col = 0usize;
        for cell in row.iter_mut() {
            let at = col;
            col += cell.col_span.max(1) as usize;
            let starts = matches!(
                cell.inlines.first(),
                Some(Inline::Text { mark: Some(_), .. })
            );
            if !starts || cell.inlines.len() < 2 {
                continue;
            }
            let name = rezzer_model::plain_text(&cell.inlines[1..]);
            if heads
                .get(at)
                .is_some_and(|h| !h.is_empty() && *h == name.trim())
            {
                cell.inlines.truncate(1);
            }
        }
    }
}

/// A rectangle a page fills, as the device sees it: its box and how dark its colour is on
/// white paper (see [`darkness`]).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Fill {
    pub b: [f32; 4],
    pub dark: f32,
}

/// How dark a colour `[r, g, b, alpha]` is on white paper: 0 for white or see-through, 1 for
/// opaque black (its lightness by the weights of the eye, times its opacity).
pub(crate) fn darkness([r, g, b, a]: [u8; 4]) -> f32 {
    let luma = (0.299 * f32::from(r) + 0.587 * f32::from(g) + 0.114 * f32::from(b)) / 255.0;
    (1.0 - luma) * f32::from(a) / 255.0
}

/// A square in a box at most this dark is a tint, no ink: the tints forms lay under boxes and
/// fields stay at a quarter (75 percent gray and lighter).
pub(crate) const LIGHT: f32 = 0.25;

/// A fill at least this dark is ink: black, and the dark grays a print gives for black (80
/// percent and darker). A box's own fill short of it is a shade, the box's body; a square in a
/// box between [`LIGHT`] and this is a middle tone on its ground, ink of no tick shape: it reads
/// unsure, a soft ramp instead of one cut.
pub(crate) const DARK: f32 = 0.8;

/// A fill over at least this share of a box's inside is the box's ground (its own fill); a
/// smaller fill inside it is ink on that ground.
pub(crate) const COVER: f32 = 0.5;

/// Fills at most this many times as long as high are kept for the look at check boxes. The
/// engine takes boxes only up to [`ticks::SQUARE`]; the fills of a box drawn a little off its
/// frame stay with room to spare, while the many long bars of a page (rules, fields) are no
/// box's fill and are not kept.
pub(crate) const SQUARISH: f32 = 2.0;

/// Whether the filled rectangle `c` is kept for the look at check boxes (see [`SQUARISH`]).
pub(crate) fn squarish(c: [f32; 4]) -> bool {
    let (w, h) = (c[2] - c[0], c[3] - c[1]);
    w.max(h) <= SQUARISH * w.min(h)
}

/// Whether `path` is open straight strokes only: lines, each piece open or a single segment
/// closed. A cross, a slash or a check mark drawn as lines is; a curve, a polygon or a ring
/// is not, and proves no tick.
pub(crate) fn straight_strokes(path: &kurbo::BezPath) -> bool {
    use kurbo::PathEl;
    let mut points = 0usize;
    for el in path.elements() {
        match el {
            PathEl::MoveTo(_) => points = 1,
            PathEl::LineTo(_) => points += 1,
            PathEl::ClosePath if points <= 2 => {}
            _ => return false,
        }
    }
    true
}

/// The straight pieces of `path` drawn with `transform`, each from one end to the other, handed
/// to `keep`: its lines, and the line that closes a subpath. Curves are left out; they are ink
/// of another kind.
pub(crate) fn straight_pieces(
    path: &kurbo::BezPath,
    transform: kurbo::Affine,
    keep: &mut dyn FnMut([f32; 4]),
) {
    use kurbo::{PathEl, Point};
    let (mut start, mut at) = (Point::ZERO, Point::ZERO);
    let mut line = |a: Point, b: Point| {
        if a != b {
            keep([a.x as f32, a.y as f32, b.x as f32, b.y as f32]);
        }
    };
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                start = transform * p;
                at = start;
            }
            PathEl::LineTo(p) => {
                let p = transform * p;
                line(at, p);
                at = p;
            }
            PathEl::QuadTo(_, p) | PathEl::CurveTo(_, _, p) => at = transform * p,
            PathEl::ClosePath => {
                line(at, start);
                at = start;
            }
        }
    }
}

/// The height of a font's capitals as a share of its size, from the `CapHeight` of its
/// descriptor (in thousandths of the size): taken when it lies within the em square. A larger
/// value is in other units (a Type 3 font) or broken, and none is taken.
pub(crate) fn cap_share(cap_height: Option<f32>) -> Option<f32> {
    cap_height
        .map(|c| c / 1000.0)
        .filter(|c| *c > 0.0 && *c <= 1.0)
}

/// What the fills of a box say about it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Ground {
    /// No fill, or one short of [`DARK`] in any tone: the box's body, and the ink on it tells
    /// the state. A shade is no mark.
    Light,
    /// Filled dark all over: ticked by filling it, or a bullet (see [`ticks::option_sets`]).
    Dark,
    /// A square in a middle tone on its ground: ink apart from the ground, of no tick shape.
    Shaded,
    /// A dark fill on its light ground: ticked.
    Ink,
}

/// What the fills of the box `b` say (see [`Ground`]): `fills` are the page's fills with their
/// place in the drawing, sorted by their left edge. The box's own fills are those with each
/// side within `nest` of the box's or inside it, over [`COVER`] of it (a fill drawn later
/// paints over an earlier one); a smaller fill inside the box, painted after its ground, is ink
/// on it.
fn ground_of(b: &Bounds, fills: &[(usize, &Fill)], nest: f32) -> Ground {
    let from = fills.partition_point(|f| f.1.b[0] < b.x0 - nest);
    let mut near: Vec<(usize, &Fill)> = fills[from..]
        .iter()
        .take_while(|f| f.1.b[0] <= b.x1)
        .copied()
        .collect();
    near.sort_by_key(|f| f.0);
    let area = ((b.x1 - b.x0) * (b.y1 - b.y0)).max(f32::EPSILON);
    let mut ground = 0.0f32;
    let mut ink = 0.0f32;
    for (_, f) in near {
        let r = f.b;
        let cover = (r[2] - r[0]) * (r[3] - r[1]) / area;
        let own = (r[0] - b.x0).abs() <= nest
            && (r[1] - b.y0).abs() <= nest
            && (r[2] - b.x1).abs() <= nest
            && (r[3] - b.y1).abs() <= nest
            && cover >= COVER;
        let inside = r[0] >= b.x0 && r[1] >= b.y0 && r[2] <= b.x1 && r[3] <= b.y1;
        if own || (inside && cover >= COVER) {
            // A ground painted over what was drawn in the box before it.
            ground = f.dark;
            ink = 0.0;
        } else if inside {
            ink = ink.max(f.dark);
        }
    }
    if ground >= DARK {
        Ground::Dark
    } else if ink >= DARK {
        Ground::Ink
    } else if ink > LIGHT {
        Ground::Shaded
    } else {
        Ground::Light
    }
}

/// The text of the glyphs of the phrase that holds the text glyph `k` on its line: its
/// neighbours on the line as long as the gap to the next is under 0.6 of its size (see
/// [`run_of`]), with the left and right end of its ink and its glyphs. `None` when the phrase
/// reaches out of `x0..x1` (a heading over the box, not the head of its column).
fn phrase(
    glyphs: &[Gl],
    texts: &Texts<'_>,
    line_of: &std::collections::HashMap<i64, Vec<usize>>,
    band: f32,
    k: usize,
    range: (f32, f32),
) -> Option<Phrase> {
    // Words of a phrase stand a space apart (a quarter of a size); the heads of two columns
    // stand farther apart than two spaces.
    run_of(glyphs, texts, line_of, band, k, range, ticks::WORD_GAP)
}

/// A gap between two glyphs of a line wider than this share of the size is written as a
/// space (a word space is about a quarter of a size, the gaps of kerning far less).
const SPACE: f32 = 0.15;

/// The text glyphs of the line of the text glyph `k` (their baselines within 0.3 of its size
/// of its own), left to right.
fn line_with(
    glyphs: &[Gl],
    line_of: &std::collections::HashMap<i64, Vec<usize>>,
    band: f32,
    k: usize,
) -> Vec<usize> {
    let g = &glyphs[k];
    let at = |y: f32| (y / band).floor() as i64;
    let mut line: Vec<usize> = (at(g.y - 0.3 * g.size)..=at(g.y + 0.3 * g.size))
        .filter_map(|r| line_of.get(&r))
        .flatten()
        .copied()
        .filter(|&o| (glyphs[o].y - g.y).abs() <= 0.3 * g.size)
        .collect();
    line.sort_by(|&a, &c| glyphs[a].x.total_cmp(&glyphs[c].x).then(a.cmp(&c)));
    line.dedup();
    line
}

/// The text of the glyphs around the text glyph `k` on its line, as long as the gap to the
/// next is at most `share` of its size, with the left and right end of their ink and the
/// glyphs; `None` when they reach out of `x0..x1`.
fn run_of(
    glyphs: &[Gl],
    texts: &Texts<'_>,
    line_of: &std::collections::HashMap<i64, Vec<usize>>,
    band: f32,
    k: usize,
    (x0, x1): (f32, f32),
    share: f32,
) -> Option<Phrase> {
    let g = &glyphs[k];
    let line = line_with(glyphs, line_of, band, k);
    let end = |o: &Gl| o.x + o.adv.unwrap_or(0.5 * o.size).max(0.0);
    let pos = line.iter().position(|&o| o == k)?;
    let gap = share * g.size;
    let (mut first, mut last) = (pos, pos);
    while first > 0 && glyphs[line[first]].x - end(&glyphs[line[first - 1]]) <= gap {
        first -= 1;
    }
    while last + 1 < line.len() && glyphs[line[last + 1]].x - end(&glyphs[line[last]]) <= gap {
        last += 1;
    }
    let (left, right) = (glyphs[line[first]].x, end(&glyphs[line[last]]));
    if left < x0 || right > x1 {
        return None;
    }
    let mut out = String::new();
    for i in first..=last {
        let o = &glyphs[line[i]];
        if i > first && o.x - end(&glyphs[line[i - 1]]) > SPACE * g.size {
            out.push(' ');
        }
        out.push_str(texts.of(o).trim());
    }
    (!out.is_empty()).then(|| (out, left, right, line[first..=last].to_vec()))
}

/// The text of a phrase of a line, the left and right end of its ink, and its glyphs.
type Phrase = (String, f32, f32, Vec<usize>);

/// Two lines of one name stand at most this many of their sizes apart, baseline to baseline:
/// type is set solid to loosely leaded (1 to 1.4 sizes). A heading over the names, or a row of
/// values of a table over them, stands farther (a line and a gap: 11 points over 6 point
/// names is 1.8 sizes). A share of the size, so that it holds at every scale.
const NAME_PITCH: f32 = 1.5;

/// The lines of one name start at one left edge, or have one middle, within this share of
/// their size: a form sets them flush with the box or centred over it, and a centring by
/// rounded widths moves a line by a fraction of a size. A line that starts or ends elsewhere
/// is no part of the name: it is another block.
const NAME_ALIGN: f32 = 0.5;

/// A third line of a name stands at the pitch of the first two within this share of the size:
/// the lines of one block share their leading, and a fifth of a size allows for rounded
/// positions. A line at another pitch is another block.
const PITCH_SLACK: f32 = 0.2;

/// The name of a box over it or under it (see [`stacked`]).
struct Stacked {
    /// The phrase next to the box alone.
    first: String,
    /// The whole name, the lines joined in reading order. `None` when a line beyond looks like
    /// the next line of the name (its size and pitch) but is not set as one (it does not split
    /// into one phrase for each box, or it is not aligned with the name): the name is unsure.
    whole: Option<String>,
    /// The lines of the whole name.
    lines: usize,
    /// The text and the glyphs of each line of the whole name, the line next to the box
    /// first; empty when the name is unsure.
    parts: Vec<(String, Vec<usize>)>,
    /// The glyphs of the phrase next to the box.
    near: Vec<usize>,
}

/// The label of a box over it (`over`) or under it, from the text glyph `k` next to the box:
/// the phrase of `k` (see [`phrase`], within `range`) and the lines farther from the box that
/// continue it as one block (each phrase within `more`), in reading order. Forms set the names of small boxes in small
/// type in two or three lines over them.
///
/// A line continues the name when its glyph across the box has the size and weight of the
/// name, stands at most [`NAME_PITCH`] sizes from the line before (at the pitch of the first
/// two lines within [`PITCH_SLACK`], from the third line on), and its phrase lies within
/// `range` (one phrase for each box: a line set with plain word spaces over several boxes, a
/// heading, names no single box, and no other phrase of the line stands across the box) and
/// starts or centres within [`NAME_ALIGN`] sizes of the line before. Each line stands within
/// `reach` of the box, as the first. A line of another size or weight, or farther, ends the name. A line at the size and
/// pitch of the name that fails the rest makes it unsure.
#[allow(clippy::too_many_arguments)]
fn stacked(
    glyphs: &[Gl],
    texts: &Texts<'_>,
    line_of: &std::collections::HashMap<i64, Vec<usize>>,
    band: f32,
    k: usize,
    (range, more): ((f32, f32), (f32, f32)),
    b: &Bounds,
    over: bool,
    reach: f32,
) -> Option<Stacked> {
    let (first, mut left, mut right, first_ids) = phrase(glyphs, texts, line_of, band, k, range)?;
    let mut parts = vec![first.clone()];
    let near = first_ids.clone();
    let mut ids = vec![first_ids];
    let mut at = k;
    let mut pitch: Option<f32> = None;
    let at_band = |y: f32| (y / band).floor() as i64;
    let whole = loop {
        let g = &glyphs[at];
        // The next line away from the box: a glyph across the box whose baseline stands past
        // this line by more than the band of [`phrase`] and at most the pitch of a name.
        let (from, to) = if over {
            (g.y + 0.3 * g.size, g.y + NAME_PITCH * g.size)
        } else {
            (g.y - NAME_PITCH * g.size, g.y - 0.3 * g.size)
        };
        let next = (at_band(from)..=at_band(to))
            .filter_map(|r| line_of.get(&r))
            .flatten()
            .copied()
            .filter(|&o| {
                let og = &glyphs[o];
                let end = og.x + og.adv.unwrap_or(0.5 * og.size).max(0.0);
                // Its ink within the label reach of the box, as the name next to it.
                let near = if over {
                    og.y - 0.2 * og.size <= b.y1 + reach
                } else {
                    og.y + 0.8 * og.size >= b.y0 - reach
                };
                og.y > from && og.y < to && near && og.x < b.x1 && end > b.x0
            })
            .min_by(|&a, &c| {
                let d = |o: usize| (glyphs[o].y - g.y).abs();
                d(a).total_cmp(&d(c)).then(a.cmp(&c))
            });
        let Some(next) = next else {
            break Some(parts);
        };
        let ng = &glyphs[next];
        let step = (ng.y - g.y).abs();
        if !layoutregions::line::same_size(ng.size, g.size)
            || ng.bold != g.bold
            || pitch.is_some_and(|p| (step - p).abs() > PITCH_SLACK * g.size)
        {
            break Some(parts);
        }
        let Some((p, l, r, more_ids)) = phrase(glyphs, texts, line_of, band, next, more) else {
            break None;
        };
        let slack = NAME_ALIGN * g.size;
        if (l - left).abs() > slack && ((l + r) / 2.0 - (left + right) / 2.0).abs() > slack {
            break None;
        }
        // One phrase over the box: another phrase of the line across it (a row of values set
        // closer than the names) leaves the name unsure.
        let other = line_with(glyphs, line_of, band, next).into_iter().any(|o| {
            let og = &glyphs[o];
            let end = og.x + og.adv.unwrap_or(0.5 * og.size).max(0.0);
            (end <= l || og.x >= r) && og.x < b.x1 && end > b.x0
        });
        if other {
            break None;
        }
        parts.push(p);
        ids.push(more_ids);
        (left, right) = (l, r);
        pitch = Some(step);
        at = next;
    };
    let lines = whole.as_ref().map_or(1, Vec::len);
    let parts = match &whole {
        Some(w) => w.iter().cloned().zip(ids).collect(),
        None => Vec::new(),
    };
    let whole = whole.map(|mut parts| {
        if over {
            parts.reverse();
        }
        parts.join(" ")
    });
    Some(Stacked {
        first,
        whole,
        lines,
        parts,
        near,
    })
}

/// Straight strokes one page keeps for the look at check boxes: a form of check boxes draws a
/// few for each box and its frame, a ruled table a few for each cell. Past this many the page
/// is a drawing, and its boxes are not read (the strokes that would tick them may be lost).
pub(crate) const MAX_STROKES: usize = 32_768;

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
    /// a box, and for each whether it is straight strokes (see [`straight_strokes`]). Those
    /// are read by their strokes, which `strokes` holds.
    pub shapes: &'a [[f32; 4]],
    pub shape_strokes: &'a [bool],
    /// The straight strokes the page draws, each from one end to the other, at most
    /// [`MAX_STROKES`], and whether more were drawn: the engine reads a tick by their shape.
    pub strokes: &'a [[f32; 4]],
    pub strokes_cut: bool,
    /// The cap height share of the font of a glyph that may tick a box, by its place (`x` and
    /// `y` as bits), when the font's descriptor gives one (see [`cap_share`]).
    pub tick_caps: &'a std::collections::HashMap<(u32, u32), f32>,
    /// The about square rectangles the page fills, in the order drawn: the ground of a box,
    /// and a square filled in it (see [`Ground`]).
    pub fills: &'a [Fill],
    /// The glyphs that may tick a box (see [`tick_glyphs`]), by their index in the glyphs.
    pub tick_glyphs: &'a [usize],
    /// The text runs are set upright: boxes are read only then.
    pub upright: bool,
    /// The boxes of the page's form field widgets: a drawn box under a widget is the field's,
    /// and the field's value, which the form lists, is its state. Its drawing says nothing.
    pub widgets: &'a [[f32; 4]],
    /// The check boxes and option buttons of the page's form fields, with their state (on,
    /// off, or `None` when the form disagrees with itself) and their field: boxes known by the
    /// form, written with their labels as drawn boxes are.
    pub known: &'a [crate::values::KnownBox],
    /// The boxes of the page's form fields, flattened ones too, and the lines and boxes the
    /// page draws: a text field that shows nearer to a name over or under a box than the box
    /// takes it (see [`names_kept`]).
    pub fields: &'a [crate::text::FieldBox],
    pub rules: &'a [crate::tables::Rule],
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

/// The cap height of a font, as a share of its size, when its descriptor gives none: the
/// standard fonts' (Helvetica 0.718, Times 0.662, ZapfDingbats' check marks about 0.7). The
/// fonts that set tick glyphs without a descriptor are the standard ones.
pub(crate) const CAP: f32 = 0.72;

/// The ink box of an upright glyph: its advance (half its size when the font gives none) from
/// its baseline to the cap height of its font above it (`cap`, as a share of its size, or
/// [`CAP`] when the font gives none), as a cross or a check mark is set.
pub(crate) fn glyph_ink(g: &Gl, cap: Option<f32>) -> Bounds {
    let w = g.adv.unwrap_or(0.5 * g.size).max(0.0);
    Bounds {
        x0: g.x,
        y0: g.y,
        x1: g.x + w,
        y1: g.y + cap.unwrap_or(CAP) * g.size,
    }
}

/// The label printed beside a form's check box or option button, or its name over or under
/// it (see [`read_page`]): its field by its index in the form, its words, and while the page
/// still prints the text apart from the box, the ink of its words, its gap to the box and the
/// box: the text the box claims.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BoxLabel {
    /// `None` for a box the page only draws: it claims its text, and lists no label.
    pub field: Option<u32>,
    pub words: String,
    pub claim: Option<([f32; 4], f32, [f32; 4])>,
    /// A name over or under the box that a text field shows nearer, or as near (see
    /// [`names_kept`]): the box keeps no label, and the claim only keeps the text from the
    /// text field when the layout weighs it as near to both.
    pub lost: bool,
}

/// The ink of the glyphs `ids`, from a fifth of a size under the baseline to the cap height
/// over it, as the layout takes the ink of a run.
fn ink_of(glyphs: &[Gl], ids: &[usize]) -> Option<[f32; 4]> {
    ids.iter()
        .map(|&k| {
            let g = &glyphs[k];
            let end = g.x + g.adv.unwrap_or(0.5 * g.size).max(0.0);
            [g.x, g.y - 0.2 * g.size, end, g.y + CAP * g.size]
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

/// Whether each of `boxes` keeps its name over or under it (`parts`: the lines of the name
/// with their glyphs, the line next to the box first; none for a box named otherwise), and the
/// box right under each column head of a grid its head (`heads`: the box, the head's text and
/// its glyphs). One
/// text names one field: the page's text fields among `fields` (see `crate::text::FieldBox`)
/// weigh the name as the layout weighs a label (see `tables::field_values`): each line is a
/// piece the box claims at the gap of the line next to it, against what the page shows of
/// each text field (`rules`, and the ink of its value). A box keeps its name when no line of
/// it goes to a text field or to neither of two as near.
#[allow(clippy::too_many_arguments)]
fn names_kept(
    glyphs: &[Gl],
    texts: &Texts<'_>,
    boxes: &[Bounds],
    sides: &[Label],
    parts: &[Vec<(String, Vec<usize>)>],
    heads: &[(usize, &str, &[usize])],
    fields: &[crate::text::FieldBox],
    rules: &[crate::tables::Rule],
) -> Vec<bool> {
    use layoutregions::extract::pairs::fields::{FieldBox as EngineBox, Piece, Went};
    let mut kept = vec![true; boxes.len()];
    // The pieces of each name: the box, the ink of the line, its text, its glyphs, the gap.
    type Line<'a> = (usize, [f32; 4], &'a str, &'a [usize], f32);
    let mut lines: Vec<Line<'_>> = Vec::new();
    for (k, (b, list)) in boxes.iter().zip(parts).enumerate() {
        let over = match sides[k] {
            Label::Over => true,
            Label::Under => false,
            _ => continue,
        };
        let Some(next) = list.first().and_then(|(_, ids)| ink_of(glyphs, ids)) else {
            continue;
        };
        let gap = if over { next[1] - b.y1 } else { b.y0 - next[3] };
        for (words, ids) in list {
            if let Some(ink) = ink_of(glyphs, ids) {
                lines.push((k, ink, words, ids, gap.max(0.0)));
            }
        }
    }
    // A column head, claimed by the box right under it at the gap over that box.
    for &(k, words, ids) in heads {
        if let Some(ink) = ink_of(glyphs, ids) {
            lines.push((k, ink, words, ids, (ink[1] - boxes[k].y1).max(0.0)));
        }
    }
    if lines.is_empty() {
        return kept;
    }
    // Only the text fields a name may label: within the label reach of its ink.
    let near = |f: &[f32; 4]| {
        lines.iter().any(|(_, ink, _, ids, _)| {
            let size = ids.iter().map(|&i| glyphs[i].size).fold(0.0f32, f32::max);
            let reach = ticks::LABEL_REACH * size;
            f[0] < ink[2] + reach
                && f[2] > ink[0] - reach
                && f[1] < ink[3] + reach
                && f[3] > ink[1] - reach
        })
    };
    let text_fields: Vec<[f32; 4]> = fields
        .iter()
        .filter(|f| !f.mark && near(&f.b))
        .map(|f| f.b)
        .collect();
    crate::work::add(fields.len() as u64 + lines.len() as u64);
    if text_fields.is_empty() {
        return kept;
    }
    // The ink of the value in each text field, as the layout takes it from the runs in it.
    let value_ink = |f: &[f32; 4]| {
        crate::work::add(glyphs.len() as u64);
        let inside: Vec<usize> = glyphs
            .iter()
            .enumerate()
            .filter(|(_, g)| {
                let w = g.adv.unwrap_or(0.5 * g.size).max(0.0);
                let (x, y) = (g.x + 0.5 * w, g.y + 0.25 * g.size);
                !g.invisible
                    && g.len > 0
                    && !texts.of(g).trim().is_empty()
                    && x >= f[0]
                    && x <= f[2]
                    && y >= f[1]
                    && y <= f[3]
            })
            .map(|(i, _)| i)
            .collect();
        ink_of(glyphs, &inside)
    };
    let bounds = |b: [f32; 4]| Bounds {
        x0: b[0],
        y0: b[1],
        x1: b[2],
        y1: b[3],
    };
    let mut engine: Vec<EngineBox> = boxes
        .iter()
        .map(|b| EngineBox { b: *b, mark: true })
        .collect();
    engine.extend(
        crate::tables::shown_boxes(&text_fields, value_ink, rules)
            .into_iter()
            .map(|b| EngineBox {
                b: bounds(b),
                mark: false,
            }),
    );
    let pieces: Vec<Piece> = lines
        .iter()
        .map(|&(k, ink, words, ids, gap)| {
            let t = words.trim();
            Piece {
                b: bounds(ink),
                size: ids.iter().map(|&i| glyphs[i].size).fold(0.0f32, f32::max),
                bold: ids.iter().any(|&i| glyphs[i].bold),
                chars: t.chars().count(),
                words: t.split_whitespace().count(),
                colon: t.ends_with(':'),
                numeric: !t.chars().any(char::is_alphabetic),
                claim: Some((k, gap)),
                key: layoutregions::extract::pairs::fields::text_key(t),
            }
        })
        .collect();
    let (_, owner) = layoutregions::extract::pairs::fields::field_labels_owned(&engine, &pieces);
    // The line next to the box decides as a label beside it does: it goes to the box, or to
    // no field. A farther line of the name is the box's unless another field takes it: as
    // near to the box and a text field, it names no other field, and one text still names
    // one field.
    let mut first = vec![true; boxes.len()];
    for (&(k, ..), went) in lines.iter().zip(owner) {
        let next = std::mem::replace(&mut first[k], false);
        let other = matches!(went, Went::Box(o) if o != k);
        if other || (next && went == Went::Neither) {
            kept[k] = false;
        }
    }
    kept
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
) -> Vec<BoxLabel> {
    let n = input.n;
    let nest = ticks::NEST * input.body;
    let mut fills: Vec<(usize, &Fill)> = input.fills.iter().enumerate().collect();
    fills.sort_by(|a, b| a.1.b[0].total_cmp(&b.1.b[0]).then(a.0.cmp(&b.0)));
    // A box under a form field widget is the field's: the middle of one lies in the other.
    let in_widget = |b: &Bounds| {
        let (cx, cy) = ((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0);
        input.widgets.iter().any(|w| {
            let (wx, wy) = ((w[0] + w[2]) / 2.0, (w[1] + w[3]) / 2.0);
            (cx >= w[0] && cx <= w[2] && cy >= w[1] && cy <= w[3])
                || (wx >= b.x0 && wx <= b.x1 && wy >= b.y0 && wy <= b.y1)
        })
    };
    let boxes: Vec<Bounds> = input
        .boxes
        .iter()
        .filter(|b| !in_widget(b))
        .copied()
        .collect();
    // The shapes that are not straight strokes are ink of no tick shape; the straight strokes
    // are read one by one, by the shape they draw together.
    let mut marks: Vec<ticks::Ink> = input
        .shapes
        .iter()
        .enumerate()
        .filter(|(k, _)| !input.shape_strokes.get(*k).copied().unwrap_or(false))
        .map(|(_, s)| ticks::Ink {
            b: Bounds {
                x0: s[0],
                y0: s[1],
                x1: s[2],
                y1: s[3],
            },
            kind: ticks::InkKind::Other,
        })
        .collect();
    marks.extend(
        input
            .strokes
            .iter()
            .map(|l| ticks::Ink::stroke(l[0], l[1], l[2], l[3])),
    );
    let shapes = marks.len();
    marks.extend(input.tick_glyphs.iter().map(|&k| {
        ticks::Ink {
            b: glyph_ink(
                &glyphs[k],
                input
                    .tick_caps
                    .get(&(glyphs[k].x.to_bits(), glyphs[k].y.to_bits()))
                    .copied(),
            ),
            kind: ticks::InkKind::Glyph,
        }
    }));
    let glyph_marks = shapes..marks.len();
    let (mut found, short) = ticks::check_boxes(&boxes, input.body, &marks);
    // The fills of each box: a ground of any tone is the box's body, and the ink on it tells
    // the state; a dark square on a light ground ticks it, a middle gray one is ink of no tick
    // shape. A box filled dark all over is read by its set of options (see below).
    let grounds: Vec<Ground> = found
        .iter()
        .map(|t| ground_of(&t.bounds, &fills, nest))
        .collect();
    for (t, g) in found.iter_mut().zip(&grounds) {
        match g {
            Ground::Dark => {
                // The fill is the mark: a glyph in a filled box is no tick of it.
                t.marks.clear();
                t.other = false;
                t.tick = Tick::Checked;
            }
            Ground::Shaded => {
                t.other = true;
                t.tick = Tick::Unsure;
            }
            Ground::Ink if t.tick == Tick::Unchecked => t.tick = Tick::Checked,
            Ground::Ink | Ground::Light => {}
        }
    }
    // Each box by its set of options (the boxes of its size on its row or down its column). A
    // box filled dark all over is a bullet alone or in a set of filled squares only; else its
    // labels decide (see below). A square with ink of no tick shape (an icon)
    // is a box, unsure, only where its set holds a box read by a tick or by none; alone it is
    // no box and stays as drawn.
    let bounds: Vec<Bounds> = found.iter().map(|t| t.bounds).collect();
    let sets = ticks::option_sets(&bounds, input.body);
    let mut size: std::collections::HashMap<usize, usize> = Default::default();
    let mut proven: std::collections::HashMap<usize, usize> = Default::default();
    for ((t, g), set) in found.iter().zip(&grounds).zip(&sets) {
        *size.entry(*set).or_default() += 1;
        if !t.other && *g != Ground::Dark {
            *proven.entry(*set).or_default() += 1;
        }
    }
    let mut keep = Vec::with_capacity(found.len());
    for ((t, g), set) in found.iter().zip(&grounds).zip(&sets) {
        let others = proven.get(set).copied().unwrap_or(0) > 0;
        if *g == Ground::Dark {
            // A filled square alone is a bullet; in a set it is read with its labels (below).
            keep.push(size[set] > 1 && others);
        } else if t.other {
            keep.push(others);
        } else {
            keep.push(true);
        }
    }
    fn kept<T>(v: &mut Vec<T>, keep: &[bool]) {
        let mut k = 0;
        v.retain(|_| {
            k += 1;
            keep[k - 1]
        });
    }
    let mut sets = sets;
    let mut dark: Vec<bool> = grounds.iter().map(|g| *g == Ground::Dark).collect();
    kept(&mut found, &keep);
    kept(&mut sets, &keep);
    kept(&mut dark, &keep);
    if short {
        notes.push(Note::Limit(format!(
            "check boxes on page {n} past the first {} are not read as check boxes: the page \
             draws more boxes for a mark than are looked at",
            ticks::MAX_TICK_BOXES
        )));
    }
    // The boxes of the form's check boxes, with the state the form gives them.
    for (b, on, _) in input.known {
        found.push(ticks::TickBox {
            bounds: *b,
            tick: match on {
                Some(true) => Tick::Checked,
                Some(false) => Tick::Unchecked,
                None => Tick::Unsure,
            },
            marks: Vec::new(),
            other: false,
        });
        sets.push(usize::MAX);
        dark.push(false);
    }
    let known = |b: &Bounds| input.known.iter().any(|(k, _, _)| k == b);
    if found.is_empty() {
        return Vec::new();
    }
    if input.strokes_cut {
        notes.push(Note::Limit(format!(
            "the {} check boxes on page {n} are not read: the page draws more than {} straight \
             strokes, and the strokes that tick a box may be among those not looked at",
            found.len(),
            MAX_STROKES
        )));
        return Vec::new();
    }
    if !input.upright {
        notes.push(Note::Unsupported(format!(
            "the {} check boxes on page {n} are not read: the text of the page is not set \
             upright",
            found.len()
        )));
        return Vec::new();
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
    // The labels of boxes: beside them, as heads of a grid, or over or under each box of a
    // row or an even column of options that no drawn line meets (see
    // [`ticks::labels_over_or_under`]).
    let label = |bounds: &[Bounds]| {
        let (mut sides, mut heads) = ticks::labels_and_heads(bounds, &ink, input.body);
        if sides.iter().any(|s| s.0 == Label::None) {
            let touched = ticks::touched(bounds, input.strokes, input.body);
            ticks::labels_over_or_under(bounds, &ink, input.body, &mut sides, &mut heads, &touched);
        }
        // The name of each box of a grid (the head of its column) and of each box named over or
        // under it (see [`stacked`]). A set of options whose name of one box is unsure has no
        // names: its boxes fall back to no label, with the note.
        let reach = ticks::LABEL_REACH * input.body;
        let mut names: Vec<Option<String>> = Vec::with_capacity(bounds.len());
        let mut unsure: std::collections::HashSet<usize> = Default::default();
        let sets = ticks::option_sets(bounds, input.body);
        // The lines of the name of each box, and the head line alone of a box of a grid.
        let mut lines = vec![0usize; bounds.len()];
        let mut firsts: Vec<Option<String>> = vec![None; bounds.len()];
        // The lines of the name over or under each box, with their glyphs.
        let mut parts: Vec<Vec<(String, Vec<usize>)>> = vec![Vec::new(); bounds.len()];
        // The glyphs of the column head of each box of a grid.
        let mut head_ids: Vec<Vec<usize>> = vec![Vec::new(); bounds.len()];
        for (k, ((side, head), t)) in sides.iter().zip(&heads).zip(bounds).enumerate() {
            let b = t;
            // The name may reach to the next box of the row on each side, not over it (forms
            // set it from the box's left edge, often wider than the box). Where no box stands
            // on a side, it may reach as far as the gap to the box on the other side (the
            // pitch of the row), and at least the label reach.
            let row = |o: &&Bounds| o.y0.max(b.y0) < o.y1.min(b.y1);
            let left = bounds
                .iter()
                .filter(|o| row(o) && o.x1 <= b.x0)
                .map(|o| o.x1)
                .fold(None, |m: Option<f32>, x| Some(m.map_or(x, |m| m.max(x))));
            let right = bounds
                .iter()
                .filter(|o| row(o) && o.x0 >= b.x1)
                .map(|o| o.x0)
                .fold(None, |m: Option<f32>, x| Some(m.map_or(x, |m| m.min(x))));
            let lo = left.unwrap_or(b.x0 - right.map_or(reach, |r| (r - b.x1).max(reach)));
            let hi = right.unwrap_or(b.x1 + left.map_or(reach, |l| (b.x0 - l).max(reach)));
            let name = match (side.0, head) {
                // The head of a column within the label reach of the box, with the lines over
                // it that continue it; when a line over it is unsure, the head alone.
                (Label::Heads, Some(h)) => stacked(
                    glyphs,
                    &texts,
                    &line_of,
                    band,
                    glyph_of[*h],
                    ((b.x0 - reach, b.x1 + reach), (lo, hi)),
                    b,
                    true,
                    reach,
                )
                .map(|s| {
                    lines[k] = if s.whole.is_some() { s.lines } else { 1 };
                    let whole = s.whole.unwrap_or_else(|| s.first.clone());
                    firsts[k] = Some(s.first);
                    head_ids[k] = s.near;
                    whole
                }),
                (Label::Over | Label::Under, Some(h)) => {
                    let name = stacked(
                        glyphs,
                        &texts,
                        &line_of,
                        band,
                        glyph_of[*h],
                        ((lo, hi), (lo, hi)),
                        b,
                        side.0 == Label::Over,
                        reach,
                    )
                    .and_then(|s| {
                        lines[k] = s.lines;
                        parts[k] = s.parts;
                        s.whole
                    });
                    if name.is_none() {
                        unsure.insert(sets[k]);
                    }
                    name
                }
                _ => None,
            };
            names.push(name);
        }
        // The names of one set have as many lines each: a set whose names differ in their
        // lines may have taken a title or a value over one box as a line of its name. Its
        // names over or under are unsure, and its heads are read by their head line alone.
        let mut counts: std::collections::HashMap<(usize, bool), (usize, usize)> =
            Default::default();
        for (k, set) in sets.iter().enumerate() {
            if lines[k] > 0 {
                let c = counts
                    .entry((*set, sides[k].0 == Label::Heads))
                    .or_insert((lines[k], lines[k]));
                *c = (c.0.min(lines[k]), c.1.max(lines[k]));
            }
        }
        for (k, set) in sets.iter().enumerate() {
            let heads_set = sides[k].0 == Label::Heads;
            let mixed = counts.get(&(*set, heads_set)).is_some_and(|c| c.0 != c.1);
            if mixed && heads_set {
                names[k] = firsts[k].take();
            } else if mixed {
                unsure.insert(*set);
            }
        }
        for (k, set) in sets.iter().enumerate() {
            if unsure.contains(set) && matches!(sides[k].0, Label::Over | Label::Under) {
                sides[k].0 = Label::None;
                heads[k] = None;
                names[k] = None;
                parts[k].clear();
            }
        }
        let parts: Vec<_> = parts.into_iter().zip(head_ids).collect();
        (sides, names, parts)
    };
    let (mut sides, mut names, mut parts) =
        label(&found.iter().map(|t| t.bounds).collect::<Vec<_>>());
    // A filled square is a ticked box only in a set of options: its set stands on one row, or
    // down one column at an even pitch (see [`ticks::aligned`]), each box of it has a label or
    // heads, and it holds an empty box for each filled one at least. Else the filled squares
    // are bullets (a list beside one box of their size), no boxes; the labels are read again
    // without them. Down a column a filled box is ticked only under an empty box of its set
    // (see [`ticks::fill_ticks`]); above every empty box it is unsure: bullets set over the
    // options at their pitch look the same as the first options filled in.
    if dark.iter().any(|d| *d) {
        let mut members: std::collections::HashMap<usize, Vec<usize>> = Default::default();
        for (k, set) in sets.iter().enumerate() {
            members.entry(*set).or_default().push(k);
        }
        let empty_box = |k: usize| !dark[k] && !found[k].other && found[k].tick == Tick::Unchecked;
        let options = |list: &Vec<usize>| {
            let bounds: Vec<Bounds> = list.iter().map(|&k| found[k].bounds).collect();
            let filled = list.iter().filter(|&&k| dark[k]).count();
            let empty = list.iter().filter(|&&k| empty_box(k)).count();
            empty >= filled.max(1)
                && list.iter().all(|&k| sides[k].0 != Label::None)
                && ticks::aligned(&bounds, input.body)
        };
        let mut unsure: Vec<usize> = Vec::new();
        for list in members.values() {
            if list.iter().any(|&k| dark[k]) && options(list) {
                let bounds: Vec<Bounds> = list.iter().map(|&k| found[k].bounds).collect();
                let empty: Vec<bool> = list.iter().map(|&k| empty_box(k)).collect();
                let may = ticks::fill_ticks(&bounds, &empty);
                unsure.extend(
                    list.iter()
                        .zip(may)
                        .filter(|(k, may)| dark[**k] && !may)
                        .map(|(k, _)| *k),
                );
            }
        }
        let bullets: std::collections::HashSet<usize> = members
            .values()
            .filter(|list| list.iter().any(|&k| dark[k]) && !options(list))
            .flatten()
            .copied()
            .filter(|&k| dark[k])
            .collect();
        for k in unsure {
            found[k].tick = Tick::Unsure;
        }
        if !bullets.is_empty() {
            let mut k = 0;
            found.retain(|_| {
                k += 1;
                !bullets.contains(&(k - 1))
            });
            if found.is_empty() {
                return Vec::new();
            }
            (sides, names, parts) = label(&found.iter().map(|t| t.bounds).collect::<Vec<_>>());
        }
    }
    // An empty square without a label is weak evidence of a check box: it may be an ornament,
    // a corner mark or a cell of a drawing. On a page where no box is ticked and no box has a
    // label, such squares are left as drawn: there is no choice on the page to read. Where
    // another box is ticked or labelled, the page is a form of choices and they are written.
    let choices = found
        .iter()
        .zip(&sides)
        .any(|(t, s)| t.tick != Tick::Unchecked || s.0 != Label::None);
    // A square left out is said in a note when a text stands within the label reach of it on
    // any side, so that a form whose labels are not read loses its boxes with a reason. It is
    // not said when a drawn line ends in the square or runs through it, as the line of a
    // chart's series meets its markers (their names under them are no labels), nor when no
    // text stands near it (an ornament, a corner mark): a note about check boxes on a page
    // that shows none would only be noise.
    let said: Vec<bool> = if choices {
        Vec::new()
    } else {
        let bounds: Vec<Bounds> = found.iter().map(|t| t.bounds).collect();
        let touched = ticks::touched(&bounds, input.strokes, input.body);
        ticks::text_near(&bounds, &ink, input.body)
            .into_iter()
            .zip(touched)
            .map(|(near, touched)| near && !touched)
            .collect()
    };
    drop(ink);
    let before = found.len();
    let mut left = 0;
    let (found, (sides, named)): (Vec<_>, (Vec<_>, Vec<_>)) = found
        .into_iter()
        .zip(sides.into_iter().zip(names.into_iter().zip(parts)))
        .enumerate()
        .filter(|(k, (t, (s, _)))| {
            let keep =
                choices || t.tick != Tick::Unchecked || s.0 != Label::None || known(&t.bounds);
            if !keep && said.get(*k).copied().unwrap_or(false) {
                left += 1;
            }
            keep
        })
        .map(|(_, x)| x)
        .unzip();
    if found.len() < before && left > 0 {
        notes.push(Note::Uncertain(if left == 1 {
            format!(
                "an empty square on page {n} is not read as a check box: no label beside it \
                 and no mark in any box of the page"
            )
        } else {
            format!(
                "{left} empty squares on page {n} are not read as check boxes: no label beside \
                 them and no mark in any box of the page"
            )
        }));
    }
    if found.is_empty() {
        return Vec::new();
    }
    let unlabelled = sides.iter().filter(|s| s.0 == Label::None).count();
    // The boxes the page draws, not the form's: a form's check box that is off is read.
    let drawn = found.iter().filter(|t| !known(&t.bounds)).count();
    let empty = drawn > 0
        && found
            .iter()
            .filter(|t| !known(&t.bounds))
            .all(|t| t.tick == Tick::Unchecked);
    // The glyph of each box, with the place in the drawing it goes to. A box with its label
    // beside it stands at the label's edge without a width of its own (right before the label's
    // first glyph, or right after the last one when the label stands left of it), so it is
    // read with its label and the runs keep the bounds they have without it: a table of
    // options keeps its columns. A box of a grid of options (row and column heads) is the
    // content of its cell: it stands where it is drawn, as wide as it is, so the grid keeps a
    // column for it. Any other box stands at its left edge without a width, on the baseline of
    // the text of its line when there is one: a run as wide as the box would join or part the
    // runs of its line where the drawing does not (a value set beside it in a data layer).
    // The label of each form box beside it, for the form's list of fields: a text with
    // letters (a number or a sign beside a box is no name of it).
    let (mut names, parts): (Vec<_>, Vec<_>) = named.into_iter().unzip();
    let (parts, head_ids): (Vec<_>, Vec<_>) = parts.into_iter().unzip();
    // The box right under each column head of a grid, the nearest of the boxes it names: it
    // claims the head for them all.
    let claimant: Vec<Option<usize>> = {
        let gap_of = |o: usize| ink_of(glyphs, &head_ids[o]).map(|i| i[1] - found[o].bounds.y1);
        let mut first: std::collections::HashMap<usize, usize> = Default::default();
        for k in (0..found.len()).filter(|&k| sides[k].0 == Label::Heads) {
            let Some(&h) = head_ids[k].first() else {
                continue;
            };
            let at = first.entry(h).or_insert(k);
            if gap_of(k).zip(gap_of(*at)).is_some_and(|(g, best)| g < best) {
                *at = k;
            }
        }
        (0..found.len())
            .map(|k| {
                let h = head_ids[k].first()?;
                (sides[k].0 == Label::Heads)
                    .then(|| first.get(h).copied())
                    .flatten()
            })
            .collect()
    };
    let mut labels: Vec<BoxLabel> = Vec::new();
    // The glyphs of the names the boxes keep, taken out of the page's glyphs below.
    let mut gone = vec![false; glyphs.len()];
    {
        let texts = Texts { text, actuals };
        // A name over or under a box that a text field shows nearer, or as near, is no name
        // of the box (one text names one field).
        let heads: Vec<(usize, &str, &[usize])> = (0..found.len())
            .filter(|&k| claimant[k] == Some(k))
            .filter_map(|k| Some((k, names[k].as_deref()?, head_ids[k].as_slice())))
            .collect();
        let mut kept = names_kept(
            glyphs,
            &texts,
            &found.iter().map(|t| t.bounds).collect::<Vec<_>>(),
            &sides.iter().map(|s| s.0).collect::<Vec<_>>(),
            &parts,
            &heads,
            input.fields,
            input.rules,
        );
        // A column head a text field takes names no box of its column.
        for k in 0..found.len() {
            if let Some(c) = claimant[k] {
                kept[k] = kept[c];
            }
        }
        for (k, ((t, (side, near)), name)) in found.iter().zip(&sides).zip(&names).enumerate() {
            // A box the page only draws has no field, but its claim keeps its text from a
            // text field all the same.
            let field = input
                .known
                .iter()
                .find(|(k, _, _)| *k == t.bounds)
                .and_then(|k| k.2);
            let b = t.bounds;
            let (words, claim) = match (side, near) {
                // The head of a column is claimed by the box right under it, the nearest of
                // its column: a text field as near or nearer takes it from them all.
                (Label::Heads, _) => {
                    let claim = ink_of(glyphs, &head_ids[k])
                        .filter(|_| claimant[k] == Some(k))
                        .map(|ink| (ink, (ink[1] - b.y1).max(0.0)));
                    (name.clone(), claim)
                }
                (Label::Right | Label::Left, Some(k)) => {
                    let right = *side == Label::Right;
                    let (w, ink) = label_words(glyphs, &texts, glyph_of[*k], right, &found);
                    let gap = if right { ink[0] - b.x1 } else { b.x0 - ink[2] };
                    (Some(w), Some((ink, gap.max(0.0))))
                }
                // A name the box keeps is written with it alone (see below); one it loses
                // stays where the page prints it, claimed for the layout's weighing.
                (Label::Over | Label::Under, _) => {
                    let ids: Vec<usize> = parts[k].iter().flat_map(|p| p.1.clone()).collect();
                    let next = parts[k].first().and_then(|p| ink_of(glyphs, &p.1));
                    let claim = match (kept[k], ink_of(glyphs, &ids), next) {
                        (false, Some(ink), Some(next)) => {
                            let gap = if *side == Label::Over {
                                next[1] - b.y1
                            } else {
                                b.y0 - next[3]
                            };
                            Some((ink, gap.max(0.0)))
                        }
                        _ => None,
                    };
                    (name.clone(), claim)
                }
                _ => (None, None),
            };
            if let Some(w) = words.filter(|w| w.chars().any(char::is_alphabetic))
                && (field.is_some() || claim.is_some())
            {
                labels.push(BoxLabel {
                    field,
                    words: w,
                    claim: claim.map(|(ink, gap)| (ink, gap, [b.x0, b.y0, b.x1, b.y1])),
                    lost: !kept[k],
                });
            }
        }
        // A box that keeps its name over or under it writes it after its state: the page's
        // print of the name is no text and no ink of its own, as a glyph that ticks a box is
        // not. A box that loses it is written alone, and the page's print stays.
        for (k, list) in parts.iter().enumerate() {
            if kept[k] {
                for &i in list.iter().flat_map(|p| &p.1) {
                    gone[i] = true;
                }
            } else {
                names[k] = None;
            }
        }
    }
    let mut added: Vec<(usize, Gl)> = Vec::new();
    for ((t, (side, near)), name) in found.iter().zip(&sides).zip(names) {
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
        text.push(placeholder(t.tick, *side != Label::None));
        if let Some(name) = name {
            text.push(' ');
            text.push_str(&name);
        }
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
    // The glyphs of the names kept go, and each place moves back by those gone before it.
    if gone.iter().any(|g| *g) {
        let mut before = Vec::with_capacity(gone.len() + 1);
        let mut n = 0;
        for g in &gone {
            before.push(n);
            n += usize::from(*g);
        }
        before.push(n);
        for a in &mut added {
            a.0 -= before[a.0.min(gone.len())];
        }
        let mut k = 0;
        glyphs.retain(|_| {
            k += 1;
            !gone.get(k - 1).copied().unwrap_or(false)
        });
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
        let count = drawn;
        let what = if count == 1 {
            "a check box".to_string()
        } else {
            format!("{count} check boxes")
        };
        // The page's form fields are read: the note names them only on a page without any.
        let other = if input.known.is_empty() {
            "a filled box, a stamp, a form field"
        } else {
            "a filled box, a stamp"
        };
        notes.push(Note::Uncertain(format!(
            "page {n} draws {what} and no mark in any: a choice marked in another way ({other}) \
             is not read"
        )));
    }
    labels
}

/// The words of the label of a box that starts at glyph `k` (`right`: the label is right of
/// the box and starts there; else it is left of it and ends there): the glyphs of its line
/// that follow each other within [`ticks::WORD_GAP`] of their size, up to another box of
/// `boxes`, and the ink of those glyphs.
fn label_words(
    glyphs: &[Gl],
    texts: &Texts<'_>,
    k: usize,
    right: bool,
    boxes: &[ticks::TickBox],
) -> (String, [f32; 4]) {
    let Some(first) = glyphs.get(k) else {
        return (String::new(), [0.0; 4]);
    };
    let end = |g: &Gl| g.x + g.adv.unwrap_or(0.5 * g.size).max(0.0);
    let mut line: Vec<&Gl> = glyphs
        .iter()
        .filter(|g| {
            !g.invisible && g.dy == 0.0 && (g.y - first.y).abs() <= 0.2 * first.size.max(g.size)
        })
        .collect();
    line.sort_by(|a, b| a.x.total_cmp(&b.x));
    let at = line
        .iter()
        .position(|g| std::ptr::eq(*g, first))
        .unwrap_or(0);
    let gap = ticks::WORD_GAP * first.size;
    let stops = |x0: f32, x1: f32| {
        boxes.iter().any(|b| {
            b.bounds.x0 < x1.max(x0)
                && b.bounds.x1 > x0.min(x1)
                && b.bounds.y1 > first.y
                && b.bounds.y0 < first.y + first.size
        })
    };
    let mut ids = vec![at];
    if right {
        let mut x = end(first);
        for (o, g) in line.iter().enumerate().skip(at + 1) {
            if g.x > x + gap || stops(x, g.x) {
                break;
            }
            x = x.max(end(g));
            ids.push(o);
        }
    } else {
        let mut x = first.x;
        for o in (0..at).rev() {
            let g = line[o];
            if end(g) < x - gap || stops(end(g), x) {
                break;
            }
            x = x.min(g.x);
            ids.insert(0, o);
        }
    }
    let all: String = ids.iter().map(|&o| texts.of(line[o])).collect();
    let ink = ids
        .iter()
        .map(|&o| {
            let g = line[o];
            [g.x, g.y - 0.2 * g.size, end(g), g.y + CAP * g.size]
        })
        .reduce(|a, b| {
            [
                a[0].min(b[0]),
                a[1].min(b[1]),
                a[2].max(b[2]),
                a[3].max(b[3]),
            ]
        })
        .unwrap_or([first.x, first.y, first.x, first.y]);
    (all.split_whitespace().collect::<Vec<_>>().join(" "), ink)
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

    /// Black is 1, white and see-through 0, a middle gray about a half.
    #[test]
    fn darkness_on_white_paper() {
        assert_eq!(darkness([0, 0, 0, 255]), 1.0);
        assert_eq!(darkness([255, 255, 255, 255]), 0.0);
        assert_eq!(darkness([0, 0, 0, 0]), 0.0);
        assert!((darkness([128, 128, 128, 255]) - 0.498).abs() < 0.01);
    }

    /// [`SQUARISH`] both ways.
    #[test]
    fn only_about_square_fills_are_kept() {
        assert!(squarish([0.0, 0.0, 19.9, 10.0]));
        assert!(!squarish([0.0, 0.0, 20.1, 10.0]));
    }

    /// A cross, a slash and a check mark are straight strokes; a triangle, a box and a curve
    /// are not.
    #[test]
    fn straight_strokes_are_open_lines() {
        let path = |s: &str| kurbo::BezPath::from_svg(s).expect("path");
        assert!(straight_strokes(&path("M1 1 L7 7 M1 7 L7 1")));
        assert!(straight_strokes(&path("M1 1 L7 7 Z")));
        assert!(straight_strokes(&path("M1 4 L3 1 L7 7")));
        assert!(!straight_strokes(&path("M1 1 L7 1 L4 7 Z")));
        assert!(!straight_strokes(&path("M1 4 C1 8 7 8 7 4")));
    }

    /// The ground of an 8 point box at 9 points (nest 2.25) by its fills, in drawing order.
    fn ground(fills: &[([f32; 4], f32)]) -> Ground {
        let fills: Vec<Fill> = fills.iter().map(|&(b, dark)| Fill { b, dark }).collect();
        let mut list: Vec<(usize, &Fill)> = fills.iter().enumerate().collect();
        list.sort_by(|a, b| a.1.b[0].total_cmp(&b.1.b[0]).then(a.0.cmp(&b.0)));
        let b = Bounds {
            x0: 100.0,
            y0: 100.0,
            x1: 108.0,
            y1: 108.0,
        };
        ground_of(&b, &list, 2.25)
    }

    /// [`DARK`] both ways for the box's own fill, a fill painted over, [`LIGHT`] and [`DARK`]
    /// both ways for a square in the box, and [`COVER`] both ways for it.
    #[test]
    fn the_fills_of_a_box_say_its_ground() {
        let own = [100.0, 100.0, 108.0, 108.0];
        assert_eq!(ground(&[]), Ground::Light);
        // The box's own fill short of DARK is its body in any tone.
        assert_eq!(ground(&[(own, 0.24)]), Ground::Light);
        assert_eq!(ground(&[(own, 0.26)]), Ground::Light);
        assert_eq!(ground(&[(own, 0.79)]), Ground::Light);
        assert_eq!(ground(&[(own, 0.81)]), Ground::Dark);
        // Black under white, half a point inside: the white is painted over it.
        let inner = [100.5, 100.5, 107.5, 107.5];
        assert_eq!(ground(&[(own, 1.0), (inner, 0.0)]), Ground::Light);
        // A black square in the box over 0.49 of it is ink; over 0.51 of it, the box's ground
        // (it is no square drawn on the box, the box is filled).
        let square = |side: f32| {
            let o = 104.0 - side / 2.0;
            [o, o, o + side, o + side]
        };
        let side = |share: f32| (share * 64.0f32).sqrt();
        assert_eq!(
            ground(&[(own, 0.0), (square(side(0.49)), 1.0)]),
            Ground::Ink
        );
        assert_eq!(
            ground(&[(own, 0.0), (square(side(0.51)), 1.0)]),
            Ground::Dark
        );
        // A gray square in it: a middle tone, between LIGHT and DARK both ways.
        assert_eq!(ground(&[(own, 0.0), (square(3.0), 0.5)]), Ground::Shaded);
        assert_eq!(ground(&[(own, 0.0), (square(3.0), 0.24)]), Ground::Light);
        assert_eq!(ground(&[(own, 0.0), (square(3.0), 0.26)]), Ground::Shaded);
        assert_eq!(ground(&[(own, 0.0), (square(3.0), 0.79)]), Ground::Shaded);
        assert_eq!(ground(&[(own, 0.0), (square(3.0), 0.81)]), Ground::Ink);
        // Drawn before the box's white ground, it is painted over.
        assert_eq!(ground(&[(square(3.0), 1.0), (own, 0.0)]), Ground::Light);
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
