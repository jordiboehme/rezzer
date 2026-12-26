// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Pages that need vision: a page without a text layer, or whose pictures cover a part of
//! it, gets an asset `page-<N>` the calling agent should look at, and a `Media` block at the
//! reading position of its first picture. With `extract_assets` the page is rendered to PNG
//! with hayro from pdfparts' canonical bytes, one page at a time. A small picture, and a
//! region of text kept as laid out, is an asset of its own that is cut out of the render of
//! its page.
//!
//! A render is bounded before it starts, because hayro cannot be stopped inside one, and an
//! allocation that fails inside it ends the process:
//! - the guard refused the pages whose streams break a limit, and a stream that stops with a
//!   decoding error holds only what the guard measured;
//! - a page whose text was cut by a limit is not rendered;
//! - the page pixmap has at most [`MAX_PIXELS`], and fewer when its PNG would not fit the
//!   render room;
//! - `cost.rs` works out every buffer the renderer would build from the file's values
//!   (pictures, tiling pattern cells, shading textures, soft masks, Type3 glyphs, annotation
//!   appearances) by running the page through the interpreter into a device that draws
//!   nothing, with what vello keeps for each draw call; a page over the render room (a
//!   quarter of the memory limit) is not rendered, and neither is one that reaches a stencil
//!   mask whose size cannot be known;
//! - the time is checked before each render, and a file renders at most [`MAX_RENDERS`]
//!   pages, and after them at most [`MAX_REGION_PICTURES`] pages for the pictures of regions
//!   of text kept as laid out.
//!
//! One render can still run past the time limit: it cannot stop in the middle of a page.

mod cost;
mod headers;
mod inline;
mod stencils;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::panic::{self, AssertUnwindSafe};
use std::time::{Duration, Instant};

use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::vello_cpu::{self, Pixmap, RenderContext};
use hayro::{RenderCache, RenderSettings};
use hayro_interpret::InterpreterSettings;
use hayro_interpret::util::TransformExt;
use kurbo::Affine;
use pdfparts::{McidPlace, PageInfo, Pdf, StructTree};
use rezzer_limits::Budget;
use rezzer_model::{Anchor, Asset, Barcode, Blob, Block, LossReason, ReadOptions, Severity};
use sha2::{Digest, Sha256};

use crate::Out;
use crate::listed::Listed;
use crate::order::Turn;
use crate::text::PageItems;

/// Pixels per point: 144 dpi.
const SCALE: f64 = 2.0;

/// The most pixels one render may have; a larger page is rendered at a smaller scale.
pub(crate) const MAX_PIXELS: u64 = 16_000_000;

/// The most pages one file renders.
pub(crate) const MAX_RENDERS: usize = 1_000;

/// Pictures that cover at least this part of the page make it need vision.
const PICTURE_SHARE: f32 = 0.02;

/// A picture that repeats on many pages and covers less than this part of the page is page
/// furniture.
const FURNITURE_SHARE: f32 = 0.25;

/// A picture of at least this many square points (1 cm2) is listed even when it does not make
/// its page need vision.
const SMALL_PICTURE: f32 = 803.6;

/// Small pictures whose box the alt text names; past them it says how many more there are.
const SMALL_LISTED: usize = 10;

/// Pictures that cover more than this part of a page without text make it a scan.
const SCAN_SHARE: f32 = 0.5;

/// Why a page needs vision, and the box of its first picture.
pub(crate) struct Vision {
    /// The asset's alt text: `no text layer`, `3 pictures`.
    pub alt: String,
    pub first: Option<[f32; 4]>,
    /// Parts of the page rendered again on their own and read for codes: pictures at a finer
    /// scale than the page's render, codes drawn as paths. The first [`PAGE_REGIONS`] are
    /// rendered again; the others, at most [`KEPT_REGIONS`], are named when the page's read
    /// gave no code there.
    pub regions: Vec<Region>,
    /// How many more such parts there are, past those in `regions`: not checked.
    pub past: usize,
    /// Rezzer cannot read the page's text: it has none, only an invisible one, or glyphs
    /// without a Unicode mapping. A vision model reads the page whole.
    pub scan: bool,
    /// The picture boxes a vision model reads one by one when the page is no scan
    /// ([`crate::targets::page_pictures`]).
    pub pictures: Vec<crate::targets::Shown>,
}

/// A part of a page that is rendered on its own to be read for codes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Region {
    /// Its box in the visible page box (`PageItems::images`).
    pub b: [f32; 4],
    pub how: How,
}

/// At what scale a part of a page is rendered to be read for codes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum How {
    /// A picture of this many pixels: at about its own resolution, at least 3 render pixels
    /// to one of its pixels when it is small (a code of one pixel a module), at most 300 dpi.
    Picture(u32, u32),
    /// A code drawn as paths, modules of this many points: whole pixels a module (3), the
    /// region's corner on a whole pixel. 300 dpi when the module size is not known (0).
    Modules(f32),
    /// A code printed with a barcode font ([`crate::barfont`]), rendered as [`How::Modules`]
    /// is. Its glyphs passed no code-shape test of paths, so a read from it is checked
    /// against its bars as a picture's is; when the Code 128 values its glyphs print are known
    /// (`Need::glyphs`), a read must be one of them.
    Glyphs(f32),
}

/// The hashes of the Code 128 values the glyphs of a code printed with a barcode font print,
/// read from their geometry (`VectorCode::texts`): 0 for none. All 0 when the values are not
/// known (another symbology, or more than four).
pub(crate) type Glyphs = [u64; 4];

/// The values (see [`Glyphs`]) of the code printed with a barcode font `c`, `None` when none
/// is known.
pub(crate) fn glyph_values(c: &crate::codes::VectorCode) -> Option<([f32; 4], Glyphs)> {
    let mut known = [0u64; 4];
    if !c.font || c.texts.is_empty() || c.texts.len() > known.len() {
        return None;
    }
    for (k, t) in c.texts.iter().enumerate() {
        known[k] = value_hash(t);
    }
    Some((c.b, known))
}

/// The hash of a code's value, as [`Glyphs`] holds it (never 0).
fn value_hash(text: &str) -> u64 {
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    h.finish().max(1)
}

impl How {
    /// The module of a code drawn as paths or printed with a barcode font.
    fn module(self) -> Option<f32> {
        match self {
            How::Modules(m) | How::Glyphs(m) => Some(m),
            How::Picture(..) => None,
        }
    }
}

/// The most regions of one page that needs vision that are rendered again; the others are
/// said.
pub(crate) const PAGE_REGIONS: usize = 8;

/// The most regions of one page that needs vision that are kept past [`PAGE_REGIONS`], to be
/// checked against the codes the page's read gave; past them they are counted.
const KEPT_REGIONS: usize = 256;

/// How far the edges of one picture may move between pages, in points, and as a share of its
/// larger side: a logo scaled a little differently on each page is still the same logo.
const SAME_SPOT: f32 = 2.0;
const SAME_SHARE: f32 = 0.02;

/// Pictures a bucket of [`Spots`] compares with; past them a box starts a spot of its own.
const SPOTS_PER_BUCKET: usize = 64;

/// Whether two picture boxes stand at the same place on their pages.
fn same_spot(a: &[f32; 4], b: &[f32; 4]) -> bool {
    let side = (a[2] - a[0]).abs().max((a[3] - a[1]).abs());
    let near = SAME_SPOT.max(SAME_SHARE * side);
    a.iter().zip(b).all(|(p, q)| (p - q).abs() <= near)
}

/// Pictures at their places, found by their lower left corner on a grid of 4 points. A spot
/// is one picture (by its identity, see `text::picture_id`) at one place: different pictures
/// at one place are different spots.
#[derive(Default)]
pub(crate) struct Spots {
    buckets: HashMap<(i32, i32), Vec<usize>>,
    boxes: Vec<([f32; 4], u64)>,
    /// The pages each spot is on, for the spots of [`SpotPages::only`].
    pages: Vec<PageRun>,
}

/// The pages something is on, added in any order, each once: the first, the last and how
/// many.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(crate) struct PageRun {
    first: u32,
    last: u32,
    count: usize,
}

impl PageRun {
    /// Adds page `n`, which was not added before.
    fn add(&mut self, n: u32) {
        if self.count == 0 {
            (self.first, self.last) = (n, n);
        } else {
            self.first = self.first.min(n);
            self.last = self.last.max(n);
        }
        self.count += 1;
    }

    /// How many pages.
    pub(crate) fn count(&self) -> usize {
        self.count
    }

    /// As words: `page 3`, `pages 1 and 2`, `pages 1 to 12` or, with gaps, `9 of the pages 1
    /// to 12`.
    fn words(&self) -> String {
        let (first, last) = (self.first, self.last);
        let running = (last - first) as usize + 1 == self.count;
        match self.count {
            0 | 1 => format!("page {first}"),
            2 if running => format!("pages {first} and {last}"),
            _ if running => format!("pages {first} to {last}"),
            n => format!("{n} of the pages {first} to {last}"),
        }
    }
}

impl Spots {
    fn cell(b: &[f32; 4]) -> (i32, i32) {
        ((b[0] / 4.0).floor() as i32, (b[1] / 4.0).floor() as i32)
    }

    /// The spot of picture `id` at `b`, if one is known.
    fn find(&self, b: &[f32; 4], id: u64) -> Option<usize> {
        let (cx, cy) = Self::cell(b);
        for dx in -1..=1 {
            for dy in -1..=1 {
                let Some(list) = self.buckets.get(&(cx + dx, cy + dy)) else {
                    continue;
                };
                if let Some(&k) = list
                    .iter()
                    .take(SPOTS_PER_BUCKET)
                    .find(|&&k| self.boxes[k].1 == id && same_spot(&self.boxes[k].0, b))
                {
                    return Some(k);
                }
            }
        }
        None
    }

    /// The spot of picture `id` at `b`, a new one when none is known.
    fn add(&mut self, b: &[f32; 4], id: u64) -> usize {
        if let Some(k) = self.find(b, id) {
            return k;
        }
        let k = self.boxes.len();
        self.boxes.push((*b, id));
        self.buckets.entry(Self::cell(b)).or_default().push(k);
        k
    }

    pub(crate) fn holds(&self, b: &[f32; 4], id: u64) -> bool {
        self.find(b, id).is_some()
    }

    /// The spot of picture `id` at `b`, with the pages it is on, if one is known.
    fn spot(&self, b: &[f32; 4], id: u64) -> Option<Furniture> {
        let spot = self.find(b, id)?;
        Some(Furniture {
            spot,
            pages: self.pages.get(spot).copied().unwrap_or_default(),
        })
    }
}

/// The spots of the pictures of the pages read so far, each with the pages it is on.
#[derive(Default)]
struct SpotPages {
    all: Spots,
    /// For each spot: the last read it was counted for, and the pages it is on.
    seen: Vec<(usize, PageRun)>,
    read: usize,
}

impl SpotPages {
    fn add(&mut self, items: &PageItems) {
        self.read += 1;
        for (i, b) in items.images.iter().enumerate() {
            let k = self
                .all
                .add(b, items.images_id.get(i).copied().unwrap_or(0));
            if k == self.seen.len() {
                self.seen.push((0, PageRun::default()));
            }
            if self.seen[k].0 != self.read {
                self.seen[k].0 = self.read;
                self.seen[k].1.add(items.page);
            }
        }
    }

    /// The spots on `keep(pages it is on, pages read)` pages, with their pages.
    fn only(&self, keep: impl Fn(usize, usize) -> bool) -> Spots {
        let mut out = Spots::default();
        for (k, &(_, pages)) in self.seen.iter().enumerate() {
            if keep(pages.count, self.read) {
                let (b, id) = self.all.boxes[k];
                let i = out.boxes.len();
                out.boxes.push((b, id));
                out.pages.push(pages);
                out.buckets.entry(Spots::cell(&b)).or_default().push(i);
            }
        }
        out
    }
}

/// `pages` by page number (see [`furniture`]).
fn in_page_order<'a>(pages: impl Iterator<Item = &'a PageItems>) -> Vec<&'a PageItems> {
    let mut pages: Vec<&PageItems> = pages.collect();
    pages.sort_by_key(|p| p.page);
    pages
}

/// The same picture drawn at the same place (within [`SAME_SPOT`]) on at least three pages
/// and on at least half of the pages read. When they are small, they are page furniture (a
/// logo in the margin, a strip along the edge), like a running header, and do not make a page
/// need vision.
///
/// The pages are taken in page order, whatever order they are handed in: a spot is the place
/// of the first picture found there, and later ones are compared with it, so the spots of a
/// picture that moves a little from page to page depend on the page looked at first.
pub(crate) fn furniture<'a>(pages: impl Iterator<Item = &'a PageItems>) -> Spots {
    let mut spots = SpotPages::default();
    for items in in_page_order(pages) {
        spots.add(items);
    }
    spots.only(|n, read| n >= 3 && n * 2 >= read)
}

/// The pictures drawn on every page of a file of two pages or more. In a file of two pages
/// they are the pictures of its template, as a footer line on both pages is furniture (see
/// `layout::Style::learn`); from three pages on, those at one place are [`furniture`].
#[derive(Default)]
pub(crate) struct Everywhere {
    /// By `PageItems::images_id`, anywhere on the page: such a picture is a logo.
    pub ids: HashSet<u64>,
    /// At one place (within [`SAME_SPOT`]) on both pages of a file of two: such a picture
    /// does not count toward the share of a page that needs vision. Empty for longer files,
    /// where such pictures are [`furniture`].
    pub spots: Spots,
}

/// The pictures on every page of a document of two pages or more. `count` is the
/// document's page count; when fewer pages were read, no picture is known to be on every
/// page.
pub(crate) fn on_every_page<'a>(
    pages: impl Iterator<Item = &'a PageItems>,
    count: usize,
) -> Everywhere {
    let mut spots = SpotPages::default();
    let mut read = 0usize;
    let mut found: Option<HashSet<u64>> = None;
    for items in in_page_order(pages) {
        read += 1;
        if count == 2 {
            spots.add(items);
        }
        let here: HashSet<u64> = items.images_id.iter().copied().collect();
        found = Some(match found {
            None => here,
            Some(mut all) => {
                all.retain(|id| here.contains(id));
                all
            }
        });
    }
    match found {
        Some(ids) if count >= 2 && read == count => Everywhere {
            ids,
            spots: spots.only(|n, read| n == read),
        },
        _ => Everywhere::default(),
    }
}

/// A picture of the page furniture: its place in the furniture's [`Spots`], and every page
/// it is on, also those rendered whole.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Furniture {
    pub spot: usize,
    pub pages: PageRun,
}

/// What a page shows that an agent may need to look at.
pub(crate) enum Seen {
    /// The whole page needs vision.
    Page(Vision),
    /// Only small pictures, each of at least 1 cm2, in the order the page draws them, how
    /// many more there are past the cap the caller can take, and how many drawings that look
    /// like codes are not read past [`crate::codes::MAX_REGIONS`].
    Small(Vec<Small>, usize, usize),
}

/// A small picture on a page that does not need vision as a whole.
pub(crate) struct Small {
    /// Its box in the visible page box (`PageItems::images`), where its crop is cut.
    pub b: [f32; 4],
    /// Its box in the frame of the runs (turned when the page is), which the text names.
    pub framed: [f32; 4],
    /// What the picture is (`PageItems::images_id`): equal pictures share one asset.
    pub id: u64,
    /// A logo: it needs no vision.
    pub logo: bool,
    /// The marked content id it was drawn in (`PageItems::images_mcid`).
    pub mcid: Option<u32>,
    /// How it is rendered again to be read for codes when its crop gives none: a likely code
    /// picture at its own resolution, a code drawn as paths at whole pixels a module.
    pub how: Option<How>,
    /// It looks like a code: a picture of 1-bit pixels or a region of paths that passed the
    /// code-shape test. One that gives no code says so.
    pub hint: bool,
    /// It is not a picture but a region of paths that may be a code.
    pub vector: bool,
    /// What it is among the page's primitives as the region engine takes them: the picture
    /// `PrimId::Picture(k)` of `PageItems::images[k]`, or the code `PrimId::Code(j)` of
    /// `PageItems::codes[j]` (see `engine::page_in`).
    pub prim: layoutregions::PrimId,
    /// It is page furniture (a picture at one place on many pages): its asset is named once,
    /// at its first place, with its pages.
    pub furniture: Option<Furniture>,
}

impl Small {
    /// It is a code printed with a barcode font.
    fn font(&self) -> bool {
        matches!(self.how, Some(How::Glyphs(..)))
    }
}

/// The top or bottom band of a page, as a share of its height, where a small picture is a
/// logo: the band of running headers and footers (`layout::BAND`).
const LOGO_BAND: f32 = 0.18;

/// The corner regions of a page, as a share of its width and height, where a small picture
/// is a logo.
const LOGO_CORNER: f32 = 0.2;

/// Whether box `b` lies wholly in the top or bottom band or in a corner region of a page `w`
/// by `h` points (all in one frame).
fn in_logo_place(b: &[f32; 4], w: f32, h: f32) -> bool {
    let (x0, y0) = (b[0].max(0.0), b[1].max(0.0));
    let (x1, y1) = (b[2].min(w), b[3].min(h));
    let band = y0 >= (1.0 - LOGO_BAND) * h || y1 <= LOGO_BAND * h;
    let side = x1 <= LOGO_CORNER * w || x0 >= (1.0 - LOGO_CORNER) * w;
    let end = y1 <= LOGO_CORNER * h || y0 >= (1.0 - LOGO_CORNER) * h;
    band || (side && end)
}

/// Whether picture `k` of a page looks like a barcode or QR code: near square, 1-bit pixels,
/// at least 21 a side.
fn looks_like_code(items: &PageItems, k: usize) -> bool {
    let b = items.images[k];
    let (w, h) = (b[2] - b[0], b[3] - b[1]);
    let square = (w - h).abs() <= 0.1 * w.max(h);
    square && items.images_code.get(k).copied().unwrap_or(false)
}

/// Pictures closer than this share of the page width and height (1 %) are one figure: a
/// picture in a logo place that is part of a figure reaching out of it is no logo.
pub(crate) const FIGURE_GAP: f32 = 0.01;

/// Pictures of one page (256) past which none is a logo of the template by its place:
/// finding the figures would take too long, so the pictures count toward the share as they
/// are. Those in a logo place are still called logos when the page does not need vision.
pub(crate) const FIGURE_PICTURES: usize = 256;

/// The visible part of box `b` on a page `width` by `height` points, in square points.
fn visible_in(b: &[f32; 4], width: f32, height: f32) -> f32 {
    let w = (b[2].min(width) - b[0].max(0.0)).max(0.0);
    let h = (b[3].min(height) - b[1].max(0.0)).max(0.0);
    w * h
}

