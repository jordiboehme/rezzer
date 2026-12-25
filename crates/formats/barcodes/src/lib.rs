// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Bounded reading of barcodes and QR codes in untrusted pictures.
//!
//! A picture comes in as 8-bit gray or RGBA pixels. It is read at its own resolution in
//! overlapping tiles, each tile in a few attempts (gray, inverted, the color channel that
//! splits best, a black and white version, a doubled small picture). A code found is painted
//! over and the attempt runs again, so several codes in one picture are all found. The scan
//! stops when an attempt finds nothing new, at the time limit or at the code cap.
//!
//! Two passes look for different kinds of codes: QR Code, Micro QR Code, Data Matrix, Aztec
//! and PDF417 first, then Code 128, Code 39, EAN-13, UPC-A and ITF. A linear code found inside
//! a two-dimensional one is a false hit and is dropped. MaxiCode, EAN-8 and UPC-E are not
//! read: the first can loop for a very long time on small pictures, the other two give many
//! false hits.
//!
//! The decoder (rxing) cannot be stopped inside a call. [`decode`] runs in the calling thread
//! and checks the time between calls. [`Worker::decode`] hands each call to a worker thread
//! on one shared queue and stops waiting at the time limit: the call that runs then is left
//! to end on its own, and a new thread takes the next call. At most two such calls run at
//! once; past that, calls wait for them.

mod prep;
mod read;
mod work;
mod worker;

#[cfg(feature = "encode")]
pub mod encode;

use std::time::{Duration, Instant};

pub use work::work_steps;
pub use worker::Worker;

/// The pixels of a picture, row by row from the top left.
#[derive(Debug, Clone, Copy)]
pub enum Pixels<'a> {
    /// One byte per pixel, 0 is black.
    Gray(&'a [u8]),
    /// Four bytes per pixel: red, green, blue and alpha, not premultiplied. Transparent
    /// pixels are read as white.
    Rgba(&'a [u8]),
}

/// A picture to scan.
#[derive(Debug, Clone, Copy)]
pub struct Picture<'a> {
    pub pixels: Pixels<'a>,
    pub width: u32,
    pub height: u32,
}

/// The bounds of one scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The most pixels a picture may have; a larger one is not scanned.
    pub max_pixels: u64,
    /// The most pixels of one tile. A larger picture is read in overlapping tiles.
    pub tile_pixels: u64,
    /// How far tiles overlap, in pixels: a code up to this size lies wholly in one tile.
    pub overlap: u32,
    /// The most codes kept from one picture.
    pub max_codes: usize,
    /// The most payload bytes kept from one code; a larger payload is only counted.
    pub max_payload: usize,
    /// The time one picture may take.
    pub time: Duration,
    /// The time the parts of a very long picture may take on top of [`Limits::time`]. A tile that
    /// is too long for what the decoder counts right is read as it is, and then again in shorter
    /// parts. The parts are extra: when their time is over the scan is whole all the same, and
    /// says [`Scan::parts_left_out`].
    pub parts_time: Duration,
    /// Only the first two attempts (gray and inverted): a cheaper scan for renders of whole
    /// pages, where a finer look at the likely codes follows.
    pub quick: bool,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_pixels: 100_000_000,
            tile_pixels: 4_000_000,
            overlap: 600,
            max_codes: 64,
            max_payload: 64 * 1024,
            time: Duration::from_secs(10),
            parts_time: Duration::from_secs(5),
            quick: false,
        }
    }
}

/// The kinds of codes that are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Symbology {
    QrCode,
    MicroQrCode,
    DataMatrix,
    Aztec,
    Pdf417,
    Code128,
    Code39,
    Ean13,
    UpcA,
    Itf,
}

impl Symbology {
    /// The usual name: `QR Code`, `Data Matrix`, `Code 128`.
    pub fn name(self) -> &'static str {
        match self {
            Symbology::QrCode => "QR Code",
            Symbology::MicroQrCode => "Micro QR Code",
            Symbology::DataMatrix => "Data Matrix",
            Symbology::Aztec => "Aztec",
            Symbology::Pdf417 => "PDF417",
            Symbology::Code128 => "Code 128",
            Symbology::Code39 => "Code 39",
            Symbology::Ean13 => "EAN-13",
            Symbology::UpcA => "UPC-A",
            Symbology::Itf => "ITF",
        }
    }

    /// Whether it is a two-dimensional code (a matrix or stacked code).
    pub fn two_d(self) -> bool {
        matches!(
            self,
            Symbology::QrCode
                | Symbology::MicroQrCode
                | Symbology::DataMatrix
                | Symbology::Aztec
                | Symbology::Pdf417
        )
    }
}

/// What a code holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Payload {
    /// Valid UTF-8 text without control characters other than tab, line breaks and the
    /// separators GS1 and ISO/IEC 15434 use (EOT, FS, GS, RS).
    Text(String),
    /// Any other bytes.
    Bytes(Vec<u8>),
    /// A payload over [`Limits::max_payload`]: only its size in bytes.
    TooLarge(usize),
}

/// One code read from a picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Code {
    pub symbology: Symbology,
    pub payload: Payload,
    /// The size of the payload in bytes, as the code holds it.
    pub bytes: usize,
    /// About where it lies, in pixels of the picture: left, top, right and bottom. A linear
    /// code read along a level or upright line is boxed by its bars; read along a slanted
    /// line, the box is that line, a little widened.
    pub bounds: [u32; 4],
    /// Whether the decoder said where the code lies. It does not for some very small codes:
    /// `bounds` is then the whole part of the picture that was read.
    pub placed: bool,
}

/// The codes of one picture.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scan {
    pub codes: Vec<Code>,
    /// More codes were found than [`Limits::max_codes`]: the rest are not kept.
    pub capped: bool,
    /// The picture is very long, and [`Limits::parts_time`] (or an error of the decoder) ended
    /// the second reading in shorter parts: a code may be missing.
    pub parts_left_out: bool,
    /// What the parts took of the time. It is not part of [`Limits::time`].
    pub parts_time: Duration,
}

/// Why a picture was not scanned, or not to the end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// The picture has more pixels than [`Limits::max_pixels`].
    TooLarge { pixels: u64, max: u64 },
    /// The pixel buffer does not match the width and height.
    BadSize,
    /// The time limit was reached. The codes found until then.
    Time(Scan),
    /// The decoder stopped with an internal error.
    Internal,
}

impl std::fmt::Display for Stop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Stop::TooLarge { pixels, max } => write!(
                f,
                "the picture has {pixels} pixels, more than the {max} a barcode scan may take"
            ),
            Stop::BadSize => write!(f, "the picture's pixels do not match its size"),
            Stop::Time(_) => write!(f, "barcode scan stopped: time limit"),
            Stop::Internal => write!(f, "the barcode reader stopped with an internal error"),
        }
    }
}

/// Scans `picture` in the calling thread. The time is checked between decoder calls, so one
/// call can run past [`Limits::time`].
pub fn decode(picture: &Picture<'_>, limits: &Limits) -> Result<Scan, Stop> {
    scan(picture, limits, &mut read::Inline)
}

/// Scans `picture` in the calling thread as [`decode`] does, and also ends it before a
/// decoder call when `stop` says so (a cancel): it ends as at the time limit, with the codes
/// found until then. One call that runs is not stopped.
pub fn decode_until(
    picture: &Picture<'_>,
    limits: &Limits,
    stop: &dyn Fn() -> bool,
) -> Result<Scan, Stop> {
    scan(picture, limits, &mut Until { stop })
}

