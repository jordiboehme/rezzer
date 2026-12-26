// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What the text pass of a page read sees, in default code so it is tested without the models:
//! the image, and the extra text region `read_page` adds for content outside every drawing on a
//! page without a text region.

use image::RgbImage;

use crate::assemble::{RegionAnswer, read_failed_diagrams_as_text};
use crate::ink::{Mask, components};
use crate::prepare::{CROP_MARGIN, blank_boxes, content_box, grid_to_px, keep_boxes};
use crate::regions::grid_box;
use crate::textdet::TextLine;
use crate::types::{Region, RegionKind};

/// The note on a text region that `read_page` adds for content outside every drawing on a page
/// without a text region.
pub const POSSIBLE_TEXT_NOTE: &str = "possible missed text";

/// The certainty of such a region: the detectors saw no text there, so it is low; the note says
/// why.
pub const POSSIBLE_TEXT_CERTAINTY: f32 = 0.5;

/// What the text pass sees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextScope {
    /// Only the given text regions (`read` with caller regions).
    Regions,
    /// The whole page with the drawings blanked (`read_page`).
    Page,
}

/// The text pass of a page.
#[derive(Debug, Clone, PartialEq)]
pub struct TextPass {
    /// The page image the text pass reads (before `prepare_page`).
    pub image: RgbImage,
    /// A text region to add (scope Page, no text region on the page, content outside every
    /// drawing): its pixel box.
    pub new_region_px: Option<[u32; 4]>,
}

/// The text pass for a page with these text and drawn regions (pixel boxes), or None when there
/// is nothing to read:
/// - Regions: a white page with only the text boxes (plus 16 px), then the drawn boxes (plus
///   16 px) blanked on top; None without a text region.
/// - Page: the whole page with the drawn boxes (plus 16 px) blanked. Without a text region, the
///   content of that image ([`content_box`]) becomes a new region; None when there is none.
pub fn text_pass(
    page: &RgbImage,
    scope: TextScope,
    text_px: &[[u32; 4]],
    drawn_px: &[[u32; 4]],
) -> Option<TextPass> {
    match scope {
        TextScope::Regions => (!text_px.is_empty()).then(|| TextPass {
            image: blank_boxes(&keep_boxes(page, text_px), drawn_px),
            new_region_px: None,
        }),
        TextScope::Page => {
            let image = blank_boxes(page, drawn_px);
            if !text_px.is_empty() {
                return Some(TextPass {
                    image,
                    new_region_px: None,
                });
            }
            let b = content_box(&image)?;
            Some(TextPass {
                image,
                new_region_px: Some(b),
            })
        }
    }
}

/// The text pass of a page whose drawings are read: its image and the pixel boxes that are blanked
/// in it, or None when there is nothing to read. Adds the regions it has to fill to `answers`:
/// - the one for content outside every drawing ([`text_pass`]);
/// - one for each diagram that failed ([`read_failed_diagrams_as_text`]), which is then not
///   blanked. A page that needs no text pass gets none for a failed diagram: that would be one
///   more model call.
pub fn plan_text(
    page: &RgbImage,
    scope: TextScope,
    answers: &mut Vec<RegionAnswer>,
) -> Option<(RgbImage, Vec<[u32; 4]>)> {
    let (width, height) = page.dimensions();
    let boxes = |answers: &[RegionAnswer], kind| -> Vec<[u32; 4]> {
        answers
            .iter()
            .filter(|a| a.region.kind == kind)
            .map(|a| grid_to_px(a.region.bbox, width, height))
            .collect()
    };
    let mut drawn = boxes(answers, RegionKind::Drawing);
    let text = boxes(answers, RegionKind::Text);
    let pass = text_pass(page, scope, &text, &drawn)?;
    if let Some(b) = pass.new_region_px {
        answers.push(RegionAnswer::new(possible_text_region(b, width, height)));
        // A stable sort: the new region takes its place in reading order.
        answers.sort_by_key(|a| (a.region.bbox.y0, a.region.bbox.x0));
    }
    let known = answers.len();
    read_failed_diagrams_as_text(answers);
    if answers.len() == known {
        return Some((pass.image, drawn));
    }
    let text = boxes(answers, RegionKind::Text);
    // The labels of a failed diagram are now a text region with the same box.
    drawn.retain(|b| !text.contains(b));
    let image = text_pass(page, scope, &text, &drawn)?.image;
    Some((image, drawn))
}