/// For each of the pictures `shown` of page `info` (not page furniture): whether it is a
/// logo, and whether it is a logo of the template, which does not count toward the share of
/// a page that needs vision. A logo of the template does not look like a code and either lies
/// in a logo place, alone covers less than [`PICTURE_SHARE`] of the page and is no part of a
/// figure (pictures within [`FIGURE_GAP`], 1 % of the page, of each other) that reaches out
/// of the logo places or covers [`PICTURE_SHARE`] together, which is looked for on pages of
/// at most [`FIGURE_PICTURES`] (256);
/// or it stands at one place on every page (`everywhere`) and covers less than
/// [`FURNITURE_SHARE`]. A picture on every page somewhere is a logo too.
fn logos(
    info: &PageInfo,
    items: &PageItems,
    shown: &[usize],
    everywhere: &Everywhere,
) -> Vec<(bool, bool)> {
    let (width, height) = (info.width, info.height);
    let area = (width * height).max(1.0);
    let (fw, fh) = items.turn.size(width, height);
    let framed: Vec<[f32; 4]> = shown
        .iter()
        .map(|&k| items.turn.place_box(items.images[k], width, height))
        .collect();
    let code: Vec<bool> = shown.iter().map(|&k| looks_like_code(items, k)).collect();
    let repeated: Vec<bool> = shown
        .iter()
        .map(|&k| {
            let b = &items.images[k];
            let id = items.images_id.get(k).copied().unwrap_or(0);
            everywhere.spots.holds(b, id) && visible_in(b, width, height) < FURNITURE_SHARE * area
        })
        .collect();
    let in_place: Vec<bool> = (0..shown.len())
        .map(|i| {
            !code[i]
                && in_logo_place(&framed[i], fw, fh)
                && visible_in(&items.images[shown[i]], width, height) < PICTURE_SHARE * area
        })
        .collect();
    // Past the cap no picture is placed: all count toward the share, and those in a logo
    // place are still called logos.
    let searched = shown.len() <= FIGURE_PICTURES;
    let mut placed: Vec<bool> = in_place.iter().map(|&p| p && searched).collect();
    // A picture of content (not a code, not a logo by its place or its repeats) makes every
    // picture of its figure content.
    let (gx, gy) = (FIGURE_GAP * fw, FIGURE_GAP * fh);
    let near = |a: &[f32; 4], b: &[f32; 4]| {
        a[0] - gx <= b[2] && b[0] <= a[2] + gx && a[1] - gy <= b[3] && b[1] <= a[3] + gy
    };
    // At most [`FIGURE_PICTURES`] pictures are placed, so this takes at most that many steps
    // for each picture.
    let mut left: Vec<usize> = (0..shown.len()).filter(|&i| placed[i]).collect();
    let mut reach: Vec<usize> = if left.is_empty() {
        Vec::new()
    } else {
        (0..shown.len())
            .filter(|&i| !code[i] && !placed[i] && !repeated[i])
            .collect()
    };
    while let Some(i) = reach.pop() {
        left.retain(|&j| {
            let joined = near(&framed[i], &framed[j]);
            if joined {
                placed[j] = false;
                reach.push(j);
            }
            !joined
        });
        if left.is_empty() {
            break;
        }
    }
    // The placed pictures that are left, joined into figures by the same gap: a figure that
    // covers [`PICTURE_SHARE`] of the page together is content drawn as tiles or strips (a
    // photo, a chart, a banner), not logos.
    while let Some(start) = left.pop() {
        let mut figure = vec![start];
        let mut at = 0;
        while at < figure.len() {
            let i = figure[at];
            left.retain(|&j| {
                let joined = near(&framed[i], &framed[j]);
                if joined {
                    figure.push(j);
                }
                !joined
            });
            at += 1;
        }
        let covers: f32 = figure
            .iter()
            .map(|&i| visible_in(&items.images[shown[i]], width, height))
            .sum();
        if covers >= PICTURE_SHARE * area {
            for i in figure {
                placed[i] = false;
            }
        }
    }
    (0..shown.len())
        .map(|i| {
            let template = !code[i] && (placed[i] || repeated[i]);
            let id = items.images_id.get(shown[i]).copied().unwrap_or(0);
            let unsearched = !searched && in_place[i];
            (
                template || unsearched || (!code[i] && everywhere.ids.contains(&id)),
                template,
            )
        })
        .collect()
}

/// What on page `info` with the items read from it needs a look. The whole page needs
/// vision when it has no text layer over a picture (a scan), its glyphs have no Unicode
/// mapping, or it is only an invisible text layer over a picture (an OCR layer); or when its
/// pictures, without the page furniture `skip` and the logos of the template (see
/// [`logos`]), cover at least 2 % of it. Otherwise each of its pictures of at least 1 cm2 is
/// a small picture of its own, marked as a logo when it is one. At most `cap` small pictures
/// are kept, the first the page draws. With `boxes` a page that needs vision as a whole has
/// its picture boxes for vision targets (`Vision::pictures`).
pub(crate) fn vision(
    info: &PageInfo,
    items: &PageItems,
    skip: &Spots,
    everywhere: &Everywhere,
    cap: usize,
    boxes: bool,
) -> Option<Seen> {
    let (width, height) = (info.width, info.height);
    let area = (width * height).max(1.0);
    let visible = |b: &[f32; 4]| visible_in(b, width, height);
    let drawn: Vec<usize> = (0..items.images.len())
        .filter(|&k| visible(&items.images[k]) > 0.0)
        .collect();
    let covered = (drawn
        .iter()
        .map(|&k| visible(&items.images[k]))
        .sum::<f32>()
        / area)
        .min(1.0);
    // Furniture is small: a picture over a quarter of the page is content wherever it is.
    let (shown_at, furniture): (Vec<usize>, Vec<usize>) = drawn.into_iter().partition(|&k| {
        let b = &items.images[k];
        let id = items.images_id.get(k).copied().unwrap_or(0);
        !(skip.holds(b, id) && visible(b) < FURNITURE_SHARE * area)
    });
    let logo = logos(info, items, &shown_at, everywhere);
    let is_logo: Vec<bool> = logo.iter().map(|&(logo, _)| logo).collect();
    let pictured = (shown_at
        .iter()
        .zip(&logo)
        .filter(|(_, (_, template))| !template)
        .map(|(&k, _)| visible(&items.images[k]))
        .sum::<f32>()
        / area)
        .min(1.0);
    let visible_text = items.mapped > 0;
    let invisible_text = !items.hidden_layer.is_empty() || !items.invisible.is_empty();
    let mut words: Vec<String> = Vec::new();
    if !visible_text && !invisible_text && covered > SCAN_SHARE {
        words.push("no text layer".into());
    }
    if items.mapped == 0 && items.unmapped_visible > 0 {
        words.push("glyphs without a Unicode mapping".into());
    }
    if !visible_text && invisible_text && covered > SCAN_SHARE {
        words.push("only an invisible text layer".into());
    }
    let mut first = shown_at.first().map(|&k| items.images[k]);
    let large = pictured >= PICTURE_SHARE;
    if large {
        // Logos are counted too: they are on the page rendered.
        let k = shown_at.len();
        words.push(format!(
            "{k} {}",
            if k == 1 { "picture" } else { "pictures" }
        ));
    }
    // Pictures too small to make the page need vision are still not dropped: each one of at
    // least 1 cm2 is named with its box.
    let small: Vec<(usize, bool)> = if large {
        Vec::new()
    } else {
        shown_at
            .iter()
            .copied()
            .zip(logo.into_iter().map(|(logo, _)| logo))
            .filter(|&(k, _)| visible(&items.images[k]) >= SMALL_PICTURE)
            .collect()
    };
    let mut vectors: Vec<(usize, &crate::codes::VectorCode)> = items
        .codes
        .iter()
        .enumerate()
        .filter(|(_, c)| visible(&c.b) > 0.0)
        .collect();
    if !words.is_empty() {
        // The page is rendered whole: its small pictures are named in its alt text and not
        // cut out again.
        if let Some(&(k, _)) = small.first() {
            first = Some(items.images[k]);
            let small: Vec<usize> = small.iter().map(|&(k, _)| k).collect();
            words.push(small_pictures(items, &small));
        }
        // The page render is read cheaply; the likely codes are looked at again finer: codes
        // drawn as paths, then pictures that look like codes.
        let mut regions: Vec<Region> = vectors
            .iter()
            .map(|&(_, c)| Region {
                b: c.b,
                how: modules_how(c),
            })
            .collect();
        regions.extend(
            shown_at
                .iter()
                .filter(|&&k| looks_like_code(items, k))
                .filter_map(|&k| {
                    let (pw, ph) = items.images_px.get(k).copied()?;
                    Some(Region {
                        b: items.images[k],
                        how: How::Picture(pw, ph),
                    })
                }),
        );
        // Past the parts rendered again, many are kept to be checked, the rest counted.
        let past = regions.len().saturating_sub(PAGE_REGIONS + KEPT_REGIONS);
        regions.truncate(PAGE_REGIONS + KEPT_REGIONS);
        // The page's text cannot be read: the page is read whole. Else each picture is read
        // on its own, logos and page furniture of at least 1 cm2 named to be skipped.
        let scan = !visible_text && covered > SCAN_SHARE
            || items.mapped == 0 && items.unmapped_visible > 0;
        let pictures = if scan || !boxes {
            Vec::new()
        } else {
            let listed = |k: &usize| visible(&items.images[*k]) >= SMALL_PICTURE;
            let content: Vec<usize> = shown_at
                .iter()
                .zip(&is_logo)
                .filter(|(_, logo)| !**logo)
                .map(|(&k, _)| k)
                .collect();
            let logos: Vec<usize> = shown_at
                .iter()
                .zip(&is_logo)
                .filter(|(k, logo)| **logo && listed(k))
                .map(|(&k, _)| k)
                .collect();
            let furniture: Vec<(usize, Option<usize>)> = furniture
                .iter()
                .filter(|k| listed(k))
                .map(|&k| {
                    let id = items.images_id.get(k).copied().unwrap_or(0);
                    (k, skip.spot(&items.images[k], id).map(|f| f.pages.count()))
                })
                .collect();
            crate::targets::page_pictures(items, (width, height), &content, &logos, &furniture)
        };
        return Some(Seen::Page(Vision {
            alt: words.join(", "),
            first,
            regions,
            past,
            scan,
            pictures,
        }));
    }
    // Page furniture of at least 1 cm2 is read for codes too, once: a code on every page is
    // named at its first place.
    let furniture: Vec<usize> = furniture
        .into_iter()
        .filter(|&k| visible(&items.images[k]) >= SMALL_PICTURE)
        .collect();
    if small.is_empty() && vectors.is_empty() && furniture.is_empty() {
        return None;
    }
    // Drawings past the most a page reads are counted (the caller says them).
    let unread = vectors.len().saturating_sub(crate::codes::MAX_REGIONS);
    vectors.truncate(crate::codes::MAX_REGIONS);
    // Past `cap` the work for each picture is more than the caller may take.
    let more = (small.len() + vectors.len() + furniture.len()).saturating_sub(cap);
    let mut small = small;
    small.truncate(cap);
    let mut list: Vec<Small> = small
        .into_iter()
        .map(|(k, logo)| {
            let b = items.images[k];
            let framed = items.turn.place_box(b, width, height);
            let id = items.images_id.get(k).copied().unwrap_or(0);
            let code = looks_like_code(items, k);
            // Rendered again at its own resolution when its crop gives no code, if that is
            // finer than the page's render.
            let how = items.images_px.get(k).map(|&(pw, ph)| How::Picture(pw, ph));
            Small {
                prim: layoutregions::PrimId::Picture(u32::try_from(k).unwrap_or(u32::MAX)),
                b,
                framed,
                id,
                logo,
                mcid: items.images_mcid.get(k).copied().flatten(),
                how,
                hint: code,
                vector: false,
                furniture: None,
            }
        })
        .collect();
    let room = cap.saturating_sub(list.len());
    list.extend(vectors.into_iter().take(room).map(|(j, c)| Small {
        prim: layoutregions::PrimId::Code(u32::try_from(j).unwrap_or(u32::MAX)),
        b: c.b,
        framed: items.turn.place_box(c.b, width, height),
        id: c.id,
        logo: false,
        mcid: None,
        how: Some(modules_how(c)),
        hint: true,
        vector: true,
        furniture: None,
    }));
    let room = cap.saturating_sub(list.len());
    list.extend(furniture.into_iter().take(room).map(|k| {
        let b = items.images[k];
        let id = items.images_id.get(k).copied().unwrap_or(0);
        Small {
            prim: layoutregions::PrimId::Picture(u32::try_from(k).unwrap_or(u32::MAX)),
            b,
            framed: items.turn.place_box(b, width, height),
            id,
            logo: true,
            mcid: items.images_mcid.get(k).copied().flatten(),
            how: items.images_px.get(k).map(|&(pw, ph)| How::Picture(pw, ph)),
            hint: looks_like_code(items, k),
            vector: false,
            furniture: skip.spot(&b, id),
        }
    }));
    // With no room for any of them (`cap` 0), the counts are still said.
    if list.is_empty() && more == 0 && unread == 0 {
        return None;
    }
    Some(Seen::Small(list, more, unread))
}

/// Whether picture box `b` on a page of `size` points is large enough (1 cm2 visible, see
/// [`SMALL_PICTURE`]) to be listed on its own.
pub(crate) fn listed_size(b: &[f32; 4], size: (f32, f32)) -> bool {
    visible_in(b, size.0, size.1) >= SMALL_PICTURE
}

/// How many pictures page `info` draws, in part or whole within the page, that are smaller
/// than [`SMALL_PICTURE`] (1 cm2, a fixed size, not a share of the page): too small to be
/// listed one by one, they are counted.
pub(crate) fn very_small(info: &PageInfo, items: &PageItems) -> usize {
    items
        .images
        .iter()
        .map(|b| visible_in(b, info.width, info.height))
        .filter(|&v| v > 0.0 && v < SMALL_PICTURE)
        .count()
}

/// The alt text for small pictures `small` of a page that needs vision as a whole: how many,
/// and the box of each of the first [`SMALL_LISTED`] in points. Codes read from them are
/// listed with the page's asset.
fn small_pictures(items: &PageItems, small: &[usize]) -> String {
    let n = small.len();
    let mut boxes: Vec<String> = small
        .iter()
        .take(SMALL_LISTED)
        .map(|&k| box_words(&items.images[k]))
        .collect();
    if n > SMALL_LISTED {
        boxes.push(format!("{} more", n - SMALL_LISTED));
    }
    format!(
        "{n} small {} ({})",
        if n == 1 { "picture" } else { "pictures" },
        boxes.join("; ")
    )
}

/// How a region of the page that may be a code is rendered again: by its modules, as a
/// code drawn as paths or one printed with a barcode font.
fn modules_how(c: &crate::codes::VectorCode) -> How {
    if c.font {
        How::Glyphs(c.module)
    } else {
        How::Modules(c.module)
    }
}

/// What a picture that looks like a code but gives none is called, after its box.
const UNREAD_WORDS: &str = ", barcode or QR code found, not decoded";

/// What a drawing of paths that passed the code-shape test is called.
const DRAWING: &str = "a drawing that looks like a barcode or QR code";

/// What a code printed with a barcode font is called.
const FONT_CODE: &str = "a barcode printed in a barcode font";

/// `box 40, 760 to 100, 800`: a box in whole points.
fn box_words(b: &[f32; 4]) -> String {
    let r = |v: f32| v.round() as i64;
    format!("box {}, {} to {}, {}", r(b[0]), r(b[1]), r(b[2]), r(b[3]))
}

/// What a small picture is called before it is read for codes: a code drawn as paths, a
/// logo, or a small picture (which needs vision).
fn small_name(logo: bool, vector: bool, font: bool) -> &'static str {
    if font {
        "barcode printed in a barcode font"
    } else if vector {
        "barcode or QR code"
    } else if logo {
        "logo or small picture"
    } else {
        "small picture"
    }
}

/// The words for one place of a small picture: `small picture, box 40, 760 to 100, 800`.
pub(crate) fn place_alt(s: &Small) -> String {
    format!(
        "{}, {}",
        small_name(s.logo, s.vector, s.font()),
        box_words(&s.framed)
    )
}

/// The words of one place `alt` (from [`place_alt`]) once its picture was read for codes:
/// named after the codes read, or marked as a code not decoded or not scanned, or as it was
/// when reading changed nothing; `more` follows.
fn reread_place(alt: &str, read: Option<&Reread>, more: &str) -> String {
    let rest = alt.find(", box ").map_or(alt, |i| &alt[i + 2..]);
    match read {
        Some(Reread::Codes(name)) => format!("{name}, {rest}{more}"),
        Some(Reread::Unread) => format!("{alt}{UNREAD_WORDS}{more}"),
        Some(Reread::Drawing(scanned, name)) => {
            format!("{name}, {rest}, {}{more}", drawing_words(*scanned))
        }
        None => format!("{alt}{more}"),
    }
}

fn drawing_words(scanned: bool) -> &'static str {
    if scanned {
        "not decoded"
    } else {
        "not scanned"
    }
}

/// What reading a small picture for codes changed.
#[derive(Clone)]
enum Reread {
    /// The kinds of codes read: `QR Code`, `QR Code and Code 128`.
    Codes(String),
    /// It looks like a code, but none was read.
    Unread,
    /// A drawing of paths that looks like a code, or a code printed with a barcode font, gave
    /// none (`true`), or was not rendered again to be read (`false`, a loss says why); with
    /// what it is called ([`DRAWING`] or [`FONT_CODE`]).
    Drawing(bool, &'static str),
}

/// The places of one small picture asset: the page and box of each of the first
/// [`SMALL_LISTED`], the pages it is on (at most [`SMALL_LISTED`] named), and how many places
/// there are.
#[derive(Default)]
pub(crate) struct Places {
    listed: Vec<(u32, [f32; 4])>,
    pages: Vec<u32>,
    more_pages: usize,
    count: usize,
    /// The last page a place was added on: places come in page order.
    last: u32,
    /// The pages of its places.
    run: PageRun,
    /// For page furniture: every page it is on, also the pages rendered whole, where it is
    /// not listed.
    stands: Option<PageRun>,
    /// Every place is a logo: the asset needs no vision.
    pub logo: bool,
    /// It is a region of paths, not a picture.
    vector: bool,
    /// It is a code printed with a barcode font.
    font: bool,
    /// One of its places looks like a code.
    hint: bool,
    /// Every place is page furniture.
    furniture: bool,
    /// What reading it for codes changed.
    read: Option<Reread>,
    /// The words of reads that are not listed, each after a comma.
    unconfirmed: String,
}

impl Places {
    /// The places of the small picture `s`, first seen on page `n`.
    pub(crate) fn new(n: u32, s: &Small) -> Places {
        let mut p = Places {
            logo: true,
            vector: s.vector,
            font: s.font(),
            furniture: true,
            stands: s.furniture.map(|f| f.pages),
            ..Places::default()
        };
        p.add(n, s);
        p
    }

    /// Adds the place of `s` on page `n`. One place that is not a logo makes the asset need
    /// vision.
    pub(crate) fn add(&mut self, n: u32, s: &Small) {
        if self.listed.len() < SMALL_LISTED {
            self.listed.push((n, s.framed));
        }
        if n != self.last {
            self.run.add(n);
            if self.pages.len() < SMALL_LISTED {
                self.pages.push(n);
            } else {
                self.more_pages += 1;
            }
            self.last = n;
        }
        self.count += 1;
        self.logo &= s.logo;
        self.hint |= s.hint;
        self.furniture &= s.furniture.is_some();
    }

    /// The pages it is on: for page furniture every page it stands on, else the pages of its
    /// places.
    fn on_pages(&self) -> PageRun {
        match self.stands {
            Some(stands) if self.furniture => stands,
            _ => self.run,
        }
    }

    /// The page of its first place.
    fn first_page(&self) -> u32 {
        self.pages.first().copied().unwrap_or(0)
    }

