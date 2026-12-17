// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Vision targets: the parts of a file a vision model can read, reported beside the document
//! when a read asks for them ([`ReadOptions::vision`](rezzer_model::ReadOptions)).
//!
//! What a page offers is noted while it is laid out ([`Targets::page`], [`Targets::whole`]):
//! - a page without a text layer is one scan target;
//! - a page that needs vision for its pictures offers each of its pictures as a crop of the
//!   page render, pictures that touch joined as one ([`page_pictures`]); a logo or page
//!   furniture is offered with the reason it is skipped;
//! - every region of text kept as laid out is a crop of the page render;
//! - the tables and the figure regions the region engine found are crops of the page render
//!   that need no vision: a model reads them only when every target or their page is asked
//!   for. A figure region that holds a picture listed as its own target is no diagram target:
//!   that picture is.
//! - a small picture is its own crop, as written with files.
//!
//! The selection decides what is rendered ([`Plan`]): a page that needs no vision is
//! rendered only when the selection can reach it (`all`, or an ID on that page). A page
//! rendered only for targets is not read for codes, so the document stays as it is without
//! the option. The renders are kept by `render::render_pages` and take from the room of the
//! extracted pictures; past that room no render is kept, and one loss says from which page
//! on. The targets are built after the codes are read ([`build`]), when each picture knows
//! whether it needs vision.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use kurbo::Affine;
use rezzer_model::{
    Anchor, Block, LossReason, Png, Severity, TargetKind, VisionSelection, VisionTarget,
};

use crate::Out;
use crate::render::{self, Need};
use crate::text::PageItems;

/// A picture box of a page that needs vision as a whole, in the visible page box, with why
/// a model skips it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Shown {
    pub b: [f32; 4],
    pub skip: Option<String>,
}

/// A table or a figure region of a page: its kind, its box in the visible page box and the
/// anchor of the block it became.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BoxSeed {
    pub kind: TargetKind,
    pub b: [f32; 4],
    pub anchor: Option<Anchor>,
}

/// What one page laid out offers.
#[derive(Debug, Default)]
pub(crate) struct PageSeed {
    /// The lower left corner of the visible page box in user space (`PageItems::origin`).
    pub origin: (f32, f32),
    /// The page is not rendered: its text came from the fallback parser, or a limit cut it.
    pub unrendered: Option<(LossReason, &'static str)>,
    /// The page needs vision as a whole, and Rezzer cannot read its text.
    pub scan: bool,
    /// The page needs vision as a whole: its picture boxes ([`page_pictures`]).
    pub pictures: Vec<Shown>,
    pub boxes: Vec<BoxSeed>,
}

/// A page render kept for targets, with the transform from user space to its pixels.
pub(crate) struct PageRender {
    pub png: Png,
    pub transform: Affine,
    pub size: (u16, u16),
}

/// The pages and small pictures a selection wants rendered.
#[derive(Debug, Default)]
pub(crate) struct Plan {
    /// Pages whose render a target is cut from.
    pub pages: BTreeSet<u32>,
    /// Small pictures whose own crop is a target: the page that cuts it, its asset and its
    /// box in the visible page box, the first page an asset stands on only.
    pub crops: Vec<(u32, usize, [f32; 4])>,
}

impl Plan {
    /// Every page the plan renders, in order.
    pub fn all_pages(&self) -> BTreeSet<u32> {
        let mut all = self.pages.clone();
        all.extend(self.crops.iter().map(|c| c.0));
        all
    }
}

/// The vision targets of one read, from the selection to the targets built.
pub(crate) struct Targets {
    pub sel: VisionSelection,
    pub seeds: BTreeMap<u32, PageSeed>,
    pub plan: Plan,
    pub pages: HashMap<u32, PageRender>,
    pub crops: HashMap<usize, Png>,
    /// The room ran out: no render is kept from here on.
    pub stopped: bool,
    pub found: Vec<VisionTarget>,
}

impl Targets {
    pub fn new(sel: VisionSelection) -> Targets {
        Targets {
            sel,
            seeds: BTreeMap::new(),
            plan: Plan::default(),
            pages: HashMap::new(),
            crops: HashMap::new(),
            stopped: false,
            found: Vec::new(),
        }
    }

    /// Notes page `n` laid out, with its origin, whether it can be rendered, and its tables
    /// and figure regions.
    pub fn page(&mut self, n: u32, items: &PageItems, boxes: Vec<BoxSeed>) {
        let seed = self.seeds.entry(n).or_default();
        seed.origin = items.origin;
        seed.unrendered = unrendered(items.fallback, items.in_part);
        seed.boxes = boxes;
    }