/// A box with a long side under this many short sides can be an arrowhead: those come out square,
/// up to about 1.4 to 1. A longer box is always writing.
const MARK_MAX_ASPECT: f64 = 2.;
/// A stroke belongs to a drawing when it is longer than this many long sides of the text box it
/// crosses. The ink of a letter or a word ends at its box; the shaft of an arrow goes on.
const MARK_STROKE: f64 = 2.;
/// A box is an arrowhead when at least this share of its ink belongs to such strokes. Nearly all,
/// so a short label next to a line stays writing. The rest is for specks.
const MARK_INK_SHARE: f64 = 0.9;

/// The lines without the arrowheads that the text detector takes for a letter. They are small, so
/// one of them would make a page of large writing look like it has small print.
pub fn without_arrowheads(ink: &Mask, mut lines: Vec<TextLine>) -> Vec<TextLine> {
    let long_side = |l: &TextLine| (l.bbox[2] - l.bbox[0]).max(l.bbox[3] - l.bbox[1]);
    if lines
        .iter()
        .all(|l| long_side(l) >= MARK_MAX_ASPECT * l.height)
    {
        return lines;
    }
    let (labels, strokes) = components(ink, 0);
    lines.retain(|l| {
        let long = long_side(l);
        if long >= MARK_MAX_ASPECT * l.height {
            return true;
        }
        let [x0, y0, x1, y1] = l.bbox.map(|v| v.max(0.) as usize);
        let (x1, y1) = (x1.min(ink.width as usize), y1.min(ink.height as usize));
        let (mut all, mut drawn) = (0usize, 0usize);
        for y in y0..y1 {
            for x in x0..x1 {
                let label = labels[y * ink.width as usize + x];
                if label == 0 {
                    continue;
                }
                all += 1;
                // The components are in label order, and no label is empty.
                let c = &strokes[label as usize - 1];
                let stroke = (c.x1 - c.x0).max(c.y1 - c.y0);
                drawn += usize::from(f64::from(stroke) > MARK_STROKE * long);
            }
        }
        all == 0 || (drawn as f64) < MARK_INK_SHARE * all as f64
    });
    lines
}

/// The heights of the text lines a whole-page read sees when the given pixel boxes (plus 16 px)
/// are blanked. A line that is only partly blanked is still seen.
pub fn visible_heights(lines: &[TextLine], blanked_px: &[[u32; 4]]) -> Vec<f64> {
    let margin = f64::from(CROP_MARGIN);
    let hidden = |l: &TextLine| {
        blanked_px.iter().any(|b| {
            let [x0, y0, x1, y1] = b.map(f64::from);
            l.bbox[0] >= x0 - margin
                && l.bbox[1] >= y0 - margin
                && l.bbox[2] <= x1 + margin
                && l.bbox[3] <= y1 + margin
        })
    };
    lines
        .iter()
        .filter(|l| !hidden(l))
        .map(|l| l.height)
        .collect()
}