    pub(crate) fn alt(&self) -> String {
        let name = match &self.read {
            Some(Reread::Codes(name)) => name.as_str(),
            Some(Reread::Drawing(_, name)) => name,
            _ => small_name(self.logo, self.vector, self.font),
        };
        let drawing = match self.read {
            Some(Reread::Drawing(scanned, _)) => format!(", {}", drawing_words(scanned)),
            _ => String::new(),
        };
        let code = match self.read {
            Some(Reread::Unread) => UNREAD_WORDS,
            Some(Reread::Drawing(..)) => drawing.as_str(),
            _ => "",
        };
        let code = format!("{code}{}", self.unconfirmed);
        let first = self
            .listed
            .first()
            .map(|(_, b)| box_words(b))
            .unwrap_or_default();
        // Page furniture stands at one place: it is named there, with its pages.
        let on = self.on_pages();
        if self.furniture && on.count > 1 {
            return format!("{name}, {first}{code}, on {}", on.words());
        }
        if self.count == 1 {
            return format!("{name}, {first}{code}");
        }
        let mut pages: Vec<String> = self.pages.iter().map(u32::to_string).collect();
        if self.more_pages > 0 {
            pages.push(format!("{} more", self.more_pages));
        }
        let mut places: Vec<String> = self
            .listed
            .iter()
            .map(|(n, b)| format!("{} on page {n}", box_words(b)))
            .collect();
        if self.count > self.listed.len() {
            let more = self.count - self.listed.len();
            places.push(format!(
                "{more} more {}",
                if more == 1 { "place" } else { "places" }
            ));
        }
        let word = if self.pages.len() + self.more_pages == 1 {
            "page"
        } else {
            "pages"
        };
        format!(
            "{name}{code}, {} places on {word} {}: {}",
            self.count,
            pages.join(", "),
            places.join("; ")
        )
    }
}

/// The top middle of the first picture in the frame of the runs (`turn` of a page `width`
/// by `height`), where the run nearest to it is looked for.
pub(crate) fn picture_top(v: &Vision, turn: Turn, width: f32, height: f32) -> Option<(f32, f32)> {
    let b = turn.place_box(v.first?, width, height);
    Some(((b[0] + b[2]) / 2.0, b[1].max(b[3])))
}

/// The anchor of a block.
fn anchor_of(block: &Block) -> Option<&Anchor> {
    match block {
        Block::Section { anchor, .. }
        | Block::Heading { anchor, .. }
        | Block::Paragraph { anchor, .. }
        | Block::List { anchor, .. }
        | Block::Table { anchor, .. }
        | Block::Code { anchor, .. }
        | Block::Spatial { anchor, .. }
        | Block::Quote { anchor, .. }
        | Block::Math { anchor, .. }
        | Block::Media { anchor, .. }
        | Block::Callout { anchor, .. }
        | Block::Rule { anchor, .. }
        | Block::ModelRead { anchor, .. }
        | Block::Task { anchor, .. } => anchor.as_ref(),
    }
}

/// The index of the first block with each anchor.
pub(crate) fn anchor_index(blocks: &[Block]) -> HashMap<Anchor, usize> {
    crate::work::add(blocks.len() as u64);
    let mut out = HashMap::new();
    for (i, b) in blocks.iter().enumerate() {
        if let Some(a) = anchor_of(b) {
            out.entry(a.clone()).or_insert(i);
        }
    }
    out
}

/// Where a picture goes among `len` blocks whose anchors `anchored` knows: after the block
/// anchored `at` when the run found there stands above the picture, else before it. Without
/// such a block it goes at the end.
pub(crate) fn position(
    anchored: &HashMap<Anchor, usize>,
    len: usize,
    at: Option<&Anchor>,
    after: bool,
) -> usize {
    match at.and_then(|a| anchored.get(a)) {
        Some(&i) if after => i + 1,
        Some(&i) => i,
        None => len,
    }
}

/// `blocks` with `media` put in, each before the block at its index (at the end past the
/// last), in one pass. `media` is sorted by index; pictures at one index keep their order.
pub(crate) fn merge(blocks: Vec<Block>, media: Vec<(usize, Block)>) -> Vec<Block> {
    crate::work::add((blocks.len() + media.len()) as u64);
    let mut out = Vec::with_capacity(blocks.len() + media.len());
    let mut media = media.into_iter().peekable();
    for (i, b) in blocks.into_iter().enumerate() {
        while let Some((_, m)) = media.next_if(|(at, _)| *at <= i) {
            out.push(m);
        }
        out.push(b);
    }
    out.extend(media.map(|(_, m)| m));
    out
}

/// A page to render: for its own asset when it needs vision, or to cut its small pictures
/// out. Also whether a limit cut its text, and whether its text came from the fallback
/// parser (its content is then missing in the canonical copy).
pub(crate) struct Need {
    pub page: u32,
    /// The index of the page's asset in the document, when the whole page needs vision.
    pub whole: Option<usize>,
    /// The small pictures first seen on this page, in reading order.
    pub crops: Vec<Crop>,
    /// The lower left corner of the visible page box in user space (`PageItems::origin`).
    pub origin: (f32, f32),
    pub cut: bool,
    pub fallback: bool,
    /// Parts of a page that needs vision as a whole to be read again for codes: the first
    /// [`PAGE_REGIONS`] are rendered again, the others only named (`Vision::regions`).
    pub regions: Vec<Region>,
    /// How many more such parts there are, not checked (`Vision::past`).
    pub past: usize,
    /// How the frame of the page's text is turned, and the size of the visible page box:
    /// the box of a code read from the page is given in that frame.
    pub turn: Turn,
    pub size: (f32, f32),
    /// The page draws few enough pictures to be rendered only to be read for codes, without
    /// files: at most [`SCAN_PICTURES`].
    pub light: bool,
    /// The codes printed with a barcode font on this page whose values their glyphs print
    /// are known: their box and values (see [`glyph_values`]).
    pub glyphs: Vec<([f32; 4], Glyphs)>,
}

/// The most pictures a page may draw to be rendered only to be read for codes.
pub(crate) const SCAN_PICTURES: usize = 1_000;

/// A small picture, or a region of text kept as laid out, to cut out of its page's render.
pub(crate) struct Crop {
    /// The index of its asset in the document.
    pub asset: usize,
    /// Its box in the visible page box.
    pub b: [f32; 4],
    /// How it is rendered again when its crop gives no code (`Small::how`).
    pub how: Option<How>,
    /// A region of text kept as laid out ([`region_asset`]): cut out to be looked at with
    /// files, never read for codes (its text is read, and a code in it is a picture or a
    /// drawing of its own). Without files no page is rendered for it.
    pub text: bool,
}

/// The most regions of text kept as laid out one file gets a picture of. Each is a picture
/// the calling agent is asked to look at and a PNG in the output, and each page that holds
/// one is rendered: fifty keep that to the pictures of a few busy pages. Past them the
/// regions keep their lines and their loss, and one loss says how many got no picture.
pub(crate) const MAX_REGION_PICTURES: usize = 50;

/// The asset of the `k`-th region of text kept as laid out on page `n` (from 1), the block
/// anchored `block` (the first block of a run), with the words `alt` ([`region_alt`]): listed
/// as needing vision, without a file until its page is rendered.
pub(crate) fn region_asset(n: u32, k: usize, block: Option<Anchor>, alt: String) -> Asset {
    Asset {
        shows: block,
        ..picture_asset(format!("page-{n}-region-{k}"), alt, None, true)
    }
}

/// The words of the picture of a region of text kept as laid out: the block it shows and its
/// box in the frame of the page's text, `text kept as laid out at p3:b41, box 40, 500 to
/// 300, 560`. A picture of a run of blocks names the first and the `last`: `at p2:b7 to
/// p2:b8`. The anchor ties a row of the list of pictures to its block also without a file.
pub(crate) fn region_alt(
    first: Option<&Anchor>,
    last: Option<&Anchor>,
    framed: &[f32; 4],
) -> String {
    let at = match (first, last) {
        (Some(first), Some(last)) => format!(" at {} to {}", first.0, last.0),
        (Some(first), None) => format!(" at {}", first.0),
        (None, _) => String::new(),
    };
    format!("text kept as laid out{at}, {}", box_words(framed))
}

/// The asset of page `n`, listed without a file until it is rendered.
pub(crate) fn asset(n: u32, alt: String, caption: Option<String>) -> Asset {
    picture_asset(format!("page-{n}"), alt, caption, true)
}

/// A picture asset, listed without a file until it is rendered.
pub(crate) fn picture_asset(
    id: String,
    alt: String,
    caption: Option<String>,
    needs_vision: bool,
) -> Asset {
    Asset {
        id,
        path: None,
        sha256: String::new(),
        mime: "image/png".into(),
        caption,
        alt: Some(alt),
        needs_vision,
        ..Asset::default()
    }
}

/// The margin around a small picture's crop, in pixels.
pub(crate) const CROP_MARGIN: u32 = 8;

/// What was not written because a limit was reached: the page it began on, why, and how many
/// pages and small pictures.
struct LeftOut {
    first: u32,
    /// What the first one left out is: `page 3 is not rendered`.
    what: String,
    why: String,
    pages: usize,
    pictures: usize,
    /// Files are written; else pages are rendered only to be read for codes.
    files: bool,
}

impl LeftOut {
    fn page(n: u32, why: String, files: bool) -> LeftOut {
        LeftOut {
            first: n,
            what: format!("page {n} {}", not_done(files)),
            why,
            pages: 1,
            pictures: 0,
            files,
        }
    }

    /// `pictures` small pictures, the first being `id` on page `n`.
    fn pictures(n: u32, id: &str, pictures: usize, why: String, files: bool) -> LeftOut {
        LeftOut {
            first: n,
            what: if files {
                format!("picture {id} is not written")
            } else {
                format!("picture {id} is not scanned for barcodes")
            },
            why,
            pages: 0,
            pictures,
            files,
        }
    }

    fn words(&self) -> String {
        let (n, why) = (self.first, &self.why);
        let s = |k: usize| if k == 1 { "" } else { "s" };
        let done = if self.files {
            "written"
        } else {
            "scanned for barcodes"
        };
        let pages = if self.files {
            "rendered"
        } else {
            "scanned for barcodes"
        };
        match (self.pages, self.pictures) {
            (1, 0) | (0, 1) => format!("{}: {why}", self.what),
            (k, 0) => {
                format!("{k} pages that need vision are not {pages}, from page {n} on: {why}")
            }
            (0, k) => format!("{k} small pictures are not {done}, from page {n} on: {why}"),
            (k, m) => format!(
                "{k} page{} that need vision and {m} small picture{} are not {done}, from page \
                 {n} on: {why}",
                s(k),
                s(m)
            ),
        }
    }
}

/// What a page that is not rendered is called in a loss: with files the page is not
/// rendered; without, it is only not read for codes.
fn not_done(files: bool) -> &'static str {
    if files {
        "is not rendered"
    } else {
        "is not scanned for barcodes"
    }
}

/// The small pictures of `need` not handled on an earlier page and not counted in a loss: an
/// asset shared with earlier pages is cut from the first page that renders. A region of text
/// kept as laid out is none of them: it is cut out after every picture of the file
/// ([`region_pictures`]).
fn pending<'n>(
    need: &'n Need,
    counted: &HashSet<usize>,
    handled: &HashSet<usize>,
) -> Vec<&'n Crop> {
    need.crops
        .iter()
        .filter(|c| !c.text)
        .filter(|c| !handled.contains(&c.asset) && !counted.contains(&c.asset))
        .collect()
}

/// The regions of text kept as laid out that got no picture file because the time or the
/// room for extracted pictures ran out: the page of the first, how many, and why. They keep
/// their lines and stay listed, so nothing of the file is unread.
struct RegionsOut {
    first: u32,
    regions: usize,
    why: String,
}

impl RegionsOut {
    fn words(&self) -> String {
        let (n, why) = (self.first, &self.why);
        match self.regions {
            1 => format!("1 region kept as laid out gets no picture file, on page {n}: {why}"),
            k => {
                format!("{k} regions kept as laid out get no picture file, from page {n} on: {why}")
            }
        }
    }
}

/// Cuts the pictures of the regions of text kept as laid out out of renders of their pages,
/// with files only and after every page and small picture of the file: a region's lines are
/// read, so its picture never takes time or room from a picture that holds what the text
/// does not. These renders do not count against [`MAX_RENDERS`]: a file lists at most
/// [`MAX_REGION_PICTURES`] regions. A page that already said why it is not rendered
/// (`failed`) says nothing again; a page not rendered here says so as Info, and so does the
/// one loss for the regions the time or the blob room left without a file. None of that
/// makes the read partial.
fn region_pictures(
    needs: &[Need],
    pages: &mut Pages<'_>,
    scans: &mut Scans,
    failed: &HashMap<u32, LossReason>,
    out: &mut Out,
) {
    let mut left_out: Option<RegionsOut> = None;
    let mut handled: HashSet<usize> = HashSet::new();
    for need in needs.iter().filter(|n| n.whole.is_none()) {
        let n = need.page;
        let todo: Vec<&Crop> = need.crops.iter().filter(|c| c.text).collect();
        if todo.is_empty() {
            continue;
        }
        if let Some(left) = &mut left_out {
            left.regions += todo.len();
            continue;
        }
        if failed.contains_key(&n) {
            continue;
        }
        let not_rendered = |why: LossReason, what: String, out: &mut Out| {
            let what = format!("page {n} {}: {what}", not_done(true));
            out.loss_info(format!("p{n}"), what, why, Severity::Info);
        };
        if need.fallback {
            not_rendered(
                LossReason::Unsupported,
                "its text was read with the fallback parser, and the renderer reads only the \
                 object layer's copy, where its content is missing"
                    .into(),
                out,
            );
            continue;
        }
        if need.cut {
            not_rendered(
                LossReason::Limit,
                "a limit cut its text, so its content is more than a render may take".into(),
                out,
            );
            continue;
        }
        let page = match pages.page(n) {
            Ok(page) => page,
            Err(Failed::Limit(why)) => {
                left_out = Some(RegionsOut {
                    first: n,
                    regions: todo.len(),
                    why,
                });
                continue;
            }
            Err(Failed::Room(why)) => {
                not_rendered(LossReason::Limit, why, out);
                continue;
            }
            Err(Failed::Damaged(why)) => {
                not_rendered(LossReason::Damaged, why, out);
                continue;
            }
        };
        let mut cut = Cut {
            need,
            todo: &todo,
            files: true,
            handled: &mut handled,
        };
        left_out = cut.run(page, pages, scans, out).map(|left| RegionsOut {
            first: n,
            regions: left.pictures,
            why: left.why,
        });
    }
    if let Some(left) = left_out {
        out.loss_info(
            format!("p{}", left.first),
            left.words(),
            LossReason::Limit,
            Severity::Info,
        );
    }
}

/// Renders the pages of `needs`: a page that needs vision into a blob of its asset (with
/// `extract_assets`), a page with small pictures into one blob for each picture first seen
/// there, cut from the render. Each render is read for barcodes and QR codes on its pixels,
/// with or without `extract_assets`, and so are parts of it rendered again at a finer scale.
/// One render buffer lives at a time, besides a part rendered again. What is not rendered
/// gets a loss: one per page for a page cap or a render that failed, one for all that is left
/// past the render count, the blob room or the time. Returns what the scans read.
pub(crate) fn render_pages(
    pdf: &Pdf,
    needs: &[Need],
    opts: &ReadOptions,
    budget: &Budget,
    out: &mut Out,
) -> Scans {
    let files = opts.extract_assets;
    let mut scans = Scans::new(budget);
    // What the vision targets want rendered (see `crate::targets`).
    let mut targets = out.targets.take();
    if let Some(t) = targets.as_deref_mut() {
        t.plan(needs, out);
    }
    out.targets = targets;
    let for_targets = out
        .targets
        .as_deref()
        .map(|t| t.plan.all_pages())
        .unwrap_or_default();
    if needs.is_empty() && for_targets.is_empty() {
        return scans;
    }
    // A page rendered only for targets says once why the renderer could not start.
    let targets_not_rendered = |out: &mut Out, why: &str, reason: LossReason| {
        let needed: HashSet<u32> = needs.iter().map(|n| n.page).collect();
        for &n in for_targets.iter().filter(|n| !needed.contains(n)) {
            crate::targets::not_rendered(n, reason, why, out);
        }
    };
    // Without files a page is rendered only to be read for codes: what is not is a gap in
    // that reading, not in the text, and the page still says it needs vision.
    let severity = if files {
        Severity::Warning
    } else {
        Severity::Info
    };
    // A gap keeps its true reason; without files it does not make the read partial.
    let note = move |out: &mut Out, location: String, what: String, why: LossReason| {
        if files {
            out.loss(location, what, why, severity);
        } else {
            out.loss_info(location, what, why, severity);
        }
    };
    // The renderer opens the file again and holds its own page list while it renders.
    let Some(_list) = crate::text::PageList::of(pdf) else {
        let why = format!(
            "the renderer's list of the {} pages would take about {} bytes, more than the \
             object limit leaves after the objects of the file",
            pdf.page_count(),
            crate::text::page_list_bytes(pdf.page_count())
        );
        for need in needs {
            note(
                out,
                format!("p{}", need.page),
                format!("page {} {}: {why}", need.page, not_done(files)),
                LossReason::Limit,
            );
        }
        targets_not_rendered(out, &why, LossReason::Limit);
        return scans;
    };
    let opened = panic::catch_unwind(AssertUnwindSafe(|| {
        hayro_syntax::Pdf::new(pdf.canonical_shared())
    }));
    let doc = match opened {
        Ok(Ok(doc)) if doc.pages().len() == pdf.page_count() as usize => doc,
        found => {
            let why = match found {
                Ok(Ok(doc)) => format!(
                    "the renderer finds {} pages where the object layer finds {}",
                    doc.pages().len(),
                    pdf.page_count()
                ),
                Ok(Err(e)) => format!("the renderer cannot open the file ({e:?})"),
                Err(_) => "the renderer stopped with an internal error".to_string(),
            };
            for need in needs {
                note(
                    out,
                    format!("p{}", need.page),
                    format!("page {} {}: {why}", need.page, not_done(files)),
                    LossReason::Damaged,
                );
            }
            targets_not_rendered(out, &why, LossReason::Damaged);
            return scans;
        }
    };
    let limits = crate::open::limits(budget);
    let stop = || budget.check_time().is_err();
    let sizes = |n: u32, g: u16| pdf.unpacked_size(n, g);
    let facts = cost::Facts {
        sizes: &sizes,
        limits: &limits,
        stop: &stop,
    };
    let room = budget.limits().max_memory_bytes / 4;
    let mut pages = Pages {
        doc: &doc,
        budget,
        room,
        facts: &facts,
        seen: HashSet::new(),
        clips: 0,
    };
    // What is left out for the render count, the blob room or the time, and the small
    // pictures it counts.
    let mut left_out: Option<LeftOut> = None;
    let mut counted: HashSet<usize> = HashSet::new();
    // The small pictures cut out (with files) or read for codes (without).
    let mut handled: HashSet<usize> = HashSet::new();
    // Why each page with small pictures was not rendered.
    let mut failed: HashMap<u32, LossReason> = HashMap::new();
    let mut rendered = 0;
    // Pages not rendered to be read for codes because they draw too many pictures.
    let mut heavy: Vec<u32> = Vec::new();
    for need in needs {
        let n = need.page;
        // A page with small pictures only is rendered for those not handled yet.
        let todo = pending(need, &counted, &handled);
        if need.whole.is_none() && todo.is_empty() {
            continue;
        }
        // Without files, a page is rendered only to be read for codes: while there is time
        // for that, and when it draws few enough pictures to render fast.
        if !files {
            if !need.light {
                heavy.push(n);
                continue;
            }
            if !scans.stopped() && scans.past() {
                scans.halt_time(n, budget);
                continue;
            }
            if scans.stopped() {
                scans.skip(n);
                continue;
            }
        }
        let mut fail = |why: LossReason, what: String, out: &mut Out| {
            let what = format!("page {n} {}: {what}", not_done(files));
            note(out, format!("p{n}"), what, why);
            failed.insert(n, why);
        };
        if let Some(left) = &mut left_out {
            match need.whole {
                Some(_) => left.pages += 1,
                None => {
                    left.pictures += todo.len();
                    counted.extend(todo.iter().map(|c| c.asset));
                }
            }
            continue;
        }
        let first_out = |why: String, counted: &mut HashSet<usize>| match need.whole {
            Some(_) => LeftOut::page(n, why, files),
            None => {
                counted.extend(todo.iter().map(|c| c.asset));
                let mut left = LeftOut::page(n, why, files);
                left.pages = 0;
                left.pictures = todo.len();
                left
            }
        };
        if rendered == MAX_RENDERS {
            left_out = Some(first_out(
                format!("a file renders at most {MAX_RENDERS} pages"),
                &mut counted,
            ));
            continue;
        }
        if need.fallback {
            fail(
                LossReason::Unsupported,
                "its text was read with the fallback parser, and the renderer reads only the \
                 object layer's copy, where its content is missing"
                    .into(),
                out,
            );
            continue;
        }
        if need.cut {
            fail(
                LossReason::Limit,
                "a limit cut its text, so its content is more than a render may take".into(),
                out,
            );
            continue;
        }
        let page = match pages.page(n) {
            Ok(page) => page,
            Err(Failed::Limit(why)) => {
                left_out = Some(first_out(why, &mut counted));
                continue;
            }
            Err(Failed::Room(why)) => {
                fail(LossReason::Limit, why, out);
                continue;
            }
            Err(Failed::Damaged(why)) => {
                fail(LossReason::Damaged, why, out);
                continue;
            }
        };
        rendered += 1;
        match need.whole {
            Some(asset) => {
                // The page render is read cheaply at its own scale; the likely codes on it
                // are looked at again finer below.
                let page_read = scans
                    .read(n, asset, &page, Some((need, None)), budget, true)
                    .is_some();
                // Codes printed in the page's pictures that the decoder did not read are
                // looked for in its render, as codes drawn as paths are.
                let until = scans.until;
                let late = || Instant::now() >= until || budget.check_time().is_err();
                let printed = page_read.then(|| printed_codes(&page, need, pages.room, &late));
                // A search cut by the time for reading codes is a time stop of the read.
                if printed.is_some() && late() {
                    scans.halt_time(n, budget);
                }
                // A vision target wants the render too: the PNG is written once.
                let wanted = out
                    .targets
                    .as_deref()
                    .is_some_and(|t| t.plan.pages.contains(&n));
                if files || wanted {
                    let (transform, size) =
                        (page.transform, (page.pixmap.width(), page.pixmap.height()));
                    match encode(page.pixmap) {
                        Ok(png) => {
                            // The file is kept first: a target's render never takes the room
                            // of a file the read writes.
                            let copy = wanted.then(|| png.clone());
                            if files && let Err(why) = keep(png, asset, out) {
                                left_out = Some(LeftOut::page(n, why, files));
                            }
                            if let Some(png) = copy {
                                crate::targets::keep_page(&png, n, transform, size, out);
                            }
                        }
                        Err(why) if files => fail(LossReason::Damaged, why, out),
                        Err(why) => crate::targets::not_rendered(n, LossReason::Damaged, &why, out),
                    }
                } else {
                    drop(page);
                }
                let mut read = vec![false; need.regions.len()];
                for (k, region) in need.regions.iter().enumerate().take(PAGE_REGIONS) {
                    if scans.stopped() {
                        break;
                    }
                    if let Ok(r) = pages.region(n, need, region, 0, &mut scans) {
                        read[k] = scans
                            .read(n, asset, &r, Some((need, Some(region))), budget, false)
                            .is_some();
                    }
                }
                scans.regions_unread(asset, need, &read);
                if let Some(printed) = printed {
                    scans.printed_unread(asset, need, printed);
                }
            }
            None => {
                let mut cut = Cut {
                    need,
                    todo: &todo,
                    files,
                    handled: &mut handled,
                };
                left_out = cut.run(page, &mut pages, &mut scans, out);
                if left_out.is_some() {
                    counted.extend(
                        todo.iter()
                            .filter(|c| !handled.contains(&c.asset))
                            .map(|c| c.asset),
                    );
                }
            }
        }
    }
    if let Some(left) = left_out {
        note(
            out,
            format!("p{}", left.first),
            left.words(),
            LossReason::Limit,
        );
    }
    if files {
        region_pictures(needs, &mut pages, &mut scans, &failed, out);
    }
    if let Some(&first) = heavy.first() {
        let what = if heavy.len() == 1 {
            format!("page {first} is")
        } else {
            format!("{} pages are", heavy.len())
        };
        // A bound of the scan: those pages keep their need of vision, so the read stays
        // complete.
        out.loss_info(
            format!("p{first}"),
            format!(
                "{what} not scanned for barcodes, from page {first} on: without an output \
                 directory a page is rendered only to look for codes, and these draw more than \
                 {SCAN_PICTURES} pictures"
            ),
            LossReason::Limit,
            Severity::Info,
        );
    }
    if files {
        unwritten(needs, &counted, &failed, out);
    }
    target_renders(&mut pages, &mut rendered, files, &failed, out);
    scans
}

