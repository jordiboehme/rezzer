// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Tells a chart of labelled boxes joined by lines (a flowchart, an org chart) from a map, a
//! plan, a photo or a plot, by the ink alone.
//!
//! In such a chart nearly every stroke that is not the wall of a labelled box runs from one box
//! to another. On a map or a plan there is a lot of other ink, or the rooms share their walls.
//! The test is strict: it accepts only when every sign agrees, and most hand drawings fail it. So
//! it can keep a box that would be dropped, but it must never drop one.
//!
//! All sizes follow the stroke width or the text of the drawing, none is a fixed pixel count.

use std::collections::{BTreeMap, BTreeSet};

use crate::ink::{Gray, Mask, components, dark_mask, dilate_cross, label4};
use crate::prepare::CROP_MARGIN;
use crate::rules::Rect;

/// Text ink may stick out of its line box by this share of the line height: the detector cuts
/// some boxes a little tight.
const TEXT_MARGIN: f64 = 0.1;
/// A pen stroke is at most this share of the height of the largest label. Thicker ink is a photo
/// or a filled area. Charts measured 0.2 and less, a photo 5 and more.
const MAX_STROKE: f64 = 0.5;
/// A label lies in a closed area when this share of its line box does. The rest is for a box
/// that reaches over the wall.
const LABEL_INSIDE: f64 = 0.9;
/// The labels fill at least this share of a chart box. A box is drawn around its words; the room
/// of a plan or the field of a map is much larger than its name. Charts measured 0.06 and more,
/// maps and plans mostly 0.03 and less.
const BOX_FILL: f64 = 0.04;
/// Fewer boxes than this are no chart: two boxes and a line are also a sign or a legend.
const MIN_BOXES: usize = 3;
/// At least this share of the labels is in boxes. The others are words at the lines, at most one
/// for each box in a chart where every line has one.
const BOXED_LABELS: f64 = 0.5;
/// At least this share of the boxes is joined to another one. The others are a legend or a note.
const LINKED_BOXES: f64 = 0.75;
/// At least this share of the boxes has one common height, give or take two strokes. A chart
/// draws its steps alike and only some boxes larger, like a decision. The buildings of a map,
/// also joined by paths, all have their own size.
const LIKE_BOXES: f64 = 0.5;
/// At most this share of the boxes has a wall in common with another one. A chart leaves paper
/// between its steps; the rooms of a plan stand wall to wall. Some charts have a pair of steps
/// drawn as one block.
const SHARED_WALLS: f64 = 0.25;
/// Connectors are at least this share of the strokes that are not box walls. Charts measured
/// 1.00; plans, plots and maps 0.30 and less, a map of buildings on one road 0.90.
const CONNECTOR_INK: f64 = 0.95;
/// A connector touches its boxes with at most this share of its ink, because it only ends there.
/// The wall between two rooms touches them with all of it. Charts measured 0.05 and less.
const CONNECTOR_CONTACT: f64 = 0.2;
/// At least this share of the connector ink is level or upright, or nearly. Charts measured 0.63
/// (a tree with slanted lines) and more, winding paths between buildings 0.35.
const LEVEL_INK: f64 = 0.5;
/// Ink is level or upright when its row or column of ink is this many strokes long, which allows
/// a slope of about 1 to 4.
const LEVEL_RUN: usize = 4;

/// What [`evidence`] finds in a drawing.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Evidence {
    /// Text lines in the drawing.
    pub labels: usize,
    /// Those that lie in a box.
    pub boxed: usize,
    /// Closed areas filled by their labels.
    pub boxes: usize,
    /// Boxes that a connector joins to another box.
    pub linked: usize,
    /// The most boxes with one common height.
    pub alike: usize,
    /// Boxes that have a wall in common with another box.
    pub shared: usize,
    /// The most boxes that one connector touches.
    pub widest: usize,
    /// The share of the strokes outside the box walls that are connectors.
    pub connector_ink: f64,
    /// The share of the connector ink that is level or upright.
    pub level_ink: f64,
}