/// Runs each call in the calling thread unless the caller's stop says to end.
struct Until<'a> {
    stop: &'a dyn Fn() -> bool,
}

impl Runner for Until<'_> {
    fn run(&mut self, job: read::Job, deadline: Instant) -> Result<Vec<read::Hit>, Stop> {
        if (self.stop)() {
            return Err(Stop::Time(Scan::default()));
        }
        read::Inline.run(job, deadline)
    }
}

/// Runs one decoder call on a prepared gray picture; the worker or the calling thread.
pub(crate) trait Runner {
    fn run(&mut self, job: read::Job, deadline: Instant) -> Result<Vec<read::Hit>, Stop>;

    /// The time now. A test has its own clock.
    fn now(&self) -> Instant {
        Instant::now()
    }
}

/// The attempts, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Attempt {
    Luma,
    Inverted,
    Channel,
    Otsu,
    Doubled,
}

/// Pixels painted over around a found code's box: the soft edge a blurred scan leaves, so it
/// does not spoil the quiet zone of a code beside it.
const FRINGE: i64 = 2;

/// The most times one attempt runs again after painting over what it found.
const ROUNDS: usize = 8;

/// The white quiet zone put around each attempt, in pixels: a picture cut tight around a
/// code has none.
const PAD: u32 = 16;

/// The longest side of a picture given to rxing that it counts right, in pixels. Reason: it
/// counts the pixels of a row or column in 16 bits and compares a run with twice another one
/// (rxing 0.9.4, `FindPattern` of the QR reader).
const RXING_SIDE: u32 = u16::MAX as u32 / 2;

/// The longest side of a tile that rxing counts right, with its quiet zone.
const MAX_SIDE: u32 = RXING_SIDE - 2 * PAD;

/// The longest side of a tile that rxing counts right when it is doubled.
const MAX_DOUBLED: u32 = MAX_SIDE / 2;

/// How a tile is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pass {
    /// A tile of the layout, with all attempts.
    Layout,
    /// A part of a tile longer than [`MAX_SIDE`], with the attempts at its own size.
    Long,
    /// A part of a tile longer than [`MAX_DOUBLED`], doubled.
    Doubled,
}

/// What became of a tile.
enum End {
    /// Read to its end. `long_doubled`: it is too long to be counted right when it is doubled.
    Read { long_doubled: bool },
    /// The most codes are found.
    Full,
}

/// How many modules a window around an Aztec finder reaches out on each side: the largest
/// Aztec code has 151 modules.
const WINDOW_MODULES: f32 = 80.0;

/// Looks for Aztec codes around their finders in `tile`, on its gray pixels with the codes
/// found so far painted over: rxing looks for the finder only near the middle of a picture.
/// Adds what it finds to `out`.
fn aztec_windows(
    tile: &prep::Tile,
    out: &mut Scan,
    limits: &Limits,
    deadline: Instant,
    runner: &mut dyn Runner,
    (w, h): (u32, u32),
) -> Result<(), Stop> {
    let r = tile.rect;
    let mut gray = tile.luma.clone();
    for c in out.codes.iter().filter(|c| c.placed) {
        let b = c.bounds;
        let to = |v: u32, o: u32| i64::from(v) - i64::from(o);
        prep::paint(
            &mut gray,
            r.w,
            r.h,
            [to(b[0], r.x), to(b[1], r.y), to(b[2], r.x), to(b[3], r.y)],
        );
    }
    for (cx, cy, m) in prep::bullseyes(&gray, r.w, r.h) {
        let reach = (WINDOW_MODULES * m).ceil() as u32;
        // A window centred on the finder, as far as the tile allows on each side alike.
        let half = reach.min(cx).min(cy).min(r.w - cx).min(r.h - cy).max(1);
        let (x, y, side) = (cx - half, cy - half, 2 * half);
        let mut window = Vec::with_capacity((side * side) as usize);
        for row in y..y + side {
            let at = (row * r.w + x) as usize;
            window.extend_from_slice(&gray[at..at + side as usize]);
        }
        // A finder at the tile's edge leaves only a small window: pad it out to the reach.
        let pad = PAD.max(reach.saturating_sub(half));
        let job = read::Job {
            gray: prep::pad(&window, side, side, pad),
            width: side + 2 * pad,
            height: side + 2 * pad,
            aztec_only: true,
        };
        work::add(1);
        let hits = runner.run(job, deadline)?;
        let map = |px: f32, py: f32| {
            (
                px - pad as f32 + (r.x + x) as f32,
                py - pad as f32 + (r.y + y) as f32,
            )
        };
        for hit in hits {
            let window = [
                r.x + x,
                r.y + y,
                (r.x + x + side).min(w),
                (r.y + y + side).min(h),
            ];
            let Some(code) = read::code_of(&hit, &map, (w, h), window, limits.max_payload) else {
                continue;
            };
            if out.codes.iter().any(|c| prep::same(c, &code)) {
                continue;
            }
            if out.codes.len() >= limits.max_codes {
                out.capped = true;
                return Ok(());
            }
            out.codes.push(code);
        }
    }
    Ok(())
}

pub(crate) fn scan(
    picture: &Picture<'_>,
    limits: &Limits,
    runner: &mut dyn Runner,
) -> Result<Scan, Stop> {
    let (w, h) = (picture.width, picture.height);
    let pixels = u64::from(w) * u64::from(h);
    if pixels > limits.max_pixels {
        return Err(Stop::TooLarge {
            pixels,
            max: limits.max_pixels,
        });
    }
    let per = match picture.pixels {
        Pixels::Gray(p) => (p, 1u64),
        Pixels::Rgba(p) => (p, 4u64),
    };
    if per.0.len() as u64 != pixels * per.1 {
        return Err(Stop::BadSize);
    }
    let mut out = Scan::default();
    if w == 0 || h == 0 || limits.max_codes == 0 {
        return Ok(out);
    }
    let deadline = runner.now() + limits.time;
    match read_tiles(picture, limits, deadline, runner, &mut out) {
        Ok(()) => Ok(out),
        Err(Stop::Time(_)) => Err(Stop::Time(out)),
        Err(e) => Err(e),
    }
}

/// Drops the linear codes from `from` on that lie in a two-dimensional code: the 1D pass may
/// have found one before the 2D code around it.
fn drop_inside_2d(out: &mut Scan, from: usize) {
    let all = out.codes.clone();
    let mut at = 0;
    out.codes.retain(|c| {
        at += 1;
        at <= from || c.symbology.two_d() || !prep::inside_2d(c, &all)
    });
}

