// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Tiles and the pixels of each attempt.

use crate::{Code, Limits, Picture, Pixels};

/// A rectangle of the picture: left, top, width and height.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// The starts of tiles of `size` along a side of `len` pixels, `step` apart; the last tile
/// ends at the side's end.
pub(crate) fn starts(len: u32, size: u32, step: u32) -> Vec<u32> {
    if size >= len {
        return vec![0];
    }
    let mut out = Vec::new();
    let mut at = 0;
    while at + size < len {
        out.push(at);
        at += step.max(1);
    }
    out.push(len - size);
    out
}

/// The tiles of a picture of `w` by `h` pixels: the whole picture when it is no larger than
/// one tile, else overlapping tiles of at most [`Limits::tile_pixels`] each.
pub(crate) fn tiles(w: u32, h: u32, limits: &Limits) -> Vec<Rect> {
    let max = limits.tile_pixels.max(1);
    if u64::from(w) * u64::from(h) <= max {
        return vec![Rect { x: 0, y: 0, w, h }];
    }
    // A step of at least half a tile, so a small tile size cannot make the tiles too many.
    let step = |size: u32| size.saturating_sub(limits.overlap).max(size / 2).max(1);
    let grid = |tw: u32, th: u32| {
        let (tw, th) = (tw.clamp(1, w), th.clamp(1, h));
        let mut out = Vec::new();
        for y in starts(h, th, step(th)) {
            for x in starts(w, tw, step(tw)) {
                out.push(Rect { x, y, w: tw, h: th });
            }
        }
        out
    };
    let side = (max as f64).sqrt().floor() as u32;
    let fit = |len: u32| (max / u64::from(len.max(1))).min(u64::from(u32::MAX)) as u32;
    // Square tiles, or strips as wide or as high as the picture: the layout that reads the
    // fewest pixels.
    let mut layouts = vec![grid(side, side)];
    if fit(w) > limits.overlap {
        layouts.push(grid(w, fit(w)));
    }
    if fit(h) > limits.overlap {
        layouts.push(grid(fit(h), h));
    }
    let read = |t: &Vec<Rect>| {
        t.iter()
            .map(|r| u64::from(r.w) * u64::from(r.h))
            .sum::<u64>()
    };
    layouts.into_iter().min_by_key(read).unwrap_or_default()
}

/// The parts of `tile`, none longer than `side`, cut along the sides that are longer.
///
/// Two neighbours share half their length, so a code up to `side / 2` pixels long lies whole in
/// one of them: 16,367 pixels for parts at the picture's own size and 8,183 for doubled ones. A
/// linear code of 80 characters (Code 128, about 900 modules) fits at 9 pixels a module.
/// The step is as small as it can be without reading a pixel more than twice.
pub(crate) fn parts(tile: Rect, side: u32) -> Vec<Rect> {
    let (w, h) = (tile.w.min(side), tile.h.min(side));
    let step = side.div_ceil(2);
    let mut out = Vec::new();
    for y in starts(tile.h, h, step) {
        for x in starts(tile.w, w, step) {
            out.push(Rect {
                x: tile.x + x,
                y: tile.y + y,
                w,
                h,
            });
        }
    }
    out
}

/// Whether the box `b` reaches into `tile`.
pub(crate) fn touches(tile: Rect, b: &[u32; 4]) -> bool {
    b[0] < tile.x + tile.w && b[2] > tile.x && b[1] < tile.y + tile.h && b[3] > tile.y
}

/// Whether the box `b` reaches an end of `tile`, along its longer side, where the picture (`w` by
/// `h` pixels) goes on. Two pixels of room: the box of a doubled code is rounded.
pub(crate) fn at_a_cut(tile: Rect, (w, h): (u32, u32), b: &[u32; 4]) -> bool {
    let (from, to, len, low, high) = if tile.w >= tile.h {
        (tile.x, tile.x + tile.w, w, b[0], b[2])
    } else {
        (tile.y, tile.y + tile.h, h, b[1], b[3])
    };
    (from > 0 && low <= from + 2) || (to < len && high + 2 >= to)
}

/// Rec. 709 luma of a color already put onto white.
fn luma(r: u8, g: u8, b: u8) -> u8 {
    ((u32::from(r) * 2126 + u32::from(g) * 7152 + u32::from(b) * 722) / 10_000) as u8
}

/// A color channel put onto white by its alpha.
fn on_white(c: u8, a: u8) -> u8 {
    ((u32::from(c) * u32::from(a) + 255 * (255 - u32::from(a))) / 255) as u8
}

/// The gray pixels of one tile.
pub(crate) struct Tile {
    pub rect: Rect,
    pub luma: Vec<u8>,
}

impl Tile {
    /// The tile `rect` of `picture` in gray: alpha put onto white, then luma.
    pub(crate) fn cut(picture: &Picture<'_>, rect: Rect) -> Tile {
        let mut luma_px = Vec::with_capacity(rect.w as usize * rect.h as usize);
        let width = picture.width as usize;
        for row in rect.y..rect.y + rect.h {
            let from = row as usize * width + rect.x as usize;
            match picture.pixels {
                Pixels::Gray(p) => luma_px.extend_from_slice(&p[from..from + rect.w as usize]),
                Pixels::Rgba(p) => {
                    for px in p[from * 4..(from + rect.w as usize) * 4].as_chunks::<4>().0 {
                        let a = px[3];
                        luma_px.push(luma(
                            on_white(px[0], a),
                            on_white(px[1], a),
                            on_white(px[2], a),
                        ));
                    }
                }
            }
        }
        Tile {
            rect,
            luma: luma_px,
        }
    }

    /// The color channel of the tile (red, green, blue, the darkest or the lightest of the
    /// three) that splits best into two classes, when one splits clearly better than luma.
    /// `None` for a gray picture.
    pub(crate) fn channel(&self, picture: &Picture<'_>) -> Option<Vec<u8>> {
        let Pixels::Rgba(p) = picture.pixels else {
            return None;
        };
        let rect = self.rect;
        let width = picture.width as usize;
        let pick = |k: usize| -> Vec<u8> {
            let mut out = Vec::with_capacity(rect.w as usize * rect.h as usize);
            for row in rect.y..rect.y + rect.h {
                let from = row as usize * width + rect.x as usize;
                for px in p[from * 4..(from + rect.w as usize) * 4].as_chunks::<4>().0 {
                    let (r, g, b) = (
                        on_white(px[0], px[3]),
                        on_white(px[1], px[3]),
                        on_white(px[2], px[3]),
                    );
                    out.push(match k {
                        0 => r,
                        1 => g,
                        2 => b,
                        3 => r.min(g).min(b),
                        _ => r.max(g).max(b),
                    });
                }
            }
            out
        };
        let base = otsu(&self.luma).1;
        let mut best: Option<(f64, Vec<u8>)> = None;
        for k in 0..5 {
            let plane = pick(k);
            let score = otsu(&plane).1;
            if score > base + 0.02 && best.as_ref().is_none_or(|(s, _)| score > *s) {
                best = Some((score, plane));
            }
        }
        // The more common class is the background: it is made light, so the code is dark on
        // light as in the gray attempt.
        best.map(|(_, plane)| {
            let (t, _) = otsu(&plane);
            let light = plane.iter().filter(|&&p| p > t).count();
            if light * 2 < plane.len() {
                plane.iter().map(|p| 255 - p).collect()
            } else {
                plane
            }
        })
    }
}