impl Evidence {
    /// True for a chart of labelled boxes joined by lines.
    pub fn is_chart(&self) -> bool {
        self.boxes >= MIN_BOXES
            && self.boxed as f64 >= BOXED_LABELS * self.labels as f64
            && self.linked as f64 >= LINKED_BOXES * self.boxes as f64
            && self.alike as f64 >= LIKE_BOXES * self.boxes as f64
            && self.shared as f64 <= SHARED_WALLS * self.boxes as f64
            // One line that ties most of the boxes together is a road or a pipe. The line from a
            // head to its teams ties some of them.
            && self.widest <= (self.boxes / 2).max(2)
            && self.connector_ink >= CONNECTOR_INK
            && self.level_ink >= LEVEL_INK
    }
}

/// The signs of a chart in the box `area` of a page with these text lines (page pixels).
pub fn evidence(gray: &Gray, area: Rect, lines: &[Rect]) -> Evidence {
    let Some(mut drawing) = cut_out(gray, area) else {
        return Evidence::default();
    };
    let lines: Vec<Rect> = lines.iter().map(|l| drawing.shift(*l)).collect();
    drawing.remove_text(&lines);
    let labels: Vec<Rect> = lines.into_iter().filter(|l| drawing.holds(l)).collect();
    let mut found = Evidence {
        labels: labels.len(),
        ..Evidence::default()
    };
    let stroke = stroke_width(&drawing.ink);
    if stroke == 0
        || !labels
            .iter()
            .any(|l| stroke as f64 <= MAX_STROKE * line_height(l))
    {
        return found;
    }
    let ink = drawing.ink;
    let (w, h) = (ink.width as usize, ink.height as usize);

    let (mut node, boxed) = boxes(&ink, &labels);
    found.boxed = boxed;
    let heights = box_heights(&node, w);
    found.boxes = heights.len();
    let like = |a: usize| {
        heights
            .iter()
            .filter(|b| a.abs_diff(**b) <= 2 * stroke)
            .count()
    };
    found.alike = heights.iter().map(|a| like(*a)).max().unwrap_or(0);
    if found.boxes < MIN_BOXES {
        return found;
    }
    // A box takes its wall. Twice the stroke width also covers a slanted or a heavy wall.
    let wall = 2 * stroke + 1;
    grow_through(&mut node, w, wall, |i| ink.bits[i]);
    let mut shared = BTreeSet::new();
    for i in (0..w * h).filter(|&i| node[i] > 0) {
        // A box is a closed area, so its wall never reaches the right or the lower border.
        for j in [i + 1, i + w] {
            if j < w * h && node[j] > 0 && node[j] != node[i] {
                shared.extend([node[i], node[j]]);
            }
        }
    }
    found.shared = shared.len();

    let rest = Mask {
        width: ink.width,
        height: ink.height,
        bits: ink
            .bits
            .iter()
            .zip(&node)
            .map(|(on, n)| *on && *n == 0)
            .collect(),
    };
    let (label, strokes) = components(&rest, 0);
    let mut touched: Vec<BTreeSet<u32>> = vec![BTreeSet::new(); strokes.len()];
    let mut contact = vec![0usize; strokes.len()];
    let mut level = vec![0usize; strokes.len()];
    let long = runs(&ink, usize::max);
    // An arrow may end one stroke width short of its box.
    let mut reach = node.clone();
    grow_through(&mut reach, w, stroke, |i| !ink.bits[i]);
    // The mask has a border of paper, so ink always has four neighbours.
    for i in (0..w * h).filter(|&i| label[i] > 0) {
        let k = label[i] as usize - 1;
        let near = [i - 1, i + 1, i - w, i + w];
        contact[k] += usize::from(near.iter().any(|&j| node[j] > 0));
        touched[k].extend(near.iter().map(|&j| reach[j]).filter(|n| *n > 0));
        level[k] += usize::from(long[i] >= LEVEL_RUN * stroke);
    }
    let loose = loose_ends(&ink, &node, &label, strokes.len(), stroke);

    let mut linked = BTreeSet::new();
    let (mut all, mut joining, mut straight) = (0usize, 0usize, 0usize);
    for (k, c) in strokes.iter().enumerate() {
        let pixels = c.pixels as usize;
        all += pixels;
        let connector = touched[k].len() >= 2
            && contact[k] as f64 <= CONNECTOR_CONTACT * pixels as f64
            && !loose[k];
        if connector {
            joining += pixels;
            straight += level[k];
            found.widest = found.widest.max(touched[k].len());
            linked.extend(touched[k].iter().copied());
        }
    }
    found.linked = linked.len();
    found.connector_ink = joining as f64 / all.max(1) as f64;
    found.level_ink = straight as f64 / joining.max(1) as f64;
    found
}

