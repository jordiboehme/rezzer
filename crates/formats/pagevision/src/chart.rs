// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Tells a chart with arrows from a map, a plan or a photo by its ink: labelled boxes joined by
//! lines that have a head at one end.
//!
//! The model gives every line between two boxes a direction. So the directions must be on the
//! page: boxes joined by plain lines (roads, pipes, an org chart) are not a chart here.
//!
//! All sizes follow the stroke width or the text of the drawing.

use std::collections::BTreeMap;

use crate::ink::{Gray, Mask, components, dark_mask, label4};
use crate::prepare::CROP_MARGIN;
use crate::rules::Rect;

/// Text ink may stick out of its line box by this share of the line height: the detector cuts
/// some boxes a little tight.
const TEXT_MARGIN: f64 = 0.1;
/// A label lies in a closed area when this share of its line box does. The rest is for a line box
/// that reaches over the wall.
const LABEL_INSIDE: f64 = 0.9;
/// An end of a line is this many strokes long. A head has 3 to 7, and most of the end must be the
/// plain line behind it.
const END: usize = 12;
/// A head is at least this many times as wide as its line. A drawn head has three times or more,
/// a plain end is as wide as its line.
const HEAD_WIDTH: usize = 2;
/// The arrows are more than this share of the ink outside the boxes. In a map with a few arrows
/// the rest is roads and coasts.
const ARROW_INK: f64 = 0.5;

/// What [`evidence`] finds in a drawing.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Evidence {
    /// Pieces of ink that touch two labelled boxes or more.
    pub joins: usize,
    /// Those with a head at some of their ends, but not at all.
    pub arrows: usize,
    /// The share of the joins in the ink outside the boxes and the text.
    pub join_ink: f64,
    /// The pixels looked at in text lines and around boxes: the work that depends on the page and
    /// not only on its size.
    pub steps: usize,
}

impl Evidence {
    /// Whether the drawing is a chart with arrows. Every join must be an arrow, because each
    /// other one gets a direction that is not on the page. One join is not enough: the streets of
    /// a map are often one piece.
    pub fn is_chart(&self) -> bool {
        self.joins >= 2 && self.arrows == self.joins && self.join_ink > ARROW_INK
    }
}

/// Looks for boxes and arrows in the part `area` of the page. `lines` are the text lines of the
/// page.
pub fn evidence(gray: &Gray, area: Rect, lines: &[Rect]) -> Evidence {
    let mut ink = cut_out(gray, area);
    let mut found = Evidence::default();
    found.steps += remove_text(&mut ink, lines);
    let stroke = stroke_width(&ink);
    if stroke == 0 {
        return found;
    }
    let w = ink.width as usize;
    let (mut node, steps) = boxes(&ink, lines);
    found.steps += steps;
    // A box takes its wall. Twice the stroke width also covers a slanted or a heavy wall.
    grow(&mut node, w, 2 * stroke + 1, |i| ink.bits[i], |_, _, _| ());
    let mut rest = ink.clone();
    for (on, n) in rest.bits.iter_mut().zip(&node) {
        *on &= *n == 0;
    }
    let (label, pieces) = components(&rest, 0);
    // An arrow may end one stroke width short of its box.
    grow(&mut node, w, stroke, |i| !ink.bits[i], |_, _, _| ());
    // For each piece and each box it touches: its width at each step away from the box.
    let mut ends: BTreeMap<u32, BTreeMap<u32, Vec<usize>>> = BTreeMap::new();
    let on = |i: usize| label[i] > 0;
    grow(&mut node, w, END * stroke, on, |i, n, step| {
        let boxes = ends.entry(label[i]).or_default();
        boxes.entry(n).or_insert_with(|| vec![0; END * stroke])[step] += 1;
        found.steps += 1;
    });
    ends.retain(|_, boxes| boxes.len() >= 2);
    let mut joining = 0;
    for (piece, boxes) in &ends {
        let heads = boxes.values().filter(|v| has_head(v, stroke)).count();
        found.arrows += usize::from(heads > 0 && heads < boxes.len());
        joining += pieces[*piece as usize - 1].pixels as usize;
    }
    found.joins = ends.len();
    let all: usize = pieces.iter().map(|c| c.pixels as usize).sum();
    found.join_ink = joining as f64 / all.max(1) as f64;
    found
}

