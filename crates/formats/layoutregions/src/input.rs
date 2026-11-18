// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use crate::region::{Bounds, Kind};

/// What a format reader hands over for one page. `y` grows upward.
#[derive(Debug, Clone, PartialEq)]
pub struct PageIn {
    pub page: u32,
    /// Width and height of the frame the primitives are in.
    pub size: [f32; 2],
    /// Quarter turns the reader applied, 0 to 3.
    pub turn: u8,
    pub texts: Vec<TextRun>,
    pub rules: Vec<RuleIn>,
    pub boxes: Vec<BoxIn>,
    pub pictures: Vec<PictureIn>,
    pub codes: Vec<CodeIn>,
    pub given: Vec<GivenRegion>,
    /// How the page uses its monospaced face, as the host hands it over (see [`FaceIn`]).
    pub face: FaceIn,
}

/// How the page uses its monospaced face (see [`crate::segment::mono::page_face`]), judged
/// once: every part of the engine reads that one judgement, and none judges again.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum FaceIn {
    /// The host has not judged the page: the segmentation judges it once, on the runs in the
    /// order of their places (see [`crate::segment::mono::judged`]).
    #[default]
    Unjudged,
    /// The host judged the page: it has no run in the face.
    NoFace,
    /// The host judged the page once: its ids are the ids of [`PageIn::texts`].
    Judged(crate::segment::mono::PageFace),
}

/// One run of text.
#[derive(Debug, Clone, PartialEq)]
pub struct TextRun {
    pub text: String,
    /// Left edge.
    pub x: f32,
    /// Baseline.
    pub y: f32,
    /// Advance width.
    pub w: f32,
    /// Rendered height.
    pub h: f32,
    pub size: f32,
    /// Family key, 0 when not known. It names the family only: the face (monospaced or not)
    /// is `font_kind` and nothing else. The engine compares the keys of runs to tell one family
    /// from another, and it takes runs out of the monospaced face by `font_kind` alone (see
    /// [`crate::segment::mono::judge_page`]); a key that carried the face would keep such a
    /// run apart from the runs of its own family.
    pub font: u32,
    pub font_kind: FontKind,
    pub bold: bool,
    pub italic: bool,
    pub color: Option<[u8; 3]>,
    pub shift: Shift,
    /// Line number in the reader's line order.
    pub line: u32,
    pub off_axis: bool,
    /// White space between words, from the glyphs, in order.
    pub gaps: Vec<GapIn>,
}

/// The white space between two words of a run: after its first `words` words (as
/// `split_whitespace` counts them), from the end of the ink before it to the start of the ink
/// after it. A run need not have a gap at each of its spaces, so `words` names the place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GapIn {
    pub words: u32,
    pub from: f32,
    pub to: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontKind {
    Unknown,
    Proportional,
    Monospace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Shift {
    Base,
    Raised,
    Lowered,
}

/// A line or a rectangle outline.
#[derive(Debug, Clone, PartialEq)]
pub struct RuleIn {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub thick: f32,
    pub dashed: bool,
    pub rect: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BoxIn {
    pub bounds: Bounds,
    pub filled: bool,
    pub stroked: bool,
    pub widget: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PictureIn {
    pub bounds: Bounds,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CodeIn {
    pub bounds: Bounds,
}

/// A region the file states itself.
#[derive(Debug, Clone, PartialEq)]
pub struct GivenRegion {
    pub kind: Kind,
    pub prims: Vec<PrimId>,
    pub order: u32,
    /// The level the file gives a heading (1 the highest); `None` for other kinds.
    pub level: Option<u8>,
    /// The role the file gives the region beyond its kind (`caption` for a caption read as a
    /// paragraph), if any.
    pub role: Option<&'static str>,
    /// The `order` of the first region of the group it belongs to (the items of one list),
    /// if any.
    pub group: Option<u32>,
}

/// A primitive of a page: the index into one of the lists of [`PageIn`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PrimId {
    Text(u32),
    Rule(u32),
    Box(u32),
    Picture(u32),
    Code(u32),
}

/// Whether every value is a finite number. The one test of places and extents the engine
/// shares.
pub(crate) fn finite(v: &[f32]) -> bool {
    v.iter().all(|x| x.is_finite())
}

/// Whether `s` is a text size the engine reads: a normal number above 0. Not 0, not negative,
/// not subnormal (one step of the size classes above a subnormal size rounds back to it, and
/// an em of one makes every gap a gutter), not infinite, not a NaN. The one test of sizes the
/// engine shares (the page gate and the em).
pub(crate) fn text_size(s: f32) -> bool {
    s.is_normal() && s > 0.0
}

impl TextRun {
    /// A run the engine can read: its size is a normal number above 0 and its place and
    /// extent are finite. Any other run is damage the host handed in; the engine leaves it out
    /// of the segments, the facts of the file, the page view of the typers, the spatial grid
    /// and the arbitration (an offer that holds it is refused), and says so (see
    /// [`PageIn::unusable`]).
    pub fn usable(&self) -> bool {
        text_size(self.size) && finite(&[self.x, self.y, self.w, self.h])
    }
}

impl RuleIn {
    /// A rule the engine can read: every end is a finite number.
    pub fn usable(&self) -> bool {
        finite(&[self.x0, self.y0, self.x1, self.y1])
    }
}

impl crate::region::Bounds {
    /// Every edge is a finite number.
    pub fn usable(&self) -> bool {
        finite(&[self.x0, self.y0, self.x1, self.y1])
    }
}

impl PageIn {
    /// Whether the engine can read the piece `p` of the page: a run, rule, box, picture or
    /// code whose numbers are finite (and a run's size a normal number above 0). A piece the
    /// page lacks is not usable.
    pub fn usable(&self, p: PrimId) -> bool {
        match p {
            PrimId::Text(i) => self.texts.get(i as usize).is_some_and(TextRun::usable),
            PrimId::Rule(i) => self.rules.get(i as usize).is_some_and(RuleIn::usable),
            PrimId::Box(i) => self
                .boxes
                .get(i as usize)
                .is_some_and(|b| b.bounds.usable()),
            PrimId::Picture(i) => self
                .pictures
                .get(i as usize)
                .is_some_and(|b| b.bounds.usable()),
            PrimId::Code(i) => self
                .codes
                .get(i as usize)
                .is_some_and(|b| b.bounds.usable()),
        }
    }

    /// The pieces of the page the engine cannot read (see [`PageIn::usable`]), in `PrimId`
    /// order. The engine leaves them out of the segments, the facts of the file and the drawn
    /// structure, and the segments of the page carry one `Damaged` issue with their count.
    pub fn unusable(&self) -> Vec<PrimId> {
        crate::work::add(
            (self.texts.len()
                + self.rules.len()
                + self.boxes.len()
                + self.pictures.len()
                + self.codes.len()) as u64,
        );
        let mut out = Vec::new();
        let ids = (0..self.texts.len() as u32)
            .map(PrimId::Text)
            .chain((0..self.rules.len() as u32).map(PrimId::Rule))
            .chain((0..self.boxes.len() as u32).map(PrimId::Box))
            .chain((0..self.pictures.len() as u32).map(PrimId::Picture))
            .chain((0..self.codes.len() as u32).map(PrimId::Code));
        for p in ids {
            if !self.usable(p) {
                out.push(p);
            }
        }
        out
    }
}