/// The most pages a file renders, for targets too ([`MAX_RENDERS`]); a test may set fewer.
fn target_render_cap() -> usize {
    #[cfg(test)]
    if let Some(cap) = TARGET_RENDER_CAP.with(std::cell::Cell::get) {
        return cap;
    }
    MAX_RENDERS
}

#[cfg(test)]
thread_local! {
    /// A smaller [`MAX_RENDERS`] for the renders of targets, in tests.
    pub(crate) static TARGET_RENDER_CAP: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
}

/// Cuts the crop of a small picture at `user` (points in user space) out of `page` and
/// writes it as PNG, as a crop is cut for its file: with [`CROP_MARGIN`], and only when the
/// render, the crop and its PNG fit `room` bytes. Else why not.
fn cut_crop(page: &Rendered, user: [f32; 4], room: u64) -> Result<Vec<u8>, (LossReason, String)> {
    let held = u64::from(page.pixmap.width()) * u64::from(page.pixmap.height()) * 4;
    let Some(rect) = crop_rect(page, user, CROP_MARGIN) else {
        return Err((
            LossReason::Damaged,
            "its box lies outside the rendered page".into(),
        ));
    };
    let takes = held + rect.pixels() * cost::PNG_BYTES;
    if takes > room {
        return Err((
            LossReason::Limit,
            format!(
                "that would take {takes} bytes, more than the {room} bytes a render may take (a \
                 quarter of the memory limit)"
            ),
        ));
    }
    encode(crop(page, rect)).map_err(|why| (LossReason::Damaged, why))
}

/// Renders what the vision targets still want (`crate::targets::Plan`): pages that need no
/// vision but the selection reaches, pages the renders above left out, and the crops of
/// small pictures not cut there. These renders are not read for codes, so the document stays
/// as it is without targets. With files a small picture's file is its crop. A page that
/// already said why it is not rendered (`failed`) says nothing again.
fn target_renders(
    pages: &mut Pages<'_>,
    rendered: &mut usize,
    files: bool,
    failed: &HashMap<u32, LossReason>,
    out: &mut Out,
) {
    let Some(t) = out.targets.as_deref() else {
        return;
    };
    let all: Vec<u32> = t.plan.all_pages().into_iter().collect();
    let cap = target_render_cap();
    for (i, &n) in all.iter().enumerate() {
        // The pages planned from this one on, which a stop here leaves without a render.
        let rest = all.len() - i;
        let Some(t) = out.targets.as_deref().filter(|t| !t.stopped) else {
            return;
        };
        let want_page = t.plan.pages.contains(&n) && !t.pages.contains_key(&n);
        let mut crops: Vec<(usize, [f32; 4])> = t
            .plan
            .crops
            .iter()
            .filter(|c| c.0 == n && !t.crops.contains_key(&c.1))
            .map(|c| (c.1, c.2))
            .collect();
        let seed = t.seeds.get(&n).map(|s| (s.origin, s.unrendered));
        if files {
            // A small picture written is its own crop.
            let written: Vec<(usize, Vec<u8>)> = crops
                .iter()
                .filter_map(|&(asset, _)| {
                    let id = &out.doc.assets.get(asset)?.id;
                    let blob = out.blobs.iter().find(|b| b.asset == *id)?;
                    Some((asset, blob.bytes.clone()))
                })
                .collect();
            crops.retain(|c| !written.iter().any(|w| w.0 == c.0));
            for (asset, png) in written {
                crate::targets::keep_crop(&png, n, asset, out);
            }
        }
        if !want_page && crops.is_empty() || failed.contains_key(&n) {
            continue;
        }
        let Some((origin, unrendered)) = seed else {
            continue;
        };
        if let Some((why, what)) = unrendered {
            crate::targets::not_rendered(n, why, what, out);
            continue;
        }
        if *rendered >= cap {
            crate::targets::not_rendered_from(
                n,
                rest,
                LossReason::Limit,
                &format!("a file renders at most {cap} pages"),
                out,
            );
            return;
        }
        let page = match pages.page(n) {
            Ok(page) => page,
            Err(Failed::Limit(why)) => {
                crate::targets::not_rendered_from(n, rest, LossReason::Limit, &why, out);
                return;
            }
            Err(Failed::Room(why)) => {
                crate::targets::not_rendered(n, LossReason::Limit, &why, out);
                continue;
            }
            Err(Failed::Damaged(why)) => {
                crate::targets::not_rendered(n, LossReason::Damaged, &why, out);
                continue;
            }
        };
        *rendered += 1;
        for (asset, b) in crops {
            let user = [
                b[0] + origin.0,
                b[1] + origin.1,
                b[2] + origin.0,
                b[3] + origin.1,
            ];
            match cut_crop(&page, user, pages.room) {
                Ok(png) => crate::targets::keep_crop(&png, n, asset, out),
                Err((why, what)) => {
                    let id = out
                        .doc
                        .assets
                        .get(asset)
                        .map_or("", |a| a.id.as_str())
                        .to_string();
                    crate::targets::not_cut(n, &id, why, &what, out);
                }
            }
        }
        if want_page {
            let (transform, size) = (page.transform, (page.pixmap.width(), page.pixmap.height()));
            match encode(page.pixmap) {
                Ok(png) => crate::targets::keep_page(&png, n, transform, size, out),
                Err(why) => crate::targets::not_rendered(n, LossReason::Damaged, &why, out),
            }
        }
    }
}

/// Small pictures most named in the loss for those that have no file.
const UNWRITTEN_NAMED: usize = 10;

/// Says which small pictures have no file because no page they stand on was rendered (each
/// page already says why): one loss for each reason, naming the first pictures with their
/// pages. Those a limit loss already counts are left out.
fn unwritten(
    needs: &[Need],
    counted: &HashSet<usize>,
    failed: &HashMap<u32, LossReason>,
    out: &mut Out,
) {
    // For each asset without a file: its pages, and why its first page was not rendered.
    let mut lost: Vec<(usize, Vec<u32>, LossReason)> = Vec::new();
    let mut at: HashMap<usize, usize> = HashMap::new();
    for need in needs.iter().filter(|n| n.whole.is_none()) {
        // A region of text kept as laid out is no small picture: its lines are read, and
        // its page says why it is not rendered.
        for c in need.crops.iter().filter(|c| !c.text) {
            if !out.doc.assets[c.asset].sha256.is_empty() || counted.contains(&c.asset) {
                continue;
            }
            let why = failed
                .get(&need.page)
                .copied()
                .unwrap_or(LossReason::Damaged);
            let k = *at.entry(c.asset).or_insert_with(|| {
                lost.push((c.asset, Vec::new(), why));
                lost.len() - 1
            });
            lost[k].1.push(need.page);
        }
    }
    for why in [
        LossReason::Limit,
        LossReason::Damaged,
        LossReason::Unsupported,
    ] {
        let these: Vec<&(usize, Vec<u32>, LossReason)> =
            lost.iter().filter(|(_, _, w)| *w == why).collect();
        let Some(first) = these.first().and_then(|(_, pages, _)| pages.first()) else {
            continue;
        };
        let mut named: Vec<String> = these
            .iter()
            .take(UNWRITTEN_NAMED)
            .map(|(asset, pages, _)| {
                let id = &out.doc.assets[*asset].id;
                let shown: Vec<String> = pages
                    .iter()
                    .take(UNWRITTEN_NAMED)
                    .map(u32::to_string)
                    .collect();
                let more = pages.len().saturating_sub(UNWRITTEN_NAMED);
                let more = if more > 0 {
                    format!(" and {more} more")
                } else {
                    String::new()
                };
                let word = if pages.len() == 1 { "page" } else { "pages" };
                format!("{id} on {word} {}{more}", shown.join(", "))
            })
            .collect();
        if these.len() > UNWRITTEN_NAMED {
            named.push(format!("{} more", these.len() - UNWRITTEN_NAMED));
        }
        let what = if these.len() == 1 {
            "1 small picture has no file".to_string()
        } else {
            format!("{} small pictures have no file", these.len())
        };
        out.loss(
            format!("p{first}"),
            format!(
                "{what}: {}; no page it stands on was rendered",
                named.join("; ")
            ),
            why,
            Severity::Warning,
        );
    }
}

/// Keeps `png` as the blob of asset `asset`, if it fits the blob room; else says why not.
fn keep(png: Vec<u8>, asset: usize, out: &mut Out) -> Result<(), String> {
    let size = png.len() as u64;
    if size > out.blob_room {
        return Err(format!(
            "its picture takes {size} bytes, more than the {} bytes left for extracted \
             pictures and attachments (an eighth of the memory limit)",
            out.blob_room
        ));
    }
    out.blob_room -= size;
    let sha256: String = Sha256::digest(&png)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let asset = &mut out.doc.assets[asset];
    asset.sha256 = sha256;
    out.blobs.push(Blob {
        asset: asset.id.clone(),
        bytes: png,
    });
    Ok(())
}

/// The small pictures of one page to cut out of its render.
struct Cut<'c> {
    need: &'c Need,
    todo: &'c [&'c Crop],
    files: bool,
    handled: &'c mut HashSet<usize>,
}

impl Cut<'_> {
    /// Cuts the small pictures out of `page`, one at a time: each crop is read for codes,
    /// rendered again at a finer scale when it gives none and may be a code, and written as a
    /// blob of its asset with files. A region of text is only cut out and written. On a page rendered coarser than 144 dpi (a very large
    /// page) the crop is rendered again at 144 dpi. A crop takes its pixels and its PNG next
    /// to the render, which must fit the render room the page was checked against. A picture
    /// not cut here stays for a later page. Returns what is left out when the time or the
    /// blob room runs out.
    fn run(
        &mut self,
        page: Rendered,
        pages: &mut Pages<'_>,
        scans: &mut Scans,
        out: &mut Out,
    ) -> Option<LeftOut> {
        let (need, todo, files) = (self.need, self.todo, self.files);
        let n = need.page;
        let budget = pages.budget;
        let room = pages.room;
        let pixels = |p: &Rendered| u64::from(p.pixmap.width()) * u64::from(p.pixmap.height());
        let held = pixels(&page) * 4;
        let coarse = page.scale < SCALE * 0.99;
        for (i, c) in todo.iter().enumerate() {
            let id = out.doc.assets[c.asset].id.clone();
            let left = |why: String| Some(LeftOut::pictures(n, &id, todo.len() - i, why, files));
            if let Err(hit) = budget.check_time() {
                return left(hit.to_string());
            }
            let user = [
                c.b[0] + need.origin.0,
                c.b[1] + need.origin.1,
                c.b[2] + need.origin.0,
                c.b[3] + need.origin.1,
            ];
            // A region of text that gets no picture keeps its lines: nothing is unread.
            let not_cut = |out: &mut Out, what: String, why: LossReason| {
                if c.text {
                    out.loss_info(format!("p{n}"), what, why, Severity::Info);
                } else {
                    out.loss(format!("p{n}"), what, why, Severity::Warning);
                }
            };
            let Some(rect) = crop_rect(&page, user, CROP_MARGIN) else {
                not_cut(
                    out,
                    format!(
                        "picture {id} is not cut out of page {n}: its box lies outside the \
                         rendered page"
                    ),
                    LossReason::Damaged,
                );
                continue;
            };
            // The render's pixels, the crop's and its PNG (twice its pixels).
            let takes = held + rect.pixels() * cost::PNG_BYTES;
            if takes > room {
                not_cut(
                    out,
                    format!(
                        "picture {id} is not cut out of page {n}: that would take {takes} bytes, \
                         more than the {room} bytes a render may take (a quarter of the memory \
                         limit)"
                    ),
                    LossReason::Limit,
                );
                continue;
            }
            let mut picture = Rendered {
                pixmap: crop(&page, rect),
                transform: Affine::translate((-f64::from(rect.x), -f64::from(rect.y)))
                    * page.transform,
                scale: page.scale,
            };
            if coarse && !c.text {
                let at = Region {
                    b: c.b,
                    how: How::Picture(0, 0),
                };
                if let Ok(fine) = pages.region_at(n, need, &at, SCALE, held, scans) {
                    picture = fine;
                }
            }
            // A code drawn as paths or printed with a barcode font is read from its own render
            // at whole pixels a module first: the page's render may hold its modules on a
            // pixel or so, where the decoder can read a wrong value. Only that read of a
            // drawing skips the check of its bars (the drawing has the pattern of a code); a
            // code printed with a font is checked against its glyphs.
            let mut fine_first = false;
            if let Some(how @ (How::Modules(_) | How::Glyphs(_))) = c.how {
                if let Some((_, known)) = need.glyphs.iter().find(|(b, _)| *b == c.b) {
                    scans.glyphs.insert(c.asset, *known);
                }
                let at = Region { b: c.b, how };
                match pages.region(n, need, &at, held, scans) {
                    Ok(fine) => {
                        let drawn = matches!(how, How::Modules(_));
                        if drawn {
                            scans.drawn.insert(c.asset);
                        }
                        scans.read(n, c.asset, &fine, None, budget, false);
                        scans.drawn.remove(&c.asset);
                        fine_first = true;
                    }
                    Err(true) => {
                        scans.unscanned.insert(c.asset);
                    }
                    Err(false) => {}
                }
            }
            let found = if fine_first || c.text {
                None
            } else {
                scans.read(n, c.asset, &picture, None, budget, false)
            };
            if found == Some(0)
                && let Some(how @ How::Picture(..)) = c.how
            {
                // Finer, when that is finer than the crop: a gap when it cannot be rendered.
                let at = Region { b: c.b, how };
                match pages.region(n, need, &at, held, scans) {
                    Ok(fine) => {
                        scans.read(n, c.asset, &fine, None, budget, false);
                    }
                    Err(true) => {
                        scans.unscanned.insert(c.asset);
                    }
                    Err(false) => {}
                }
            }
            if !files {
                self.handled.insert(c.asset);
                continue;
            }
            match encode(picture.pixmap) {
                Ok(png) => {
                    if let Err(why) = keep(png, c.asset, out) {
                        return left(why);
                    }
                    self.handled.insert(c.asset);
                }
                Err(why) => not_cut(
                    out,
                    format!("picture {id} is not cut out of page {n}: {why}"),
                    LossReason::Damaged,
                ),
            }
        }
        None
    }
}

/// Why a render did not happen.
enum Failed {
    /// The time ran out: no later page is rendered either.
    Limit(String),
    /// The page would take more than the render room, or what it takes cannot be known.
    Room(String),
    Damaged(String),
}

/// A rendered page or part of one: its pixels, the transform from user space to them, and
/// its pixels per point.
pub(crate) struct Rendered {
    pub pixmap: Pixmap,
    pub transform: Affine,
    pub scale: f64,
}

/// A rectangle of pixels in a render: left, top, width and height.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PixelRect {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

impl PixelRect {
    fn pixels(&self) -> u64 {
        u64::from(self.w) * u64::from(self.h)
    }
}

/// The pixels of `page` under box `b` (points in user space), at the render's own scale,
/// with `margin` pixels on each side, clipped to the page. `None` when the box lies outside
/// the page.
pub(crate) fn crop_rect(page: &Rendered, b: [f32; 4], margin: u32) -> Option<PixelRect> {
    let size = (page.pixmap.width(), page.pixmap.height());
    pixel_rect(page.transform, size, b, margin)
}

