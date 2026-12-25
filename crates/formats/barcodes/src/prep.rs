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

/// The longest side of a tile, in pixels. Reason: rxing counts the pixels of a row or column in
/// 16 bits and compares a run with twice another one, so twice a padded side must fit; and a
/// tile may be read at twice its size.
pub(crate) const MAX_SIDE: u32 = (u16::MAX as u32 / 2 - 2 * crate::PAD) / 2;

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
/// one tile, else overlapping tiles of at most [`Limits::tile_pixels`] and [`MAX_SIDE`] each.
pub(crate) fn tiles(w: u32, h: u32, limits: &Limits) -> Vec<Rect> {
    let max = limits.tile_pixels.max(1);
    if u64::from(w) * u64::from(h) <= max && w.max(h) <= MAX_SIDE {
        return vec![Rect { x: 0, y: 0, w, h }];
    }
    // A step of at least half a tile, so a small tile size cannot make the tiles too many.
    let step = |size: u32| size.saturating_sub(limits.overlap).max(size / 2).max(1);
    let grid = |tw: u32, th: u32| {
        let (tw, th) = (
            tw.min(MAX_SIDE).clamp(1, w.max(1)),
            th.min(MAX_SIDE).clamp(1, h.max(1)),
        );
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
    let (long, high) = (w.min(MAX_SIDE), h.min(MAX_SIDE));
    if fit(long) > limits.overlap.min(h.saturating_sub(1)) {
        layouts.push(grid(long, fit(long)));
    }
    if fit(high) > limits.overlap.min(w.saturating_sub(1)) {
        layouts.push(grid(fit(high), high));
    }
    let read = |t: &Vec<Rect>| {
        t.iter()
            .map(|r| u64::from(r.w) * u64::from(r.h))
            .sum::<u64>()
    };
    layouts.into_iter().min_by_key(read).unwrap_or_default()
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
/// 15 % of its larger side): a stacked or matrix code read as a line by mistake.
pub(crate) fn inside_2d(c: &Code, codes: &[Code]) -> bool {
    let mid = (
        (c.bounds[0] + c.bounds[2]) / 2,
        (c.bounds[1] + c.bounds[3]) / 2,
    );
    codes.iter().filter(|o| o.symbology.two_d()).any(|o| {
        let b = o.bounds;
        let m = (b[2] - b[0]).max(b[3] - b[1]) * 15 / 100;
        let grown = [
            b[0].saturating_sub(m),
            b[1].saturating_sub(m),
            b[2] + m,
            b[3] + m,
        ];
        let at = |x: u32, y: u32| x >= grown[0] && x <= grown[2] && y >= grown[1] && y <= grown[3];
        at(c.bounds[0], mid.1) || at(c.bounds[2], mid.1) || at(mid.0, mid.1)
    })
}

/// Whether a linear code read along a line of `v` (`w` by `h` pixels) between the hit's
/// first and last point has bars: a line beside it, parallel and a little away, shows the
/// same pattern, give or take two pixels of shift; or, for bars shorter than that, the lines
/// two pixels away on both sides show it and the lines a little away on both sides are
/// paper. Noise can read as a linear code along one line, but its neighbouring lines differ.
/// The line may run in any direction, so a code turned a quarter or a little is checked
/// along its own line.
pub(crate) fn bars_hold(v: &[u8], w: u32, h: u32, points: &[(f32, f32)]) -> bool {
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
    let agrees = |other: &[Option<u8>]| {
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
        (-2i32..=2).any(|shift| {
            let (mut same, mut n) = (0usize, 0usize);
            for (k, mine) in dark.iter().enumerate() {
                let j = k as i32 + shift;
                if j < 0 || j as usize >= other.len() {
                    continue;
                }
                if let (Some(m), Some(o)) = (mine, other[j as usize]) {
                    n += 1;
                    same += usize::from(*m == (o <= t));
                }
            }
            n >= 8 && same * 100 >= n * 85
        })
    };
    if agrees(&line(d)) || agrees(&line(-d)) {
        return true;
    }
    // Bars shorter than that: the lines close by on both sides show the same bars, and the
    // lines at `d` on both sides are paper (light, or off the picture).
    let paper = |other: &[Option<u8>]| {
        let known: Vec<u8> = other.iter().flatten().copied().collect();
        known.iter().filter(|&&p| p > t).count() * 100 >= known.len() * 90
    };
    agrees(&line(2.0)) && agrees(&line(-2.0)) && paper(&line(d)) && paper(&line(-d))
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
    let reach = |from: u32, step: i64| -> u32 {
        let (mut edge, mut light, mut t) = (from, 0u32, i64::from(from));
        loop {
            t += step;
            if t < 0 || t >= i64::from(len) {
                return edge;
            }
            if dark(t as u32, s0) {
                edge = t as u32;
                light = 0;
            } else {
                light += 1;
                if light > quiet {
                    return edge;
                }
            }
        }
    };
    let (first, last) = (reach(t0, -1), reach(t1, 1));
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
            let core: Vec<usize> = (1..row.len().saturating_sub(1))
                .filter(|&k| row[k - 1] == row[k] && row[k] == row[k + 1])
                .collect();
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

    /// No tile is longer than what rxing can count, with its padding and doubled, both ways.
    #[test]
    fn no_side_of_a_tile_is_longer_than_rxing_counts() {
        let limits = Limits::default();
        let twice = |side: u32| 2 * (2 * side + 2 * crate::PAD);
        assert!(twice(MAX_SIDE) <= u32::from(u16::MAX));
        assert!(twice(MAX_SIDE + 1) > u32::from(u16::MAX));
        assert_eq!(tiles(MAX_SIDE, 50, &limits).len(), 1);
        assert_eq!(tiles(50, MAX_SIDE, &limits).len(), 1);
        for (w, h) in [
            (MAX_SIDE + 1, 50),
            (50, MAX_SIDE + 1),
            (400_000, 9),
            (9, 400_000),
        ] {
            let t = tiles(w, h, &limits);
            assert!(t.len() > 1, "{w} by {h}");
            assert!(t.iter().all(|r| r.w.max(r.h) <= MAX_SIDE), "{w} by {h}");
            // They reach the end, and neighbours share the overlap.
            let last = t.last().unwrap();
            assert_eq!((last.x + last.w, last.y + last.h), (w, h));
            for pair in t.windows(2) {
                let shared = (pair[0].x + pair[0].w).saturating_sub(pair[1].x)
                    + (pair[0].y + pair[0].h).saturating_sub(pair[1].y);
                assert!(shared >= limits.overlap, "{w} by {h}: {shared}");
            }
        }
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
        assert!(thin.iter().all(|r| r.w == 100 && r.h == MAX_SIDE));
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