/// The Otsu threshold of `v` and how well it splits the values (0 to 1, weighted by the
/// contrast).
pub(crate) fn otsu(v: &[u8]) -> (u8, f64) {
    let mut hist = [0u64; 256];
    for &x in v {
        hist[x as usize] += 1;
    }
    let total = v.len() as f64;
    if total == 0.0 {
        return (127, 0.0);
    }
    let sum: f64 = hist
        .iter()
        .enumerate()
        .map(|(i, &c)| i as f64 * c as f64)
        .sum();
    let mean = sum / total;
    let var: f64 = hist
        .iter()
        .enumerate()
        .map(|(i, &c)| c as f64 * (i as f64 - mean).powi(2))
        .sum::<f64>()
        / total;
    let (mut wb, mut sb) = (0f64, 0f64);
    let (mut best, mut threshold) = (0f64, 127u8);
    for (t, &count) in hist.iter().enumerate() {
        wb += count as f64;
        if wb == 0.0 {
            continue;
        }
        let wf = total - wb;
        if wf == 0.0 {
            break;
        }
        sb += t as f64 * count as f64;
        let (mb, mf) = (sb / wb, (sum - sb) / wf);
        let between = wb * wf * (mb - mf).powi(2) / (total * total);
        if between > best {
            best = between;
            threshold = t as u8;
        }
    }
    let split = if var > 0.0 { best / var } else { 0.0 };
    (threshold, split * (var.sqrt() / 128.0).min(1.0))
}

/// `v` in black and white at its Otsu threshold.
pub(crate) fn otsu_binary(v: &[u8]) -> Vec<u8> {
    let (t, _) = otsu(v);
    v.iter().map(|&x| if x > t { 255 } else { 0 }).collect()
}

/// `v` of `w` by `h` pixels at twice the size, each pixel copied.
pub(crate) fn doubled(v: &[u8], w: u32, h: u32) -> Vec<u8> {
    let (w, h) = (w as usize, h as usize);
    let mut out = Vec::with_capacity(w * h * 4);
    for row in v.chunks_exact(w.max(1)).take(h) {
        let line: Vec<u8> = row.iter().flat_map(|&p| [p, p]).collect();
        out.extend_from_slice(&line);
        out.extend_from_slice(&line);
    }
    out
}

/// `v` of `w` by `h` pixels with `pad` white pixels on each side: a code cut tight has no
/// quiet zone. The attempt decides the polarity: an inverted code is dark on light in the
/// inverted attempt, where white is its quiet zone.
pub(crate) fn pad(v: &[u8], w: u32, h: u32, pad: u32) -> Vec<u8> {
    let (w, h, p) = (w as usize, h as usize, pad as usize);
    let pw = w + 2 * p;
    let mut out = vec![255u8; pw * (h + 2 * p)];
    for (row, line) in v.chunks_exact(w.max(1)).take(h).enumerate() {
        let at = (row + p) * pw + p;
        out[at..at + w].copy_from_slice(line);
    }
    out
}

/// Paints box `b` (left, top, right, bottom, may reach past the edges) of a picture `w` by
/// `h` in the paper around it: the middle value of the pixels on the line just outside the
/// box (white when there are none). White on gray paper would leave an edge that darkens the
/// quiet zone of a faint code beside it.
pub(crate) fn paint(v: &mut [u8], w: u32, h: u32, b: [i64; 4]) {
    let x0 = b[0].clamp(0, i64::from(w)) as usize;
    let x1 = b[2].clamp(0, i64::from(w)) as usize;
    let y0 = b[1].clamp(0, i64::from(h)) as usize;
    let y1 = b[3].clamp(0, i64::from(h)) as usize;
    let (wu, hu) = (w as usize, h as usize);
    let mut ring: Vec<u8> = Vec::new();
    for row in [y0.checked_sub(1), (y1 < hu).then_some(y1)]
        .into_iter()
        .flatten()
    {
        ring.extend_from_slice(&v[row * wu + x0..row * wu + x1]);
    }
    for col in [x0.checked_sub(1), (x1 < wu).then_some(x1)]
        .into_iter()
        .flatten()
    {
        ring.extend((y0..y1).map(|row| v[row * wu + col]));
    }
    let paper = if ring.is_empty() {
        255
    } else {
        let mid = ring.len() / 2;
        *ring.select_nth_unstable(mid).1
    };
    for row in y0..y1 {
        let at = row * wu;
        v[at + x0..at + x1].fill(paper);
    }
}

/// Whether boxes `a` and `b` overlap.
fn overlap(a: &[u32; 4], b: &[u32; 4]) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

/// Whether `a` and `b` are the same code read twice: same kind, same payload, overlapping
/// boxes.
pub(crate) fn same(a: &Code, b: &Code) -> bool {
    a.symbology == b.symbology && a.payload == b.payload && overlap(&a.bounds, &b.bounds)
}

/// Whether the linear code `c` lies in one of the two-dimensional `codes` (a box grown by
/// 15 % of its larger side): a stacked or matrix code read as a line by mistake. A code that is
/// longer or higher than that box is one of its own: rxing puts some upright PDF417 codes at a
/// wrong place, onto other codes. A code without a place has no box to be in.
pub(crate) fn inside_2d(c: &Code, codes: &[Code]) -> bool {
    let mid = (
        (c.bounds[0] + c.bounds[2]) / 2,
        (c.bounds[1] + c.bounds[3]) / 2,
    );
    let placed = codes.iter().filter(|o| o.placed && o.symbology.two_d());
    placed.into_iter().any(|o| {
        let b = o.bounds;
        let m = (b[2] - b[0]).max(b[3] - b[1]) * 15 / 100;
        let grown = [
            b[0].saturating_sub(m),
            b[1].saturating_sub(m),
            b[2] + m,
            b[3] + m,
        ];
        let at = |x: u32, y: u32| x >= grown[0] && x <= grown[2] && y >= grown[1] && y <= grown[3];
        let fits = c.bounds[2] - c.bounds[0] <= grown[2] - grown[0]
            && c.bounds[3] - c.bounds[1] <= grown[3] - grown[1];
        fits && (at(c.bounds[0], mid.1) || at(c.bounds[2], mid.1) || at(mid.0, mid.1))
    })
}