/// [`crop_rect`] in a render of `size` pixels whose transform from user space is
/// `transform`.
pub(crate) fn pixel_rect(
    transform: Affine,
    size: (u16, u16),
    b: [f32; 4],
    margin: u32,
) -> Option<PixelRect> {
    let corners = [(b[0], b[1]), (b[2], b[1]), (b[0], b[3]), (b[2], b[3])]
        .map(|(x, y)| transform * kurbo::Point::new(f64::from(x), f64::from(y)));
    let xs = corners.map(|p| p.x);
    let ys = corners.map(|p| p.y);
    let min = |v: [f64; 4]| v.into_iter().fold(f64::INFINITY, f64::min);
    let max = |v: [f64; 4]| v.into_iter().fold(f64::NEG_INFINITY, f64::max);
    let m = f64::from(margin);
    let (pw, ph) = (f64::from(size.0), f64::from(size.1));
    // Rounded to a hundredth first, so a box on whole pixels does not grow by one.
    let snap = |v: f64| (v * 100.0).round() / 100.0;
    let x0 = (snap(min(xs)).floor() - m).clamp(0.0, pw);
    let y0 = (snap(min(ys)).floor() - m).clamp(0.0, ph);
    let x1 = (snap(max(xs)).ceil() + m).clamp(0.0, pw);
    let y1 = (snap(max(ys)).ceil() + m).clamp(0.0, ph);
    if !(x1 > x0 && y1 > y0) {
        return None;
    }
    Some(PixelRect {
        x: x0 as u16,
        y: y0 as u16,
        w: (x1 - x0) as u16,
        h: (y1 - y0) as u16,
    })
}

/// The pixels of `rect` of `page`, as a pixmap of their own.
pub(crate) fn crop(page: &Rendered, rect: PixelRect) -> Pixmap {
    let mut out = Pixmap::new(rect.w, rect.h);
    let src = page.pixmap.data();
    let width = usize::from(page.pixmap.width());
    let (x, w) = (usize::from(rect.x), usize::from(rect.w));
    for (row, dst) in out.data_mut().chunks_exact_mut(w).enumerate() {
        let at = (usize::from(rect.y) + row) * width + x;
        dst.copy_from_slice(&src[at..at + w]);
    }
    out.set_may_have_transparency(page.pixmap.may_have_transparency());
    out
}

/// Writes `pixmap` as PNG.
fn encode(pixmap: Pixmap) -> Result<Vec<u8>, String> {
    match panic::catch_unwind(AssertUnwindSafe(|| pixmap.into_png())) {
        Ok(Ok(png)) => Ok(png),
        Ok(Err(e)) => Err(format!("the PNG could not be written ({e})")),
        Err(_) => Err("the PNG writer stopped with an internal error".into()),
    }
}

/// The most parts of pages a file renders again to read codes.
const MAX_REGIONS: usize = 500;

/// The scale at most of a part of a page rendered again: 300 dpi.
const REGION_SCALE: f64 = 300.0 / 72.0;

/// The most pixels of a part of a page rendered again.
const REGION_PIXELS: u64 = 16_000_000;

/// Pixels a module of a code drawn as paths takes when it is rendered again.
const MODULE_PIXELS: f64 = 3.0;

/// The margin around a part of a page rendered again, in pixels: the quiet zone.
const REGION_MARGIN: f64 = 12.0;

/// The scale a part of a page is rendered again at, in pixels per point: 3 pixels a module
/// for a code drawn as paths (the region's corner on a whole pixel makes every module edge
/// fall on one), 300 dpi when its module size is not known; a picture at its own pixels per
/// point (three times that when it has at most 400 pixels a side, for codes of one pixel a
/// module), at most 300 dpi. `None` when that is not finer than the page's render.
pub(crate) fn region_scale(region: &Region) -> Option<f64> {
    let (bw, bh) = (
        f64::from(region.b[2] - region.b[0]),
        f64::from(region.b[3] - region.b[1]),
    );
    if !(bw > 0.0 && bh > 0.0) {
        return None;
    }
    match region.how {
        How::Picture(pw, ph) => {
            let own = (f64::from(pw) / bw).max(f64::from(ph) / bh);
            let want = if pw.max(ph) <= 400 {
                own * MODULE_PIXELS
            } else {
                own
            };
            Some(want.min(REGION_SCALE)).filter(|&s| s > SCALE * 1.01)
        }
        How::Modules(m) | How::Glyphs(m) if m > 0.0 => Some(MODULE_PIXELS / f64::from(m)),
        How::Modules(_) | How::Glyphs(..) => Some(REGION_SCALE),
    }
}

/// Why a part of a page was not rendered again to be read for codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Unrendered {
    Cap,
    /// Past [`PAGE_REGIONS`] of one page.
    PageCap,
    /// Past [`PAGE_REGIONS`] and [`KEPT_REGIONS`] of one page: not even checked against the
    /// codes the page's read gave.
    Unchecked,
    Room,
    Damaged,
    Time,
}

/// The renderer on the pages of one file, with what it checked already.
struct Pages<'p> {
    doc: &'p hayro_syntax::Pdf,
    budget: &'p Budget,
    /// What one render may take, in bytes.
    room: u64,
    facts: &'p cost::Facts<'p>,
    /// The content streams and stencils checked for earlier pages.
    seen: HashSet<hayro_syntax::object::ObjectIdentifier>,
    /// Parts of pages rendered again so far.
    clips: usize,
}

impl<'p> Pages<'p> {
    /// Renders page `page` (1-based) at 144 dpi, at a smaller scale when that would pass
    /// [`MAX_PIXELS`] or the PNG would not fit the room.
    fn page(&mut self, page: u32) -> Result<Rendered, Failed> {
        self.budget
            .check_time()
            .map_err(|hit| Failed::Limit(hit.to_string()))?;
        let p = self.find(page)?;
        let (w, h) = p.render_dimensions();
        let (w, h) = (f64::from(w), f64::from(h));
        if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
            return Err(Failed::Damaged("the page has no size".into()));
        }
        let (px, py) = pixel_size(w, h, MAX_PIXELS.min(self.room / cost::PNG_BYTES));
        let transform = Affine::scale_non_uniform(f64::from(px) / w, f64::from(py) / h)
            * p.initial_transform(true).to_kurbo();
        let pixmap = self.draw(p, transform, (px, py), 0)?;
        Ok(Rendered {
            pixmap,
            transform,
            scale: f64::from(px) / w,
        })
    }

    fn find(&self, page: u32) -> Result<&'p hayro_syntax::page::Page<'p>, Failed> {
        let doc: &'p hayro_syntax::Pdf = self.doc;
        usize::try_from(page)
            .ok()
            .and_then(|n| n.checked_sub(1))
            .and_then(|i| doc.pages().get(i))
            .ok_or_else(|| Failed::Damaged("the renderer does not find it".into()))
    }

    /// Renders `region` of page `n` again on its own to be read for codes, at the scale its
    /// kind asks for; `held` bytes of an earlier render are still alive. `None` when it is not
    /// rendered: the regions cap, a scale no finer than the page's, a picture too large to
    /// scan (`scans` counts it), or a render that does not fit or fails.
    fn region(
        &mut self,
        n: u32,
        need: &Need,
        region: &Region,
        held: u64,
        scans: &mut Scans,
    ) -> Result<Rendered, bool> {
        if let How::Picture(pw, ph) = region.how
            && u64::from(pw) * u64::from(ph) > barcodes::Limits::default().max_pixels
        {
            scans.too_large(n);
            return Err(true);
        }
        // Finer than the page's own render, or there is nothing to gain.
        let scale = region_scale(region).ok_or(false)?;
        self.region_at(n, need, region, scale, held, scans)
    }

    /// Renders `region` of page `n` at `scale` pixels per point, its top left corner
    /// `REGION_MARGIN` pixels in from the corner of the render (so the modules of a code
    /// drawn at the scale's module size fall on whole pixels).
    fn region_at(
        &mut self,
        n: u32,
        need: &Need,
        region: &Region,
        scale: f64,
        held: u64,
        scans: &mut Scans,
    ) -> Result<Rendered, bool> {
        let mut gap = |why: Unrendered| {
            scans.unrendered(n, why);
            Err(true)
        };
        if self.clips >= MAX_REGIONS {
            return gap(Unrendered::Cap);
        }
        if self.budget.check_time().is_err() {
            return gap(Unrendered::Time);
        }
        let Some(room) = self.room.checked_sub(held) else {
            return gap(Unrendered::Room);
        };
        let Ok(p) = self.find(n) else {
            return gap(Unrendered::Damaged);
        };
        let init = p.initial_transform(true).to_kurbo();
        let (ox, oy) = (f64::from(need.origin.0), f64::from(need.origin.1));
        let b = region.b.map(f64::from);
        let corners = [(b[0], b[1]), (b[2], b[1]), (b[0], b[3]), (b[2], b[3])]
            .map(|(x, y)| init * kurbo::Point::new(x + ox, y + oy));
        let min_x = corners.iter().map(|c| c.x).fold(f64::INFINITY, f64::min);
        let max_x = corners
            .iter()
            .map(|c| c.x)
            .fold(f64::NEG_INFINITY, f64::max);
        let min_y = corners.iter().map(|c| c.y).fold(f64::INFINITY, f64::min);
        let max_y = corners
            .iter()
            .map(|c| c.y)
            .fold(f64::NEG_INFINITY, f64::max);
        let size = |s: f64| {
            (
                ((max_x - min_x) * s + 2.0 * REGION_MARGIN).ceil(),
                ((max_y - min_y) * s + 2.0 * REGION_MARGIN).ceil(),
            )
        };
        let max = REGION_PIXELS.min(room / cost::PNG_BYTES) as f64;
        let mut s = scale;
        let (w, h) = size(s);
        if w * h > max {
            s *= (max / (w * h)).sqrt();
        }
        let (w, h) = size(s);
        if !(w >= 1.0 && h >= 1.0 && w <= f64::from(u16::MAX) && h <= f64::from(u16::MAX)) {
            return gap(Unrendered::Damaged);
        }
        let transform = Affine::translate((REGION_MARGIN - s * min_x, REGION_MARGIN - s * min_y))
            * Affine::scale(s)
            * init;
        self.clips += 1;
        let pixmap = match self.draw(p, transform, (w as u16, h as u16), held) {
            Ok(pixmap) => pixmap,
            Err(Failed::Room(_)) => return gap(Unrendered::Room),
            Err(Failed::Limit(_)) => return gap(Unrendered::Time),
            Err(Failed::Damaged(_)) => return gap(Unrendered::Damaged),
        };
        Ok(Rendered {
            pixmap,
            transform,
            scale: s,
        })
    }

    /// Draws page `p` through `transform` into a pixmap of `px` by `py` pixels, once what
    /// it takes is known to fit the room less `held` bytes.
    fn draw(
        &mut self,
        p: &hayro_syntax::page::Page<'_>,
        transform: Affine,
        (px, py): (u16, u16),
        held: u64,
    ) -> Result<Pixmap, Failed> {
        let room = self.room.saturating_sub(held);
        let settings = InterpreterSettings::default();
        stencils::page_stencils(p, room, self.facts, &mut self.seen).map_err(Failed::Room)?;
        match cost::estimate(p, transform, (px, py), &settings, room, self.facts) {
            Ok(_) => {}
            Err(cost::Unknown::Over(kind, bytes)) => {
                return Err(Failed::Room(format!(
                    "{} would take {bytes} bytes or more to render, more than the {room} bytes a \
                     render may take (a quarter of the memory limit)",
                    kind.words()
                )));
            }
            Err(cost::Unknown::Unbounded(why)) => return Err(Failed::Room(why)),
            Err(cost::Unknown::Stopped) => {
                return Err(Failed::Limit("the time limit was reached".into()));
            }
        }
        // A step per 4,096 pixels rendered: a picture refused before it is rendered shows
        // none.
        crate::work::add(u64::from(px) * u64::from(py) / 4_096 + 1);
        let run = panic::catch_unwind(AssertUnwindSafe(|| {
            // A cache of its own, so nothing a page decoded stays for the next.
            let cache = RenderCache::new();
            let mut ctx = RenderContext::new(px, py);
            hayro::render_into(
                p,
                &cache,
                &settings,
                &RenderSettings::default(),
                &mut ctx,
                transform,
            );
            ctx.flush();
            let mut pixmap = Pixmap::new(px, py);
            ctx.render_with(
                &mut pixmap,
                &mut vello_cpu::Resources::default(),
                vello_cpu::RasterizerSettings {
                    target_init: vello_cpu::TargetInit::Clear(WHITE),
                    ..Default::default()
                },
            );
            drop(ctx);
            drop(cache);
            pixmap
        }));
        run.map_err(|_| Failed::Damaged("the renderer stopped with an internal error".into()))
    }
}

/// The pixel size of a page of `w` by `h` points: twice its size, scaled down to at most
/// `max` pixels, each side at least 1 and at most 65,535 pixels.
fn pixel_size(w: f64, h: f64, max: u64) -> (u16, u16) {
    let mut scale = SCALE;
    let pixels = w * scale * h * scale;
    if pixels > max as f64 {
        scale *= (max as f64 / pixels).sqrt();
    }
    let side = |v: f64| (v * scale).floor().clamp(1.0, f64::from(u16::MAX)) as u16;
    (side(w), side(h))
}

/// The most codes kept from one picture, and from one file.
const PICTURE_CODES: usize = 50;
const FILE_CODES: usize = 500;

/// What reading the pictures of one asset for codes found.
#[derive(Debug, Default)]
pub(crate) struct Found {
    pub codes: Vec<Barcode>,
    /// It was read.
    pub read: bool,
    /// For a page that needs vision as a whole: the words for each part of it that looks
    /// like a code and gave none (see [`Scans::regions_unread`]).
    pub unread: Vec<String>,
    /// The words for each part the decoder read as a code that is not listed, as nothing
    /// confirms it (see [`evidence`]): its kind, its place on a page, and why.
    pub unconfirmed: Vec<String>,
}

/// The barcode scans of one read: their bounds, what they found and what they could not do.
pub(crate) struct Scans {
    /// When reading stops for the file.
    until: Instant,
    /// The time one picture may take.
    per_picture: Duration,
    /// The time left for the shorter parts of very long pictures, for all of them together. What
    /// they take moves `until`, so it is taken from no other picture.
    parts: Duration,
    /// Pages with a very long picture whose parts were left out.
    long: Vec<u32>,
    tile_pixels: u64,
    /// Codes kept in the file.
    kept: usize,
    /// What each asset holds.
    pub found: HashMap<usize, Found>,
    /// Small pictures whose finer look was not rendered (a loss says why).
    pub unscanned: HashSet<usize>,
    /// The assets that are codes drawn as paths: their drawing has the pattern of a code.
    drawn: HashSet<usize>,
    /// The assets that are codes printed with a barcode font, with the values their glyphs
    /// print (see [`Glyphs`]).
    glyphs: HashMap<usize, Glyphs>,
    /// Why reading stopped, and on which page.
    stop: Option<(u32, String)>,
    /// The stop is a bound of the file's own (its code cap or the bytes it may keep), not
    /// the time for reading codes.
    stop_limit: bool,
    /// Pages with pictures or a render not read after the stop.
    skipped: Vec<u32>,
    /// Pages with a picture that holds more codes than are kept, too large a picture, or an
    /// internal error of the decoder; codes whose payload is only counted.
    capped: Vec<u32>,
    too_large: Vec<u32>,
    internal: Vec<u32>,
    large_payloads: usize,
    /// Pages with parts not rendered again to be read finer, by why.
    unrendered: HashMap<Unrendered, Vec<u32>>,
    /// Pages whose render was not searched for printed parts that look like codes, and why
    /// for the first.
    unsearched: Vec<u32>,
    unsearched_why: Option<String>,
    /// Pages whose render was searched only in part for such parts, and why.
    partly: Vec<u32>,
    partly_why: Option<String>,
}