/// The ink of the drawing with a border of 1 px of paper, so all the paper outside is one area.
struct Drawing {
    ink: Mask,
    /// The page pixel at (1, 1).
    origin: [f64; 2],
    /// The box of the drawing in the pixels of `ink`.
    area: Rect,
}

fn cut_out(gray: &Gray, area: Rect) -> Option<Drawing> {
    let margin = f64::from(CROP_MARGIN);
    let x0 = (area[0] - margin).max(0.) as usize;
    let y0 = (area[1] - margin).max(0.) as usize;
    let x1 = ((area[2] + margin) as usize).min(gray.width as usize);
    let y1 = ((area[3] + margin) as usize).min(gray.height as usize);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let page = dark_mask(gray);
    let (w, h) = (x1 - x0 + 2, y1 - y0 + 2);
    let mut ink = Mask::new(w as u32, h as u32);
    for y in y0..y1 {
        let from = y * gray.width as usize;
        let to = (y - y0 + 1) * w + 1;
        ink.bits[to..to + x1 - x0].copy_from_slice(&page.bits[from + x0..from + x1]);
    }
    let mut drawing = Drawing {
        ink,
        origin: [x0 as f64, y0 as f64],
        area,
    };
    drawing.area = drawing.shift(area);
    Some(drawing)
}

impl Drawing {
    fn shift(&self, r: Rect) -> Rect {
        let [x, y] = self.origin;
        [r[0] - x + 1., r[1] - y + 1., r[2] - x + 1., r[3] - y + 1.]
    }

    fn holds(&self, line: &Rect) -> bool {
        let (x, y) = ((line[0] + line[2]) / 2., (line[1] + line[3]) / 2.);
        x >= self.area[0] && x <= self.area[2] && y >= self.area[1] && y <= self.area[3]
    }

    /// Removes the pieces of ink that lie in a text line.
    fn remove_text(&mut self, lines: &[Rect]) {
        let (label, pieces) = components(&self.ink, 0);
        let text: Vec<bool> = pieces
            .iter()
            .map(|c| {
                lines.iter().any(|l| {
                    let m = TEXT_MARGIN * line_height(l);
                    f64::from(c.x0) >= l[0] - m
                        && f64::from(c.y0) >= l[1] - m
                        && f64::from(c.x1) <= l[2] + m
                        && f64::from(c.y1) <= l[3] + m
                })
            })
            .collect();
        for (on, &l) in self.ink.bits.iter_mut().zip(&label) {
            *on &= l == 0 || !text[l as usize - 1];
        }
    }
}

/// For each pixel of ink, its unbroken row and column of ink joined by `pick`; 0 on paper.
fn runs(ink: &Mask, pick: fn(usize, usize) -> usize) -> Vec<usize> {
    let (w, h) = (ink.width as usize, ink.height as usize);
    let mut out = vec![0usize; w * h];
    let mut scan = |lines: usize, length: usize, at: &dyn Fn(usize, usize) -> usize, first| {
        for line in 0..lines {
            let mut start = 0;
            for i in 0..=length {
                if i < length && ink.bits[at(line, i)] {
                    continue;
                }
                for k in start..i {
                    let v = &mut out[at(line, k)];
                    *v = if first {
                        i - start
                    } else {
                        pick(*v, i - start)
                    };
                }
                start = i + 1;
            }
        }
    };
    scan(h, w, &|y, x| y * w + x, true);
    scan(w, h, &|x, y| y * w + x, false);
    out
}

/// The short side, so a turned line has the height of its letters.
fn line_height(l: &Rect) -> f64 {
    (l[2] - l[0]).min(l[3] - l[1])
}