/// How far the bars of a Code 39 may move from one line to the next one read, a pixel beside:
/// a code turned by 15 degrees is still read along a level line, and its bars move by 0.27.
/// [`code39_ends`] gives the bars' own ends, so the line has no paper that agrees anyway.
pub(crate) const LEAN39: f32 = 0.27;

/// The part of a line the bars must fill for the paper past them not to count: a line beside
/// the one read leaves a leaning code at one end, by a sixth of its length at 8 degrees
/// (a fortieth of the length beside, over the tangent). More than a quarter is other matter.
const LEAN_FILL: f32 = 0.75;

/// Whether a linear code read along a line of `v` (`w` by `h` pixels) between the hit's
/// first and last point has bars: a line beside it, parallel and a little away, shows the
/// same pattern, give or take two pixels of shift; or, for bars shorter than that, the lines
/// two pixels away on both sides show it and the lines a little away on both sides are
/// paper. Noise can read as a linear code along one line, but its neighbouring lines differ.
/// The line may run in any direction, so a code turned a quarter or a little is checked
/// along its own line. `lean` is how far the bars may move besides for each pixel between the
/// lines; they are then followed by quarters of a pixel, as bars two pixels wide need, and the
/// paper past their ends does not count while they fill [`LEAN_FILL`] of the line.
pub(crate) fn bars_hold(v: &[u8], w: u32, h: u32, points: &[(f32, f32)], lean: f32) -> bool {
    let (Some(&a), Some(&b)) = (points.first(), points.last()) else {
        return false;
    };
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = dx.hypot(dy);
    if len.is_nan() || len <= 8.0 {
        return false;
    }
    let (ux, uy) = (dx / len, dy / len);
    let (nx, ny) = (-uy, ux);
    let at = |x: f32, y: f32| -> Option<u8> {
        (x >= 0.0 && y >= 0.0 && (x as u32) < w && (y as u32) < h)
            .then(|| v[(y as u32 * w + x as u32) as usize])
    };
    let steps = len as i32;
    let line = |off: f32| -> Vec<Option<u8>> {
        (0..=steps)
            .map(|t| {
                at(
                    a.0 + ux * t as f32 + nx * off,
                    a.1 + uy * t as f32 + ny * off,
                )
            })
            .collect()
    };
    let base = line(0.0);
    let known: Vec<u8> = base.iter().flatten().copied().collect();
    if known.len() < 8 {
        return false;
    }
    let (t, _) = otsu(&known);
    let dark: Vec<Option<bool>> = base.iter().map(|p| p.map(|p| p <= t)).collect();
    let d = (len / 20.0).max(3.0);
    let span = |p: &[u8]| {
        let (lo, hi) = p
            .iter()
            .fold((255u8, 0u8), |(a, b), &x| (a.min(x), b.max(x)));
        hi.saturating_sub(lo)
    };
    let full = span(&known);
    let square = dx.abs() >= 10.0 * dy.abs() || dy.abs() >= 10.0 * dx.abs();
    // Shifts in parts of a pixel.
    let parts = if lean > 0.0 { 4 } else { 1 };
    let agrees = |off: f32| {
        let mut other = line(off);
        let reach = (2 + (off.abs() * lean) as i32) * parts;
        // On a level or upright line, the other line at its own threshold when it has the
        // contrast of bars: the soft rows at the ends of blurred bars are lighter than the
        // middle ones. (Such reads are boxed by their bars, so two reads of one code are one;
        // a slanted read keeps the box of its line and the one threshold.)
        let seen: Vec<u8> = other.iter().flatten().copied().collect();
        let t = if square && u32::from(span(&seen)) * 2 >= u32::from(full) {
            otsu(&seen).0
        } else {
            t
        };
        if lean > 0.0 {
            let bar = |p: &Option<u8>| p.is_some_and(|p| p <= t);
            let (first, last) = (other.iter().position(bar), other.iter().rposition(bar));
            let (first, last) = (first.unwrap_or(0), last.unwrap_or(0));
            if (last - first) as f32 >= other.len() as f32 * LEAN_FILL {
                other[..first].fill(None);
                other[last + 1..].fill(None);
            }
        }
        (-reach..=reach).any(|shift| {
            let (mut same, mut n) = (0usize, 0usize);
            for (k, mine) in dark.iter().enumerate() {
                let j = k as i32 + shift.div_euclid(parts);
                if j < 0 || j as usize >= other.len() {
                    continue;
                }
                let (j, part) = (j as usize, shift.rem_euclid(parts));
                let there = if part == 0 {
                    other[j]
                } else {
                    let next = other.get(j + 1).copied().flatten();
                    other[j].zip(next).map(|(p, q)| {
                        ((i32::from(p) * (parts - part) + i32::from(q) * part) / parts) as u8
                    })
                };
                if let (Some(m), Some(o)) = (mine, there) {
                    n += 1;
                    same += usize::from(*m == (o <= t));
                }
            }
            n >= 8 && same * 100 >= n * 85
        })
    };
    if agrees(d) || agrees(-d) {
        return true;
    }
    // Read in the middle of low bars: two lines as far from each other.
    if agrees(d / 2.0) && agrees(-d / 2.0) {
        return true;
    }
    // Bars shorter than that: the lines close by show the same bars, and the lines at `d` on
    // both sides are paper (light, or off the picture).
    let paper = |other: &[Option<u8>]| {
        let known: Vec<u8> = other.iter().flatten().copied().collect();
        known.iter().filter(|&&p| p > t).count() * 100 >= known.len() * 90
    };
    // The line that was read may be any of five, not only the middle one.
    let near = |off: u8| agrees(f32::from(off)) || off == 0;
    let far = |off: u8| agrees(-f32::from(off)) || off == 0;
    let five = (0..=4).any(|k| near(k) && far(4 - k));
    five && paper(&line(d)) && paper(&line(-d))
}

/// Whether the padded picture `v` (`w` pixels wide, `pad` on each side) has anything to read
/// inside its paddings and outside the boxes `found`. rxing takes a picture whose pixels differ
/// by no more than [`FLAT`] for blank.
pub(crate) fn has_marks(v: &[u8], w: u32, pad: u32, found: &[[i64; 4]]) -> bool {
    let high = v.len() as u64 / u64::from(w.max(1));
    let (from, to) = (i64::from(pad), i64::from(w) - i64::from(pad));
    let (mut lo, mut hi) = (255u8, 0u8);
    for y in i64::from(pad)..high as i64 - i64::from(pad) {
        let row = &v[(y * i64::from(w)) as usize..][..w as usize];
        // The stretches of the row that no box covers.
        let mut boxes: Vec<(i64, i64)> = found
            .iter()
            .filter(|b| b[1] <= y && y < b[3])
            .map(|b| (b[0], b[2]))
            .collect();
        boxes.sort_unstable();
        boxes.push((to, to));
        let mut x = from;
        for (start, end) in boxes {
            for &p in &row[x as usize..start.clamp(x, to.max(x)) as usize] {
                (lo, hi) = (lo.min(p), hi.max(p));
            }
            x = x.max(end.min(to));
        }
        if hi.saturating_sub(lo) > FLAT {
            return true;
        }
    }
    false
}