#[cfg(test)]
thread_local! {
    /// Decoder runs in this thread, for tests.
    pub(crate) static SCAN_RUNS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Pages as words: `page 3`, or `pages 3, 4` with the first ten, then how many more.
fn page_list(list: &[u32]) -> String {
    let mut v: Vec<String> = list.iter().take(10).map(u32::to_string).collect();
    if list.len() > 10 {
        v.push(format!("{} more", list.len() - 10));
    }
    let word = if list.len() == 1 { "page" } else { "pages" };
    format!("{word} {}", v.join(", "))
}

/// `pages` with `n` added once (pages come in order).
fn add_page(pages: &mut Vec<u32>, n: u32) {
    if pages.last() != Some(&n) && !pages.contains(&n) {
        pages.push(n);
    }
}

impl Scans {
    /// The scans of a read under `budget`: a quarter of the time limit in all, ending an
    /// eighth of it before the end, and at most 10 seconds a picture. The time that the shorter
    /// parts of very long pictures take (`parts`) moves this end, by a 24th of the limit at most.
    fn new(budget: &Budget) -> Scans {
        let max = budget.limits().max_time;
        let left = max.saturating_sub(budget.elapsed()).saturating_sub(max / 8);
        let room = budget.limits().max_memory_bytes / 4;
        Scans {
            until: Instant::now() + (max / 4).min(left),
            per_picture: Duration::from_secs(10).min(max / 12),
            parts: max / rezzer_picture::codes::PARTS_SHARE,
            long: Vec::new(),
            // rxing takes about 30 bytes a pixel of a tile while it reads.
            tile_pixels: 4_000_000u64.min(room / 48).max(10_000),
            kept: 0,
            found: HashMap::new(),
            unscanned: HashSet::new(),
            drawn: HashSet::new(),
            glyphs: HashMap::new(),
            stop: None,
            stop_limit: false,
            skipped: Vec::new(),
            capped: Vec::new(),
            too_large: Vec::new(),
            internal: Vec::new(),
            large_payloads: 0,
            unrendered: HashMap::new(),
            unsearched: Vec::new(),
            unsearched_why: None,
            partly: Vec::new(),
            partly_why: None,
        }
    }

    fn stopped(&self) -> bool {
        self.stop.is_some()
    }

    /// The time for reading codes is over.
    fn past(&self) -> bool {
        Instant::now() >= self.until
    }

    /// Stops reading codes on page `n` for `why`; `limit` when it is a bound of the file
    /// (codes or kept bytes) rather than the time for reading codes.
    fn halt(&mut self, n: u32, why: String, limit: bool) {
        if self.stop.is_none() {
            self.stop = Some((n, why));
            self.stop_limit = limit;
        }
        add_page(&mut self.skipped, n);
    }

    /// Stops reading codes on page `n` because the time for it is over. That is a time stop
    /// of the read: what it gives depends on the machine's load.
    fn halt_time(&mut self, n: u32, budget: &Budget) {
        budget.note_time_stop();
        self.halt(n, "barcode scan stopped: time limit".into(), false);
    }

    /// Page `n` is not read for codes: reading stopped.
    fn skip(&mut self, n: u32) {
        add_page(&mut self.skipped, n);
    }

    fn too_large(&mut self, n: u32) {
        add_page(&mut self.too_large, n);
    }

    fn unrendered(&mut self, n: u32, why: Unrendered) {
        add_page(self.unrendered.entry(why).or_default(), n);
    }

    /// Reads `picture` (of page `n`, for asset `asset`) for codes, with the cheap attempts
    /// only when `quick`. With `on`, the picture is the page, or the part of it that is the
    /// region given, and each code gets its box on the page and its place in words. Returns
    /// how many new codes it gave, `None` when it was not read.
    fn read(
        &mut self,
        n: u32,
        asset: usize,
        picture: &Rendered,
        on: Option<(&Need, Option<&Region>)>,
        budget: &Budget,
        quick: bool,
    ) -> Option<usize> {
        if self.stopped() {
            self.skip(n);
            return None;
        }
        if self.kept >= FILE_CODES {
            self.halt(
                n,
                format!("the file holds more than {FILE_CODES} codes, the most that are read"),
                true,
            );
            return None;
        }
        let now = Instant::now();
        if now >= self.until || budget.check_time().is_err() {
            self.halt_time(n, budget);
            return None;
        }
        let limits = barcodes::Limits {
            time: self.per_picture.min(self.until - now),
            parts_time: self.parts,
            tile_pixels: self.tile_pixels,
            max_codes: PICTURE_CODES,
            quick,
            ..barcodes::Limits::default()
        };
        let p = &picture.pixmap;
        // The render is cleared to white: every pixel is opaque, so premultiplied is plain.
        let scan = barcodes::Picture {
            pixels: barcodes::Pixels::Rgba(p.data_as_u8_slice()),
            width: u32::from(p.width()),
            height: u32::from(p.height()),
        };
        #[cfg(test)]
        SCAN_RUNS.with(|r| r.set(r.get() + 1));
        // A step per 4,096 pixels handed to the decoder; its calls count on this thread too.
        crate::work::add(u64::from(p.width()) * u64::from(p.height()) / 4_096 + 1);
        self.found.entry(asset).or_default().read = true;
        let codes = match barcodes::Worker::global().decode(&scan, &limits) {
            Ok(s) => {
                if s.capped {
                    add_page(&mut self.capped, n);
                }
                self.parts = self.parts.saturating_sub(s.parts_time);
                self.until += s.parts_time;
                if s.parts_left_out {
                    budget.note_time_stop();
                    add_page(&mut self.long, n);
                }
                s.codes
            }
            Err(barcodes::Stop::Time(s)) => {
                // A timeout of one picture depends on the load as much as the scan time.
                self.halt_time(n, budget);
                s.codes
            }
            Err(barcodes::Stop::TooLarge { .. }) => {
                self.too_large(n);
                return None;
            }
            Err(barcodes::Stop::Internal | barcodes::Stop::BadSize) => {
                add_page(&mut self.internal, n);
                return None;
            }
        };
        let mut added = 0;
        // The region's box is one code's box: with more codes in one render, each keeps the
        // decoder's own box. One code read twice, at two lines across its bars, is one code.
        let alone = distinct_codes(&codes) == 1;
        let drawn_asset = self.drawn.contains(&asset);
        // The linear codes this page read added: their boxes in the render's pixels and where
        // they are in the asset's codes.
        let mut read_here: Vec<([u32; 4], usize)> = Vec::new();
        for c in codes {
            // Checking the reads is bounded by the time for reading codes, as the reads are.
            if Instant::now() >= self.until || budget.check_time().is_err() {
                self.halt_time(n, budget);
                break;
            }
            // A code printed with a barcode font whose glyphs' values are known: the read must
            // be one of them. Otherwise the drawing, or the bars in the render, confirm it.
            // A read of the page's render inside a part that is rendered again by its modules
            // is left to that finer read: at a pixel or so a module the decoder can read a
            // wrong value.
            if let Some((need, None)) = on {
                let px = page_rect(picture, need, c.bounds);
                if need
                    .regions
                    .iter()
                    .take(PAGE_REGIONS)
                    .any(|r| r.how.module().is_some_and(|m| around(r, m, &px)))
                {
                    continue;
                }
            }
            let known = self.glyphs.get(&asset).copied().or_else(|| {
                let (need, region) = on?;
                let px = page_rect(picture, need, c.bounds);
                region
                    .into_iter()
                    .chain(&need.regions)
                    .find_map(|r| match r.how {
                        How::Glyphs(m) if around(r, m, &px) => {
                            need.glyphs.iter().find(|(b, _)| *b == r.b).map(|(_, k)| *k)
                        }
                        _ => None,
                    })
            });
            let until = self.until;
            let late = || Instant::now() >= until || budget.check_time().is_err();
            let verdict = match known.filter(|k| k.iter().any(|&h| h != 0)) {
                Some(k) => glyph_evidence(&c, &k),
                None if drawn_asset => Ok(()),
                None => match evidence(&c, picture, on, &late) {
                    Some(verdict) => verdict,
                    // The time ran out while its bars were checked: a time stop, not a
                    // misread.
                    None => {
                        self.halt_time(n, budget);
                        break;
                    }
                },
            };
            if let Err(why) = verdict {
                // Not listed, and said: the kind, the place and why, without the value.
                let place = on.map_or(" ".to_string(), |(need, _)| {
                    let (w, h) = need.size;
                    let framed = need
                        .turn
                        .place_box(page_rect(picture, need, c.bounds), w, h);
                    let (fw, fh) = need.turn.size(w, h);
                    format!(", {}, ", place_words(framed, fw, fh))
                });
                let words = format!(
                    "a part read as {}{place}{why}, not listed",
                    c.symbology.name()
                );
                let found = self.found.entry(asset).or_default();
                if !found.unconfirmed.contains(&words) {
                    found.unconfirmed.push(words);
                }
                continue;
            }
            if self.kept >= FILE_CODES {
                self.halt(
                    n,
                    format!("the file holds more than {FILE_CODES} codes, the most that are read"),
                    true,
                );
                break;
            }
            let mut b = rezzer_picture::barcode(&c);
            if b.text.is_none() && b.base64.is_none() {
                self.large_payloads += 1;
            }
            let mut drawn = false;
            let mut crossed = None;
            if let Some((need, region)) = on {
                let px = page_rect(picture, need, c.bounds);
                // A code drawn as paths or a picture that looks like a code takes the box
                // drawn; a linear code drawn as paths only when its bars fill it (codes side
                // by side closer than their quiet zone are one drawing).
                let shape = region
                    .filter(|r| alone && takes_region(&px, c.symbology.two_d(), r))
                    .map(|r| r.b);
                drawn = shape.is_some();
                let (w, h) = need.size;
                let framed = need
                    .turn
                    .place_box(shape.unwrap_or(px), w, h)
                    .map(|v| (v * 10.0).round() / 10.0);
                let (fw, fh) = need.turn.size(w, h);
                b.place = Some(place_words(framed, fw, fh));
                b.bounds = Some(framed);
                // In the page's own read, two equal linear codes one over the other with little
                // paper between them may be read as one: a lighter line across its bars says
                // so.
                let p = &picture.pixmap;
                if region.is_none()
                    && !c.symbology.two_d()
                    && crate::codes::crossed(
                        p.data_as_u8_slice(),
                        (usize::from(p.width()), usize::from(p.height())),
                        c.bounds,
                    )
                {
                    crossed = Some(format!(
                        "a lighter line runs across the bars of the {}, {}: it may be two \
                         codes, one not decoded",
                        b.symbology,
                        b.place.as_deref().unwrap_or_default()
                    ));
                }
            }
            let found = self.found.entry(asset).or_default();
            if let Some(words) = crossed
                && !found.unread.contains(&words)
            {
                found.unread.push(words);
            }
            // In the page's own read, a dark line across the bars of a linear code (a rule, a
            // stroke) cuts them in two, and each part reads as the code: it is one code, or two
            // equal codes one over the other with a dark line between them, and that is said.
            if let Some((need, None)) = on
                && !c.symbology.two_d()
            {
                let p = &picture.pixmap;
                let size = (usize::from(p.width()), usize::from(p.height()));
                let split = read_here.iter_mut().find_map(|(px, i)| {
                    let o = &found.codes[*i];
                    (o.symbology == b.symbology && o.text == b.text && o.base64 == b.base64)
                        .then(|| crate::codes::joined(p.data_as_u8_slice(), size, *px, c.bounds))
                        .flatten()
                        .map(|how| (px, i, how))
                });
                if let Some((px, i, how)) = split {
                    let u = c.bounds;
                    *px = [
                        px[0].min(u[0]),
                        px[1].min(u[1]),
                        px[2].max(u[2]),
                        px[3].max(u[3]),
                    ];
                    let (w, h) = need.size;
                    let framed = need
                        .turn
                        .place_box(page_rect(picture, need, *px), w, h)
                        .map(|v| (v * 10.0).round() / 10.0);
                    let (fw, fh) = need.turn.size(w, h);
                    let place = place_words(framed, fw, fh);
                    let o = &mut found.codes[*i];
                    o.bounds = Some(framed);
                    o.place = Some(place.clone());
                    // Read on two lines of one code, its bars going on between them: one code.
                    if how == crate::codes::Joined::Dark {
                        let words = format!(
                            "a dark line runs across the bars of the {}, {place}: it may be two \
                             codes, one not decoded",
                            b.symbology
                        );
                        if !found.unread.contains(&words) {
                            found.unread.push(words);
                        }
                    }
                    continue;
                }
            }
            let same: Vec<usize> = (0..found.codes.len())
                .filter(|&i| same_code(&found.codes[i], &b))
                .collect();
            if let Some(&first) = same.first() {
                // Read again from its region: the box drawn replaces the page read's, and the
                // page read's copies at other lines across the same bars are this code too.
                // Each copy dropped gives back its count and its element.
                if drawn {
                    for &i in same[1..].iter().rev() {
                        found.codes.remove(i);
                        self.kept -= 1;
                        budget.release_elements(1);
                    }
                    let o = &mut found.codes[first];
                    o.bounds = b.bounds;
                    o.place = b.place;
                }
                continue;
            }
            let size = b.text.as_ref().map_or(0, String::len)
                + b.base64.as_ref().map_or(0, String::len)
                + b.symbology.len()
                + 64;
            if let Err(hit) = budget
                .add_elements(1)
                .and_then(|()| budget.charge_text(size))
            {
                self.halt(
                    n,
                    format!("the codes read take more than the file may keep: {hit}"),
                    true,
                );
                break;
            }
            if matches!(on, Some((_, None))) && !c.symbology.two_d() {
                read_here.push((c.bounds, found.codes.len()));
            }
            found.codes.push(b);
            self.kept += 1;
            added += 1;
        }
        Some(added)
    }

    /// Marks the parts of the page `need` (a page that needs vision as a whole, asset `asset`)
    /// that look like a code and gave none: a part no code read on the page lies in, or a code
    /// drawn as paths whose linear codes read do not fill most of it (codes side by side closer
    /// than their quiet zone). `read` says for each of `need.regions` whether it was rendered
    /// again and read. Each part gets its words for the page's alt text: what it is, where,
    /// and `not decoded` (or `not scanned`). The parts past [`PAGE_REGIONS`] are not rendered
    /// again: those the page's read gave no code are named not scanned (past
    /// [`PAGE_REGIONS`] and [`SMALL_LISTED`] of them, counted), and a loss says why. A loss
    /// also says when parts past `need.regions` were not checked.
    fn regions_unread(&mut self, asset: usize, need: &Need, read: &[bool]) {
        let (w, h) = need.size;
        let (fw, fh) = need.turn.size(w, h);
        let found = self.found.entry(asset).or_default();
        let mut capped = false;
        let (mut named, mut more) = (0, 0);
        for (k, r) in need.regions.iter().enumerate() {
            let framed = need.turn.place_box(r.b, w, h);
            // A matrix code read there fills it; linear codes reach its ends.
            let Some(part) = unread_at(&found.codes, &framed, r.how.module().is_some()) else {
                continue;
            };
            capped |= k >= PAGE_REGIONS;
            if named == PAGE_REGIONS + SMALL_LISTED {
                more += 1;
                continue;
            }
            named += 1;
            let what = match r.how {
                How::Modules(_) => DRAWING,
                How::Glyphs(..) => FONT_CODE,
                How::Picture(..) => "a picture that looks like a barcode or QR code",
            };
            let part = if part { "part of " } else { "" };
            let scanned = read.get(k).copied().unwrap_or(false);
            found.unread.push(format!(
                "{part}{what}, {}, {}",
                place_words(framed, fw, fh),
                drawing_words(scanned)
            ));
        }
        if more > 0 {
            found.unread.push(format!(
                "{more} more {} like a barcode or QR code, not scanned",
                if more == 1 {
                    "part that looks"
                } else {
                    "parts that look"
                }
            ));
        }
        if capped {
            self.unrendered(need.page, Unrendered::PageCap);
        }
        if need.past > 0 {
            self.unrendered(need.page, Unrendered::Unchecked);
        }
    }

    /// Marks the parts of the render of page `need` (a page that needs vision as a whole,
    /// asset `asset`) that look like a code and gave none, from `printed` (their boxes in the
    /// visible page box, and the QR finders each shows, see [`printed_codes`]): a part no code
    /// read lies in, one whose linear codes read do not fill most of it, or one with fewer QR
    /// codes read in it than its finders show. Parts that are regions of the page are left
    /// to [`Scans::regions_unread`]. The first [`SMALL_LISTED`] get their words for the page's
    /// alt text, the others are counted. `Err` says why the render was not searched.
    fn printed_unread(&mut self, asset: usize, need: &Need, printed: Result<Printed, String>) {
        let printed = match printed {
            Ok(p) => {
                if let Some(why) = p.partly {
                    add_page(&mut self.partly, need.page);
                    self.partly_why.get_or_insert(why);
                }
                p.parts
            }
            Err(why) => {
                add_page(&mut self.unsearched, need.page);
                self.unsearched_why.get_or_insert(why);
                return;
            }
        };
        let (w, h) = need.size;
        let (fw, fh) = need.turn.size(w, h);
        let found = self.found.entry(asset).or_default();
        let mut more = 0;
        let mut listed = 0;
        for (b, finders) in printed {
            if need.regions.iter().any(|r| overlap(&r.b, &b)) {
                continue;
            }
            let framed = need.turn.place_box(b, w, h);
            // QR finders show how many QR codes at least are there (three finders each, a code
            // cut by the edge of the page fewer): fewer read there, the part is said.
            let part = if finders >= 2 {
                let read = found
                    .codes
                    .iter()
                    .filter(|c| {
                        two_d(&c.symbology) && c.bounds.is_some_and(|q| overlap(&q, &framed))
                    })
                    .count();
                if read >= finders.div_ceil(3) {
                    continue;
                }
                read > 0
            } else {
                let Some(part) = unread_at(&found.codes, &framed, true) else {
                    continue;
                };
                part
            };
            if listed == SMALL_LISTED {
                more += 1;
                continue;
            }
            listed += 1;
            found.unread.push(format!(
                "{PRINTED}, {}, {}",
                place_words(framed, fw, fh),
                if part {
                    "only in part decoded"
                } else {
                    "not decoded"
                }
            ));
        }
        if more > 0 {
            found.unread.push(format!(
                "{more} more printed {} like a barcode or QR code, not decoded",
                if more == 1 {
                    "part that looks"
                } else {
                    "parts that look"
                }
            ));
        }
    }

    /// Says in losses what was not read: one for a stop, one for each kind of other gap.
    /// What only the time or a render bound left out is Info: its pictures and pages keep
    /// their need of vision, so the read stays complete.
    pub(crate) fn finish(&self, out: &mut Out) {
        if let Some((n, why)) = &self.stop {
            let location = format!("p{n}");
            let what = format!(
                "{why}: codes are not read on {}; their pictures keep their need of vision",
                page_list(&self.skipped)
            );
            if self.stop_limit {
                out.loss(location, what, LossReason::Limit, Severity::Warning);
            } else {
                // The time for reading codes ran out: a bound, but the pages keep their need
                // of vision, so the read stays complete (R14e-C).
                out.loss_info(location, what, LossReason::Limit, Severity::Info);
            }
        }
        if let Some(first) = self.capped.first() {
            out.loss(
                format!("p{first}"),
                format!(
                    "pictures on {} hold more than {PICTURE_CODES} codes each; the codes past \
                     the first {PICTURE_CODES} of a picture are not read",
                    page_list(&self.capped)
                ),
                LossReason::Limit,
                Severity::Warning,
            );
        }
        if let Some(first) = self.long.first() {
            out.loss_info(
                format!("p{first}"),
                format!(
                    "very long pictures on {} are scanned for codes as a whole; the time for \
                     scanning them again in shorter parts was used up, so codes may be missing",
                    page_list(&self.long)
                ),
                LossReason::Limit,
                Severity::Info,
            );
        }
        if let Some(first) = self.too_large.first() {
            out.loss(
                format!("p{first}"),
                format!(
                    "pictures on {} are too large to scan for codes: more than {} pixels",
                    page_list(&self.too_large),
                    barcodes::Limits::default().max_pixels
                ),
                LossReason::Limit,
                Severity::Warning,
            );
        }
        if let Some(first) = self.internal.first() {
            out.loss(
                format!("p{first}"),
                format!(
                    "the barcode reader stopped with an internal error on {}",
                    page_list(&self.internal)
                ),
                LossReason::Internal,
                Severity::Warning,
            );
        }
        if self.large_payloads > 0 {
            out.loss(
                "document",
                format!(
                    "{} codes hold more than {} bytes; only their size is kept",
                    self.large_payloads,
                    barcodes::Limits::default().max_payload
                ),
                LossReason::Limit,
                Severity::Warning,
            );
        }
        if let (Some(&first), Some(why)) = (self.unsearched.first(), &self.unsearched_why) {
            // The page keeps its need of vision: an agent looks at it anyway.
            out.loss_info(
                format!("p{first}"),
                format!(
                    "the renders of {} are not searched for printed parts that look like a \
                     barcode or QR code the decoder did not read: {why}",
                    page_list(&self.unsearched)
                ),
                LossReason::Limit,
                Severity::Info,
            );
        }
        if let (Some(&first), Some(why)) = (self.partly.first(), &self.partly_why) {
            out.loss_info(
                format!("p{first}"),
                format!(
                    "the renders of {} are searched only in part for printed parts that look \
                     like a barcode or QR code the decoder did not read: {why}",
                    page_list(&self.partly)
                ),
                LossReason::Limit,
                Severity::Info,
            );
        }
        for why in [
            Unrendered::Cap,
            Unrendered::PageCap,
            Unrendered::Unchecked,
            Unrendered::Room,
            Unrendered::Damaged,
            Unrendered::Time,
        ] {
            let Some(pages) = self.unrendered.get(&why).filter(|p| !p.is_empty()) else {
                continue;
            };
            let reason = match why {
                Unrendered::Damaged => LossReason::Damaged,
                Unrendered::Cap
                | Unrendered::PageCap
                | Unrendered::Unchecked
                | Unrendered::Room
                | Unrendered::Time => LossReason::Limit,
            };
            let words = match why {
                Unrendered::Cap => {
                    format!("a file renders at most {MAX_REGIONS} parts of pages again")
                }
                Unrendered::PageCap => {
                    format!("a page renders at most {PAGE_REGIONS} parts again")
                }
                Unrendered::Unchecked => format!(
                    "a page keeps at most {} parts that look like a code; the others are not \
                     checked against the codes its render gave",
                    PAGE_REGIONS + KEPT_REGIONS
                ),
                Unrendered::Room => {
                    "their render would take more than a render may take (a quarter of the memory \
                     limit)"
                        .to_string()
                }
                Unrendered::Damaged => "the renderer could not draw them".to_string(),
                Unrendered::Time => "the time limit was reached".to_string(),
            };
            // The page render was read for codes; only the finer look is missing.
            out.loss_info(
                format!("p{}", pages[0]),
                format!(
                    "codes in parts of {} are not looked for at a finer scale: {words}",
                    page_list(pages)
                ),
                reason,
                Severity::Info,
            );
        }
    }
}

/// Whether code `c`, read by the decoder from `picture` (with `on` as in [`Scans::read`]),
/// stands there on evidence of a code. A code drawn as paths has it (its own asset, or a read
/// within its region of a page): its drawing passed the code-shape test
/// ([`crate::codes::vector_codes`]). Else a matrix or stacked code holds a
/// payload (a screen of dots read on a lattice gives code words of nothing but padding), and a
/// linear code stands in bars that fit it ([`crate::codes::bars_fit`]). `Err` says why not,
/// in words after "a part read as Code 39". `None` when `late` says the time for reading codes
/// is over before the bars are checked to the end.
fn evidence(
    c: &barcodes::Code,
    picture: &Rendered,
    on: Option<(&Need, Option<&Region>)>,
    late: &dyn Fn() -> bool,
) -> Option<Result<(), &'static str>> {
    // A read of a drawing of paths that looks like a code from its own render at whole
    // pixels a module, within it (give or take two of its modules): the drawing is the
    // evidence. A read elsewhere on the page is not, nor a read of the page's coarser render
    // (a part past those rendered again), nor one within a code printed with a barcode font
    // (a font named for codes may draw letters).
    if let Some((need, Some(r))) = on
        && let How::Modules(m) = r.how
        && around(r, m, &page_rect(picture, need, c.bounds))
    {
        return Some(Ok(()));
    }
    use barcodes::Symbology as S;
    let text = match &c.payload {
        barcodes::Payload::Text(t) => t.as_str(),
        _ => "",
    };
    let kind = match c.symbology {
        S::Ean13 | S::UpcA => crate::codes::Linear::Ean(text),
        S::Code128 => crate::codes::Linear::Code128,
        S::Code39 => crate::codes::Linear::Code39(text),
        S::Itf => crate::codes::Linear::Itf(text),
        _ if c.bytes > 0 => return Some(Ok(())),
        _ => return Some(Err("that holds nothing")),
    };
    let p = &picture.pixmap;
    let fit = crate::codes::bars_fit(
        p.data_as_u8_slice(),
        (usize::from(p.width()), usize::from(p.height())),
        c.bounds,
        kind,
        late,
    )?;
    Some(fit.then_some(()).ok_or("that its bars do not confirm"))
}