/// Reads the picture tile by tile into `out`.
///
/// First the layout. Then the tiles in it that are too long for what rxing counts are read
/// again in parts that are not. This only adds codes: those of the layout are settled before. It
/// has its own time, so it takes nothing from the layout of this picture or of a later one, and
/// neither its end nor an error in it costs a code of the layout.
fn read_tiles(
    picture: &Picture<'_>,
    limits: &Limits,
    deadline: Instant,
    runner: &mut dyn Runner,
    out: &mut Scan,
) -> Result<(), Stop> {
    let again = read_layout(picture, limits, deadline, runner, out);
    drop_inside_2d(out, 0);
    let again = again?;
    if again.is_empty() {
        return Ok(());
    }
    let settled = out.codes.len();
    let start = runner.now();
    let deadline = start + limits.parts_time;
    let end = read_parts(picture, again, limits, deadline, runner, out);
    drop_inside_2d(out, settled);
    let now = runner.now();
    out.parts_time = now.saturating_duration_since(start);
    match end {
        Ok(()) => Ok(()),
        // Not the time of the parts, so the caller stopped it.
        Err(Stop::Time(s)) if now < deadline => Err(Stop::Time(s)),
        Err(_) => {
            out.parts_left_out = true;
            Ok(())
        }
    }
}

/// Reads the tiles `again` in parts, to the end or until the most codes are found.
fn read_parts(
    picture: &Picture<'_>,
    again: Vec<(prep::Rect, Pass, u32)>,
    limits: &Limits,
    deadline: Instant,
    runner: &mut dyn Runner,
    out: &mut Scan,
) -> Result<(), Stop> {
    for (rect, pass, side) in again {
        for part in prep::parts(rect, side) {
            let tile = prep::Tile::cut(picture, part);
            if let End::Full = read_tile(picture, &tile, pass, limits, deadline, runner, out)? {
                return Ok(());
            }
        }
    }
    Ok(())
}

/// Reads the tiles of the layout into `out`. Gives the tiles to read again in parts, each with
/// the longest side of a part; none when the most codes are found.
fn read_layout(
    picture: &Picture<'_>,
    limits: &Limits,
    deadline: Instant,
    runner: &mut dyn Runner,
    out: &mut Scan,
) -> Result<Vec<(prep::Rect, Pass, u32)>, Stop> {
    let size = (picture.width, picture.height);
    let mut again = Vec::new();
    for rect in prep::tiles(size.0, size.1, limits) {
        let tile = prep::Tile::cut(picture, rect);
        let end = read_tile(picture, &tile, Pass::Layout, limits, deadline, runner, out)?;
        let End::Read { long_doubled } = end else {
            return Ok(Vec::new());
        };
        aztec_windows(&tile, out, limits, deadline, runner, size)?;
        if out.capped {
            return Ok(Vec::new());
        }
        if rect.w.max(rect.h) > MAX_SIDE {
            again.push((rect, Pass::Long, MAX_SIDE));
        }
        if long_doubled {
            again.push((rect, Pass::Doubled, MAX_DOUBLED));
        }
    }
    Ok(again)
}

/// Whether an ITF code read in `tile` goes on where the tile ends: the tile shows a piece of it.
/// Seen on the line of the read (`points`, put into the picture by `map`) in the whole picture.
fn goes_on_past(
    picture: &Picture<'_>,
    tile: prep::Rect,
    attempt: Attempt,
    points: &[(f32, f32)],
    map: &dyn Fn(f32, f32) -> (f32, f32),
) -> bool {
    let (w, h) = (picture.width, picture.height);
    // A colour channel sees bars that the gray line may not show.
    if (tile.w, tile.h) == (w, h) || attempt == Attempt::Channel {
        return false;
    }
    let (Some(a), Some(b)) = (points.first(), points.last()) else {
        return false;
    };
    let (a, b) = (map(a.0, a.1), map(b.0, b.1));
    let level = (b.0 - a.0).abs() >= (b.1 - a.1).abs();
    let (rect, ends) = if level {
        let y = (a.1.max(0.0) as u32).min(h - 1);
        (prep::Rect { x: 0, y, w, h: 1 }, [(a.0, 0.0), (b.0, 0.0)])
    } else {
        let x = (a.0.max(0.0) as u32).min(w - 1);
        (prep::Rect { x, y: 0, w: 1, h }, [(0.0, a.1), (0.0, b.1)])
    };
    let mut line = prep::Tile::cut(picture, rect).luma;
    if attempt == Attempt::Inverted {
        line.iter_mut().for_each(|v| *v = 255 - *v);
    }
    prep::itf_goes_on(&line, rect.w, rect.h, &ends)
}