/// Whether anything can be read in the box `b` of the picture `v` of `w` by `h` pixels.
pub(crate) fn marks_in(v: &[u8], w: u32, h: u32, b: [i64; 4]) -> bool {
    let at = |v: i64, max: u32| v.clamp(0, i64::from(max)) as usize;
    let (x0, x1) = (at(b[0], w), at(b[2], w));
    let (mut lo, mut hi) = (255u8, 0u8);
    for y in at(b[1], h)..at(b[3], h) {
        for &p in &v[y * w as usize..][x0..x1.max(x0)] {
            (lo, hi) = (lo.min(p), hi.max(p));
        }
    }
    hi.saturating_sub(lo) > FLAT
}

/// The most gray levels between the pixels of a picture that is blank to rxing: its
/// `HybridBinarizer` takes a block with less for paper (`MIN_DYNAMIC_RANGE`).
const FLAT: u8 = 24;

/// The first and last dark pixel of a Code 39 in `v` (`w` by `h` pixels) on the line of the
/// hit's `points`.
///
/// rxing 0.9.4 gives the middle of the start pattern as the first point, which is right. Its
/// second point is wrong: `(start + size) / 2` where `start + size / 2` is meant, so it stands
/// halfway between the start of the row and the end of the code, for a code read backwards or
/// upright on that side of it. The bars themselves say where it ends: from the start pattern
/// out to the last bar before a light run of more than [`QUIET_MODULES`] modules. `None` when
/// no start pattern stands at the first point.
pub(crate) fn code39_ends(
    v: &[u8],
    w: u32,
    h: u32,
    points: &[(f32, f32)],
) -> Option<Vec<(f32, f32)>> {
    let (&a, &b) = (points.first()?, points.last()?);
    let (dx, dy) = ((b.0 - a.0).abs(), (b.1 - a.1).abs());
    // The wrong point can fall on the first one: then the line may run either way.
    let ways: &[bool] = match dx.partial_cmp(&dy)? {
        std::cmp::Ordering::Greater => &[true],
        std::cmp::Ordering::Less => &[false],
        std::cmp::Ordering::Equal => &[true, false],
    };
    ways.iter().find_map(|&level| {
        let (len, wide) = if level { (w, h) } else { (h, w) };
        let (t, s) = if level { a } else { (a.1, a.0) };
        let (t, s) = (t.round(), s.floor());
        if !(0.0..len as f32).contains(&t) || !(0.0..wide as f32).contains(&s) {
            return None;
        }
        let (t, s) = (t as u32, s as u32);
        let at = |t: u32| {
            let (x, y) = if level { (t, s) } else { (s, t) };
            v[(y * w + x) as usize]
        };
        let (first, last) = around_start39(len, t, &at)?;
        let point = |t: u32| {
            if level {
                (t as f32, a.1)
            } else {
                (a.0, t as f32)
            }
        };
        Some(vec![point(first), point(last)])
    })
}

/// The bars of a start pattern of Code 39 and the spaces between them, by the definition of the
/// code.
const START39_RUNS: usize = 9;

/// The first and last dark pixel of the Code 39 along a line `at` of `len` pixels whose start
/// pattern has its middle at `mid`.
fn around_start39(len: u32, mid: u32, at: &dyn Fn(u32) -> u8) -> Option<(u32, u32)> {
    // A stretch around the point, twice as long each time, until it holds the whole pattern: the
    // threshold is that of the pattern and not of what else stands on the line.
    let side = START39_RUNS / 2;
    let mut half = 8u32;
    let (threshold, module) = loop {
        let (from, to) = (mid.saturating_sub(half), (mid + half).min(len - 1));
        let part: Vec<u8> = (from..=to).map(at).collect();
        let (threshold, _) = otsu(&part);
        let found = runs(part.iter().map(|&p| p <= threshold));
        let k = found
            .iter()
            .position(|r| (r.0..r.0 + r.1).contains(&(mid - from)))?;
        // The middle of the pattern is its middle bar; rounding can put it on a space beside.
        let near = [Some(k), k.checked_sub(1), Some(k + 1)];
        let pattern = near.into_iter().flatten().find_map(|k| {
            let runs = found.get(k.checked_sub(side + 1)? + 1..k + side + 1)?;
            (runs[side].2 && k + side + 1 < found.len()).then_some(runs)
        });
        if let Some(runs) = pattern {
            let narrowest = |d: bool| runs.iter().filter(|r| r.2 == d).map(|r| r.1).min();
            break (
                threshold,
                (narrowest(true)? + narrowest(false)?).div_ceil(2),
            );
        }
        if from == 0 && to == len - 1 {
            return None;
        }
        half *= 2;
    };
    let dark = |t: u32| at(t) <= threshold;
    let quiet = QUIET_MODULES * module;
    Some((
        reach(len, mid, -1, quiet, &dark),
        reach(len, mid, 1, quiet, &dark),
    ))
}

/// The bars of a pair of digits of an ITF code, and those of its start or stop pattern.
const ITF_PAIR_BARS: usize = 5;
const ITF_GUARD_BARS: usize = 2;