/// Whether box `px` lies within region `r` of modules of `m` points, give or take two modules
/// and a point.
fn around(r: &Region, m: f32, px: &[f32; 4]) -> bool {
    let g = 2.0 * m + 1.0;
    px[0] >= r.b[0] - g && px[1] >= r.b[1] - g && px[2] <= r.b[2] + g && px[3] <= r.b[3] + g
}

/// Whether a read `c` from a code printed with a barcode font is one of the Code 128 values
/// its glyphs print (`known`, see [`Glyphs`]): the glyphs' geometry is the evidence, and a
/// read that differs from it is a misread.
fn glyph_evidence(c: &barcodes::Code, known: &Glyphs) -> Result<(), &'static str> {
    let text = match &c.payload {
        barcodes::Payload::Text(t) => Some(t.as_str()),
        _ => None,
    };
    match text {
        Some(t)
            if c.symbology == barcodes::Symbology::Code128 && known.contains(&value_hash(t)) =>
        {
            Ok(())
        }
        _ => Err("that the bars of its glyphs do not confirm"),
    }
}

/// Whether two codes read from one asset are the same code: same kind and payload, and boxes
/// that overlap when both have one.
fn same_code(a: &Barcode, b: &Barcode) -> bool {
    a.symbology == b.symbology
        && a.text == b.text
        && a.base64 == b.base64
        && a.bytes == b.bytes
        && match (a.bounds, b.bounds) {
            (Some(p), Some(q)) => overlap(&p, &q),
            _ => true,
        }
}

/// How many different codes, by kind and payload, `codes` holds.
fn distinct_codes(codes: &[barcodes::Code]) -> usize {
    let mut seen: Vec<(&barcodes::Symbology, &barcodes::Payload)> = Vec::new();
    for c in codes {
        if !seen.contains(&(&c.symbology, &c.payload)) {
            seen.push((&c.symbology, &c.payload));
        }
    }
    seen.len()
}

/// Where the box `b` lies on a page `w` wide and `h` high, in words, by its middle and thirds
/// of the page (y grows upward): `top left of the page`, `middle of the page`.
pub(crate) fn place_words(b: [f32; 4], w: f32, h: f32) -> String {
    let (x, y) = ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0);
    let v = if y > h * 2.0 / 3.0 {
        "top"
    } else if y < h / 3.0 {
        "bottom"
    } else {
        "middle"
    };
    let across = if x < w / 3.0 {
        "left"
    } else if x > w * 2.0 / 3.0 {
        "right"
    } else {
        "centre"
    };
    match (v, across) {
        ("middle", "centre") => "middle of the page".to_string(),
        _ => format!("{v} {across} of the page"),
    }
}

/// Whether two boxes (x0, y0, x1, y1) overlap or touch.
fn overlap(a: &[f32; 4], b: &[f32; 4]) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

/// Whether the code kind named `name` (as [`barcodes::Symbology::name`] gives it) is a matrix
/// or stacked code.
fn two_d(name: &str) -> bool {
    use barcodes::Symbology::{Aztec, DataMatrix, MicroQrCode, Pdf417, QrCode};
    [QrCode, MicroQrCode, DataMatrix, Aztec, Pdf417]
        .iter()
        .any(|s| s.name() == name)
}

/// Whether a code read from the render of region `r`, at `px` (in the frame of `r.b`), takes
/// the region's box: when it overlaps the region, and, for a linear code (not `two_d`) drawn
/// as paths, when its bars fill most of the region both ways (codes side by side closer than
/// their quiet zone are one region, each half of it; a code partly over a dark picture shows
/// a little less of its bars).
fn takes_region(px: &[f32; 4], two_d: bool, r: &Region) -> bool {
    overlap(px, &r.b)
        && match r.how {
            How::Modules(_) | How::Glyphs(..) if !two_d => fills(px, &r.b),
            _ => true,
        }
}

/// Whether box `framed` (in the frame of the codes' boxes) gave no code of `codes`
/// (`Some(false)`), or only in part (`Some(true)`): no code read lies in it, or, when it
/// `may_be_linear` and no matrix code was read there, the linear codes read there do not fill
/// it ([`fills`]). `None` when it was read.
fn unread_at(codes: &[Barcode], framed: &[f32; 4], may_be_linear: bool) -> Option<bool> {
    let on: Vec<[f32; 4]> = codes
        .iter()
        .filter_map(|c| c.bounds)
        .filter(|b| overlap(b, framed))
        .collect();
    if on.is_empty() {
        return Some(false);
    }
    let matrix = codes
        .iter()
        .any(|c| two_d(&c.symbology) && c.bounds.is_some_and(|b| overlap(&b, framed)));
    if !may_be_linear || matrix {
        return None;
    }
    let u = on
        .iter()
        .fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |u, b| {
            [
                u[0].min(b[0]),
                u[1].min(b[1]),
                u[2].max(b[2]),
                u[3].max(b[3]),
            ]
        });
    (!fills(&u, framed)).then_some(true)
}

/// What a printed part of a render that passed the code-shape test is called.
const PRINTED: &str = "a printed part that looks like a barcode or QR code";

/// The parts of the render of a page that needs vision (`page`, of `need`) that look like a
/// code: its dark parts as rectangles in points (see [`crate::codes::pixel_cells`]),
/// searched as codes drawn as paths are ([`crate::codes::printed_codes`]), within `room`
/// bytes with the render, until `late`. Their boxes in the visible page box, and why only
/// part of the render was searched when it was; `Err` says why the render was not searched.
fn printed_codes(
    page: &Rendered,
    need: &Need,
    room: u64,
    late: &dyn Fn() -> bool,
) -> Result<Printed, String> {
    let p = &page.pixmap;
    let (w, h) = (usize::from(p.width()), usize::from(p.height()));
    let held = (w * h * 4) as u64;
    let max = (room.saturating_sub(held) / crate::codes::PIXEL_CELL_BYTES)
        .min(crate::codes::MAX_CELLS as u64) as usize;
    let cells = crate::codes::pixel_cells(p.data_as_u8_slice(), w, h, max)
        .ok_or_else(|| format!("it has more dark parts than are searched ({max})"))?;
    // A bar cut across by the edge of the render is no whole bar: left out, the code's bars
    // before it are looked at as they are.
    // They are kept apart: a code running off the edge shows them past its last bar.
    let (wr, hr) = (w as u32, h as u32);
    let (cut, points): (Vec<[u32; 4]>, Vec<[u32; 4]>) = cells.into_iter().partition(|c| {
        let (cw, ch) = (c[2] - c[0], c[3] - c[1]);
        (c[0] == 0 || c[2] == wr) && ch > cw || (c[1] == 0 || c[3] == hr) && cw > ch
    });
    let to_points = |v: Vec<[u32; 4]>| -> Vec<[f32; 4]> {
        v.into_iter().map(|c| page_rect(page, need, c)).collect()
    };
    let (cut, points) = (to_points(cut), to_points(points));
    let found = crate::codes::printed_codes(
        &points,
        (1.0 / page.scale) as f32,
        page_rect(page, need, [0, 0, wr, hr]),
        &cut,
        late,
    )?;
    Ok(Printed {
        parts: found.codes.into_iter().map(|c| (c.b, c.finders)).collect(),
        partly: found.partly,
    })
}

/// The parts of a page's render that look like a code (their boxes in the visible page box
/// and the QR finders each shows), and why only part of the render was searched when it was.
struct Printed {
    parts: Vec<([f32; 4], usize)>,
    partly: Option<String>,
}

/// Whether box `a` fills at least [`FILLS`] of box `b` each way.
fn fills(a: &[f32; 4], b: &[f32; 4]) -> bool {
    let share = |a0: f32, a1: f32, b0: f32, b1: f32| {
        (a1.min(b1) - a0.max(b0)).max(0.0) / (b1 - b0).max(f32::MIN_POSITIVE)
    };
    share(a[0], a[2], b[0], b[2]) >= FILLS && share(a[1], a[3], b[1], b[3]) >= FILLS
}

/// The share of a drawn code's region, each way, that the bars of a linear code read from it
/// fill at least for the code to take the region's box.
const FILLS: f32 = 0.75;

/// The box of pixels `px` of `picture` on its page, in points in the visible page box (the
/// frame of [`Region::b`]), not turned.
fn page_rect(picture: &Rendered, need: &Need, px: [u32; 4]) -> [f32; 4] {
    let back = picture.transform.inverse();
    let corners = [
        (px[0], px[1]),
        (px[2], px[1]),
        (px[0], px[3]),
        (px[2], px[3]),
    ]
    .map(|(x, y)| back * kurbo::Point::new(f64::from(x), f64::from(y)));
    let xs = corners.map(|p| p.x as f32 - need.origin.0);
    let ys = corners.map(|p| p.y as f32 - need.origin.1);
    let min = |v: [f32; 4]| v.into_iter().fold(f32::MAX, f32::min);
    let max = |v: [f32; 4]| v.into_iter().fold(f32::MIN, f32::max);
    [min(xs), min(ys), max(xs), max(ys)]
}

/// The new words of the places of one asset after it was read for codes.
struct Renamed {
    /// What reading it for codes changed, if anything.
    read: Option<Reread>,
    /// The page of its first place: later places point there for the codes.
    first: u32,
    /// The pages it is on, said at the first place of page furniture.
    pages: Option<String>,
    codes: bool,
    /// The words of reads not listed (see [`Places::unconfirmed`]).
    unconfirmed: String,
}

/// Puts what the scans read into the model:
/// - the codes of each asset; a small picture a code was read from needs no vision and is
///   named after its codes at every place; its codes are listed at its first place only
///   (later places point there);
/// - a likely code picture that gave none says so;
/// - a drawing of paths that passed the code-shape test and gave none is listed as a drawing
///   that looks like a code, not decoded (or not scanned, when it was not rendered again),
///   and needs vision;
/// - page furniture is named at its first place with its pages; it needs no vision.
///
/// `places` are the small picture assets with their places; their alt texts are written
/// here.
pub(crate) fn apply_codes(scans: Option<Scans>, places: Vec<(usize, Places)>, out: &mut Out) {
    let (mut found, unscanned) = match scans {
        Some(scans) => {
            scans.finish(out);
            (scans.found, scans.unscanned)
        }
        None => (HashMap::new(), HashSet::new()),
    };
    // The new words of each place by asset id.
    let mut places_of: HashMap<String, Renamed> = HashMap::new();
    for (asset, mut p) in places {
        let f = found.remove(&asset).unwrap_or_default();
        let a = &mut out.doc.assets[asset];
        a.needs_vision = !p.logo;
        // Reads not listed, said after what it is.
        p.unconfirmed = f
            .unconfirmed
            .iter()
            .map(|w| format!(", {w}"))
            .collect::<String>();
        if !p.unconfirmed.is_empty() {
            a.code_unread = true;
            a.needs_vision = true;
        }
        let read = if !f.codes.is_empty() {
            let mut names: Vec<&str> = Vec::new();
            for c in &f.codes {
                if !names.contains(&c.symbology.as_str()) {
                    names.push(&c.symbology);
                }
            }
            a.needs_vision = false;
            a.codes = f.codes.clone();
            Some(Reread::Codes(names.join(" and ")))
        } else if p.vector {
            a.needs_vision = true;
            a.code_unread = true;
            Some(Reread::Drawing(
                f.read && !unscanned.contains(&asset),
                if p.font { FONT_CODE } else { DRAWING },
            ))
        } else if p.hint && f.read {
            a.code_unread = true;
            Some(Reread::Unread)
        } else {
            None
        };
        let on = p.on_pages();
        let pages = (p.furniture && on.count > 1).then(|| on.words());
        if read.is_some() || pages.is_some() || !p.unconfirmed.is_empty() {
            places_of.insert(
                a.id.clone(),
                Renamed {
                    read: read.clone(),
                    first: p.first_page(),
                    pages,
                    codes: !a.codes.is_empty(),
                    unconfirmed: p.unconfirmed.clone(),
                },
            );
        }
        p.read = read;
        a.alt = Some(p.alt());
        // Why it needs no vision, from the decision just made: its codes were read, it is
        // page furniture on several pages, or a logo.
        a.vision_note = if a.needs_vision {
            None
        } else if !a.codes.is_empty() {
            Some("code read".to_string())
        } else if p.furniture && on.count > 1 {
            Some(format!("repeated on {} pages", on.count))
        } else {
            Some("logo".to_string())
        };
    }
    // Pages that need vision as a whole keep it, and list their codes; their alt says what
    // looks like a code there and gave none.
    for (asset, f) in found {
        if let Some(a) = out.doc.assets.get_mut(asset) {
            a.codes = f.codes;
            let all: Vec<&String> = f.unread.iter().chain(&f.unconfirmed).collect();
            if !all.is_empty() {
                a.code_unread = true;
                let words = all
                    .iter()
                    .map(|w| w.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                a.alt = Some(match a.alt.take() {
                    Some(alt) if !alt.is_empty() => format!("{alt}, {words}"),
                    _ => words,
                });
            }
        }
    }
    if places_of.is_empty() {
        return;
    }
    fn walk(blocks: &mut [Block], places: &HashMap<String, Renamed>, seen: &mut HashSet<String>) {
        // The words of one place of a picture, a media block or a table cell's picture.
        let place = |asset: &String, alt: &mut Option<String>, seen: &mut HashSet<String>| {
            if let (Some(r), Some(words)) = (places.get(asset), alt.as_mut()) {
                let first = seen.insert(asset.clone());
                let more = match (&r.pages, first, r.codes) {
                    (Some(pages), true, _) => format!(", on {pages}"),
                    (_, false, true) => {
                        format!(
                            ", its codes are listed at its first place on page {}",
                            r.first
                        )
                    }
                    _ => String::new(),
                };
                let more = format!("{}{more}", r.unconfirmed);
                *words = reread_place(words, r.read.as_ref(), &more);
            }
        };
        for b in blocks.iter_mut() {
            match b {
                Block::Media { asset, alt, .. } => place(asset, alt, seen),
                Block::Table { rows, .. } => {
                    for m in rows.iter_mut().flatten().flat_map(|c| c.media.iter_mut()) {
                        place(&m.asset, &mut m.alt, seen);
                    }
                }
                Block::Section { blocks, .. }
                | Block::Quote { blocks, .. }
                | Block::Callout { blocks, .. } => walk(blocks, places, seen),
                Block::List { items, .. } => {
                    for item in items {
                        walk(item, places, seen);
                    }
                }
                _ => {}
            }
        }
    }
    walk(&mut out.doc.body, &places_of, &mut HashSet::new());
}

/// A Figure of the tag tree with an alt text: the text, and the marked content ids of its
/// own content on its page.
pub(crate) struct Figure {
    /// Its place in the tag tree.
    elem: usize,
    /// Shared by the entries of its pages.
    pub alt: std::rc::Rc<str>,
    pub mcids: Vec<u32>,
    /// The first of `mcids` that a reference puts into a form (`/Stm`): they and those after
    /// them are numbers of forms.
    of_forms: usize,
    /// The Figure has another page of its own, where its alt text is said when it has no
    /// picture there: here it only names the pictures it marks.
    pub again: bool,
}

/// The Figures with an alt text of each page, in the order of the tag tree. A Figure with
/// content on several pages stands on each of them, on the later ones after the page's own.
/// `pages` are the pages read, and `listed` holds the lists read so far.
pub(crate) fn page_figures<'a>(
    pdf: &Pdf,
    pages: impl Iterator<Item = &'a PageItems>,
    listed: &mut Listed,
) -> HashMap<u32, Vec<Figure>> {
    let mut out: HashMap<u32, Vec<Figure>> = HashMap::new();
    let mut again: Vec<(u32, Figure)> = Vec::new();
    let Some(tree) = pdf.struct_tree() else {
        return out;
    };
    // The content of Figures in the forms of each page.
    let is_figure = |elem: usize| tree.elems.get(elem).is_some_and(|e| e.role == "Figure");
    let in_forms = pages.flat_map(|p| p.in_forms.iter().map(|f| (f.elem, p.page, f.number)));
    let in_forms: HashSet<(usize, u32, u32)> = in_forms.filter(|f| is_figure(f.0)).collect();
    for (elem, e) in tree.elems.iter().enumerate() {
        let Some(alt) = e.alt.as_ref().filter(|a| !a.trim().is_empty()) else {
            continue;
        };
        if e.role != "Figure" {
            continue;
        }
        let alt: std::rc::Rc<str> = alt.as_str().into();
        let found = |page: u32, number: u32| in_forms.contains(&(elem, page, number));
        let content = figure_content(pdf, tree, elem, &found, listed);
        // The page of the element, or the first one of its content when it has none there.
        let has_some = |page: &u32| content.iter().any(|(_, at)| at.page == Some(*page));
        let first = || content.iter().find_map(|(_, at)| at.page);
        let home = e.page.filter(has_some).or_else(first);
        let Some(home) = home.or(e.page) else {
            continue;
        };
        // The numbers in the content of each page, then those in forms.
        let mut on: BTreeMap<u32, [Vec<u32>; 2]> = BTreeMap::new();
        on.entry(home).or_default();
        for (m, at) in content {
            let page = on.entry(at.page.unwrap_or(home)).or_default();
            page[usize::from(at.stream.is_some())].push(m);
        }
        for (page, [mut mcids, in_forms]) in on {
            let of_forms = mcids.len();
            mcids.extend(in_forms);
            let figure = Figure {
                elem,
                alt: alt.clone(),
                mcids,
                of_forms,
                again: page != home,
            };
            if figure.again {
                again.push((page, figure));
            } else {
                out.entry(page).or_default().push(figure);
            }
        }
    }
    for (page, figure) in again {
        out.entry(page).or_default().push(figure);
    }
    out
}