    /// Notes that page `n` needs vision as a whole: a scan, or its picture boxes.
    pub fn whole(&mut self, n: u32, scan: bool, pictures: Vec<Shown>) {
        let seed = self.seeds.entry(n).or_default();
        seed.scan = scan;
        seed.pictures = if scan { Vec::new() } else { pictures };
    }

    /// Whether the selection reaches the render of page `n`: [`Targets::reaches`], or a part
    /// ID of that page (`page-3/table-1`, as `vision_failed` prints it). A part ID never names
    /// a small picture's own crop, so it does not reach those.
    fn reaches_page(&self, n: u32, ids: &[&str]) -> bool {
        let part_of_page = |w: &String| {
            w.strip_prefix("page-")
                .and_then(|rest| rest.split_once('/'))
                .is_some_and(|(digits, _)| {
                    digits.parse::<u32>().ok() == Some(n)
                        && digits.bytes().all(|b| b.is_ascii_digit())
                })
        };
        match &self.sel {
            VisionSelection::Ids(want) => want.iter().any(part_of_page) || self.reaches(n, ids),
            _ => self.reaches(n, ids),
        }
    }

    /// Whether the selection reaches page `n` or one of the `ids` on it.
    fn reaches(&self, n: u32, ids: &[&str]) -> bool {
        match &self.sel {
            VisionSelection::Needs => false,
            VisionSelection::All => true,
            VisionSelection::Ids(want) => {
                let page = format!("page-{n}");
                want.iter().any(|w| *w == page || ids.contains(&w.as_str()))
            }
        }
    }