/// The "possible missed text" region for a pixel box of a `width` x `height` page.
pub fn possible_text_region(b: [u32; 4], width: u32, height: u32) -> Region {
    Region {
        bbox: grid_box(b.map(i64::from), width, height),
        kind: RegionKind::Text,
        certainty: POSSIBLE_TEXT_CERTAINTY,
        note: Some(POSSIBLE_TEXT_NOTE.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::split_text;

    /// Black ink over x0..x1, y0..y1.
    fn fill(m: &mut Mask, [x0, y0, x1, y1]: [u32; 4]) {
        for y in y0..y1 {
            for x in x0..x1 {
                m.set(x, y, true);
            }
        }
    }

    fn kept(m: &Mask, bbox: [f64; 4]) -> bool {
        let height = (bbox[2] - bbox[0]).min(bbox[3] - bbox[1]);
        !without_arrowheads(m, vec![TextLine { bbox, height }]).is_empty()
    }

    #[test]
    fn an_arrowhead_is_no_writing() {
        // A shaft of 100 px that ends in a 16 px head.
        let mut m = Mask::new(W, H);
        fill(&mut m, [100, 107, 190, 110]);
        fill(&mut m, [184, 100, 200, 116]);
        let head = [183., 99., 201., 117.];
        assert!(!kept(&m, head));
        // The same ink without the shaft is a small letter.
        let mut letter = Mask::new(W, H);
        fill(&mut letter, [184, 100, 200, 116]);
        assert!(kept(&letter, head));
        // A box without ink is not judged.
        assert!(kept(&Mask::new(W, H), head));
    }

    #[test]
    fn the_arrowhead_rule_ends_at_its_limits() {
        // MARK_MAX_ASPECT: 36 x 18 is a line of writing, 35 x 18 can be a head.
        let mut m = Mask::new(W, H);
        fill(&mut m, [20, 107, 200, 110]);
        assert!(kept(&m, [164., 99., 200., 117.]));
        assert!(!kept(&m, [165., 99., 200., 117.]));
        // MARK_STROKE: the box is 20 px long, so the stroke has to be longer than 40 px.
        for (length, writing) in [(40, true), (41, false)] {
            let mut m = Mask::new(W, H);
            fill(&mut m, [100, 107, 100 + length, 110]);
            assert_eq!(kept(&m, [100., 99., 120., 117.]), writing, "{length}");
        }
        // MARK_INK_SHARE: 60 px of the shaft are in the box; 6 loose px are a speck, 8 are not.
        for (loose, writing) in [(6, false), (8, true)] {
            let mut m = Mask::new(W, H);
            fill(&mut m, [100, 107, 180, 110]);
            fill(&mut m, [101, 100, 101 + loose, 101]);
            assert_eq!(kept(&m, [100., 99., 120., 117.]), writing, "{loose}");
        }
    }

    #[test]
    fn a_blanked_line_does_not_count() {
        let line = |bbox: [f64; 4], height| TextLine { bbox, height };
        let lines = [
            line([10., 10., 300., 90.], 80.),
            line([100., 200., 180., 220.], 20.),
            line([150., 290., 260., 320.], 30.),
        ];
        assert_eq!(visible_heights(&lines, &[]), [80., 20., 30.]);
        // The drawing hides the second line. The third one sticks out of it.
        assert_eq!(visible_heights(&lines, &[[90, 190, 200, 300]]), [80., 30.]);
        // The 16 px around the box are blanked as well, but not a 17th.
        assert_eq!(visible_heights(&lines, &[[116, 205, 164, 215]]), [80., 30.]);
        assert_eq!(visible_heights(&lines, &[[117, 205, 164, 215]]).len(), 3);
    }

    const W: u32 = 400;
    const H: u32 = 600;

    /// A page with black squares (20 x 20 px) at the given top-left corners.
    fn page(marks: &[(u32, u32)]) -> RgbImage {
        let mut img = RgbImage::from_pixel(W, H, image::Rgb([255, 255, 255]));
        for &(x0, y0) in marks {
            for y in y0..y0 + 20 {
                for x in x0..x0 + 20 {
                    img.put_pixel(x, y, image::Rgb([0, 0, 0]));
                }
            }
        }
        img
    }

    fn ink(img: &RgbImage, x: u32, y: u32) -> bool {
        img.get_pixel(x + 10, y + 10)[0] == 0
    }

    // Marks: a text line inside the text box, a stray line outside every region, a mark inside
    // the drawing, and one in the overlap of the text box and the drawing.
    const IN_TEXT: (u32, u32) = (60, 60);
    const STRAY: (u32, u32) = (60, 400);
    const IN_DRAWING: (u32, u32) = (300, 250);
    const OVERLAP: (u32, u32) = (200, 150);
    const TEXT_BOX: [u32; 4] = [50, 50, 230, 180];
    const DRAWN_BOX: [u32; 4] = [190, 140, 380, 300];

    /// `read` with caller regions: only the given text regions are read, drawings blanked even
    /// where they overlap a text box.
    #[test]
    fn regions_scope_shows_only_the_text_regions() {
        let p = page(&[IN_TEXT, STRAY, IN_DRAWING, OVERLAP]);
        let pass = text_pass(&p, TextScope::Regions, &[TEXT_BOX], &[DRAWN_BOX]).unwrap();
        assert!(ink(&pass.image, IN_TEXT.0, IN_TEXT.1));
        assert!(
            !ink(&pass.image, STRAY.0, STRAY.1),
            "stray text outside the regions"
        );
        assert!(!ink(&pass.image, IN_DRAWING.0, IN_DRAWING.1));
        assert!(
            !ink(&pass.image, OVERLAP.0, OVERLAP.1),
            "drawing ink in a text box"
        );
        assert_eq!(pass.new_region_px, None);
        // No text region: no text pass.
        assert_eq!(text_pass(&p, TextScope::Regions, &[], &[DRAWN_BOX]), None);
    }

    /// `read_page`: the whole page with only the drawings blanked, so stray text is kept.
    #[test]
    fn page_scope_blanks_only_the_drawings() {
        let p = page(&[IN_TEXT, STRAY, IN_DRAWING, OVERLAP]);
        let pass = text_pass(&p, TextScope::Page, &[TEXT_BOX], &[DRAWN_BOX]).unwrap();
        assert!(ink(&pass.image, IN_TEXT.0, IN_TEXT.1));
        assert!(
            ink(&pass.image, STRAY.0, STRAY.1),
            "stray text must be read"
        );
        assert!(!ink(&pass.image, IN_DRAWING.0, IN_DRAWING.1));
        assert!(!ink(&pass.image, OVERLAP.0, OVERLAP.1));
        // With a text region, no extra region.
        assert_eq!(pass.new_region_px, None);
    }

    /// `read_page` on a page without a text region: content outside the drawings becomes a new
    /// region; a page whose ink is all in drawings gets no text pass.
    #[test]
    fn page_scope_without_text_region_adds_possible_missed_text() {
        let p = page(&[STRAY, IN_DRAWING]);
        let pass = text_pass(&p, TextScope::Page, &[], &[DRAWN_BOX]).unwrap();
        assert_eq!(pass.new_region_px, Some([60, 400, 80, 420]));
        assert!(ink(&pass.image, STRAY.0, STRAY.1));
        assert!(!ink(&pass.image, IN_DRAWING.0, IN_DRAWING.1));
        let only_drawing = page(&[IN_DRAWING]);
        assert_eq!(
            text_pass(&only_drawing, TextScope::Page, &[], &[DRAWN_BOX]),
            None
        );
        // The region: text, the note, certainty 0.5, the box on the grid.
        let r = possible_text_region([60, 400, 80, 420], W, H);
        assert_eq!(r.kind, RegionKind::Text);
        assert_eq!(r.note.as_deref(), Some(POSSIBLE_TEXT_NOTE));
        assert_eq!(r.certainty, POSSIBLE_TEXT_CERTAINTY);
        assert_eq!(
            (r.bbox.x0, r.bbox.y0, r.bbox.x1, r.bbox.y1),
            (150, 667, 200, 700)
        );
    }

    #[test]
    fn the_text_pass_shows_only_the_diagrams_that_failed() {
        use crate::parse::DrawingClass;
        let good = "```mermaid\ngraph TD\n  A --> B\n```\n\n> Two steps.";
        let read = |scope, points: &[(u32, u32)], text: bool, answer: &str| {
            let mut drawing = RegionAnswer::new(Region {
                bbox: grid_box(DRAWN_BOX.map(i64::from), W, H),
                kind: RegionKind::Drawing,
                certainty: 1.,
                note: None,
            });
            drawing.class = Some(DrawingClass::Diagram);
            drawing.text = answer.into();
            let mut answers = vec![drawing];
            if text {
                answers.push(RegionAnswer::new(possible_text_region(
                    [60, 400, 80, 420],
                    W,
                    H,
                )));
            }
            let plan = plan_text(&page(points), scope, &mut answers);
            let shown = plan
                .map(|(image, blanked)| (ink(&image, IN_DRAWING.0, IN_DRAWING.1), blanked.len()));
            (shown, answers.len())
        };
        for scope in [TextScope::Page, TextScope::Regions] {
            let points = [IN_DRAWING, STRAY];
            assert_eq!(read(scope, &points, true, good), (Some((false, 1)), 2));
            assert_eq!(read(scope, &points, true, "no block"), (Some((true, 0)), 3));
            // Nothing else to read, so no call only for the labels.
            assert_eq!(read(scope, &[IN_DRAWING], false, "no block"), (None, 1));
        }
        // The region for stray content comes first, then the labels.
        let stray = read(TextScope::Page, &[IN_DRAWING, STRAY], false, "no block");
        assert_eq!(stray, (Some((true, 0)), 3));
    }

    /// The text of a page read goes to the text regions with no line dropped, also the lines of
    /// text that lies outside every region (they go to a region next to them in reading order).
    #[test]
    fn page_text_with_stray_lines_keeps_every_line() {
        // A page read: two lines from the text region, a stray line below it.
        let answer = "# Plan\nfirst line\n\nstray line far below";
        for heights in [&[130u32][..], &[130, 20], &[10, 10, 10, 10]] {
            let parts = split_text(answer, heights);
            let lines: Vec<&str> = parts
                .iter()
                .flat_map(|p| p.lines())
                .filter(|l| !l.trim().is_empty())
                .collect();
            assert_eq!(
                lines,
                ["# Plan", "first line", "stray line far below"],
                "{heights:?}"
            );
        }
    }
}