/// Whether the bars of an ITF code in `v` go on past the start or the end that was read, by a
/// pair of digits or more: the number is a piece of a longer one.
///
/// An ITF code has no check digit and its start and stop patterns also stand inside its digits.
/// rxing looks for more codes in crops of the picture, and a crop that goes through an ITF code
/// has no pixels where the quiet zone should be, which it takes for quiet. One bar is left for the
/// rounding of the points; a frame around the code is one or two bars.
pub(crate) fn itf_goes_on(v: &[u8], w: u32, h: u32, points: &[(f32, f32)]) -> bool {
    let (Some(&a), Some(&b)) = (points.first(), points.last()) else {
        return false;
    };
    let level = (b.0 - a.0).abs() >= (b.1 - a.1).abs();
    let (len, wide) = if level { (w, h) } else { (h, w) };
    let (t0, t1, s) = if level {
        (a.0.min(b.0), a.0.max(b.0), a.1)
    } else {
        (a.1.min(b.1), a.1.max(b.1), a.0)
    };
    if t0 < 0.0 || s < 0.0 || t1 >= len as f32 || s >= wide as f32 || t1 - t0 <= 8.0 {
        return false;
    }
    let (t0, t1, s) = (t0 as u32, t1 as u32, s as u32);
    let at = |t: u32| {
        let (x, y) = if level { (t, s) } else { (s, t) };
        v[(y * w + x) as usize]
    };
    let (threshold, _) = otsu(&(t0..=t1).map(at).collect::<Vec<u8>>());
    let dark = |t: u32| at(t) <= threshold;
    let inside = runs((t0..=t1).map(dark));
    let inner = inside.get(1..inside.len().saturating_sub(1)).unwrap_or(&[]);
    let narrowest = |d: bool| inner.iter().filter(|r| r.2 == d).map(|r| r.1).min();
    let (Some(bar), Some(space)) = (narrowest(true), narrowest(false)) else {
        return false;
    };
    let quiet = QUIET_MODULES * (bar + space).div_ceil(2);
    let bars = |from: u32, to: u32| runs((from..=to).map(dark)).iter().filter(|r| r.2).count();
    let most = ITF_GUARD_BARS + ITF_PAIR_BARS - 1;
    bars(reach(len, t0, -1, quiet, &dark), t0) >= most
        || bars(t1, reach(len, t1, 1, quiet, &dark)) >= most
}

/// From `from` along a line of `len` pixels by `step`: the last dark pixel before a light run
/// longer than `quiet`, or `from`.
fn reach(len: u32, from: u32, step: i64, quiet: u32, dark: &dyn Fn(u32) -> bool) -> u32 {
    let (mut edge, mut light, mut t) = (from, 0u32, i64::from(from));
    loop {
        t += step;
        if t < 0 || t >= i64::from(len) {
            return edge;
        }
        if dark(t as u32) {
            edge = t as u32;
            light = 0;
        } else {
            light += 1;
            if light > quiet {
                return edge;
            }
        }
    }
}

/// Gray levels between dark and light, at least, for a pixel to be told dark or light against
/// its neighbours when the box of a linear code is measured.
const FAINT: u8 = 24;

/// A light run along a linear code longer than this many modules ends the code: its widest
/// inner space is 4 modules, its quiet zone at least 5.
const QUIET_MODULES: u32 = 4;

/// The box of the bars of a linear code read along a line of `v` (`w` by `h` pixels) between
/// the hit's first and last point: left, top, right and bottom, the right and bottom edges
/// past the last dark pixel. Along the line it reaches out from the points (the decoder gives
/// points inside the code, at its start and stop patterns) to the last bar before a light run
/// of more than [`QUIET_MODULES`] modules, a module being the mean of the narrowest bar and
/// the narrowest space on the line (ink gain and blur shift both alike); across it, to the
/// last line on each side that shows the same bars, each pixel dark or light against its
/// neighbours. `None` for a line
/// that is neither level nor upright, or for bars fewer than three lines high: such a code
/// keeps the box of its line.
pub(crate) fn bars_box(v: &[u8], w: u32, h: u32, points: &[(f32, f32)]) -> Option<[u32; 4]> {
    let (&a, &b) = (points.first()?, points.last()?);
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let level = dx.abs() >= 10.0 * dy.abs();
    if !level && dy.abs() < 10.0 * dx.abs() {
        return None;
    }
    // Along and across in the frame of the line: `at(t, s)` is the pixel `t` along the line
    // and `s` across it.
    let (len, wide) = if level { (w, h) } else { (h, w) };
    let at = |t: u32, s: u32| -> u8 {
        if level {
            v[(s * w + t) as usize]
        } else {
            v[(t * w + s) as usize]
        }
    };
    let clamp = |x: f32, max: u32| x.round().clamp(0.0, max.saturating_sub(1) as f32) as u32;
    let (t0, t1, s0) = if level {
        (
            clamp(a.0.min(b.0), w),
            clamp(a.0.max(b.0), w),
            clamp((a.1 + b.1) / 2.0, h),
        )
    } else {
        (
            clamp(a.1.min(b.1), h),
            clamp(a.1.max(b.1), h),
            clamp((a.0 + b.0) / 2.0, w),
        )
    };
    if t1 <= t0 + 8 {
        return None;
    }
    let line: Vec<u8> = (t0..=t1).map(|t| at(t, s0)).collect();
    let (threshold, _) = otsu(&line);
    let dark = |t: u32, s: u32| at(t, s) <= threshold;
    // A module: the mean of the narrowest dark and the narrowest light run inside the line
    // read. Ink gain and blur widen the dark runs and narrow the light ones alike.
    let inside = runs((t0..=t1).map(|t| dark(t, s0)));
    let inner = inside.get(1..inside.len().saturating_sub(1)).unwrap_or(&[]);
    let narrowest = |d: bool| inner.iter().filter(|r| r.2 == d).map(|r| r.1).min();
    let module = match (narrowest(true), narrowest(false)) {
        (Some(a), Some(b)) => (a + b).div_ceil(2),
        _ => return None,
    };
    let quiet = QUIET_MODULES * module;
    // Out from the points along the line: past dark pixels and light runs up to `quiet`.
    let on_line = |t: u32| dark(t, s0);
    let (first, last) = (
        reach(len, t0, -1, quiet, &on_line),
        reach(len, t1, 1, quiet, &on_line),
    );
    // Across: each line on either side that shows the same bars as the line read; a line of
    // little contrast is paper.
    let span = |s: u32| -> Vec<u8> { (first..=last).map(|t| at(t, s)).collect() };
    let contrast = |p: &[u8]| {
        let (lo, hi) = p
            .iter()
            .fold((255u8, 0u8), |(a, b), &x| (a.min(x), b.max(x)));
        hi.saturating_sub(lo)
    };
    let level_of = |p: &[u8]| -> Vec<bool> {
        let (t, _) = otsu(p);
        p.iter().map(|&x| x <= t).collect()
    };
    // Dark or light against the pixels within two modules around: bars over a darker picture
    // or at the soft ends of blurred bars keep their pattern. Where those pixels hardly differ,
    // it is paper.
    let reach_px = (2 * module).max(2) as usize;
    let pattern = |p: &[u8]| -> Vec<bool> {
        (0..p.len())
            .map(|k| {
                let near = &p[k.saturating_sub(reach_px)..(k + reach_px + 1).min(p.len())];
                let (lo, hi) = near
                    .iter()
                    .fold((255u8, 0u8), |(a, b), &x| (a.min(x), b.max(x)));
                hi - lo >= FAINT && u16::from(p[k]) * 2 <= u16::from(lo) + u16::from(hi)
            })
            .collect()
    };
    let full = contrast(&span(s0));
    // Line `s` shows the bars of line `next` (the last one taken): each line is compared with
    // its neighbour, so a code turned a little, whose bars shift from line to line, is
    // followed to its ends.
    let same = |s: u32, next: u32| {
        let p = span(s);
        if contrast(&p) < FAINT.max(full / 8) {
            return false;
        }
        let q = span(next);
        // Pixels a pixel or more inside a bar or a space of the line before: the edges move
        // with the threshold. Each line at its own threshold (the soft rows at the ends of
        // blurred bars), or each pixel against its neighbours (bars over a darker picture).
        let agrees = |row: Vec<bool>, other: Vec<bool>| {
            let mut core: Vec<usize> = (1..row.len().saturating_sub(1))
                .filter(|&k| row[k - 1] == row[k] && row[k] == row[k + 1])
                .collect();
            // Modules of a pixel leave no such pixel: then every pixel counts.
            if core.is_empty() {
                core = (0..row.len()).collect();
            }
            let agree = core.iter().filter(|&&k| other[k] == row[k]).count();
            !core.is_empty() && agree * 100 >= core.len() * 90
        };
        agrees(level_of(&q), level_of(&p)) || agrees(pattern(&q), pattern(&p))
    };
    let (mut lo, mut hi) = (s0, s0);
    while lo > 0 && same(lo - 1, lo) {
        lo -= 1;
    }
    while hi + 1 < wide && same(hi + 1, hi) {
        hi += 1;
    }
    // Fewer than three lines: no bars to measure across; the code keeps the box of its line.
    if hi - lo < 2 {
        return None;
    }
    Some(if level {
        [first, lo, last + 1, hi + 1]
    } else {
        [lo, first, hi + 1, last + 1]
    })
}