/// The usual stroke width: the median over the ink of the shorter run. 0 without ink.
fn stroke_width(ink: &Mask) -> usize {
    let mut widths: Vec<usize> = runs(ink, usize::min);
    widths.retain(|v| *v > 0);
    let middle = widths.len() / 2;
    if widths.is_empty() {
        return 0;
    }
    *widths.select_nth_unstable(middle).1
}

fn inverted(m: &Mask) -> Mask {
    Mask {
        width: m.width,
        height: m.height,
        bits: m.bits.iter().map(|b| !b).collect(),
    }
}

/// The closed areas that their labels fill, as a number for each pixel (0 elsewhere), and how many
/// labels lie in one.
fn boxes(ink: &Mask, labels: &[Rect]) -> (Vec<u32>, usize) {
    let (w, h) = (ink.width as usize, ink.height as usize);
    let (area, n) = label4(&inverted(ink));
    let mut size = vec![0usize; n as usize + 1];
    for &a in &area {
        size[a as usize] += 1;
    }
    let outside = area[0];
    let mut written = vec![0f64; n as usize + 1];
    let mut homes = Vec::new();
    for l in labels {
        let [x0, y0, x1, y1] = l.map(|v| v.max(0.) as usize);
        let mut inside: Vec<u32> = (y0..y1.min(h))
            .flat_map(|y| (x0..x1.min(w)).map(move |x| y * w + x))
            .map(|i| area[i])
            .collect();
        if inside.is_empty() {
            continue;
        }
        // An area that holds most of the pixels is also the middle one of the sorted list.
        inside.sort_unstable();
        let home = inside[inside.len() / 2];
        let share = inside.iter().filter(|a| **a == home).count() as f64 / inside.len() as f64;
        if home != 0 && home != outside && share >= LABEL_INSIDE {
            written[home as usize] += (l[2] - l[0]) * (l[3] - l[1]);
            homes.push(home);
        }
    }
    let is_box = |a: u32| {
        written[a as usize] > 0. && written[a as usize] >= BOX_FILL * size[a as usize] as f64
    };
    let boxed = homes.into_iter().filter(|a| is_box(*a)).count();
    let node = area
        .iter()
        .map(|&a| if is_box(a) { a } else { 0 })
        .collect();
    (node, boxed)
}

/// The height of each box.
fn box_heights(node: &[u32], w: usize) -> Vec<usize> {
    let mut rows: BTreeMap<u32, (usize, usize)> = BTreeMap::new();
    for (i, n) in node.iter().enumerate().filter(|(_, n)| **n > 0) {
        let y = i / w;
        rows.entry(*n).or_insert((y, y)).1 = y;
    }
    rows.values()
        .map(|(top, bottom)| bottom - top + 1)
        .collect()
}

/// Spreads the box numbers `steps` pixels over the pixels that `open` lets through.
fn grow_through(node: &mut [u32], w: usize, steps: usize, open: impl Fn(usize) -> bool) {
    let h = node.len() / w;
    let mut front: Vec<usize> = (0..node.len()).filter(|&i| node[i] > 0).collect();
    for _ in 0..steps {
        let mut next = Vec::new();
        for i in front {
            let (x, y) = (i % w, i / w);
            if x == 0 || y == 0 || x + 1 == w || y + 1 == h {
                continue;
            }
            for j in [i - 1, i + 1, i - w, i + w] {
                if node[j] == 0 && open(j) {
                    node[j] = node[i];
                    next.push(j);
                }
            }
        }
        front = next;
    }
}