/// Whether the end of a line starts with a head: from the box on it is wider than the line, up to
/// [`HEAD_WIDTH`] times. A valve or a tick on the line has plain line before it.
fn has_head(widths: &[usize], stroke: usize) -> bool {
    // The first steps go along the wall of the box.
    let widths = &widths[stroke..];
    let mut sorted: Vec<usize> = widths.iter().copied().filter(|v| *v > 0).collect();
    sorted.sort_unstable();
    // The lower quarter is still the line when a big head fills more than half of the end.
    let Some(&line) = sorted.get(sorted.len() / 4) else {
        return false;
    };
    widths
        .iter()
        .take_while(|v| **v > line)
        .any(|v| *v >= HEAD_WIDTH * line)
}

/// The ink of the page without all that lies outside `area`. The model cuts some boxes a little
/// tight, so [`CROP_MARGIN`] is added. The outermost pixels are paper, so the paper outside is one
/// area.
fn cut_out(gray: &Gray, area: Rect) -> Mask {
    let mut ink = dark_mask(gray);
    let margin = f64::from(CROP_MARGIN);
    let (w, h) = (ink.width as usize, ink.height as usize);
    for (i, on) in ink.bits.iter_mut().enumerate() {
        let (x, y) = (i % w, i / w);
        let inner = x > 0 && y > 0 && x + 1 < w && y + 1 < h;
        let (x, y) = (x as f64, y as f64);
        *on &= inner
            && x >= area[0] - margin
            && y >= area[1] - margin
            && x < area[2] + margin
            && y < area[3] + margin;
    }
    ink
}

/// The pixels of a box on a page.
fn pixels(r: Rect, page: &Mask) -> impl Iterator<Item = usize> + use<> {
    let [x0, y0, x1, y1] = r.map(|v| v.max(0.) as usize);
    let (w, h) = (page.width as usize, page.height as usize);
    (y0..y1.min(h)).flat_map(move |y| (x0..x1.min(w)).map(move |x| y * w + x))
}

/// Removes the pieces of ink that lie in a text line. Returns the pixels looked at.
fn remove_text(ink: &mut Mask, lines: &[Rect]) -> usize {
    let (label, pieces) = components(ink, 0);
    let mut steps = 0;
    for l in lines {
        // The short side, so a turned line has the height of its letters.
        let m = TEXT_MARGIN * (l[2] - l[0]).min(l[3] - l[1]);
        let [x0, y0, x1, y1] = [l[0] - m, l[1] - m, l[2] + m, l[3] + m];
        for i in pixels([x0, y0, x1, y1], ink) {
            steps += 1;
            if label[i] > 0 {
                let c = &pieces[label[i] as usize - 1];
                ink.bits[i] &= f64::from(c.x0) < x0
                    || f64::from(c.y0) < y0
                    || f64::from(c.x1) > x1
                    || f64::from(c.y1) > y1;
            }
        }
    }
    steps
}

/// The usual stroke width: the median over the ink of the shorter one of its row and its column
/// of ink. 0 without ink.
fn stroke_width(ink: &Mask) -> usize {
    let (w, h) = (ink.width as usize, ink.height as usize);
    let mut widths = vec![usize::MAX; w * h];
    for (lines, length, across, along) in [(h, w, w, 1), (w, h, 1, w)] {
        for line in 0..lines {
            let mut start = 0;
            // The last pixel of each row and column is paper ([`cut_out`]).
            for i in 0..length {
                if ink.bits[line * across + i * along] {
                    continue;
                }
                for k in start..i {
                    let v = &mut widths[line * across + k * along];
                    *v = (*v).min(i - start);
                }
                start = i + 1;
            }
        }
    }
    widths.retain(|v| *v < usize::MAX);
    if widths.is_empty() {
        return 0;
    }
    let middle = widths.len() / 2;
    *widths.select_nth_unstable(middle).1
}