/// The most Aztec finders looked at in one tile.
pub(crate) const MAX_BULLSEYES: usize = 64;

/// Runs of equal widths along a line, dark and light in turn: `(start, length, dark)`.
fn runs(line: impl Iterator<Item = bool>) -> Vec<(u32, u32, bool)> {
    let mut out: Vec<(u32, u32, bool)> = Vec::new();
    for (i, dark) in line.enumerate() {
        match out.last_mut() {
            Some(r) if r.2 == dark => r.1 += 1,
            _ => out.push((i as u32, 1, dark)),
        }
    }
    out
}

/// Where along `runs` seven runs of about equal width, light first, lie between two dark
/// runs at least half as wide: the middle of the fourth run and the mean width. The rings of
/// an Aztec finder seen through its centre; its outer dark ring may run on into dark data.
fn equal_seven(runs: &[(u32, u32, bool)]) -> Vec<(f32, f32)> {
    let mut out = Vec::new();
    for k in 1..runs.len().saturating_sub(7) {
        let seven = &runs[k..k + 7];
        if seven[0].2 {
            continue;
        }
        let mean = seven.iter().map(|r| r.1 as f32).sum::<f32>() / 7.0;
        if mean < 1.5 || seven.iter().any(|r| (r.1 as f32 - mean).abs() > 0.4 * mean) {
            continue;
        }
        let (before, after) = (runs[k - 1], runs[k + 7]);
        if (before.1 as f32) < 0.5 * mean || (after.1 as f32) < 0.5 * mean {
            continue;
        }
        let mid = seven[3];
        out.push((mid.0 as f32 + mid.1 as f32 / 2.0, mean));
    }
    out
}