/// Reads one tile in its attempts and adds the codes to `out`.
fn read_tile(
    picture: &Picture<'_>,
    base: &prep::Tile,
    pass: Pass,
    limits: &Limits,
    deadline: Instant,
    runner: &mut dyn Runner,
    out: &mut Scan,
) -> Result<End, Stop> {
    let (w, h) = (picture.width, picture.height);
    let tile = base.rect;
    let long = tile.w.max(tile.h);
    let attempts: &[Attempt] = match pass {
        Pass::Doubled => &[Attempt::Doubled],
        _ if limits.quick => &[Attempt::Luma, Attempt::Inverted],
        Pass::Long => &[
            Attempt::Luma,
            Attempt::Inverted,
            Attempt::Channel,
            Attempt::Otsu,
        ],
        Pass::Layout => &[
            Attempt::Luma,
            Attempt::Inverted,
            Attempt::Channel,
            Attempt::Otsu,
            Attempt::Doubled,
        ],
    };
    // A part of a long tile has the codes of the layout painted over, and its rounds end when
    // nothing new is found: each finds at least one code, so the most codes bound them too.
    let rounds = if pass == Pass::Layout {
        ROUNDS
    } else {
        limits.max_codes
    };
    let mut long_doubled = false;
    let mut found_any = false;
    // The codes of earlier tiles.
    let known = out.codes.len();
    for &attempt in attempts {
        // Only a small picture is doubled, and only when the result stays a tile.
        let double = w.min(h) < 400
            && u64::from(tile.w) * u64::from(tile.h) * 4 <= limits.tile_pixels
            && attempt == Attempt::Doubled;
        long_doubled |= double && pass == Pass::Layout && long > MAX_DOUBLED;
        let image = match attempt {
            Attempt::Luma => Some(base.luma.clone()),
            Attempt::Inverted => Some(base.luma.iter().map(|v| 255 - v).collect()),
            Attempt::Channel => base.channel(picture),
            Attempt::Otsu => Some(prep::otsu_binary(&base.luma)),
            Attempt::Doubled => double.then(|| prep::doubled(&base.luma, tile.w, tile.h)),
        };
        let Some(image) = image else {
            continue;
        };
        let scale = if attempt == Attempt::Doubled { 2 } else { 1 };
        let (iw, ih) = (tile.w * scale, tile.h * scale);
        let mut padded = prep::pad(&image, iw, ih, PAD);
        let (pw, ph) = (iw + 2 * PAD, ih + 2 * PAD);
        // The box to paint over for a found code, in the attempt's own pixels.
        let cover_box = |b: [u32; 4]| {
            let to = |v: u32, origin: u32| {
                i64::from(v.saturating_sub(origin)) * i64::from(scale) + i64::from(PAD)
            };
            [
                to(b[0], tile.x) - FRINGE,
                to(b[1], tile.y) - FRINGE,
                to(b[2], tile.x) + FRINGE,
                to(b[3], tile.y) + FRINGE,
            ]
        };
        if pass != Pass::Layout {
            let found: Vec<[i64; 4]> = out
                .codes
                .iter()
                .filter(|c| c.placed && prep::touches(tile, &c.bounds))
                .map(|c| cover_box(c.bounds))
                .collect();
            // All codes are found and nothing else stands there, or it was blank.
            if !prep::has_marks(&padded, pw, PAD, &found) {
                continue;
            }
            for b in found {
                prep::paint(&mut padded, pw, ph, b);
            }
        }
        let mut new = 0;
        // Reads that are not taken: a part of a code only.
        let mut cut: Vec<Code> = Vec::new();
        let (mut left, mut short_rounds) = (rounds, ROUNDS);
        // Short reads not painted over yet, and what stands beside a Code 39 (see below).
        let mut short: Vec<[u32; 4]> = Vec::new();
        let mut beside: Vec<[i64; 4]> = Vec::new();
        let mut hidden = false;
        while left > 0 {
            let job = read::Job {
                gray: padded.clone(),
                width: pw,
                height: ph,
                aztec_only: false,
            };
            work::add(1);
            let hits = match runner.run(job, deadline) {
                Ok(hits) => hits,
                // A tile of the layout too long for what rxing counts. With overflow checks
                // rxing panics there and this attempt gives nothing. In a release build the
                // count wraps: codes are found all the same or missed, as in 0.2.1. Either way
                // the tile is read again in parts.
                Err(Stop::Internal) if pw.max(ph) > RXING_SIDE => break,
                Err(e) => return Err(e),
            };
            let map = |x: f32, y: f32| {
                (
                    (x - PAD as f32) / scale as f32 + tile.x as f32,
                    (y - PAD as f32) / scale as f32 + tile.y as f32,
                )
            };
            let mut added = Vec::new();
            // Codes of earlier tiles: painted over with the new ones, but no reason to look
            // again.
            let mut again: Vec<[u32; 4]> = Vec::new();
            // With a part hidden, bars are measured in the picture itself, without the codes
            // that are found: a code may be hidden in part.
            let whole = (hidden && !hits.is_empty()).then(|| {
                let mut whole = prep::pad(&image, iw, ih, PAD);
                for c in out.codes.iter().filter(|c| c.placed) {
                    if prep::touches(tile, &c.bounds) {
                        prep::paint(&mut whole, pw, ph, cover_box(c.bounds));
                    }
                }
                whole
            });
            let seen = whole.as_ref().unwrap_or(&padded);
            for mut hit in hits {
                if hit.symbology == Symbology::Code39
                    && let Some(ends) = prep::code39_ends(&padded, pw, ph, &hit.points)
                {
                    if let Some(b) = prep::bars_box(&padded, pw, ph, &ends)
                        && let Some(&(x, y)) = hit.points.last()
                    {
                        let (x, y) = (x as i64, y as i64);
                        let b = b.map(i64::from);
                        beside.push([
                            b[0].min(x) - FRINGE,
                            b[1].min(y) - FRINGE,
                            b[2].max(x) + FRINGE,
                            b[3].max(y) + FRINGE,
                        ]);
                    }
                    hit.points = ends;
                }
                let lean = if hit.symbology == Symbology::Code39 {
                    prep::LEAN39
                } else {
                    0.0
                };
                if !hit.symbology.two_d() && !prep::bars_hold(&padded, pw, ph, &hit.points, lean) {
                    continue;
                }
                let tile_box = [tile.x, tile.y, tile.x + tile.w, tile.y + tile.h];
                let Some(mut code) =
                    read::code_of(&hit, &map, (w, h), tile_box, limits.max_payload)
                else {
                    continue;
                };
                // A linear code is boxed by its bars, not by the line it was read on.
                if !code.symbology.two_d()
                    && let Some(b) = prep::bars_box(seen, pw, ph, &hit.points)
                {
                    let (x0, y0) = map(b[0] as f32, b[1] as f32);
                    let (x1, y1) = map(b[2] as f32, b[3] as f32);
                    let clamp = |v: f32, max: u32| v.clamp(0.0, max as f32).round() as u32;
                    code.bounds = [clamp(x0, w), clamp(y0, h), clamp(x1, w), clamp(y1, h)];
                }
                // An earlier tile can hold only some rows of a linear code: its box grows with
                // what this one sees, or a third tile takes the rest for another code.
                if !code.symbology.two_d()
                    && let Some(c) = out.codes[..known].iter_mut().find(|c| prep::same(c, &code))
                {
                    let (a, b) = (c.bounds, code.bounds);
                    c.bounds = [
                        a[0].min(b[0]),
                        a[1].min(b[1]),
                        a[2].max(b[2]),
                        a[3].max(b[3]),
                    ];
                    again.push(code.bounds);
                    continue;
                }
                if out.codes.iter().chain(&cut).any(|c| prep::same(c, &code))
                    || (!code.symbology.two_d() && prep::inside_2d(&code, &out.codes))
                {
                    continue;
                }
                // The bars go on: a shorter number out of the middle of the code. It may read
                // whole once other codes are gone.
                if code.symbology == Symbology::Itf
                    && (prep::itf_goes_on(seen, pw, ph, &hit.points)
                        || goes_on_past(picture, tile, attempt, &hit.points, &map))
                {
                    short.push(code.bounds);
                    cut.push(code);
                    continue;
                }
                // A linear code cut off at the edge of a part can read as a shorter one. The
                // next part holds it whole. It is painted over and not counted, and
                // one that comes back does not keep the rounds going.
                if pass != Pass::Layout
                    && !code.symbology.two_d()
                    && prep::at_a_cut(tile, (w, h), &code.bounds)
                {
                    added.push((code.bounds, code.placed));
                    cut.push(code);
                    continue;
                }
                if out.codes.len() >= limits.max_codes {
                    out.capped = true;
                    return Ok(End::Full);
                }
                new += 1;
                added.push((code.bounds, code.placed));
                out.codes.push(code);
            }
            if !added.is_empty() {
                left -= 1;
            } else if !short.is_empty() && short_rounds > 0 {
                // Only short reads are left: painted over too, so what they hide is found. This
                // is not one of the rounds.
                short_rounds -= 1;
                added.extend(short.drain(..).map(|b| (b, true)));
            } else {
                // Two ITF codes in a row hide each other: rxing takes the start of the first
                // and the end of the last. For one more look the picture is hidden from each
                // Code 39 to the wrong end rxing gives it, so that one of them may go. 0.2.1
                // took that for the box of the code and found the other one.
                beside.retain(|b| prep::marks_in(&padded, pw, ph, *b));
                if beside.is_empty() {
                    break;
                }
                for b in beside.drain(..) {
                    prep::paint(&mut padded, pw, ph, b);
                }
                hidden = true;
                left -= 1;
            }
            // Paint over what was found and look again. The box of a code without a place is
            // the whole tile: painting it would hide every other code.
            let placed = added.into_iter().filter(|a| a.1).map(|a| a.0);
            for b in placed.chain(again) {
                prep::paint(&mut padded, pw, ph, cover_box(b));
            }
        }
        if found_any && new == 0 {
            break;
        }
        found_any |= new > 0;
    }
    Ok(End::Read { long_doubled })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A decoder that gives a QR code and a Code 128 read across its middle, once.
    struct Fake(bool);

    impl Runner for Fake {
        fn run(&mut self, job: read::Job, _: Instant) -> Result<Vec<read::Hit>, Stop> {
            if self.0 || job.aztec_only {
                return Ok(Vec::new());
            }
            self.0 = true;
            let hit = |symbology, text: &str, points: Vec<(f32, f32)>| read::Hit {
                symbology,
                text: text.into(),
                bytes: None,
                points,
            };
            Ok(vec![
                hit(
                    Symbology::QrCode,
                    "https://example.org/q",
                    vec![(40.0, 40.0), (140.0, 40.0), (40.0, 140.0)],
                ),
                hit(Symbology::Code128, "123", vec![(50.0, 90.0), (130.0, 90.0)]),
            ])
        }
    }

    /// A decoder that finds a linear code in the whole strip and, in its parts, a matrix code
    /// close to it and a second linear code in that one. It stops after `calls` calls.
    struct Parts {
        calls: usize,
    }

    impl Runner for Parts {
        fn run(&mut self, job: read::Job, _: Instant) -> Result<Vec<read::Hit>, Stop> {
            let Some(left) = self.calls.checked_sub(1) else {
                return Err(Stop::Time(Scan::default()));
            };
            self.calls = left;
            Ok(if job.aztec_only {
                Vec::new()
            } else if job.width > RXING_SIDE {
                vec![hit(
                    Symbology::Code128,
                    "strip",
                    &[(50.0, 40.0), (130.0, 40.0)],
                )]
            } else {
                vec![
                    hit(Symbology::Code39, "part", &[(150.0, 40.0), (230.0, 40.0)]),
                    hit(
                        Symbology::QrCode,
                        "part",
                        &[(135.0, 20.0), (235.0, 20.0), (135.0, 70.0)],
                    ),
                ]
            })
        }
    }

    /// The parts of a long tile add codes and take none away, also when the time ends there.
    #[test]
    fn the_parts_of_a_long_tile_only_add() {
        let (w, h) = (MAX_SIDE + 1, 60);
        let gray: Vec<u8> = (0..w * h)
            .map(|i| i % w)
            // The bars of the two linear codes.
            .map(|x| (34..114).contains(&x) || (134..214).contains(&x))
            .zip(0u32..)
            .map(|(bars, i)| if bars && (i % w) / 4 % 2 == 0 { 0 } else { 255 })
            .collect();
        let picture = Picture {
            pixels: Pixels::Gray(&gray),
            width: w,
            height: h,
        };
        let kinds = |s: &Scan| s.codes.iter().map(|c| c.symbology).collect::<Vec<_>>();
        let mut calls = 0;
        let mut seen = Vec::new();
        let whole = loop {
            let mut runner = Parts { calls };
            match scan(&picture, &Limits::default(), &mut runner) {
                Ok(s) => break s,
                Err(Stop::Time(s)) => seen.push(kinds(&s)),
                Err(e) => panic!("{e:?}"),
            }
            calls += 1;
        };
        // The linear code in the matrix code is dropped, the one beside it is not.
        assert_eq!(kinds(&whole), [Symbology::Code128, Symbology::QrCode]);
        assert_eq!(seen[0], []);
        for s in &seen[1..] {
            assert_eq!(s[0], Symbology::Code128);
        }
        assert!(seen.iter().any(|s| s.len() > 1));
    }

    /// A decoder that answers by a function and notes the size of each picture it gets.
    struct Script<F> {
        answer: F,
        sizes: Vec<(u32, u32)>,
    }

    impl<F: FnMut(&read::Job) -> Result<Vec<read::Hit>, Stop>> Runner for Script<F> {
        fn run(&mut self, job: read::Job, _: Instant) -> Result<Vec<read::Hit>, Stop> {
            self.sizes.push((job.width, job.height));
            (self.answer)(&job)
        }
    }

    fn hit(symbology: Symbology, text: &str, points: &[(f32, f32)]) -> read::Hit {
        read::Hit {
            symbology,
            text: text.into(),
            bytes: None,
            points: points.to_vec(),
        }
    }

    /// Scans a white strip `w` pixels long with bars at `bars` by the answers of `answer`.
    fn script(
        (w, h): (u32, u32),
        bars: &[(u32, u32)],
        limits: &Limits,
        answer: impl FnMut(&read::Job) -> Result<Vec<read::Hit>, Stop>,
    ) -> (Result<Scan, Stop>, Vec<(u32, u32)>) {
        let gray: Vec<u8> = (0..w * h)
            .map(|i| i % w)
            .map(|x| {
                let bar = bars.iter().any(|b| (b.0..b.1).contains(&x)) && x / 4 % 2 == 0;
                if bar { 0 } else { 255 }
            })
            .collect();
        script_on(&gray, (w, h), limits, answer)
    }

    /// [`script`] with the gray pixels given.
    fn script_on(
        gray: &[u8],
        (w, h): (u32, u32),
        limits: &Limits,
        answer: impl FnMut(&read::Job) -> Result<Vec<read::Hit>, Stop>,
    ) -> (Result<Scan, Stop>, Vec<(u32, u32)>) {
        let picture = Picture {
            pixels: Pixels::Gray(gray),
            width: w,
            height: h,
        };
        let mut runner = Script {
            answer,
            sizes: Vec::new(),
        };
        let scan = scan(&picture, limits, &mut runner);
        (scan, runner.sizes)
    }

    /// The gray value at a place of the picture, for a tile that starts at its corner.
    fn seen(job: &read::Job, x: u32, y: u32) -> u8 {
        job.gray[((y + PAD) * job.width + x + PAD) as usize]
    }

    /// A stop inside the decoder is only passed over for a tile that is too long for it.
    #[test]
    fn a_failure_of_the_decoder_is_passed_over_only_for_a_too_long_tile() {
        let fails_over = |side: u32| {
            move |job: &read::Job| {
                if job.width > side {
                    Err(Stop::Internal)
                } else {
                    Ok(Vec::new())
                }
            }
        };
        let limits = Limits::default();
        assert!(
            script((MAX_SIDE + 1, 30), &[], &limits, fails_over(RXING_SIDE))
                .0
                .is_ok()
        );
        let (scan, _) = script((MAX_SIDE, 30), &[], &limits, fails_over(RXING_SIDE - 1));
        assert!(matches!(scan, Err(Stop::Internal)));
    }

    /// A tile that is too long when it is doubled is doubled in the layout as in 0.2.1, where a
    /// release build finds codes, and then in parts.
    #[test]
    fn a_long_tile_is_doubled_in_parts() {
        let doubled = |w: u32| {
            let (scan, sizes) = script((w, 30), &[(0, w)], &Limits::default(), |_| Ok(Vec::new()));
            scan.expect("a scan");
            let mut long: Vec<u32> = sizes
                .iter()
                .filter(|s| s.1 == 60 + 2 * PAD)
                .map(|s| s.0 - 2 * PAD)
                .collect();
            long.dedup();
            long
        };
        // Half of what rxing counts, less the paper around it.
        assert_eq!(MAX_DOUBLED, 16_367);
        assert_eq!(doubled(MAX_DOUBLED), [2 * MAX_DOUBLED]);
        assert_eq!(
            doubled(MAX_DOUBLED + 1),
            [2 * (MAX_DOUBLED + 1), 2 * MAX_DOUBLED]
        );
        assert_eq!(doubled(MAX_SIDE), [2 * MAX_SIDE, 2 * MAX_DOUBLED]);
        assert_eq!(doubled(MAX_SIDE + 1), [2 * (MAX_SIDE + 1), 2 * MAX_DOUBLED]);
    }

    /// The parts look for what the layout has not found: its codes are painted over, and there
    /// are as many rounds as there are codes.
    #[test]
    fn the_parts_of_a_long_tile_go_on_from_the_layout() {
        let many = 3 * ROUNDS;
        let mut round = 0;
        let mut shown = Vec::new();
        let size = (MAX_SIDE + 1, 30);
        let (scan, _) = script(size, &[(48, 88), (400, 408)], &Limits::default(), |job| {
            if job.width > RXING_SIDE {
                let points = [(66.0, 30.0), (100.0, 30.0)];
                return Ok(vec![hit(Symbology::Code128, "layout", &points)]);
            }
            if round == 0 {
                shown = vec![seen(job, 56, 10), seen(job, 400, 10)];
            }
            round += 1;
            let x = 600.0 * round as f32;
            Ok(if round <= many {
                let points = [(x, 20.0), (x + 20.0, 20.0), (x, 40.0)];
                vec![hit(Symbology::QrCode, "part", &points)]
            } else {
                Vec::new()
            })
        });
        assert_eq!(scan.expect("a scan").codes.len(), 1 + many);
        assert_eq!(shown, [255, 0]);
    }

    /// A quick scan makes its two attempts in the parts of a long tile too, and no others.
    #[test]
    fn a_quick_scan_stays_quick_in_the_parts() {
        let limits = Limits {
            quick: true,
            ..Limits::default()
        };
        let bars = [(0, MAX_SIDE + 1)];
        let (_, sizes) = script((MAX_SIDE + 1, 30), &bars, &limits, |_| Ok(Vec::new()));
        // Two for the tile and two for each of its two parts.
        assert_eq!(sizes.len(), 6);
    }

    /// A linear code at the cut end of a part is not taken; a matrix code there is, as it reads
    /// whole or not at all. The rounds go on to other codes,
    /// and end when it is all that is found.
    #[test]
    fn a_code_at_a_cut_does_not_end_the_rounds_nor_keep_them_going() {
        let end = (MAX_SIDE + PAD) as f32;
        let bars = [(0, 8), (MAX_SIDE - 80, MAX_SIDE)];
        let size = (MAX_SIDE + 1_000, 30);
        let (scan, sizes) = script(size, &bars, &Limits::default(), |job| {
            // Only the first part has the bar at the start of the strip.
            let first = (seen(job, 0, 10), seen(job, 4, 10)) == (0, 255);
            if job.width > RXING_SIDE || job.height != 30 + 2 * PAD || !first {
                return Ok(Vec::new());
            }
            // The other code shows only when the bars at the cut are gone.
            let mut hits = vec![hit(
                Symbology::Itf,
                "1234",
                &[(end - 80.0, 30.0), (end, 30.0)],
            )];
            if (MAX_SIDE - 80..MAX_SIDE).all(|x| seen(job, x, 10) == 255) {
                let points = [(end - 30.0, 20.0), (end - 4.0, 20.0), (end - 30.0, 40.0)];
                hits.push(hit(Symbology::QrCode, "whole", &points));
            }
            Ok(hits)
        });
        let found = scan.expect("a scan").codes;
        let kinds: Vec<Symbology> = found.iter().map(|c| c.symbology).collect();
        assert_eq!(kinds, [Symbology::QrCode], "{found:?}");
        assert!(sizes.len() < 30, "{}", sizes.len());
    }

    /// A scan that ends at the most codes says so when there are more, wherever they are.
    #[test]
    fn a_scan_that_is_full_says_whether_there_are_more_codes() {
        let limits = Limits {
            max_codes: 1,
            ..Limits::default()
        };
        let qr = |text: &str, x: f32| {
            hit(
                Symbology::QrCode,
                text,
                &[(x, 20.0), (x + 20.0, 20.0), (x, 40.0)],
            )
        };
        let run = |more: bool| {
            let size = (MAX_SIDE + 1, 30);
            script(size, &[(0, size.0)], &limits, move |job| {
                Ok(if job.width > RXING_SIDE {
                    vec![qr("strip", 300.0)]
                } else if more {
                    vec![qr("part", 900.0)]
                } else {
                    Vec::new()
                })
            })
            .0
            .expect("a scan")
        };
        // Two codes at once: nothing is looked at after that.
        let (_, sizes) = script((MAX_SIDE + 1, 30), &[], &limits, |_| {
            Ok(vec![qr("one", 300.0), qr("two", 900.0)])
        });
        assert_eq!(sizes.len(), 1);
        for more in [false, true] {
            let scan = run(more);
            assert_eq!((scan.codes.len(), scan.capped), (1, more));
        }
    }

    /// The box of a code without a place is the whole tile: it hides no pixel from the next
    /// round, nor from the search for Aztec finders.
    #[test]
    fn a_code_without_a_place_is_not_painted_over() {
        let mut round = 0;
        let mut second = None;
        let (scan, _) = script((200, 200), &[(0, 8)], &Limits::default(), |job| {
            round += 1;
            if round == 2 {
                second = Some(seen(job, 0, 100));
            }
            Ok(if round == 1 {
                vec![hit(Symbology::DataMatrix, "nowhere", &[])]
            } else {
                Vec::new()
            })
        });
        assert_eq!(scan.expect("a scan").codes.len(), 1);
        assert_eq!(second, Some(0));
    }

    /// rxing ends a Code 39 at the wrong place. What stands between the code and that place is
    /// hidden for one more look when nothing more is found, and only when something stands there.
    #[test]
    fn what_stands_beside_a_code_39_is_hidden_last() {
        // The bars of a Code 39 with the middle of its start pattern at 218, and others beside
        // it. rxing's wrong end is at 60. The decoder gives the Code 39, then nothing, and the
        // second code once the other bars are gone.
        let look = |other: (u32, u32)| {
            let mut calls = 0;
            let bars = [(200, 268), other];
            let (scan, _) = script((600, 60), &bars, &Limits::default(), |job| {
                if job.aztec_only || job.width != 600 + 2 * PAD || seen(job, 590, 30) < 128 {
                    return Ok(Vec::new());
                }
                calls += 1;
                let dark = |x: u32| seen(job, x, 30) < 128;
                let at = |x: u32| ((PAD + x) as f32, (PAD + 30) as f32);
                Ok(if dark(200) && !dark(204) {
                    vec![hit(Symbology::Code39, "39", &[at(218), at(60)])]
                } else if dark(other.0) {
                    Vec::new()
                } else {
                    let points = [(420.0, 20.0), (440.0, 20.0), (420.0, 40.0)];
                    vec![hit(Symbology::QrCode, "shown", &points)]
                })
            });
            (scan.expect("a scan").codes.len(), calls)
        };
        let (codes, near) = look((96, 140));
        assert_eq!(codes, 2);
        // Past the wrong end: not hidden, and no call for nothing.
        let (codes, far) = look((16, 52));
        assert_eq!(codes, 1);
        // The call that finds the code and the one after it.
        assert_eq!((far, near), (2, 4));
    }

    /// Stripes of four pixels in each box (left, top, right, bottom) of a picture.
    fn striped((w, h): (u32, u32), boxes: &[[u32; 4]]) -> Vec<u8> {
        (0..w * h)
            .map(|i| (i % w, i / w))
            .map(|(x, y)| {
                let inside = |b: &[u32; 4]| (b[0]..b[2]).contains(&x) && (b[1]..b[3]).contains(&y);
                boxes.iter().any(inside) && x / 4 % 2 == 0
            })
            .map(|dark| if dark { 0 } else { 255 })
            .collect()
    }

    /// Whether the picture of the job stands as it was given, not inverted and not doubled.
    fn plain(job: &read::Job, w: u32) -> bool {
        let corner = seen(job, 0, 0);
        !job.aztec_only && job.width == w + 2 * PAD && corner > 128
    }

    /// While a part of the picture is hidden, a code is measured in the picture itself: it is
    /// boxed whole, and a number whose bars go on under the hidden part is not given.
    #[test]
    fn a_code_beside_a_hidden_part_is_measured_whole() {
        let size = (600, 120);
        // An ITF code and a lower Code 39 whose wrong end is at 200: the part between is hidden.
        let gray = striped(size, &[[96, 20, 300, 100], [400, 40, 468, 60]]);
        let look = |line: [(f32, f32); 2]| {
            let (scan, _) = script_on(&gray, size, &Limits::default(), |job| {
                if !plain(job, 600) {
                    return Ok(Vec::new());
                }
                let at = |(x, y): (f32, f32)| (x + PAD as f32, y + PAD as f32);
                Ok(if seen(job, 400, 50) < 128 {
                    let line = [at((418.0, 50.0)), at((200.0, 50.0))];
                    vec![hit(Symbology::Code39, "39", &line)]
                } else if seen(job, 248, 50) < 128 {
                    Vec::new()
                } else {
                    vec![hit(Symbology::Itf, "2 of 5", &line.map(at))]
                })
            });
            let codes = scan.expect("a scan").codes;
            let itf = codes.iter().find(|c| c.symbology == Symbology::Itf);
            itf.map(|c| c.bounds)
        };
        let b = look([(97.0, 30.0), (290.0, 30.0)]).expect("the ITF code");
        assert!(b[1] <= 21 && b[3] >= 99, "{b:?}");
        assert_eq!(look([(113.0, 50.0), (190.0, 50.0)]), None);
    }

    /// A short ITF read is painted over when nothing else is left, also when it was seen in a
    /// round that gave another code.
    #[test]
    fn a_short_read_is_painted_over_last() {
        for with_other in [false, true] {
            let size = (900, 60);
            let gray = striped(size, &[[200, 0, 400, 60], [600, 0, 700, 60]]);
            let (scan, _) = script_on(&gray, size, &Limits::default(), |job| {
                if !plain(job, 900) {
                    return Ok(Vec::new());
                }
                let at = |x: f32| (x + PAD as f32, 30.0 + PAD as f32);
                let short = hit(Symbology::Itf, "12", &[at(260.0), at(330.0)]);
                let other = hit(Symbology::Code128, "other", &[at(601.0), at(698.0)]);
                let points = [(800.0, 30.0), (820.0, 30.0), (800.0, 50.0)];
                Ok(match (seen(job, 296, 30) < 128, seen(job, 600, 30) < 128) {
                    (true, true) if with_other => vec![short, other],
                    (true, _) => vec![short],
                    (false, _) => vec![hit(Symbology::QrCode, "shown", &points)],
                })
            });
            let codes = scan.expect("a scan").codes;
            let texts: Vec<_> = codes.iter().map(|c| c.payload.clone()).collect();
            let text = |t: &str| Payload::Text(t.into());
            let want = [text("other"), text("shown")];
            assert_eq!(texts, want[usize::from(!with_other)..]);
        }
    }

    /// A code of an earlier tile is painted over in a later one too, with the first new code.
    #[test]
    fn a_code_of_an_earlier_tile_hides_nothing_in_the_next() {
        let size = (700, 1_400);
        // `a` in the first two tiles, `b` not in the first, and a mark that stands by `a`.
        let gray = striped(
            size,
            &[
                [96, 360, 200, 460],
                [296, 800, 400, 900],
                [600, 360, 604, 460],
            ],
        );
        let limits = Limits {
            tile_pixels: 490_000,
            ..Limits::default()
        };
        let mut b_seen = false;
        let (scan, _) = script_on(&gray, size, &limits, |job| {
            if !plain(job, 700) {
                return Ok(Vec::new());
            }
            // The middle of the dark rows of a column.
            let row = |x: u32| {
                let rows: Vec<u32> = (0..job.height - 2 * PAD)
                    .filter(|&y| seen(job, x, y) < 128)
                    .collect();
                rows.get(rows.len() / 2).map(|&y| y as f32)
            };
            let at = |x: f32, y: f32| (x + PAD as f32, y + PAD as f32);
            let line =
                |t: &str, x: f32, y: f32| hit(Symbology::Code128, t, &[at(x, y), at(x + 100.0, y)]);
            let (a, b) = (row(96), row(296));
            if a.is_none() && b.is_none() && b_seen && row(600).is_some() {
                let points = [at(500.0, 20.0), at(520.0, 20.0), at(500.0, 40.0)];
                return Ok(vec![hit(Symbology::QrCode, "shown", &points)]);
            }
            b_seen |= b.is_some();
            let a = a.map(|y| line("a", 97.0, y));
            Ok(a.into_iter()
                .chain(b.map(|y| line("b", 297.0, y)))
                .collect())
        });
        let codes = scan.expect("a scan").codes;
        let shown = |c: &Code| c.payload == Payload::Text("shown".into());
        assert!(codes.iter().any(shown), "{codes:?}");
    }

    /// A code without a place leaves an Aztec finder in the pixels its window is cut from.
    #[test]
    fn a_code_without_a_place_hides_no_aztec_finder() {
        let side = 200u32;
        // The finder: squares in each other around module 15 of modules four pixels wide.
        let gray: Vec<u8> = (0..side * side)
            .map(|i| (i % side / 4).abs_diff(15).max((i / side / 4).abs_diff(15)))
            .map(|ring| if ring <= 4 && ring % 2 == 0 { 0 } else { 255 })
            .collect();
        let picture = Picture {
            pixels: Pixels::Gray(&gray),
            width: side,
            height: side,
        };
        let mut windows = 0;
        let mut runner = Script {
            answer: |job: &read::Job| {
                windows += usize::from(job.aztec_only);
                Ok(if job.aztec_only {
                    Vec::new()
                } else {
                    vec![hit(Symbology::DataMatrix, "nowhere", &[])]
                })
            },
            sizes: Vec::new(),
        };
        let scan = scan(&picture, &Limits::default(), &mut runner).expect("a scan");
        assert_eq!(scan.codes.len(), 1);
        assert!(windows > 0);
    }

    /// A decoder whose calls take one second each on a clock of its own. A strip gives a code of
    /// its own in the layout and one in each part; other pictures give one code.
    struct Clocked {
        now: Instant,
        calls: u32,
        /// The caller stops before this call.
        cancel_at: u32,
        /// The answer to every call for a part.
        parts: Result<(), Stop>,
    }

    const CALL: Duration = Duration::from_secs(1);

    impl Clocked {
        fn new() -> Clocked {
            Clocked {
                now: Instant::now(),
                calls: 0,
                cancel_at: u32::MAX,
                parts: Ok(()),
            }
        }
    }

    impl Runner for Clocked {
        fn run(&mut self, job: read::Job, deadline: Instant) -> Result<Vec<read::Hit>, Stop> {
            if self.now >= deadline || self.calls >= self.cancel_at {
                return Err(Stop::Time(Scan::default()));
            }
            self.calls += 1;
            self.now += CALL;
            let layout = job.width > RXING_SIDE;
            if !layout {
                self.parts.clone()?;
            }
            let text = if layout { "layout" } else { "part" };
            let x = if layout { 300.0 } else { 900.0 };
            let points = [(x, 20.0), (x + 20.0, 20.0), (x, 40.0)];
            Ok(vec![hit(Symbology::QrCode, text, &points)])
        }

        fn now(&self) -> Instant {
            self.now
        }
    }

    /// Scans a strip a pixel too long, with bars all over it.
    fn clocked(runner: &mut Clocked, limits: &Limits) -> Result<Scan, Stop> {
        let (w, h) = (MAX_SIDE + 1, 30);
        let gray: Vec<u8> = (0..w * h)
            .map(|i| if (i % w) / 4 % 2 == 0 { 0 } else { 255 })
            .collect();
        let picture = Picture {
            pixels: Pixels::Gray(&gray),
            width: w,
            height: h,
        };
        scan(&picture, limits, runner)
    }

    /// The parts have their own time: the layout ends at the same call with any time for them,
    /// and what they took is told apart. Counted calls stand for the time.
    #[test]
    fn the_parts_take_no_time_from_the_layout() {
        let limits = |time: u32, parts: u32| Limits {
            time: CALL * time,
            parts_time: CALL * parts,
            ..Limits::default()
        };
        let texts =
            |s: &Scan| -> Vec<Payload> { s.codes.iter().map(|c| c.payload.clone()).collect() };
        let text = |t: &str| Payload::Text(t.into());
        // Without time for the parts.
        let mut alone = Clocked::new();
        let whole = clocked(&mut alone, &limits(100, 0)).expect("a scan");
        assert_eq!(texts(&whole), [text("layout")]);
        assert_eq!(
            (whole.parts_left_out, whole.parts_time),
            (true, Duration::ZERO)
        );
        let layout = alone.calls;
        assert!(layout > 1, "{layout}");
        for parts in [1, 2, 3, 100] {
            // Just the time the layout needs: the parts do not need any of it.
            let mut runner = Clocked::new();
            let scan = clocked(&mut runner, &limits(layout, parts)).expect("a scan");
            let used = runner.calls - layout;
            assert!((1..=parts).contains(&used), "{used} of {parts}");
            assert_eq!(texts(&scan), [text("layout"), text("part")]);
            assert_eq!(scan.parts_time, CALL * used);
            assert_eq!(scan.parts_left_out, parts < 100);
            // A call less: the layout is cut at the same call, and there are no parts.
            let mut runner = Clocked::new();
            let Err(Stop::Time(scan)) = clocked(&mut runner, &limits(layout - 1, parts)) else {
                panic!("not cut");
            };
            assert_eq!(runner.calls, layout - 1);
            assert_eq!(
                (scan.parts_left_out, scan.parts_time),
                (false, Duration::ZERO)
            );
        }
    }

    /// An error of the decoder in a part costs no code of the layout; a stop of the caller there
    /// is a stop of the scan.
    #[test]
    fn a_part_that_fails_leaves_the_layout_as_it_is() {
        let limits = Limits {
            time: CALL * 100,
            parts_time: CALL * 100,
            ..Limits::default()
        };
        let mut runner = Clocked {
            parts: Err(Stop::Internal),
            ..Clocked::new()
        };
        let scan = clocked(&mut runner, &limits).expect("a scan");
        assert_eq!((scan.codes.len(), scan.parts_left_out), (1, true));
        let layout = runner.calls - 1;
        let mut runner = Clocked {
            cancel_at: layout + 1,
            ..Clocked::new()
        };
        let Err(Stop::Time(scan)) = clocked(&mut runner, &limits) else {
            panic!("not stopped");
        };
        assert_eq!((scan.codes.len(), scan.parts_left_out), (2, false));
        assert_eq!(scan.parts_time, CALL);
    }

    /// A part is read only when something is left in it: not a blank one, and not one whose
    /// codes are all found. What is not due is not missed either.
    #[test]
    fn a_part_with_nothing_left_costs_no_call() {
        let size = (MAX_SIDE + 1, 30);
        let none = Limits {
            parts_time: Duration::ZERO,
            ..Limits::default()
        };
        let strip = |bars: &[(u32, u32)], limits: &Limits| {
            let mut parts = 0;
            let (scan, _) = script(size, bars, limits, |job| {
                Ok(if job.width > RXING_SIDE {
                    vec![hit(
                        Symbology::Code128,
                        "found",
                        &[(66.0, 30.0), (100.0, 30.0)],
                    )]
                } else {
                    parts += 1;
                    Vec::new()
                })
            });
            (scan.expect("a scan").parts_left_out, parts)
        };
        // Blank, with one code that is found, and with bars beside it.
        assert_eq!(strip(&[], &none), (false, 0));
        assert_eq!(strip(&[(48, 88)], &none), (false, 0));
        assert_eq!(strip(&[(48, 88)], &Limits::default()), (false, 0));
        let (left_out, parts) = strip(&[(48, 88), (400, 408)], &Limits::default());
        assert!(!left_out && parts > 0, "{left_out} {parts}");
    }

    /// A linear code found before the matrix code around it, in a whole scan, in one that is
    /// full and in one that is out of time.
    #[test]
    fn a_linear_hit_before_its_matrix_code_is_dropped() {
        for (max_codes, calls) in [(64, 99), (2, 99), (64, 1)] {
            let limits = Limits {
                max_codes,
                ..Limits::default()
            };
            let mut call = 0;
            let (scan, _) = script((300, 140), &[(48, 132)], &limits, |job| {
                call += 1;
                if call > calls {
                    return Err(Stop::Time(Scan::default()));
                }
                Ok(if job.aztec_only {
                    Vec::new()
                } else {
                    let qr = |text: &str, x: f32| {
                        let points = [(x, 40.0), (x + 100.0, 40.0), (x, 140.0)];
                        hit(Symbology::QrCode, text, &points)
                    };
                    let line = [(66.0, 90.0), (140.0, 90.0)];
                    vec![
                        hit(Symbology::Code128, "123", &line),
                        qr("around", 50.0),
                        qr("beside", 190.0),
                    ]
                })
            });
            let found = match scan {
                Ok(scan) | Err(Stop::Time(scan)) => scan.codes,
                Err(e) => panic!("{e:?}"),
            };
            assert!(!found.is_empty());
            assert!(found.iter().all(|c| c.symbology.two_d()), "{found:?}");
        }
    }

    #[test]
    fn a_linear_hit_inside_a_matrix_code_is_dropped() {
        // A white picture: the bars check would drop the fake linear hit anyway, so the
        // pixels show a bar pattern, no larger than the matrix code.
        let (w, h) = (200u32, 200u32);
        let gray: Vec<u8> = (0..w * h)
            .map(|i| (i % w, i / w))
            .map(|(x, y)| [x, y].iter().all(|v| (24..124).contains(v)) && x / 4 % 2 == 0)
            .map(|dark| if dark { 0 } else { 255 })
            .collect();
        let pic = Picture {
            pixels: Pixels::Gray(&gray),
            width: w,
            height: h,
        };
        let scan = scan(&pic, &Limits::default(), &mut Fake(false)).expect("scan");
        let kinds: Vec<Symbology> = scan.codes.iter().map(|c| c.symbology).collect();
        assert_eq!(kinds, [Symbology::QrCode]);
    }
}