/// Which strokes have an end that is not at a box, like a road that runs off a map. A pixel is
/// at an end when the ink crosses the square around it only once.
fn loose_ends(ink: &Mask, node: &[u32], label: &[u32], strokes: usize, stroke: usize) -> Vec<bool> {
    let (w, h) = (ink.width as i64, ink.height as i64);
    // The square is wider than a corner or a crossing of two strokes.
    let reach = 4 * stroke as i64;
    // An arrowhead looks like an end, but it is at a box: a few squares around the boxes are left
    // out.
    let boxes = Mask {
        width: ink.width,
        height: ink.height,
        bits: node.iter().map(|n| *n > 0).collect(),
    };
    let near = dilate_cross(&boxes, 3 * reach as u32);
    let mut square: Vec<(i64, i64)> = Vec::new();
    for d in -reach..reach {
        square.push((d, -reach));
    }
    for d in -reach..reach {
        square.push((reach, d));
    }
    for d in -reach..reach {
        square.push((-d, reach));
    }
    for d in -reach..reach {
        square.push((-reach, -d));
    }
    let mut loose = vec![false; strokes];
    for i in 0..label.len() {
        if label[i] == 0 || near.bits[i] || loose[label[i] as usize - 1] {
            continue;
        }
        let (x, y) = (i as i64 % w, i as i64 / w);
        let on = |&(dx, dy): &(i64, i64)| {
            let (x, y) = (x + dx, y + dy);
            (0..w).contains(&x) && (0..h).contains(&y) && ink.bits[(y * w + x) as usize]
        };
        let mut before = on(&square[square.len() - 1]);
        let mut crossings = 0;
        for p in &square {
            let now = on(p);
            crossings += usize::from(now && !before);
            before = now;
        }
        loose[label[i] as usize - 1] = crossings < 2;
    }
    loose
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A drawing in the making: a white page, its ink and its text lines.
    struct Page {
        gray: Gray,
        lines: Vec<Rect>,
    }

    const AREA: Rect = [0., 0., 1000., 700.];

    impl Page {
        fn new() -> Self {
            Self {
                gray: Gray {
                    width: 1000,
                    height: 700,
                    data: vec![255; 700_000],
                },
                lines: Vec::new(),
            }
        }

        fn fill(&mut self, [x0, y0, x1, y1]: [usize; 4]) {
            for y in y0..y1 {
                self.gray.data[y * 1000 + x0..y * 1000 + x1].fill(0);
            }
        }

        /// A word of 60 x 24 px in the middle of (x, y): three loose letters.
        fn word(&mut self, x: usize, y: usize) {
            for letter in 0..3 {
                let x0 = x - 28 + 20 * letter;
                self.fill([x0, y - 10, x0 + 4, y + 10]);
                self.fill([x0, y - 10, x0 + 14, y - 6]);
            }
            let (x, y) = (x as f64, y as f64);
            self.lines.push([x - 30., y - 12., x + 30., y + 12.]);
        }

        /// A box around (x, y) with walls of `wall` px, without a word.
        fn walls(&mut self, x: usize, y: usize, [w, h]: [usize; 2], wall: usize) {
            let [x0, y0, x1, y1] = [x - w / 2, y - h / 2, x + w / 2, y + h / 2];
            self.fill([x0, y0, x1, y0 + wall]);
            self.fill([x0, y1 - wall, x1, y1]);
            self.fill([x0, y0, x0 + wall, y1]);
            self.fill([x1 - wall, y0, x1, y1]);
        }

        fn boxed(&mut self, x: usize, y: usize) {
            self.walls(x, y, [140, 80], 4);
            self.word(x, y);
        }

        fn evidence(&self) -> Evidence {
            evidence(&self.gray, AREA, &self.lines)
        }
    }

    const CENTRES: [(usize, usize); 4] = [(150, 200), (450, 200), (750, 200), (750, 500)];

    /// Four boxes, without the lines between them.
    fn four_boxes() -> Page {
        let mut p = Page::new();
        for (x, y) in CENTRES {
            p.boxed(x, y);
        }
        p
    }

    /// Four boxes in a chain. Each line ends `gap` px short of the next box, in an arrowhead.
    fn chart(gap: usize) -> Page {
        let mut p = four_boxes();
        for x1 in [380 - gap, 680 - gap] {
            p.fill([x1 - 160 + gap, 198, x1, 202]);
            for k in 0..12 {
                p.fill([x1 - k - 1, 200 - k / 2 - 1, x1 - k, 200 + k / 2 + 1]);
            }
        }
        p.fill([748, 240, 752, 460]);
        p
    }

    #[test]
    fn boxes_joined_by_lines_are_a_chart() {
        let e = chart(0).evidence();
        assert_eq!((e.labels, e.boxed, e.boxes, e.linked), (4, 4, 4, 4));
        assert_eq!((e.widest, e.connector_ink), (2, 1.));
        assert!(e.is_chart(), "{e:?}");
        // Without the lines the same boxes are a legend or a seating plan.
        assert!(!four_boxes().evidence().is_chart());
        // An arrow may end one stroke (4 px) short of its box.
        assert_eq!(chart(4).evidence().linked, 4);
        assert_eq!(chart(5).evidence().linked, 2);
        // Nothing drawn, and an area outside the page.
        assert_eq!(Page::new().evidence(), Evidence::default());
        let page = chart(0);
        let outside = evidence(&page.gray, [2000., 0., 3000., 700.], &page.lines);
        assert_eq!(outside, Evidence::default());
    }

    #[test]
    fn the_signs_of_a_chart_do_not_depend_on_the_scale() {
        let page = chart(0);
        let mut large = Page::new();
        large.gray = Gray {
            width: 2000,
            height: 1400,
            data: (0..2_800_000)
                .map(|i| page.gray.data[i / 2000 / 2 * 1000 + i % 2000 / 2])
                .collect(),
        };
        large.lines = page.lines.iter().map(|l| l.map(|v| v * 2.)).collect();
        let e = evidence(&large.gray, AREA.map(|v| v * 2.), &large.lines);
        assert!(e.is_chart(), "{e:?}");
        assert_eq!((e.boxes, e.linked), (4, 4));
    }

    #[test]
    fn every_sign_has_its_limit() {
        let good = Evidence {
            labels: 20,
            boxed: 20,
            boxes: 20,
            linked: 20,
            alike: 20,
            shared: 0,
            widest: 2,
            connector_ink: 1.,
            level_ink: 1.,
        };
        assert!(good.is_chart());
        type Change = fn(&mut Evidence);
        let limits: [(&str, Change, Change); 8] = [
            (
                "MIN_BOXES",
                |e| (e.boxes, e.linked) = (3, 3),
                |e| (e.boxes, e.linked) = (2, 2),
            ),
            ("BOXED_LABELS", |e| e.boxed = 10, |e| e.boxed = 9),
            ("LINKED_BOXES", |e| e.linked = 15, |e| e.linked = 14),
            ("LIKE_BOXES", |e| e.alike = 10, |e| e.alike = 9),
            ("SHARED_WALLS", |e| e.shared = 5, |e| e.shared = 6),
            ("widest", |e| e.widest = 10, |e| e.widest = 11),
            (
                "CONNECTOR_INK",
                |e| e.connector_ink = 0.95,
                |e| e.connector_ink = 0.94,
            ),
            ("LEVEL_INK", |e| e.level_ink = 0.5, |e| e.level_ink = 0.49),
        ];
        for (name, inside, outside) in limits {
            let mut e = good;
            inside(&mut e);
            assert!(e.is_chart(), "{name}: {e:?}");
            let mut e = good;
            outside(&mut e);
            assert!(!e.is_chart(), "{name}: {e:?}");
        }
    }

    #[test]
    fn a_large_room_is_no_box() {
        // BOX_FILL: the word fills 1440 px, so a box holds up to 36,000 px of paper.
        for (w, boxes) in [(214, 1), (216, 0)] {
            let mut p = Page::new();
            p.walls(400, 300, [w, 183], 4);
            p.word(400, 300);
            // The paper inside is (w - 8) x 174 px.
            assert_eq!(p.evidence().boxes, boxes, "{w}");
        }
    }

    #[test]
    fn a_label_must_lie_inside_its_box() {
        // LABEL_INSIDE: the line box of 60 px may reach 6 px over the inner wall.
        for (over, boxed) in [(6., 1), (7., 0)] {
            let mut p = Page::new();
            p.walls(400, 300, [140, 80], 4);
            p.word(400, 300);
            // The inner wall is at 466. The letters stay where they are.
            p.lines[0] = [406. + over, 288., 466. + over, 312.];
            assert_eq!(p.evidence().boxed, boxed, "{over}");
        }
    }

    #[test]
    fn thick_ink_is_no_stroke() {
        // MAX_STROKE: the words are 24 px high, so strokes of up to 12 px count.
        for (wall, boxes) in [(12, 3), (13, 0)] {
            let mut p = Page::new();
            for (x, y) in &CENTRES[..3] {
                p.walls(*x, *y, [160, 100], wall);
                p.word(*x, *y);
            }
            assert_eq!(p.evidence().boxes, boxes, "{wall}");
        }
    }

    #[test]
    fn text_ink_is_no_stroke() {
        // TEXT_MARGIN: the ink of a word may stick out of its 24 px line by 2 px, not by 3.
        for (out, ink) in [(2, 1.), (3, 0.9)] {
            let mut p = chart(0);
            p.word(450, 400);
            let line = p.lines.last_mut().unwrap();
            line[1] = 390. + f64::from(out);
            line[3] = line[1] + 24.;
            let e = p.evidence();
            assert_eq!(e.connector_ink == 1., ink == 1., "{out}: {e:?}");
        }
    }

    #[test]
    fn a_shared_wall_is_no_connector() {
        // CONNECTOR_CONTACT: a bar between two boxes that touches them with its long sides.
        // It is 40 px high; its ends touch with 2 * 40 of its 40 * w pixels.
        let bar = |w: usize| {
            let mut p = Page::new();
            for x in [200, 200 + 140 + w, 200 + 2 * (140 + w)] {
                p.boxed(x, 200);
            }
            // The walls take 9 px of the bar on both sides.
            p.fill([270, 180, 270 + w, 220]);
            p.fill([410 + w, 180, 410 + 2 * w, 220]);
            p.evidence().linked
        };
        // 10 columns left: 2 of 10 touch. 8 left: 2 of 8.
        assert_eq!(bar(10 + 10), 3);
        assert_eq!(bar(8 + 10), 0);
    }

    #[test]
    fn rooms_beside_a_row_of_halls_are_no_chart() {
        // The walls between the halls join each room to the one below, like connectors.
        let mut p = Page::new();
        p.walls(500, 350, [804, 504], 4);
        p.fill([100, 200, 900, 204]);
        p.fill([100, 500, 900, 504]);
        for x in [300, 500, 700] {
            p.fill([x - 2, 100, x + 2, 600]);
        }
        for x in [200, 400, 600, 800] {
            p.word(x, 150);
            p.word(x, 550);
        }
        let e = p.evidence();
        assert_eq!((e.boxes, e.shared), (8, 8));
        assert!(!e.is_chart(), "{e:?}");
        assert!(Evidence { shared: 0, ..e }.is_chart(), "{e:?}");
        // The boxes of a chart stand apart.
        assert_eq!(chart(0).evidence().shared, 0);
    }

    #[test]
    fn a_road_that_runs_off_the_boxes_is_no_connector() {
        let road = |end: usize| {
            let mut p = four_boxes();
            // Under three boxes, with a way up to each of them.
            p.fill([148, 330, end, 334]);
            for x in [150, 450, 750] {
                p.fill([x - 2, 240, x + 2, 334]);
            }
            p.evidence().linked
        };
        assert_eq!(road(752), 3);
        assert_eq!(road(980), 0);
    }

    #[test]
    fn boxes_are_alike_within_two_strokes() {
        // Strokes of 4 px, so heights that differ by 8 px are alike.
        for (more, alike) in [(8, 3), (10, 2)] {
            let mut p = Page::new();
            p.boxed(150, 200);
            p.boxed(450, 200);
            p.walls(750, 200, [140, 80 + more], 4);
            p.word(750, 200);
            assert_eq!(p.evidence().alike, alike, "{more}");
        }
    }

    #[test]
    fn winding_paths_are_not_level() {
        // LEVEL_RUN: ink in rows of 4 strokes (16 px) is level, in rows of 15 px it is not.
        let stairs = |row: usize| {
            let mut p = four_boxes();
            for x0 in [220, 520] {
                // Steps of 4 px down that share one column, from box to box.
                for k in 0..=160 / (row - 1) {
                    let start = x0 + k * (row - 1);
                    let end = (start + row).min(x0 + 160);
                    if start < end {
                        p.fill([start, 170 + 4 * k, end, 174 + 4 * k]);
                    }
                }
            }
            p.evidence()
        };
        let (level, slanted) = (stairs(16), stairs(15));
        assert_eq!((level.linked, slanted.linked), (3, 3));
        assert!(level.level_ink > 0.9, "{level:?}");
        assert!(slanted.level_ink < 0.1, "{slanted:?}");
    }
}