/// Likely centres of Aztec finders in `v` of `w` by `h` pixels: seven runs of equal width
/// across a row, and again down the column through their middle. At most
/// [`MAX_BULLSEYES`], each with its module size.
pub(crate) fn bullseyes(v: &[u8], w: u32, h: u32) -> Vec<(u32, u32, f32)> {
    let (t, _) = otsu(v);
    let dark = |x: u32, y: u32| v[(y * w + x) as usize] <= t;
    let mut out: Vec<(u32, u32, f32)> = Vec::new();
    for y in (0..h).step_by(2) {
        let row = runs((0..w).map(|x| dark(x, y)));
        for (cx, m) in equal_seven(&row) {
            let x = cx as u32;
            if out.iter().any(|&(ox, oy, om)| {
                ox.abs_diff(x) as f32 <= 4.0 * om && oy.abs_diff(y) as f32 <= 4.0 * om
            }) {
                continue;
            }
            let col = runs((0..h).map(|yy| dark(x, yy)));
            let down = equal_seven(&col)
                .into_iter()
                .find(|&(cy, cm)| (cy - y as f32).abs() <= m && (cm - m).abs() <= 0.5 * m);
            if let Some((cy, _)) = down {
                out.push((x, cy as u32, m));
                if out.len() >= MAX_BULLSEYES {
                    return out;
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The layouts of 0.2.1, also for long pictures: what it read stays read.
    #[test]
    fn long_pictures_keep_their_layout() {
        let limits = Limits::default();
        let all =
            |t: Vec<Rect>| -> Vec<[u32; 4]> { t.iter().map(|r| [r.x, r.y, r.w, r.h]).collect() };
        for (w, h) in [
            (16_368, 100),
            (32_736, 100),
            (65_535, 61),
            (100, 40_000),
            (400_000, 9),
        ] {
            assert_eq!(all(tiles(w, h, &limits)), [[0, 0, w, h]]);
        }
        assert_eq!(all(tiles(4_800, 220, &limits)), [[0, 0, 4_800, 220]]);
        let wide = all(tiles(25_000, 220, &limits));
        assert_eq!(wide.len(), 18);
        assert_eq!(
            (wide[1], wide[17]),
            ([1_400, 0, 2_000, 220], [23_000, 0, 2_000, 220])
        );
        // Upright, the strip is as wide as the picture and cut along its height.
        assert_eq!(all(tiles(220, 25_000, &limits))[1], [0, 1_400, 220, 2_000]);
    }

    /// The parts of a long tile fit what they are cut for, both ways, and half of each lies in
    /// the next one.
    #[test]
    fn the_parts_of_a_long_tile_share_half_their_length() {
        for (side, padded) in [
            (crate::MAX_SIDE, crate::MAX_SIDE + 2 * crate::PAD),
            (crate::MAX_DOUBLED, 2 * crate::MAX_DOUBLED + 2 * crate::PAD),
        ] {
            assert!(2 * padded <= u32::from(u16::MAX));
            let rect = |w, h| Rect { x: 7, y: 9, w, h };
            assert_eq!(parts(rect(side, 60), side), [rect(side, 60)]);
            for turned in [false, true] {
                let len = 3 * side;
                let tile = if turned { rect(60, len) } else { rect(len, 60) };
                let along = |r: &Rect| {
                    if turned {
                        (r.y - 9, r.h)
                    } else {
                        (r.x - 7, r.w)
                    }
                };
                let all = parts(tile, side);
                assert!(all.iter().all(|r| r.w.min(r.h) == 60 && along(r).1 == side));
                assert_eq!(along(&all[0]).0, 0);
                assert_eq!(along(&all[all.len() - 1]).0 + side, len);
                for pair in all.windows(2) {
                    assert!(along(&pair[0]).0 + side - along(&pair[1]).0 >= side / 2);
                }
            }
        }
        assert!(crate::MAX_SIDE + 1 + 2 * crate::PAD > u32::from(u16::MAX) / 2);
    }

    #[test]
    fn marks_are_what_differs_outside_the_boxes() {
        // 20 by 12 pixels with a padding of 2.
        let page = |marks: &[(usize, usize, u8)]| {
            let mut v = vec![200u8; 20 * 12];
            for &(x, y, p) in marks {
                v[y * 20 + x] = p;
            }
            v
        };
        let marks = |v: &[u8], found: &[[i64; 4]]| has_marks(v, 20, 2, found);
        assert!(!marks(&page(&[]), &[]));
        // As much as rxing takes for paper, and one more.
        assert!(!marks(&page(&[(5, 5, 200 - 24)]), &[]));
        assert!(marks(&page(&[(5, 5, 199 - 24)]), &[]));
        // In the padding, and at the corners inside of it.
        assert!(!marks(
            &page(&[(1, 5, 0), (18, 5, 0), (5, 1, 0), (5, 10, 0)]),
            &[]
        ));
        assert!(marks(&page(&[(2, 2, 0)]), &[]));
        assert!(marks(&page(&[(17, 9, 0)]), &[]));
        // In a box, beside it, and between two that overlap.
        let one = [4, 4, 8, 8];
        assert!(!marks(&page(&[(4, 4, 0), (7, 7, 0)]), &[one]));
        assert!(marks(&page(&[(8, 7, 0)]), &[one]));
        assert!(marks(&page(&[(7, 8, 0)]), &[one]));
        let v = page(&[(5, 5, 0), (9, 5, 0)]);
        assert!(!marks(&v, &[[-3, 0, 12, 30], [4, 4, 6, 8]]));
        assert!(marks(&v, &[[6, 4, 30, 8]]));
    }

    /// The bars of an ITF code past the points that were read, with a frame around it.
    #[test]
    fn an_itf_code_goes_on_past_a_pair_of_digits() {
        // Bars and spaces of one and three pixels: the start pattern, pairs, the stop pattern.
        let pair = [1, 3, 1, 1, 3, 1, 3, 1, 1, 3];
        let draw = |pairs: usize, frame: bool| {
            let mut widths = vec![1, 1, 1, 1];
            for _ in 0..pairs {
                widths.extend(pair);
            }
            widths.extend([3, 1, 1]);
            let mut line = vec![255u8; 20];
            if frame {
                // Two lines, closer than the quiet zone.
                for k in [12, 13, 16, 17] {
                    line[k] = 0;
                }
            }
            for (k, w) in widths.iter().enumerate() {
                line.extend(std::iter::repeat_n(if k % 2 == 0 { 0 } else { 255 }, *w));
            }
            line.extend([255u8; 20]);
            line
        };
        let pair_len: usize = pair.iter().sum();
        // The points of rxing: the end of the start pattern and the start of the stop pattern.
        let goes_on = |line: &[u8], from: usize, to: usize| {
            let w = line.len() as u32;
            let v: Vec<u8> = line.repeat(5);
            let level = itf_goes_on(&v, w, 5, &[(from as f32, 2.0), (to as f32, 2.0)]);
            let up: Vec<u8> = line.iter().flat_map(|&p| [p; 5]).collect();
            let upright = itf_goes_on(&up, 5, w, &[(2.0, to as f32), (2.0, from as f32)]);
            assert_eq!(level, upright);
            level
        };
        for frame in [false, true] {
            let line = draw(5, frame);
            let (from, to) = (24, 24 + 5 * pair_len);
            assert!(!goes_on(&line, from, to));
            // A pixel off, as for a code read backwards.
            assert!(!goes_on(&line, from - 1, to - 1));
            // A pair less at the end, and at the start.
            assert!(goes_on(&line, from, to - pair_len));
            assert!(goes_on(&line, from + pair_len, to));
        }
    }

    /// Bars of five rows hold on whichever of them the code was read, bars of four on none.
    #[test]
    fn low_bars_hold_on_every_row() {
        let (w, h) = (400u32, 45u32);
        for high in [4, 5] {
            let bars: Vec<u8> = (0..w * h)
                .map(|i| (i % w, i / w))
                .map(|(x, y)| (20..20 + high).contains(&y) && [0, 1, 4].contains(&(x % 7)))
                .map(|dark| if dark { 0 } else { 255 })
                .collect();
            for y in 20..20 + high {
                let line = [(2.0, y as f32), (397.0, y as f32)];
                assert_eq!(bars_hold(&bars, w, h, &line, 0.0), high == 5, "{high} {y}");
            }
        }
    }

    /// Bars that move from row to row hold up to the lean that is given, seen at the lines
    /// nearest the one read: 25 pixels on each side for a line of 1,000.
    #[test]
    fn leaning_bars_hold_up_to_the_lean_of_a_turned_code() {
        let (w, h) = (1_100u32, 140u32);
        let holds = |moved: f32, lean: f32| {
            let bars: Vec<u8> = (0..w * h)
                .map(|i| (i % w) as f32 + ((i / w) as f32 - 70.0) * moved)
                // Runs of no steady rhythm, so that only the right shift fits.
                .map(|x| ((x + 200.0) as u32 / 6).wrapping_mul(2_654_435_761) >> 31 == 0)
                .map(|dark| if dark { 0 } else { 255 })
                .collect();
            bars_hold(&bars, w, h, &[(50.0, 70.0), (1_050.0, 70.0)], lean)
        };
        assert!(holds(0.0, 0.0) && holds(0.0, LEAN39));
        assert!(!holds(0.36, 0.0));
        assert!(holds(0.36, LEAN39) && holds(-0.36, LEAN39));
        assert!(!holds(0.4, LEAN39) && !holds(-0.4, LEAN39));
    }

    /// The lines beside the one read leave a leaning code at one end: that paper does not
    /// count, but a line whose bars fill two thirds of it only is no second line of the code.
    #[test]
    fn paper_past_leaning_bars_does_not_count_up_to_a_quarter() {
        let (w, h) = (1_100u32, 140u32);
        let holds = |fill: f32| {
            // Three quarters of the runs are ink, so paper that counts is a clear difference.
            let ink = |x: u32| (x / 6).wrapping_mul(2_654_435_761) >> 30 != 0;
            let bars: Vec<u8> = (0..w * h)
                .map(|i| (i % w, i / w))
                .map(|(x, y)| ink(x) && (y == 70 || (x as f32) < 50.0 + 1_000.0 * fill))
                .map(|dark| if dark { 0 } else { 255 })
                .collect();
            bars_hold(&bars, w, h, &[(50.0, 70.0), (1_050.0, 70.0)], LEAN39)
        };
        assert!(holds(1.0) && holds(0.78));
        assert!(!holds(0.68));
    }

    /// Soft bars of two and four pixels that move by one and a half to the line beside: at
    /// whole pixels every edge is half a pixel off.
    #[test]
    fn leaning_bars_are_followed_by_parts_of_a_pixel() {
        let (w, h) = (1_100u32, 140u32);
        let bars: Vec<u8> = (0..w * h)
            .map(|i| (i % w, i / w))
            // In quarters of a pixel: all rows but the one read are moved by six.
            .map(|(x, y)| (4 * x + 400 - 6 * u32::from(y != 70)) as usize)
            .map(|quarters| {
                let dark = |q: &usize| (q / 4 + q / 28) % 6 < 2;
                (255 - 60 * (quarters..quarters + 4).filter(dark).count()) as u8
            })
            .collect();
        let points = [(50.0, 70.0), (1_050.0, 70.0)];
        assert!(bars_hold(&bars, w, h, &points, LEAN39));
        assert!(!bars_hold(&bars, w, h, &points, 0.0));
    }

    /// The start pattern of a Code 39 has nine bars and spaces. rxing's wrong end can fall on
    /// its middle, and then nothing says which way the line runs.
    #[test]
    fn code_39_ends_need_the_whole_start_pattern() {
        // `runs` bars and spaces of one and three pixels with the middle of a bar in their middle.
        let line = |runs: usize| {
            let mut v = vec![255u8; 30];
            for k in 0..runs {
                let dark = k % 2 == runs / 2 % 2;
                v.extend(vec![
                    if dark { 0 } else { 255 };
                    if k % 3 == 0 { 3 } else { 1 }
                ]);
            }
            let end = v.len();
            v.extend([255u8; 30]);
            (v, end)
        };
        let ends = |runs: usize, level: bool| {
            let (v, end) = line(runs);
            let mid: usize = 30
                + (0..runs / 2)
                    .map(|k| if k % 3 == 0 { 3 } else { 1 })
                    .sum::<usize>();
            let len = v.len() as u32;
            let (v, w, h) = if level {
                (v.repeat(3), len, 3)
            } else {
                (v.iter().flat_map(|&p| [p; 3]).collect(), 3, len)
            };
            let turn = |t: usize| {
                if level {
                    (t as f32, 1.0)
                } else {
                    (1.0, t as f32)
                }
            };
            let found = code39_ends(&v, w, h, &[turn(mid), turn(mid)]);
            (found, vec![turn(30), turn(end - 1)])
        };
        for level in [true, false] {
            let (found, want) = ends(9, level);
            assert_eq!(found, Some(want), "level {level}");
            // Five of them (the outer two of seven are light) are something else.
            assert_eq!(ends(7, level).0, None, "level {level}");
        }
    }

    /// A line read in a matrix code is no code of its own, one larger than the matrix is.
    #[test]
    fn a_code_larger_than_the_matrix_code_is_not_inside() {
        let code = |symbology, bounds| Code {
            symbology,
            payload: crate::Payload::Text("x".into()),
            bytes: 1,
            bounds,
            placed: true,
        };
        // Grown by 15 on each side: 85 to 215 both ways.
        let matrix = [code(crate::Symbology::Pdf417, [100, 100, 200, 200])];
        let inside = |b: [u32; 4]| inside_2d(&code(crate::Symbology::Code39, b), &matrix);
        assert!(inside([110, 140, 190, 160]));
        assert!(inside([85, 85, 215, 215]));
        assert!(!inside([85, 140, 216, 160]));
        assert!(!inside([140, 85, 160, 216]));
        // Beside it, and with an end in it.
        assert!(!inside([216, 140, 300, 160]));
        assert!(inside([200, 140, 300, 160]));
    }

    #[test]
    fn a_box_at_a_cut_is_told_from_one_at_the_picture_edge() {
        let tile = |x, y, w, h| Rect { x, y, w, h };
        let size = (300, 20);
        assert!(at_a_cut(tile(100, 0, 100, 20), size, &[102, 0, 150, 20]));
        assert!(!at_a_cut(tile(100, 0, 100, 20), size, &[103, 0, 197, 20]));
        assert!(at_a_cut(tile(100, 0, 100, 20), size, &[103, 0, 198, 20]));
        assert!(!at_a_cut(tile(0, 0, 100, 20), size, &[0, 0, 97, 20]));
        assert!(!at_a_cut(tile(200, 0, 100, 20), size, &[203, 0, 300, 20]));
        assert!(at_a_cut(
            tile(0, 100, 20, 100),
            (20, 300),
            &[0, 150, 20, 198]
        ));
        assert!(at_a_cut(
            tile(0, 100, 20, 100),
            (20, 300),
            &[0, 102, 20, 150]
        ));
        assert!(!at_a_cut(
            tile(0, 200, 20, 100),
            (20, 300),
            &[0, 203, 20, 300]
        ));
    }

    #[test]
    fn a_large_picture_is_cut_into_overlapping_tiles() {
        let limits = Limits::default();
        assert_eq!(tiles(1000, 1000, &limits).len(), 1);
        let t = tiles(8000, 8000, &limits);
        assert!(
            t.iter()
                .all(|r| u64::from(r.w) * u64::from(r.h) <= 4_000_000)
        );
        // Every pixel lies in a tile, and neighbours overlap by at least 600 pixels.
        assert_eq!(t.last().map(|r| (r.x + r.w, r.y + r.h)), Some((8000, 8000)));
        let xs: Vec<u32> = t.iter().filter(|r| r.y == 0).map(|r| r.x).collect();
        for pair in xs.windows(2) {
            assert!(pair[0] + 2000 - pair[1] >= 600, "{xs:?}");
        }
        // A long thin picture keeps its tiles under the cap.
        let thin = tiles(100, 1_000_000, &limits);
        assert!(thin.iter().all(|r| r.w == 100 && r.h == 40_000));
        // An A4 page at 300 dpi is read in strips, not in six square tiles.
        let page = tiles(2481, 3508, &limits);
        assert_eq!(page.len(), 3, "{page:?}");
        assert!(
            page.iter()
                .all(|r| u64::from(r.w) * u64::from(r.h) <= 4_000_000)
        );
        // Nor when it lies on its side.
        assert_eq!(tiles(3508, 2481, &limits).len(), 3);
    }

    #[test]
    fn padding_is_white() {
        let dark = pad(&[0, 0, 0, 0], 2, 2, 1);
        assert_eq!(dark.len(), 16);
        assert_eq!(dark.iter().filter(|&&v| v == 255).count(), 12);
    }
}