    /// Works out what to render: for each page of `needs` and each page noted, whether its
    /// render is wanted, and which small pictures are cut for their own crop.
    pub fn plan(&mut self, needs: &[Need], out: &Out) {
        let mut plan = Plan::default();
        let mut on_page: HashMap<u32, Vec<&str>> = HashMap::new();
        for need in needs {
            let ids = on_page.entry(need.page).or_default();
            if let Some(a) = need.whole.and_then(|k| out.doc.assets.get(k)) {
                ids.push(&a.id);
            }
            for c in &need.crops {
                if let Some(a) = out.doc.assets.get(c.asset) {
                    ids.push(&a.id);
                }
            }
        }
        let mut cropped: BTreeSet<usize> = BTreeSet::new();
        for need in needs {
            let n = need.page;
            let ids = on_page.get(&n).map_or(&[][..], Vec::as_slice);
            // A page that needs vision, or holds a region that does, is rendered for what
            // needs vision; one that does not only when the selection reaches it, and only
            // for what is cut from its render.
            let needed = need.whole.is_some() || need.crops.iter().any(|c| c.text);
            let offers = needed || self.seeds.get(&n).is_some_and(|s| !s.boxes.is_empty());
            let wanted = match &self.sel {
                VisionSelection::Needs => needed,
                VisionSelection::All => offers,
                VisionSelection::Ids(_) => offers && self.reaches_page(n, ids),
            };
            if wanted {
                plan.pages.insert(n);
            }
            for c in need.crops.iter().filter(|c| !c.text) {
                let Some(a) = out.doc.assets.get(c.asset) else {
                    continue;
                };
                let wanted = match &self.sel {
                    VisionSelection::Needs => a.needs_vision,
                    _ => self.reaches(n, &[a.id.as_str()]),
                };
                if wanted && cropped.insert(c.asset) {
                    plan.crops.push((n, c.asset, c.b));
                }
            }
        }
        // Pages with tables or figures and nothing that needs vision.
        for (&n, seed) in &self.seeds {
            if !seed.boxes.is_empty() && self.reaches_page(n, &[]) {
                plan.pages.insert(n);
            }
        }
        self.plan = plan;
    }
}

/// Why a page cannot be rendered, if it cannot (see `render::render_pages`).
fn unrendered(fallback: bool, cut: bool) -> Option<(LossReason, &'static str)> {
    if fallback {
        Some((
            LossReason::Unsupported,
            "its text was read with the fallback parser, and the renderer reads only the object \
             layer's copy, where its content is missing",
        ))
    } else if cut {
        Some((
            LossReason::Limit,
            "a limit cut its text, so its content is more than a render may take",
        ))
    } else {
        None
    }
}

/// Keeps `png`, the render of page `n`, for targets if it fits the room of the extracted
/// pictures; else says once from which page on no render is kept.
pub(crate) fn keep(png: &[u8], n: u32, out: &mut Out) -> Option<Png> {
    let t = out.targets.as_deref_mut()?;
    if t.stopped {
        return None;
    }
    let size = png.len() as u64;
    if size > out.blob_room {
        t.stopped = true;
        let room = out.blob_room;
        out.loss_info(
            format!("p{n}"),
            format!(
                "the renders for vision are not kept from page {n} on: its render takes {size} \
                 bytes, more than the {room} bytes left for extracted pictures and attachments \
                 (an eighth of the memory limit)"
            ),
            LossReason::Limit,
            Severity::Warning,
        );
        return None;
    }
    out.blob_room -= size;
    Some(Png(Arc::from(png)))
}

/// Keeps the render `png` of page `n` with its `transform` and pixel `size`.
pub(crate) fn keep_page(png: &[u8], n: u32, transform: Affine, size: (u16, u16), out: &mut Out) {
    if let Some(png) = keep(png, n, out)
        && let Some(t) = out.targets.as_deref_mut()
    {
        t.pages.insert(
            n,
            PageRender {
                png,
                transform,
                size,
            },
        );
    }
}

/// Keeps `png` as the crop of the small picture `asset`, cut on page `n`.
pub(crate) fn keep_crop(png: &[u8], n: u32, asset: usize, out: &mut Out) {
    if let Some(png) = keep(png, n, out)
        && let Some(t) = out.targets.as_deref_mut()
    {
        t.crops.insert(asset, png);
    }
}

/// Says that the `rest` pages planned from page `n` on are not rendered for vision, and why:
/// a stop that leaves every later page without a render too.
pub(crate) fn not_rendered_from(n: u32, rest: usize, why: LossReason, what: &str, out: &mut Out) {
    if rest <= 1 {
        not_rendered(n, why, what, out);
        return;
    }
    out.loss_info(
        format!("p{n}"),
        format!("{rest} pages are not rendered for vision, from page {n} on: {what}"),
        why,
        Severity::Warning,
    );
}

/// Says that small picture `id` is not cut out of page `n` for vision, and why.
pub(crate) fn not_cut(n: u32, id: &str, why: LossReason, what: &str, out: &mut Out) {
    out.loss_info(
        format!("p{n}"),
        format!("picture {id} is not cut out of page {n} for vision: {what}"),
        why,
        Severity::Warning,
    );
}

/// Says that page `n` is not rendered for vision, and why.
pub(crate) fn not_rendered(n: u32, why: LossReason, what: &str, out: &mut Out) {
    out.loss_info(
        format!("p{n}"),
        format!("page {n} is not rendered for vision: {what}"),
        why,
        Severity::Warning,
    );
}

/// Why a model skips a picture under the size a picture is listed at.
pub(crate) const SMALL_ICON: &str = "small icon";

/// The picture boxes of a page that needs vision as a whole (`render::vision`), in the order
/// the page draws them. `content` are the pictures that count toward the page's need; those
/// that touch (closer than `render::FIGURE_GAP` of the page, the gap `render::logos` joins a
/// figure by) are one box, when there are at most `render::FIGURE_PICTURES` of them, as there
/// the figures are looked for; past that the content is one box around all of it. A box of
/// content under 1 cm2 is skipped as a `small icon`. `logos` and `furniture` are each a box
/// of their own with why a model skips it: `logo`, or `repeated on N pages`. Of them at most
/// `render::FIGURE_PICTURES` are listed: they are skipped anyway.
pub(crate) fn page_pictures(
    items: &PageItems,
    size: (f32, f32),
    content: &[usize],
    logos: &[usize],
    furniture: &[(usize, Option<usize>)],
) -> Vec<Shown> {
    let (w, h) = size;
    let (fw, fh) = items.turn.size(w, h);
    let framed = |k: usize| items.turn.place_box(items.images[k], w, h);
    let (gx, gy) = (render::FIGURE_GAP * fw, render::FIGURE_GAP * fh);
    let near = |a: &[f32; 4], b: &[f32; 4]| {
        a[0] - gx <= b[2] && b[0] <= a[2] + gx && a[1] - gy <= b[3] && b[1] <= a[3] + gy
    };
    let union = |ks: &[usize]| {
        ks.iter().fold(
            [
                f32::INFINITY,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
            ],
            |u, &k| {
                let b = items.images[k];
                [
                    u[0].min(b[0]),
                    u[1].min(b[1]),
                    u[2].max(b[2]),
                    u[3].max(b[3]),
                ]
            },
        )
    };
    // A box of content under the size a picture is listed at (1 cm2, `render::SMALL_PICTURE`)
    // is a small icon: it needs no vision.
    let content_box = |b: [f32; 4]| Shown {
        b,
        skip: (!render::listed_size(&b, size)).then(|| SMALL_ICON.to_string()),
    };
    // Each box with the first picture it holds, by the order the page draws.
    let mut boxes: Vec<(usize, Shown)> = Vec::new();
    if content.len() <= render::FIGURE_PICTURES {
        let groups = join(content.len(), &|i, j| {
            near(&framed(content[i]), &framed(content[j]))
        });
        for group in groups {
            let ks: Vec<usize> = group.iter().map(|&i| content[i]).collect();
            let first = ks.iter().copied().min().unwrap_or(0);
            boxes.push((first, content_box(union(&ks))));
        }
    } else if let Some(&first) = content.iter().min() {
        boxes.push((first, content_box(union(content))));
    }
    let skipped = logos
        .iter()
        .map(|&k| (k, "logo".to_string()))
        .chain(furniture.iter().map(|&(k, pages)| {
            let words = match pages {
                Some(n) if n > 1 => format!("repeated on {n} pages"),
                _ => "logo".to_string(),
            };
            (k, words)
        }))
        .take(render::FIGURE_PICTURES);
    for (k, skip) in skipped {
        boxes.push((
            k,
            Shown {
                b: items.images[k],
                skip: Some(skip),
            },
        ));
    }
    boxes.sort_by_key(|(k, _)| *k);
    boxes.into_iter().map(|(_, s)| s).collect()
}

/// The groups of `n` items that `near` joins, directly or through others, each in item
/// order, the groups by their first item. At most `n * n` steps.
fn join(n: usize, near: &dyn Fn(usize, usize) -> bool) -> Vec<Vec<usize>> {
    let mut group: Vec<usize> = (0..n).collect();
    fn root(group: &mut [usize], mut i: usize) -> usize {
        while group[i] != i {
            group[i] = group[group[i]];
            i = group[i];
        }
        i
    }
    for i in 0..n {
        for j in i + 1..n {
            if near(i, j) {
                let (a, b) = (root(&mut group, i), root(&mut group, j));
                if a != b {
                    group[a.max(b)] = a.min(b);
                }
            }
        }
    }
    let mut out: Vec<Vec<usize>> = Vec::new();
    let mut at: HashMap<usize, usize> = HashMap::new();
    for i in 0..n {
        let r = root(&mut group, i);
        let k = *at.entry(r).or_insert_with(|| {
            out.push(Vec::new());
            out.len() - 1
        });
        out[k].push(i);
    }
    out
}

/// The box `b` (visible page box, points) of a page with origin `origin` in the pixels of
/// `render`: `x0, y0, x1, y1` from the top left corner.
fn pixel_box(render: &PageRender, origin: (f32, f32), b: &[f32; 4]) -> Option<[u32; 4]> {
    let user = [
        b[0] + origin.0,
        b[1] + origin.1,
        b[2] + origin.0,
        b[3] + origin.1,
    ];
    let r = render::pixel_rect(render.transform, render.size, user, 0)?;
    Some([
        u32::from(r.x),
        u32::from(r.y),
        u32::from(r.x) + u32::from(r.w),
        u32::from(r.y) + u32::from(r.h),
    ])
}

/// The anchor of the first media block of each asset; a picture in a table cell stands at
/// its table.
fn media_anchors(blocks: &[Block], found: &mut HashMap<String, Anchor>) {
    for b in blocks {
        match b {
            Block::Media {
                asset,
                anchor: Some(a),
                ..
            } => {
                found.entry(asset.clone()).or_insert_with(|| a.clone());
            }
            Block::Table {
                rows,
                anchor: Some(a),
                ..
            } => {
                for m in rows.iter().flatten().flat_map(|c| c.media.iter()) {
                    found.entry(m.asset.clone()).or_insert_with(|| a.clone());
                }
            }
            Block::Section { blocks, .. }
            | Block::Quote { blocks, .. }
            | Block::Callout { blocks, .. } => media_anchors(blocks, found),
            Block::List { items, .. } => {
                for item in items {
                    media_anchors(item, found);
                }
            }
            _ => {}
        }
    }
}

/// Builds the targets from the renders kept, once the codes are read: each picture knows
/// whether it needs vision and why not.
pub(crate) fn build(needs: &[Need], out: &mut Out) {
    let Some(mut t) = out.targets.take() else {
        return;
    };
    let mut anchors: HashMap<String, Anchor> = HashMap::new();
    media_anchors(&out.doc.body, &mut anchors);
    let assets = &out.doc.assets;
    let mut found: Vec<VisionTarget> = Vec::new();
    let mut by_page: BTreeMap<u32, Vec<&Need>> = BTreeMap::new();
    for need in needs {
        by_page.entry(need.page).or_default().push(need);
    }
    let pages: BTreeSet<u32> = t
        .pages
        .keys()
        .copied()
        .chain(t.plan.crops.iter().map(|c| c.0))
        .collect();
    for n in pages {
        let id = format!("page-{n}");
        if let (Some(render), Some(seed)) = (t.pages.get(&n), t.seeds.get(&n)) {
            let target = |kind, part: String, bbox_px, needs_vision, skip, after| VisionTarget {
                id: id.clone(),
                part,
                page: n,
                kind,
                render: render.png.clone(),
                bbox_px,
                needs_vision,
                skip,
                after,
                scope: None,
            };
            let page_needs = assets
                .iter()
                .find(|a| a.id == id)
                .is_some_and(|a| a.needs_vision);
            if seed.scan {
                found.push(target(
                    TargetKind::ScanPage,
                    id.clone(),
                    None,
                    page_needs,
                    None,
                    anchors.get(&id).cloned(),
                ));
            }
            for (i, p) in seed.pictures.iter().enumerate() {
                let Some(px) = pixel_box(render, seed.origin, &p.b) else {
                    continue;
                };
                found.push(target(
                    TargetKind::Picture,
                    format!("{id}/picture-{}", i + 1),
                    Some(px),
                    p.skip.is_none(),
                    p.skip.clone(),
                    anchors.get(&id).cloned(),
                ));
            }
            // The regions of text kept as laid out, each its own asset.
            for need in by_page.get(&n).into_iter().flatten() {
                for c in need.crops.iter().filter(|c| c.text) {
                    let (Some(a), Some(px)) =
                        (assets.get(c.asset), pixel_box(render, seed.origin, &c.b))
                    else {
                        continue;
                    };
                    found.push(VisionTarget {
                        id: a.id.clone(),
                        part: a.id.clone(),
                        page: n,
                        kind: TargetKind::Region,
                        render: render.png.clone(),
                        bbox_px: Some(px),
                        needs_vision: a.needs_vision,
                        skip: None,
                        after: anchors.get(&a.id).cloned(),
                        scope: None,
                    });
                }
            }
            let (mut tables, mut diagrams) = (0, 0);
            for s in &seed.boxes {
                let Some(px) = pixel_box(render, seed.origin, &s.b) else {
                    continue;
                };
                let part = if s.kind == TargetKind::Table {
                    tables += 1;
                    format!("{id}/table-{tables}")
                } else {
                    diagrams += 1;
                    format!("{id}/diagram-{diagrams}")
                };
                found.push(target(
                    s.kind,
                    part,
                    Some(px),
                    false,
                    None,
                    s.anchor.clone(),
                ));
            }
        }
        for &(_, asset, _) in t.plan.crops.iter().filter(|c| c.0 == n) {
            let (Some(a), Some(png)) = (assets.get(asset), t.crops.get(&asset)) else {
                continue;
            };
            found.push(VisionTarget {
                id: a.id.clone(),
                part: a.id.clone(),
                page: n,
                kind: TargetKind::Picture,
                render: png.clone(),
                bbox_px: None,
                needs_vision: a.needs_vision,
                skip: if a.needs_vision {
                    None
                } else {
                    a.vision_note.clone()
                },
                after: anchors.get(&a.id).cloned(),
                scope: None,
            });
        }
    }
    t.found = found;
    out.targets = Some(t);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_takes_items_through_others() {
        // 0 touches 1, 1 touches 2, 3 stands alone.
        let near = |i: usize, j: usize| j == i + 1 && j < 3;
        assert_eq!(join(4, &near), [vec![0, 1, 2], vec![3]]);
        assert_eq!(join(0, &near), Vec::<Vec<usize>>::new());
        // Joined out of order: 2 touches 0 only.
        let near = |i: usize, j: usize| (i, j) == (0, 2);
        assert_eq!(join(3, &near), [vec![0, 2], vec![1]]);
    }
}