/// The closed areas that hold a label, as a number for each pixel (0 elsewhere), and the pixels
/// looked at in the labels.
fn boxes(ink: &Mask, labels: &[Rect]) -> (Vec<u32>, usize) {
    let mut paper = ink.clone();
    paper.bits.iter_mut().for_each(|b| *b = !*b);
    let (mut area, n) = label4(&paper);
    let outside = area[0];
    let mut is_box = vec![false; n as usize + 1];
    let mut steps = 0;
    for l in labels {
        let mut inside: Vec<u32> = pixels(*l, ink).map(|i| area[i]).collect();
        steps += inside.len();
        // An area that holds most of the pixels is also the middle one of the sorted list.
        inside.sort_unstable();
        let Some(&home) = inside.get(inside.len() / 2) else {
            continue;
        };
        let share = inside.iter().filter(|a| **a == home).count() as f64 / inside.len() as f64;
        is_box[home as usize] |= home != 0 && home != outside && share >= LABEL_INSIDE;
    }
    for a in &mut area {
        *a *= u32::from(is_box[*a as usize]);
    }
    (area, steps)
}

/// Spreads the box numbers `steps` pixels over the pixels that `open` lets through, and gives
/// `reached` each new pixel with its box and its step. No pixel is reached twice.
fn grow(
    node: &mut [u32],
    w: usize,
    steps: usize,
    open: impl Fn(usize) -> bool,
    mut reached: impl FnMut(usize, u32, usize),
) {
    let mut front: Vec<usize> = (0..node.len()).filter(|&i| node[i] > 0).collect();
    for step in 0..steps {
        let mut next = Vec::new();
        for i in front {
            let (x, y) = (i % w, i / w);
            if x == 0 || y == 0 || x + 1 == w || i + w >= node.len() {
                continue;
            }
            for j in [i - 1, i + 1, i - w, i + w] {
                if node[j] == 0 && open(j) {
                    node[j] = node[i];
                    reached(j, node[i], step);
                    next.push(j);
                }
            }
        }
        front = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A drawing in the making: a white page, its ink and its text lines.
    struct Page {
        gray: Gray,
        lines: Vec<Rect>,
    }

    const W: usize = 1000;
    const AREA: Rect = [0., 0., 1000., 700.];
    /// The first pixel of the walls of the first box.
    const LEFT: f64 = 80.;

    /// What stands at an end of a line.
    #[derive(Clone, Copy)]
    enum End {
        Plain,
        /// A head of this full width and length, this far from the box.
        Head(usize, usize, usize),
    }
    use End::{Head, Plain};
    const HEAD: End = Head(14, 14, 0);

    impl Page {
        /// Four labelled boxes in a row, `ends` at the lines between them.
        fn chain(ends: [[End; 2]; 3]) -> Self {
            let data = vec![255; W * 700];
            let gray = Gray {
                width: W as u32,
                height: 700,
                data,
            };
            let mut p = Self {
                gray,
                lines: Vec::new(),
            };
            for k in 0..4 {
                let x = 80 + 240 * k;
                p.fill([x, 160, x + 100, 240]);
                p.paint([x + 4, 164, x + 96, 236], 255);
                // Three loose letters.
                for letter in 0..3 {
                    let x = x + 22 + 20 * letter;
                    p.fill([x, 190, x + 4, 210]);
                    p.fill([x, 190, x + 14, 194]);
                }
                let x = x as f64;
                p.lines.push([x + 20., 188., x + 80., 212.]);
            }
            for (k, [a, b]) in ends.into_iter().enumerate() {
                let (x0, x1) = (180 + 240 * k, 320 + 240 * k);
                p.fill([x0, 198, x1, 202]);
                p.end(a, x0, |x, d| x + d);
                p.end(b, x1 - 1, |x, d| x - d);
            }
            p
        }

        fn end(&mut self, end: End, at: usize, step: fn(usize, usize) -> usize) {
            if let Head(width, length, off) = end {
                for d in 0..length {
                    let (x, half) = (step(at, off + d), (width * (d + 1) / length).div_ceil(2));
                    self.fill([x, 200 - half, x + 1, 200 + half]);
                }
            }
        }

        fn fill(&mut self, r: [usize; 4]) {
            self.paint(r, 0);
        }

        fn paint(&mut self, [x0, y0, x1, y1]: [usize; 4], value: u8) {
            for y in y0..y1 {
                self.gray.data[y * W + x0..y * W + x1].fill(value);
            }
        }

        fn evidence(&self) -> Evidence {
            evidence(&self.gray, AREA, &self.lines)
        }
    }

    fn arrows(end: End) -> Evidence {
        Page::chain([[Plain, end]; 3]).evidence()
    }

    #[test]
    fn only_boxes_joined_by_arrows_are_a_chart() {
        let e = arrows(HEAD);
        assert_eq!((e.joins, e.arrows, e.join_ink), (3, 3, 1.));
        assert!(e.is_chart());
        // An arrow may point back.
        let e = Page::chain([[Plain, HEAD], [HEAD, Plain], [Plain, HEAD]]).evidence();
        assert!(e.is_chart(), "{e:?}");
        // Roads, pipes, an org chart. Then dimension lines.
        for ends in [[Plain, Plain], [HEAD, HEAD]] {
            let e = Page::chain([ends; 3]).evidence();
            assert_eq!((e.joins, e.arrows), (3, 0));
            assert!(!e.is_chart());
        }
        // One plain line gets an arrow from the model that is not on the page.
        let e = Page::chain([[Plain, HEAD], [Plain, HEAD], [Plain, Plain]]).evidence();
        assert_eq!((e.joins, e.arrows), (3, 2));
        assert!(!e.is_chart());
        // Nothing drawn, and an area outside the page.
        let mut page = Page::chain([[Plain, HEAD]; 3]);
        let outside = evidence(&page.gray, [2000., 0., 3000., 700.], &page.lines);
        assert!(!outside.is_chart());
        page.gray.data.fill(255);
        assert!(!page.evidence().is_chart());
    }

    #[test]
    fn a_head_is_wide_and_starts_at_its_box() {
        // The line is 4 px wide.
        for (width, arrows) in [(8, 3), (6, 0)] {
            let mut p = Page::chain([[Plain, Plain]; 3]);
            for k in 0..3 {
                let x = 320 + 240 * k;
                p.fill([x - 20, 200 - width / 2, x, 200 + width / 2]);
            }
            assert_eq!(p.evidence().arrows, arrows, "{width}");
        }
        // A valve or a tick further along the line.
        assert_eq!(arrows(Head(14, 14, 20)).arrows, 0);
        // A big head still has line behind it, one that fills the whole end has not.
        assert_eq!(arrows(Head(28, 30, 0)).arrows, 3);
        assert_eq!(arrows(Head(28, 44, 0)).arrows, 0);
    }

    #[test]
    fn an_arrow_may_end_one_stroke_before_its_box() {
        for (gap, joins) in [(4, 3), (5, 0)] {
            let mut p = Page::chain([[Plain, Plain]; 3]);
            for k in 0..3 {
                let x = 320 + 240 * k;
                p.paint([x - gap, 190, x, 210], 255);
            }
            assert_eq!(p.evidence().joins, joins, "{gap}");
        }
    }

    #[test]
    fn a_map_with_a_few_arrows_is_no_chart() {
        let one = Evidence {
            joins: 1,
            arrows: 1,
            join_ink: 1.,
            steps: 0,
        };
        assert!(!one.is_chart());
        assert!(
            Evidence {
                joins: 2,
                arrows: 2,
                ..one
            }
            .is_chart()
        );
        // The three arrows have about 2100 px of ink.
        for (road, chart) in [(400, true), (650, false)] {
            let mut p = Page::chain([[Plain, HEAD]; 3]);
            p.fill([100, 500, 100 + road, 504]);
            let e = p.evidence();
            assert_eq!((e.joins, e.arrows), (3, 3));
            assert_eq!(e.is_chart(), chart, "{e:?}");
        }
    }

    #[test]
    fn a_label_lies_in_its_box() {
        // The line box is 60 px wide, the inner side of the wall is 16 px to the right of it.
        for (shift, joins) in [(20., 3), (26., 0)] {
            let mut p = Page::chain([[Plain, HEAD]; 3]);
            for l in &mut p.lines {
                // The letters would stay in the box as strokes.
                for y in l[1] as usize..l[3] as usize {
                    p.gray.data[y * W + l[0] as usize..y * W + l[2] as usize].fill(255);
                }
                (l[0], l[2]) = (l[0] + shift, l[2] + shift);
            }
            assert_eq!(p.evidence().joins, joins, "{shift}");
        }
    }

    #[test]
    fn a_letter_may_stick_out_of_its_line_box_a_little() {
        // The letters are 20 px high, 2 px below the top of a box of 24 px.
        for (cut, left) in [(4., false), (6., true)] {
            let mut p = Page::chain([[Plain, Plain]; 3]);
            p.lines.iter_mut().for_each(|l| l[1] += cut);
            let mut ink = cut_out(&p.gray, AREA);
            remove_text(&mut ink, &p.lines);
            assert_eq!(ink.bits[192 * W + 104], left, "{cut}");
        }
    }

    #[test]
    fn the_area_is_a_little_larger_than_the_box_of_the_model() {
        let p = Page::chain([[Plain, HEAD]; 3]);
        let joins = |cut: f64| evidence(&p.gray, [LEFT + cut, 0., 1000., 700.], &p.lines).joins;
        // The first wall is 4 px wide. Without it the first box is open.
        assert_eq!([joins(16.), joins(19.), joins(20.)], [3, 3, 2]);
    }

    #[test]
    fn the_signs_do_not_depend_on_the_scale() {
        let page = Page::chain([[Plain, HEAD]; 3]);
        let data = (0..2 * W * 1400)
            .map(|i| page.gray.data[i / (2 * W) / 2 * W + i % (2 * W) / 2])
            .collect();
        let large = Gray {
            width: 2 * W as u32,
            height: 1400,
            data,
        };
        let lines: Vec<Rect> = page.lines.iter().map(|l| l.map(|v| v * 2.)).collect();
        assert!(evidence(&large, AREA.map(|v| v * 2.), &lines).is_chart());
    }

    #[test]
    fn noise_does_not_add_work() {
        let mut p = Page::chain([[Plain, HEAD]; 3]);
        for i in (0..p.gray.data.len()).step_by(7) {
            p.gray.data[i] = 0;
        }
        // Text lines next to each other over the whole page, on 100 000 specks.
        p.lines = (0..700)
            .map(|k| {
                [
                    (k % 10 * 100) as f64,
                    (k / 10 * 10) as f64,
                    (k % 10 * 100 + 100) as f64,
                    (k / 10 * 10 + 10) as f64,
                ]
            })
            .collect();
        let steps = p.evidence().steps;
        // Each pixel once for the text, with the margin, once for the labels, once for the ends.
        assert!(steps < 4 * p.gray.data.len(), "{steps}");
    }
}