/// The content of the Figure `elem` of the tree, with its places. A reference can
/// name a wrong page: when the parent tree gives its number to the Figure only on the page of
/// the element, it stands there. A number that the Figure lists for that page as well is what
/// the parent tree means, so it says nothing about the reference. Nor does a parent tree that
/// is wrong itself: one that gives the number, on the page of the reference, to an element
/// that lists it but has nothing to do with that page. `found` says whether a form of a page
/// shows a number of the Figure: then the reference is right.
fn figure_content(
    pdf: &Pdf,
    tree: &StructTree,
    elem: usize,
    found: &dyn Fn(u32, u32) -> bool,
    listed: &mut Listed,
) -> Vec<(u32, McidPlace)> {
    let e = &tree.elems[elem];
    crate::work::add(e.mcids.len() as u64);
    let mut content: Vec<(u32, McidPlace)> = e.content().collect();
    let Some(own) = e.page else {
        return content;
    };
    let here = content.iter().filter(|(_, at)| at.page == Some(own));
    let here: HashSet<u32> = here.map(|(m, _)| *m).collect();
    for (m, at) in &mut content {
        let Some(page) = at.page.filter(|p| *p != own) else {
            continue;
        };
        if here.contains(m) || found(page, *m) || pdf.role_of(own, *m) != Some(elem) {
            continue;
        }
        let right = match pdf.role_of(page, *m) {
            Some(other) if other == elem => true,
            Some(other) => {
                listed.lists(tree, other, *m)
                    && !listed.on_page(tree, other, *m, page)
                    && tree.elems[other].page != Some(page)
            }
            None => false,
        };
        if !right {
            at.page = Some(own);
        }
    }
    content
}

/// Gives the `figures` of page `page` their content inside forms (see
/// [`crate::text::IN_FORM`]). An element lists its content in forms by number too, and such a
/// number is none of the page's: where the reference names the form, or where the page gives
/// the number to another element that lists it itself. A parent tree that only names the
/// element around a Figure, or a wrong one, takes nothing from it. `listed` holds the lists
/// read so far, for all pages of the file.
pub(crate) fn figures_in_forms(
    pdf: &Pdf,
    page: u32,
    figures: &mut [Figure],
    in_forms: &[crate::text::InForm],
    listed: &mut Listed,
) {
    if in_forms.is_empty() && figures.iter().all(|f| f.of_forms == f.mcids.len()) {
        return;
    }
    let Some(tree) = pdf.struct_tree() else {
        return;
    };
    let mut of: HashMap<usize, Vec<usize>> = HashMap::new();
    for (k, content) in in_forms.iter().enumerate() {
        of.entry(content.elem).or_default().push(k);
    }
    // Whether the page gives the number to another element, which lists it.
    let mut others = |number: u32, elem: usize| {
        let other = pdf.role_of(page, number).filter(|o| *o != elem);
        other.is_some_and(|other| listed.lists(tree, other, number))
    };
    for f in figures {
        let ids = of.get(&f.elem).map_or(&[][..], Vec::as_slice);
        let shown: HashSet<u32> = ids.iter().map(|&k| in_forms[k].number).collect();
        crate::work::add((f.mcids.len() + ids.len()) as u64);
        let mcids = std::mem::take(&mut f.mcids).into_iter().enumerate();
        f.mcids = mcids
            .filter(|&(k, m)| {
                let (of_form, shown) = (k >= f.of_forms, shown.contains(&m));
                !(of_form && shown || (of_form || shown) && others(m, f.elem))
            })
            .map(|(_, m)| m)
            .chain(ids.iter().map(|&k| crate::text::IN_FORM + k as u32))
            .collect();
        f.of_forms = f.mcids.len();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_crop_for_a_target_is_cut_only_within_the_render_room() {
        let page = Rendered {
            pixmap: Pixmap::new(200, 200),
            transform: Affine::IDENTITY,
            scale: 1.0,
        };
        // A box of 10 by 10 pixels and the margin of 8 on each side: 26 by 26 pixels, next
        // to the render's 200 by 200 at 4 bytes each.
        let takes = 200 * 200 * 4 + 26 * 26 * cost::PNG_BYTES;
        let at = [50.0, 50.0, 60.0, 60.0];
        let png = cut_crop(&page, at, takes).expect("it fits");
        assert!(png.starts_with(b"\x89PNG"));
        let (why, what) = cut_crop(&page, at, takes - 1).expect_err("one byte short");
        assert_eq!(why, LossReason::Limit);
        assert!(
            what.starts_with(&format!("that would take {takes} bytes")),
            "{what}"
        );
        // A box off the render.
        let (why, _) = cut_crop(&page, [500.0, 500.0, 510.0, 510.0], u64::MAX).expect_err("off");
        assert_eq!(why, LossReason::Damaged);
    }

    #[test]
    fn a_read_cut_short_never_finds_a_picture_on_every_page() {
        let page = |n: u32| PageItems {
            page: n,
            images: vec![[0.0, 0.0, 30.0, 30.0]],
            images_id: vec![7],
            ..PageItems::default()
        };
        let read = [page(1), page(2)];
        let all = on_every_page(read.iter(), 2);
        assert_eq!(all.ids, HashSet::from([7]));
        assert!(all.spots.holds(&[0.0, 0.0, 30.0, 30.0], 7));
        // Two pages read of three: the third may not have it.
        let all = on_every_page(read.iter(), 3);
        assert!(all.ids.is_empty() && all.spots.boxes.is_empty());
        // One page is not every page.
        let all = on_every_page(read[..1].iter(), 1);
        assert!(all.ids.is_empty() && all.spots.boxes.is_empty());
    }

    #[test]
    fn small_pictures_and_drawings_past_a_cap_of_0_are_counted() {
        // A page with three small pictures and ten drawings that look like codes, and no room
        // for any of them: none is listed, but how many are not is said (the caller turns the
        // counts into losses), and the drawings past the most a page reads apart.
        let info = PageInfo {
            number: 1,
            label: None,
            width: 595.0,
            height: 842.0,
            rotation: 0,
            has_fonts: true,
            images: std::sync::Arc::from(Vec::new()),
        };
        let items = PageItems {
            page: 1,
            mapped: 10,
            images: (0..3)
                .map(|k| [40.0 + 60.0 * k as f32, 400.0, 80.0 + 60.0 * k as f32, 440.0])
                .collect(),
            images_id: vec![1, 2, 3],
            codes: (0..10)
                .map(|k| crate::codes::VectorCode {
                    b: [40.0 + 50.0 * k as f32, 100.0, 80.0 + 50.0 * k as f32, 120.0],
                    module: 0.5,
                    id: k,
                    finders: 0,
                    font: false,
                    texts: Vec::new(),
                })
                .collect(),
            ..PageItems::default()
        };
        let none = furniture(std::iter::empty());
        let every = on_every_page(std::iter::empty(), 1);
        match vision(&info, &items, &none, &every, 0, false) {
            Some(Seen::Small(list, more, unread)) => {
                assert!(list.is_empty());
                assert_eq!((more, unread), (3 + crate::codes::MAX_REGIONS, 2));
            }
            _ => panic!("the counts are not said"),
        }
        // With room, the same page lists them.
        match vision(&info, &items, &none, &every, 100, false) {
            Some(Seen::Small(list, more, unread)) => {
                assert_eq!(
                    (list.len(), more, unread),
                    (3 + crate::codes::MAX_REGIONS, 0, 2)
                );
            }
            _ => panic!("nothing listed"),
        }
        // A page without small pictures or drawings has nothing to say.
        let bare = PageItems {
            page: 1,
            mapped: 10,
            ..PageItems::default()
        };
        assert!(vision(&info, &bare, &none, &every, 0, false).is_none());
    }

    /// The furniture of a file does not depend on the order its pages are handed in (the
    /// reader keeps them in a map). A picture that moves 1.5 points from page to page: from
    /// page 1 the pages 1 and 2 are one spot and 3 and 4 another, each on two pages, and
    /// none is furniture. Taken from page 2 first, the pages 1 to 3 would be one spot on
    /// three pages.
    #[test]
    fn furniture_does_not_depend_on_the_order_of_the_pages() {
        let page = |n: u32| PageItems {
            page: n,
            images: vec![[40.0 + 1.5 * n as f32, 700.0, 70.0 + 1.5 * n as f32, 730.0]],
            images_id: vec![7],
            ..PageItems::default()
        };
        let read: Vec<PageItems> = (1..=4).map(page).collect();
        let found = |order: [usize; 4]| -> Vec<bool> {
            let spots = furniture(order.iter().map(|&k| &read[k]));
            read.iter()
                .map(|p| spots.holds(&p.images[0], p.images_id[0]))
                .collect()
        };
        let in_order = found([0, 1, 2, 3]);
        assert_eq!(in_order, [false; 4]);
        for order in [[1, 0, 2, 3], [3, 2, 1, 0], [2, 0, 3, 1]] {
            assert_eq!(found(order), in_order, "{order:?}");
        }
        // The pictures of both pages of a file of two: the same in either order.
        let two = |order: [usize; 2]| {
            let all = on_every_page(order.iter().map(|&k| &read[k]), 2);
            (all.spots.boxes.clone(), all.ids.len())
        };
        assert_eq!(two([0, 1]), two([1, 0]));
    }

    #[test]
    fn a_picture_on_every_page_at_other_places_is_at_no_spot_on_every_page() {
        let page = |n: u32, x: f32| PageItems {
            page: n,
            images: vec![[x, 0.0, x + 30.0, 30.0]],
            images_id: vec![7],
            ..PageItems::default()
        };
        let read = [page(1, 0.0), page(2, 200.0)];
        let all = on_every_page(read.iter(), 2);
        assert_eq!(all.ids, HashSet::from([7]));
        assert!(!all.spots.holds(&[0.0, 0.0, 30.0, 30.0], 7));
        assert!(!all.spots.holds(&[200.0, 0.0, 230.0, 30.0], 7));
    }

    #[test]
    fn distinct_codes_count_kind_and_payload() {
        let code = |s, t: &str, top| barcodes::Code {
            symbology: s,
            payload: barcodes::Payload::Text(t.to_string()),
            bytes: t.len(),
            bounds: [0, top, 100, top + 2],
            placed: true,
        };
        use barcodes::Symbology::{Code128, QrCode};
        assert_eq!(distinct_codes(&[]), 0);
        // One linear code read at two lines across its bars is one code.
        let twice = [
            code(Code128, "0000000001", 10),
            code(Code128, "0000000001", 30),
        ];
        assert_eq!(distinct_codes(&twice), 1);
        let two = [
            code(Code128, "0000000001", 10),
            code(Code128, "0000000002", 10),
        ];
        assert_eq!(distinct_codes(&two), 2);
        let kinds = [
            code(Code128, "0000000001", 10),
            code(QrCode, "0000000001", 10),
        ];
        assert_eq!(distinct_codes(&kinds), 2);
    }

    #[test]
    fn a_linear_code_takes_its_drawing_box_only_when_its_bars_fill_it() {
        let drawn = Region {
            b: [100.0, 500.0, 248.0, 520.0],
            how: How::Modules(0.8),
        };
        // The bars of a code that fills the drawing, a little off: its box.
        assert!(takes_region(&[100.5, 500.2, 247.4, 519.6], false, &drawn));
        // One of two codes side by side in one drawing: its own box.
        assert!(!takes_region(&[100.0, 500.0, 172.0, 520.0], false, &drawn));
        // A matrix code, and a picture that looks like a code, take the box they overlap.
        assert!(takes_region(&[110.0, 505.0, 160.0, 515.0], true, &drawn));
        let picture = Region {
            how: How::Picture(300, 40),
            ..drawn
        };
        assert!(takes_region(&[110.0, 505.0, 160.0, 515.0], false, &picture));
        // Elsewhere: not.
        assert!(!takes_region(
            &[300.0, 500.0, 400.0, 520.0],
            false,
            &picture
        ));
    }

    #[test]
    fn parts_that_look_like_codes_and_give_none_are_named_with_their_place() {
        let budget = Budget::new(rezzer_limits::Limits::default());
        let region = |b: [f32; 4]| Region {
            b,
            how: How::Modules(0.8),
        };
        let need = Need {
            page: 1,
            whole: Some(0),
            crops: Vec::new(),
            origin: (0.0, 0.0),
            cut: false,
            fallback: false,
            regions: vec![
                region([330.0, 700.0, 478.0, 720.0]),
                region([330.0, 100.0, 402.0, 120.0]),
                region([40.0, 400.0, 112.0, 420.0]),
                region([40.0, 100.0, 82.0, 142.0]),
            ],
            past: 0,
            turn: Turn::None,
            size: (595.0, 842.0),
            light: true,
            glyphs: Vec::new(),
        };
        let code = |s: &str, b: [f32; 4]| Barcode {
            symbology: s.to_string(),
            text: Some("0000000001".into()),
            base64: None,
            bytes: 10,
            bounds: Some(b),
            place: None,
        };
        let mut scans = Scans::new(&budget);
        let found = scans.found.entry(0).or_default();
        // Half of the first drawing read; the second filled; nothing in the third; a matrix
        // code in the fourth.
        found.codes = vec![
            code("Code 128", [330.0, 700.0, 402.0, 720.0]),
            code("Code 128", [330.2, 100.1, 401.7, 119.8]),
            code("QR Code", [44.0, 104.0, 78.0, 138.0]),
        ];
        scans.regions_unread(0, &need, &[true, true, false, true]);
        assert_eq!(
            scans.found[&0].unread,
            [
                "part of a drawing that looks like a barcode or QR code, top right of the page, \
                 not decoded",
                "a drawing that looks like a barcode or QR code, middle left of the page, not \
                 scanned",
            ]
        );
    }

    /// What the shorter parts of a very long picture take is taken from no other picture, and
    /// pages whose parts were left out get one loss.
    #[test]
    fn the_parts_of_very_long_pictures_have_their_own_time() {
        let (w, h) = (32_736u16, 12u16);
        let mut pixmap = Pixmap::new(w, h);
        let (pixels, _) = pixmap.data_as_u8_slice_mut().as_chunks_mut::<4>();
        for (k, px) in pixels.iter_mut().enumerate() {
            let v = if k % usize::from(w) % 40 < 4 { 0 } else { 255 };
            *px = [v, v, v, 255];
        }
        let long = Rendered {
            pixmap,
            transform: Affine::IDENTITY,
            scale: 1.0,
        };
        // Time enough for the parts on any machine.
        let budget = Budget::new(rezzer_limits::Limits {
            max_time: Duration::from_secs(2_400),
            ..rezzer_limits::Limits::default()
        });
        let max = budget.limits().max_time;
        let mut scans = Scans::new(&budget);
        let (until, pool) = (scans.until, scans.parts);
        assert_eq!(pool, max / 24);
        assert_eq!(scans.read(1, 0, &long, None, &budget, false), Some(0));
        let took = pool - scans.parts;
        assert!(took > Duration::ZERO);
        assert_eq!(scans.until, until + took);
        scans.parts = Duration::ZERO;
        for n in [2, 3] {
            assert_eq!(scans.read(n, 0, &long, None, &budget, false), Some(0));
        }
        assert!(budget.time_stopped() && !scans.stopped());
        let mut out = Out::new(rezzer_model::Document::new(crate::source_info(
            &crate::fixtures::source(&[]),
        )));
        scans.finish(&mut out);
        let told: Vec<_> = (out.doc.losses.iter())
            .map(|l| (l.location.as_str(), l.severity, l.what.as_str()))
            .collect();
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!((told[0].0, told[0].1), ("p2", Severity::Info));
        assert!(told[0].2.starts_with("very long pictures on "), "{told:?}");
        assert!(told[0].2.contains("shorter parts was used up"), "{told:?}");
        assert!(!out.partial);
    }

    #[test]
    fn place_words_thirds() {
        // By the middle of the box, in thirds of the page: y grows upward.
        let (w, h) = (595.0, 842.0);
        let words = |b: [f32; 4]| place_words(b, w, h);
        assert_eq!(words([40.0, 760.0, 200.0, 780.0]), "top left of the page");
        assert_eq!(words([420.0, 760.0, 560.0, 780.0]), "top right of the page");
        assert_eq!(words([40.0, 40.0, 200.0, 60.0]), "bottom left of the page");
        assert_eq!(
            words([420.0, 40.0, 560.0, 60.0]),
            "bottom right of the page"
        );
        assert_eq!(words([250.0, 400.0, 350.0, 440.0]), "middle of the page");
        assert_eq!(
            words([250.0, 760.0, 350.0, 780.0]),
            "top centre of the page"
        );
        assert_eq!(
            words([40.0, 400.0, 200.0, 440.0]),
            "middle left of the page"
        );
        // A box over a third line goes by its middle: 195 is left of 198.3.
        assert_eq!(words([150.0, 40.0, 240.0, 60.0]), "bottom left of the page");
        // The thirds are of the page given: the same box is right on a narrow page.
        assert_eq!(
            place_words([150.0, 40.0, 240.0, 60.0], 280.0, h),
            "bottom right of the page"
        );
    }

    #[test]
    fn regions_render_at_three_pixels_a_module() {
        let at = |how| {
            region_scale(&Region {
                b: [0.0, 0.0, 60.0, 60.0],
                how,
            })
        };
        // A module of 1.2 points on 3 whole pixels: 2.5 pixels a point.
        let near = |got: Option<f64>, want: f64| got.is_some_and(|g| (g - want).abs() < 1e-5);
        assert!(near(at(How::Modules(1.2)), 2.5));
        assert!(near(at(How::Modules(0.5)), 6.0));
        assert_eq!(at(How::Modules(0.0)), Some(300.0 / 72.0));
        // A picture of 29 pixels on 60 points is coarser than the page render even at three
        // times: not rendered again. One of 300 pixels is, capped at 300 dpi.
        assert_eq!(at(How::Picture(29, 29)), None);
        assert_eq!(at(How::Picture(300, 300)), Some(300.0 / 72.0));
    }

    #[test]
    fn pages_stay_under_the_pixel_cap() {
        assert_eq!(pixel_size(595.0, 842.0, MAX_PIXELS), (1190, 1684));
        let (w, h) = pixel_size(200_000.0, 200_000.0, MAX_PIXELS);
        assert!(u64::from(w) * u64::from(h) <= MAX_PIXELS);
        assert_eq!((w, h), (4000, 4000));
        // A long thin page keeps each side inside a pixmap's bounds.
        let (w, h) = pixel_size(1e9, 0.001, MAX_PIXELS);
        assert_eq!((w, h), (u16::MAX, 1));
    }

    #[test]
    fn a_read_of_a_code_in_a_barcode_font_must_be_what_its_glyphs_print() {
        // The value read from the glyphs' geometry is the evidence: a decoder's misread of
        // the render (another value, or another kind) is not listed.
        let code = |s, t: &str| barcodes::Code {
            symbology: s,
            payload: barcodes::Payload::Text(t.to_string()),
            bytes: t.len(),
            bounds: [0, 0, 100, 20],
            placed: true,
        };
        use barcodes::Symbology::{Code39, Code128};
        let known = [value_hash("4006381333931"), value_hash("2026004711"), 0, 0];
        assert!(glyph_evidence(&code(Code128, "4006381333931"), &known).is_ok());
        assert!(glyph_evidence(&code(Code128, "2026004711"), &known).is_ok());
        assert!(glyph_evidence(&code(Code128, "4-(63)1%3!931"), &known).is_err());
        assert!(glyph_evidence(&code(Code39, "2026004711"), &known).is_err());
        // The texts of a code become the hashes of its region; past four none are known.
        let mut c = crate::codes::VectorCode {
            b: [0.0, 0.0, 100.0, 20.0],
            module: 0.6,
            id: 1,
            finders: 0,
            font: true,
            texts: vec!["2026004711".into()],
        };
        assert!(matches!(modules_how(&c), How::Glyphs(_)));
        assert_eq!(
            glyph_values(&c).map(|(_, k)| k[0]),
            Some(value_hash("2026004711"))
        );
        c.texts = vec!["1".into(); 5];
        assert_eq!(glyph_values(&c), None);
    }
}
