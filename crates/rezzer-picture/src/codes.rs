// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The barcode scan of one picture: a PNG, a JPEG, the first frame of a GIF, a WebP or a BMP is
//! decoded to 8-bit gray and read with the `barcodes` crate; any other kind is not scanned.
//!
//! Before any pixel buffer is allocated, from the picture's own header and segments:
//!
//! - The pixel count is checked against [`barcodes::Limits::max_pixels`]
//! - The memory the decode and the scan need is estimated and checked against the room (a
//!   quarter of the read's memory limit, as the PDF reader takes; see [`limits_for`])
//! - The gray pixels are offered to the caller, who may count them against a limit of its own
//! - The data floor: a picture's compressed data cannot be smaller than its format allows
//!   for its size ([`PNG_MAX_EXPANSION`], [`jpeg_floor`] and, for the other kinds, the module
//!   `formats`, which also says which kinds have no such floor). A file of 150 bytes that says
//!   10,000 by 10,000 pixels is damaged, never decoded into a made-up picture
//!
//! Then the decode never reads more pixels than the header gives. A PNG's gray buffer grows
//! with the rows that arrive. Every JPEG is decoded non-strict: data cut short is filled with
//! gray, which cannot make a wrong code, and a JPEG without its end marker is scanned and
//! named as maybe cut ([`Scanned::may_be_cut`]). Extra data
//! past what the header gives is left unread, as the PNG decoder (like libpng) and browsers
//! do. A transparent pixel is read on white, as a browser shows it on a white page.
//!
//! The work is counted in steps of [`BYTES_PER_STEP`] bytes of input and of samples converted;
//! the decoder's own calls count in [`barcodes::work_steps`]. [`ScanClock`] is the scan time of
//! a whole read.

use std::io::Cursor;
use std::panic::AssertUnwindSafe;
use std::time::{Duration, Instant};

use rezzer_model::Barcode;

use crate::formats;

/// How many bytes count as one step of work for decoding and converting, as in the assets.
pub(crate) const BYTES_PER_STEP: u64 = 64;

/// The most bytes deflate can give for one byte of its stream (RFC 1951). Reason: the longest
/// match is 258 bytes (3.2.5, length code 285, no extra bits), and a Huffman code is at least
/// one bit long (3.2.2), so a length and distance pair with no extra bits takes at least two
/// bits: 258 bytes from 2 bits is 1032 bytes a byte. No other code gives more per bit. So a
/// PNG's image data (its zlib stream, which also carries a header and a checksum) holds at
/// least its raw size / 1032 bytes.
pub const PNG_MAX_EXPANSION: u64 = 1032;

/// Bytes of memory rxing and the tile copies take for one pixel of a tile while a tile is
/// read. Reason: rxing takes about 30 bytes a pixel; the PDF reader counts 48 with the tile
/// copies and attempts, and the same figure keeps one estimate for both readers.
const BYTES_PER_TILE_PIXEL: u64 = 48;

/// The share of the read's memory limit the scan of one picture may use: a quarter, as the
/// PDF reader's scans take. Reason: the page's blocks, the other assets and their blobs are
/// held at the same time.
const ROOM_SHARE: u64 = 4;

/// The largest tile the scan reads at once, and the smallest: the `barcodes` default, and a
/// tile of 100 by 100 so a small room still reads codes of a usual size.
const MAX_TILE_PIXELS: u64 = 4_000_000;
const MIN_TILE_PIXELS: u64 = 10_000;

/// The time one picture's scan may take at most, as in the PDF reader.
const PER_PICTURE: Duration = Duration::from_secs(10);

/// Why a picture was not scanned for codes, or not to the end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanStop {
    /// A kind of picture that is not scanned (`AVIF`, `SVG`, `lossless JPEG`): its name.
    NotScanned(&'static str),
    /// The header gives more pixels than the scan may take.
    TooLarge { pixels: u64, max: u64 },
    /// Decoding and scanning the picture needs about `need` bytes, more than the `room`.
    OverRoom { need: u64, room: u64 },
    /// The caller's limit on unpacked bytes does not leave room for the gray pixels.
    OverUnpacked,
    /// The size of the picture is not readable, or its pixels do not match it.
    BadSize,
    /// The picture does not decode: its data is damaged, cut short or less than its size
    /// needs.
    Damaged,
    /// The decoder's own memory limit stopped it.
    DecoderLimit,
    /// The scan reached its time limit; the codes found until then are kept.
    Time,
    /// The decoder or the barcode reader stopped with an internal error.
    Internal,
    /// The read was cancelled while the picture was scanned; the codes read until then are
    /// kept.
    CancelledDuring,
    /// The read stopped before this picture was scanned, or while it was: `cancelled`,
    /// `time` (the read's time limit) or `scan time` (the time of all scans of the read).
    Stopped(&'static str),
}

/// Decodes the JPEG `bytes` with `decode`. When the file has no end marker (`ends` false)
/// and the decoder ran out of data (it errs on a scan whose last bits sit right before where
/// the marker would be), it decodes once more on a copy with the end marker after it, as a
/// whole file has it. The copy and the second decode are counted as work.
fn decode_closing<T>(
    bytes: &[u8],
    ends: bool,
    decode: impl Fn(&[u8]) -> Result<T, zune_jpeg::errors::DecodeErrors>,
) -> Result<T, zune_jpeg::errors::DecodeErrors> {
    match decode(bytes) {
        Err(zune_jpeg::errors::DecodeErrors::ExhaustedData) if !ends => {
            crate::work::add(bytes.len() as u64 / BYTES_PER_STEP);
            let mut closed = Vec::with_capacity(bytes.len() + 2);
            closed.extend_from_slice(bytes);
            closed.extend([0xff, 0xd9]);
            decode(&closed)
        }
        other => other,
    }
}

/// What the scan of one picture gave.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Scanned {
    pub codes: Vec<Barcode>,
    /// The share of the picture's width and of its height that `codes` cover (see
    /// [`code_cover`]).
    pub cover: [f32; 2],
    /// The picture holds more codes than [`barcodes::Limits::max_codes`]; the rest are not in
    /// `codes`.
    pub capped: bool,
    /// The `barcodes` crate gives no sign that a picture looks like a code it could not read,
    /// so this stays false; it is here so the asset takes what the scan reports.
    pub code_unread: bool,
    pub stop: Option<ScanStop>,
    /// Bytes of the gray buffer the decode held at its largest (0 when nothing was decoded).
    pub held: u64,
    /// The picture is animated: only its first frame was scanned.
    pub first_frame_only: bool,
    /// Only the first layer of a hierarchical JPEG was read, which may be a smaller version of
    /// the picture; `cover` is a share of that layer.
    pub one_layer_only: bool,
    /// The picture was decoded and scanned, but its data ends without its end marker, so it
    /// may be cut (a JPEG decoder fills missing data with gray).
    pub may_be_cut: bool,
    /// The picture is very long, and the time for reading it again in shorter parts was used up
    /// ([`ScanClock::parts`]): a code may be missing.
    pub parts_left_out: bool,
    /// What those parts took, for [`ScanClock::spent_on_parts`].
    pub parts_time: Duration,
}

impl Scanned {
    pub(crate) fn stopped(stop: ScanStop, held: u64) -> Scanned {
        Scanned {
            stop: Some(stop),
            held,
            ..Scanned::default()
        }
    }
}

/// The scan time of one read, as the PDF reader gives it: all scans together a quarter of
/// the read's time, ending an eighth of it before the read's end, and one picture's barcode
/// scan at most min(10 s, the read's time / 12), never more than the scan time left. The
/// picture's decode comes before its scan and is not part of that time; the data floor and
/// the memory room bound it.
///
/// A very long picture is read a second time in shorter parts. These have a time of their own
/// for the whole read, [`PARTS_SHARE`] of the read's time. What they take moves the end of the
/// scan time, so no picture has less time for its own scan than without them. The scan time
/// ends an eighth before the read does, which is more than the parts can take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanClock {
    max: Duration,
    until: Duration,
    per_picture: Duration,
    parts: Duration,
}

/// The parts of very long pictures get this share of the read's time: 5 s of 120 s. It is enough
/// for one or two strips of 65,535 pixels full of codes, and a third of the eighth that is left
/// after the scan time.
pub const PARTS_SHARE: u32 = 24;

impl ScanClock {
    /// The scan time of a read of `max` whose first scan starts at `elapsed`.
    pub fn new(max: Duration, elapsed: Duration) -> ScanClock {
        let left = max.saturating_sub(max / 8).saturating_sub(elapsed);
        ScanClock {
            max,
            until: elapsed + (max / 4).min(left),
            per_picture: PER_PICTURE.min(max / 12),
            parts: max / PARTS_SHARE,
        }
    }

    /// The time that is left for the parts of very long pictures.
    pub fn parts(&self) -> Duration {
        self.parts
    }

    /// Notes that the parts of a picture took `time`: it is taken from theirs and from no scan
    /// after it.
    pub fn spent_on_parts(&mut self, time: Duration) {
        self.parts = self.parts.saturating_sub(time);
        self.until = (self.until + time).min(self.max);
    }

    /// The time the next picture's scan may take at `elapsed`, or why no scan runs: `time`
    /// past the read's own limit, `scan time` once the scan time is used up.
    pub fn next(&self, elapsed: Duration) -> Result<Duration, &'static str> {
        if elapsed > self.max {
            Err("time")
        } else if elapsed >= self.until {
            Err("scan time")
        } else {
            Ok(self.per_picture.min(self.until - elapsed))
        }
    }
}

/// The scan limits and the memory room of one picture for a read whose memory limit is
/// `max_memory_bytes`: the room is a quarter of it, and the tiles are as large as the room
/// allows for rxing's bytes a tile pixel, as in the PDF reader.
pub fn limits_for(max_memory_bytes: u64) -> (barcodes::Limits, u64) {
    let room = max_memory_bytes / ROOM_SHARE;
    let limits = barcodes::Limits {
        tile_pixels: MAX_TILE_PIXELS
            .min(room / BYTES_PER_TILE_PIXEL)
            .max(MIN_TILE_PIXELS),
        ..barcodes::Limits::default()
    };
    (limits, room)
}

/// The name of a picture kind that has no decoder here, so it is not scanned for codes; `None`
/// for PNG, JPEG, GIF, WebP and BMP.
pub fn kind_not_scanned(mime: &str) -> Option<&'static str> {
    Some(match mime {
        "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "image/bmp" => return None,
        "image/avif" => "AVIF",
        "image/jxl" => "JPEG XL",
        "image/x-icon" => "ICO",
        "image/svg+xml" => "SVG",
        _ => "other",
    })
}

/// [`scan_with`] with the room of the default memory limit and no stop.
pub fn scan(bytes: &[u8], mime: &str, limits: &barcodes::Limits) -> Scanned {
    let room = rezzer_limits::Limits::default().max_memory_bytes / ROOM_SHARE;
    scan_with(bytes, mime, limits, room, &|| false)
}

/// Scans the picture `bytes` of type `mime` (as typed from the bytes) for codes within
/// `limits`, with `room` bytes for the decode and the scan. `stop` is asked before each
/// decoder call (a cancel): it ends the scan as `CancelledDuring` with the codes found.
/// Never panics: a panic of a decoder is an internal stop.
pub fn scan_with(
    bytes: &[u8],
    mime: &str,
    limits: &barcodes::Limits,
    room: u64,
    stop: &dyn Fn() -> bool,
) -> Scanned {
    scan_gated(
        bytes,
        mime,
        &Gate {
            limits,
            room,
            take: &|_| true,
        },
        stop,
    )
}

/// [`scan_with`] within `gate`.
pub(crate) fn scan_gated(
    bytes: &[u8],
    mime: &str,
    gate: &Gate<'_>,
    stop: &dyn Fn() -> bool,
) -> Scanned {
    if let Some(kind) = kind_not_scanned(mime) {
        return Scanned::stopped(ScanStop::NotScanned(kind), 0);
    }
    let mut held = 0u64;
    let started = Instant::now();
    let decoded = rezzer_limits::contain(AssertUnwindSafe(|| match mime {
        "image/png" => png_gray(bytes, gate, &mut held),
        "image/gif" => formats::gif_gray(bytes, gate, &mut held),
        "image/webp" => formats::webp_gray(bytes, gate, &mut held),
        "image/bmp" => formats::bmp_gray(bytes, gate, &mut held),
        _ => jpeg_gray(bytes, gate, &mut held),
    }));
    let picture = match decoded {
        Ok(Ok(p)) => p,
        Ok(Err(s)) => return Scanned::stopped(s, held),
        Err(_) => return Scanned::stopped(ScanStop::Internal, held),
    };
    let scan = barcodes::Picture {
        pixels: barcodes::Pixels::Gray(&picture.gray),
        width: picture.width,
        height: picture.height,
    };
    // The decode is outside the scan time. What it took is not there for the parts, so that they
    // end before the read does.
    let limits = barcodes::Limits {
        parts_time: gate.limits.parts_time.saturating_sub(started.elapsed()),
        ..*gate.limits
    };
    let read = rezzer_limits::contain(AssertUnwindSafe(|| {
        barcodes::decode_until(&scan, &limits, stop)
    }));
    let (found, s) = match read.unwrap_or(Err(barcodes::Stop::Internal)) {
        Ok(s) => (s, None),
        Err(e) => match code_stop(e, stop) {
            (Some(s), why) => (s, Some(why)),
            (None, why) => return Scanned::stopped(why, held),
        },
    };
    Scanned {
        codes: found.codes.iter().map(barcode).collect(),
        cover: code_cover(&found.codes, picture.width, picture.height),
        capped: found.capped,
        code_unread: false,
        stop: s,
        held,
        first_frame_only: picture.first_frame_only,
        one_layer_only: picture.one_layer_only,
        may_be_cut: picture.may_be_cut,
        parts_left_out: found.parts_left_out,
        parts_time: found.parts_time,
    }
}

/// What a stop of the barcode reader means here, with the codes read until then when it keeps
/// them.
fn code_stop(e: barcodes::Stop, stop: &dyn Fn() -> bool) -> (Option<barcodes::Scan>, ScanStop) {
    match e {
        barcodes::Stop::Time(s) if stop() => (Some(s), ScanStop::CancelledDuring),
        barcodes::Stop::Time(s) => (Some(s), ScanStop::Time),
        barcodes::Stop::TooLarge { pixels, max } => (None, ScanStop::TooLarge { pixels, max }),
        barcodes::Stop::BadSize => (None, ScanStop::BadSize),
        barcodes::Stop::Internal => (None, ScanStop::Internal),
    }
}

/// How much of a picture of `width` by `height` pixels `codes` take, as a share of its width and
/// one of its height, each from 0 to 1.
///
/// Each share counts the columns (or rows) that a code stands in, so the space between two codes
/// is not counted. The two shares multiplied are never more than the area of the boxes of the
/// codes: two small codes in opposite corners give two small shares. So both are high only when
/// codes fill the picture.
///
/// - The box of a QR code that is turned is about 20 % too large a side
/// - A code whose place the decoder does not give ([`barcodes::Code::placed`]) counts nothing.
///   With no other code both shares are 0, next to the code that was read
pub fn code_cover(codes: &[barcodes::Code], width: u32, height: u32) -> [f32; 2] {
    if width == 0 || height == 0 {
        return [0.0, 0.0];
    }
    let boxes: Vec<[u32; 4]> = codes
        .iter()
        .filter(|c| c.placed)
        .map(|c| {
            let [x0, y0, x1, y1] = c.bounds;
            [x0, y0, x1.min(width), y1.min(height)]
        })
        .filter(|b| b[0] < b[2] && b[1] < b[3])
        .collect();
    // The columns or rows that lie in at least one box.
    let taken = |low: usize, high: usize| {
        let mut spans: Vec<(u32, u32)> = boxes.iter().map(|b| (b[low], b[high])).collect();
        spans.sort_unstable();
        let (mut sum, mut end) = (0, 0);
        for (from, to) in spans {
            sum += to.saturating_sub(from.max(end));
            end = end.max(to);
        }
        f64::from(sum)
    };
    let (w, h) = (f64::from(width), f64::from(height));
    let (x, y) = (taken(0, 2) / w, taken(1, 3) / h);
    let area: f64 = boxes
        .iter()
        .map(|b| f64::from(b[2] - b[0]) * f64::from(b[3] - b[1]))
        .sum::<f64>()
        / (w * h);
    // Codes that lie apart both ways take less than the two shares say.
    let less = if x * y > area {
        (area / (x * y)).sqrt()
    } else {
        1.0
    };
    [(x * less) as f32, (y * less) as f32]
}

/// A picture decoded to gray.
pub(crate) struct Gray {
    pub(crate) gray: Vec<u8>,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) first_frame_only: bool,
    /// The first layer of a hierarchical JPEG.
    pub(crate) one_layer_only: bool,
    /// A JPEG without its end marker: its data may be cut short and filled with gray.
    pub(crate) may_be_cut: bool,
}

/// What a picture has to pass before a pixel of it is decoded.
pub(crate) struct Gate<'a> {
    pub(crate) limits: &'a barcodes::Limits,
    /// Bytes of memory for the decode and the scan.
    pub(crate) room: u64,
    /// Takes the bytes of the gray pixels against a limit of the caller; `false` refuses them.
    /// Asked last, so a picture that is refused for another reason takes nothing.
    pub(crate) take: &'a dyn Fn(u64) -> bool,
}

impl Gate<'_> {
    /// Lets a picture of `pixels` in whose decode needs `decode` bytes that are still held while
    /// it is scanned.
    fn admit(&self, decode: u64, pixels: u64) -> Result<(), ScanStop> {
        check_room(decode, pixels, self.limits, self.room)?;
        self.charge(pixels)
    }

    /// Lets a picture of `pixels` in whose decoder needs `decode` bytes and frees them before the
    /// scan, which holds the gray pixels only.
    pub(crate) fn admit_apart(&self, decode: u64, pixels: u64) -> Result<(), ScanStop> {
        check_room(pixels, pixels, self.limits, self.room)?;
        let need = decode.saturating_add(pixels);
        if need > self.room {
            return Err(ScanStop::OverRoom {
                need,
                room: self.room,
            });
        }
        self.charge(pixels)
    }

    fn charge(&self, pixels: u64) -> Result<(), ScanStop> {
        if (self.take)(pixels) {
            Ok(())
        } else {
            Err(ScanStop::OverUnpacked)
        }
    }
}

/// The model's code for `c`: its payload as text, else as base64, else only its size. It has no
/// place: a reader that knows the page the picture is on adds it.
pub fn barcode(c: &barcodes::Code) -> Barcode {
    let (text, base64) = match &c.payload {
        barcodes::Payload::Text(t) => (Some(t.clone()), None),
        barcodes::Payload::Bytes(b) => (None, Some(base64(b))),
        barcodes::Payload::TooLarge(_) => (None, None),
    };
    Barcode {
        symbology: c.symbology.name().to_string(),
        text,
        base64,
        bytes: c.bytes as u64,
        // The box is in points of a page, which the picture alone does not have.
        bounds: None,
        place: None,
    }
}

/// `bytes` in standard base64 with padding (RFC 4648 section 4). A payload is at most
/// [`barcodes::Limits::max_payload`] bytes, so this small writer keeps the crate's short list
/// of dependencies.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &b)| n | (u32::from(b) << (16 - 8 * i)));
        for k in 0..4 {
            if k <= chunk.len() {
                out.push(char::from(ALPHABET[(n >> (18 - 6 * k) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The stop for a picture of `w` by `h` pixels when it has no pixel or more than `max`.
pub(crate) fn check_size(w: u64, h: u64, max: u64) -> Result<(), ScanStop> {
    if w == 0 || h == 0 {
        return Err(ScanStop::Damaged);
    }
    let pixels = w.saturating_mul(h);
    if pixels > max {
        return Err(ScanStop::TooLarge { pixels, max });
    }
    Ok(())
}

/// The stop when decoding a picture of `pixels` that needs `decode` bytes, and scanning it in
/// tiles of `limits.tile_pixels`, needs more than `room`.
fn check_room(
    decode: u64,
    pixels: u64,
    limits: &barcodes::Limits,
    room: u64,
) -> Result<(), ScanStop> {
    let tile = pixels.min(limits.tile_pixels);
    let need = decode.saturating_add(tile.saturating_mul(BYTES_PER_TILE_PIXEL));
    if need > room {
        return Err(ScanStop::OverRoom { need, room });
    }
    Ok(())
}

/// The gray level on white of one pixel of 8-bit samples: gray, gray and alpha, RGB or RGBA.
pub(crate) fn gray_of(px: &[u8]) -> u8 {
    let (g, a) = match *px {
        [g] => (u32::from(g), 255),
        [g, a] => (u32::from(g), u32::from(a)),
        [r, g, b] => (luma(r, g, b), 255),
        [r, g, b, a] => (luma(r, g, b), u32::from(a)),
        _ => (255, 255),
    };
    // Over white: g * a + 255 * (255 - a), rounded.
    ((g * a + 255 * (255 - a) + 127) / 255) as u8
}

/// The ITU-R BT.601 luma of an RGB pixel (weights in 256ths).
fn luma(r: u8, g: u8, b: u8) -> u32 {
    (u32::from(r) * 77 + u32::from(g) * 150 + u32::from(b) * 29 + 128) >> 8
}

/// Writes the gray levels of the 8-bit samples `row` (`channels` a pixel) to `out`.
pub(crate) fn row_to_gray(row: &[u8], channels: usize, out: &mut [u8]) {
    for (o, px) in out.iter_mut().zip(row.chunks_exact(channels)) {
        *o = gray_of(px);
    }
}

/// What a PNG's chunks say before it is decoded.
struct PngFacts {
    width: u32,
    height: u32,
    /// Bits a pixel: bit depth times the channels of the color type.
    bits: u64,
    interlaced: bool,
    /// Bytes of image data (the `IDAT` chunks as far as the file holds them).
    data: u64,
    /// The frames an `acTL` chunk names.
    frames: u32,
}

/// Walks the chunks of a PNG by their lengths: the header, the image data and the animation
/// control. `None` when the header is missing or names an unknown color type.
fn png_facts(b: &[u8]) -> Option<PngFacts> {
    let u32_at = |i: usize| {
        b.get(i..i + 4)
            .map(|x| u32::from_be_bytes([x[0], x[1], x[2], x[3]]))
    };
    let mut at = 8usize;
    let mut facts: Option<PngFacts> = None;
    while let (Some(len), Some(name)) = (u32_at(at), b.get(at + 4..at + 8)) {
        crate::work::add(1);
        let body = at + 8;
        let len = len as usize;
        match name {
            b"IHDR" => {
                let h = b.get(body..body + 13)?;
                let channels = match h[9] {
                    0 | 3 => 1,
                    2 => 3,
                    4 => 2,
                    6 => 4,
                    _ => return None,
                };
                facts = Some(PngFacts {
                    width: u32_at(body)?,
                    height: u32_at(body + 4)?,
                    bits: u64::from(h[8]) * channels,
                    interlaced: h[12] == 1,
                    data: 0,
                    frames: 1,
                });
            }
            b"IDAT" => {
                let held = b.len().saturating_sub(body).min(len) as u64;
                if let Some(f) = facts.as_mut() {
                    f.data = f.data.saturating_add(held);
                }
            }
            b"acTL" => {
                if let (Some(f), Some(n)) = (facts.as_mut(), u32_at(body)) {
                    f.frames = n;
                }
            }
            b"IEND" => break,
            _ => {}
        }
        at = match body.checked_add(len).and_then(|e| e.checked_add(4)) {
            Some(n) => n,
            None => break,
        };
    }
    facts
}

/// A PNG decoded to gray: its first frame, row by row into a buffer of one byte a pixel that
/// grows with the rows (an interlaced picture fills a whole buffer pass by pass, allocated
/// once the data floor holds).
fn png_gray(bytes: &[u8], gate: &Gate<'_>, held: &mut u64) -> Result<Gray, ScanStop> {
    let f = png_facts(bytes).ok_or(ScanStop::Damaged)?;
    let (w, h) = (u64::from(f.width), u64::from(f.height));
    check_size(w, h, gate.limits.max_pixels)?;
    let pixels = w * h;
    // The floor before the room: a file too small for its frame is damaged, whatever its
    // decode would need.
    let raw = pixels.saturating_mul(f.bits).div_ceil(8);
    if f.data < raw.div_ceil(PNG_MAX_EXPANSION) {
        return Err(ScanStop::Damaged);
    }
    gate.admit(pixels, pixels)?;
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(png_stop)?;
    let (width, height) = reader.info().size();
    if (width, height) != (f.width, f.height) {
        return Err(ScanStop::Damaged);
    }
    let first_frame_only = reader
        .info()
        .animation_control()
        .is_some_and(|a| a.num_frames > 1);
    let channels = match reader.output_color_type() {
        (png::ColorType::Grayscale, png::BitDepth::Eight) => 1,
        (png::ColorType::GrayscaleAlpha, png::BitDepth::Eight) => 2,
        (png::ColorType::Rgb, png::BitDepth::Eight) => 3,
        (png::ColorType::Rgba, png::BitDepth::Eight) => 4,
        _ => return Err(ScanStop::Damaged),
    };
    crate::work::add(bytes.len() as u64 / BYTES_PER_STEP);
    let stride = width as usize;
    let total = stride * height as usize;
    let mut gray: Vec<u8> = if f.interlaced {
        vec![255u8; total]
    } else {
        Vec::new()
    };
    *held = gray.capacity() as u64;
    let mut line = Vec::new();
    while let Some(row) = reader.next_interlaced_row().map_err(png_stop)? {
        let samples = row.data();
        crate::work::add(samples.len() as u64 / BYTES_PER_STEP + 1);
        match row.interlace() {
            png::InterlaceInfo::Null(_) => {
                let start = gray.len();
                if start + stride > total {
                    return Err(ScanStop::Damaged);
                }
                // Doubles as a growing Vec does, but never past the picture.
                if gray.capacity() < start + stride {
                    let to = (2 * gray.capacity()).max(start + stride).min(total);
                    gray.reserve_exact(to - start);
                }
                gray.resize(start + stride, 255);
                *held = (*held).max(gray.capacity() as u64);
                row_to_gray(samples, channels, &mut gray[start..]);
            }
            png::InterlaceInfo::Adam7(info) => {
                line.clear();
                line.resize(samples.len() / channels, 255);
                row_to_gray(samples, channels, &mut line);
                png::expand_interlaced_row(&mut gray, stride, &line, info, 8);
            }
        }
    }
    if gray.len() != total {
        return Err(ScanStop::Damaged);
    }
    Ok(Gray {
        gray,
        width,
        height,
        first_frame_only,
        one_layer_only: false,
        may_be_cut: false,
    })
}

fn png_stop(e: png::DecodingError) -> ScanStop {
    match e {
        png::DecodingError::LimitsExceeded => ScanStop::DecoderLimit,
        _ => ScanStop::Damaged,
    }
}

/// What a JPEG's segments say before it is decoded.
struct JpegFacts {
    /// The frame is the first layer of a hierarchical JPEG (a DHP segment stands before it).
    one_layer: bool,
    /// The frame marker (`C0` baseline, `C1` extended, `C2` progressive and the others).
    sof: u8,
    precision: u8,
    width: u64,
    height: u64,
    /// The sampling factors of each component.
    sampling: Vec<(u8, u8)>,
    /// Components in the first scan. Fewer than the frame's means the decoder holds the
    /// coefficients of every block until the last scan.
    first_scan: usize,
    /// Entropy-coded bytes from the first start of scan to the first end marker: a stuffed
    /// `FF 00` is one byte; restart markers, marker segments between scans (headers of later
    /// scans, tables, comments) and everything after the end marker do not count.
    entropy: u64,
    /// An end marker ends the entropy data; without one the file may be cut.
    ends: bool,
}

/// Whether the decoder's own facts give `b` a size, for a picture whose header gives none: the
/// first layer of a hierarchical JPEG. GIF, WebP and BMP are decoded at the size of the header
/// only.
pub(crate) fn has_facts(b: &[u8], kind: pictureinfo::Kind) -> bool {
    match kind {
        pictureinfo::Kind::Jpeg => jpeg_facts(b).is_ok_and(|f| f.width > 0 && f.height > 0),
        pictureinfo::Kind::Png => png_facts(b).is_some_and(|f| f.width > 0 && f.height > 0),
        _ => false,
    }
}

/// Walks the segments of a JPEG by their lengths up to the first start of scan, so an
/// embedded thumbnail (a whole JPEG inside an `APP1` segment) is never taken for the
/// picture's own frame or scan. Damaged when no frame comes before the scan or a length runs
/// past the end.
fn jpeg_facts(b: &[u8]) -> Result<JpegFacts, ScanStop> {
    let mut at = 2usize;
    let mut frame: Option<JpegFacts> = None;
    let mut scan = None;
    let mut layers = false;
    // The walk that finds the size for the facts of the picture finds the frame here too. A
    // hierarchical JPEG (DHP) has no size there, since its first frame may be a smaller version
    // of the picture (ITU T.81, annex J). A code in that layer is right all the same, so it is
    // read here, and the result says that it is one layer.
    for s in pictureinfo::jpeg_segments(b) {
        let end = s.start + s.length;
        let body = b.get(s.start..end).ok_or(ScanStop::Damaged)?;
        crate::work::add(1 + s.start.saturating_sub(at) as u64 / BYTES_PER_STEP);
        at = end;
        match s.marker {
            0xde if frame.is_none() => layers = true,
            0xda => scan = Some((usize::from(*body.first().ok_or(ScanStop::Damaged)?), end)),
            // SOF0 to SOF15, without DHT (C4), JPG (C8) and DAC (CC). The first one counts.
            m @ 0xc0..=0xcf if !matches!(m, 0xc4 | 0xc8 | 0xcc) && frame.is_none() => {
                frame = Some(jpeg_frame(m, body).ok_or(ScanStop::Damaged)?);
            }
            _ => {}
        }
    }
    let (Some(mut f), Some((first_scan, start))) = (frame, scan) else {
        // Without a scan the walk may have looked at the rest for a marker.
        crate::work::add(b.len().saturating_sub(at) as u64 / BYTES_PER_STEP);
        return Err(ScanStop::Damaged);
    };
    f.first_scan = first_scan;
    f.one_layer = layers;
    let first_only = f.sof != 0xc2 && f.first_scan == f.sampling.len();
    let data = b.get(start..).ok_or(ScanStop::Damaged)?;
    (f.entropy, f.ends) = jpeg_entropy(data, first_only);
    Ok(f)
}

/// The fields of the frame header `body` behind the marker `sof`.
fn jpeg_frame(sof: u8, body: &[u8]) -> Option<JpegFacts> {
    let (&[precision, h0, h1, w0, w1, n], rest) = body.split_first_chunk()?;
    // The length must be that of its components, as in `pictureinfo`.
    let components = Some(rest).filter(|r| r.len() == 3 * usize::from(n))?;
    Some(JpegFacts {
        one_layer: false,
        sof,
        precision,
        width: u64::from(u16::from_be_bytes([w0, w1])),
        height: u64::from(u16::from_be_bytes([h0, h1])),
        sampling: components
            .chunks(3)
            .map(|c| (c[1] >> 4, c[1] & 0xf))
            .collect(),
        first_scan: 0,
        entropy: 0,
        ends: false,
    })
}

/// The entropy-coded bytes of `data` (from the first scan's data on), as `JpegFacts::entropy`
/// counts them, and whether an end marker ends them. With `first_only` the count ends at the
/// first marker after the first scan other than a restart: the decoder stops there for a
/// sequential frame whose first scan holds every component (T.81 gives such a frame no
/// second scan), so later data would not be decoded.
fn jpeg_entropy(data: &[u8], first_only: bool) -> (u64, bool) {
    crate::work::add(data.len() as u64 / BYTES_PER_STEP);
    let (mut at, mut entropy, mut counting) = (0usize, 0u64, true);
    while let Some(ff) = data
        .get(at..)
        .and_then(|r| r.iter().position(|&x| x == 0xff))
    {
        if counting {
            entropy += ff as u64;
        }
        at += ff;
        match data.get(at + 1) {
            // A lone FF at the end.
            None => return (entropy, false),
            Some(0x00) => {
                entropy += u64::from(counting);
                at += 2;
            }
            // Fill bytes before a marker.
            Some(0xff) => at += 1,
            // The restarts and TEM carry no length.
            Some(&m) if m == 0x01 || (0xd0..=0xd7).contains(&m) => at += 2,
            Some(0xd9) => return (entropy, true),
            Some(_) => {
                counting &= !first_only;
                let Some(len) = data.get(at + 2..at + 4) else {
                    return (entropy, false);
                };
                at += 2 + usize::from(u16::from_be_bytes([len[0], len[1]]));
            }
        }
    }
    if counting {
        entropy += data.len().saturating_sub(at) as u64;
    }
    (entropy, false)
}

/// The kind of a JPEG frame the decoder does not read, by its marker and precision.
fn jpeg_kind_not_read(sof: u8, precision: u8) -> Option<&'static str> {
    Some(match sof {
        0xc3 => "lossless JPEG",
        0xc5..=0xc7 => "hierarchical JPEG",
        0xc9..=0xcb | 0xcd..=0xcf => "arithmetic-coded JPEG",
        _ if precision != 8 => "12-bit JPEG",
        _ => return None,
    })
}

/// The blocks of each component of a frame (T.81 A.1.1: a component of sampling `(h, v)` is
/// `ceil(X * h / Hmax)` by `ceil(Y * v / Vmax)` samples, in blocks of 8 by 8), summed. `None`
/// for a sampling factor of 0.
fn jpeg_blocks(f: &JpegFacts) -> Option<u64> {
    let hmax = u64::from(f.sampling.iter().map(|s| s.0).max()?);
    let vmax = u64::from(f.sampling.iter().map(|s| s.1).max()?);
    if hmax == 0 || vmax == 0 {
        return None;
    }
    let mut sum = 0u64;
    for &(h, v) in &f.sampling {
        if h == 0 || v == 0 {
            return None;
        }
        let x = (f.width * u64::from(h)).div_ceil(hmax);
        let y = (f.height * u64::from(v)).div_ceil(vmax);
        sum = sum.saturating_add(x.div_ceil(8).saturating_mul(y.div_ceil(8)));
    }
    Some(sum)
}

/// The least entropy bytes a Huffman-coded JPEG of `blocks` blocks has: one bit a block.
/// Reason: T.81 (F.1.2.1 and G.1.2.1) codes each block's DC difference in a scan with a
/// Huffman code, and a code is one to 16 bits (the BITS list of a table, B.2.4.2), so the DC
/// scans of all components take at least one bit a block. Baseline adds an AC code a block,
/// and byte stuffing adds bytes, so the floor holds for every frame the decoder reads.
pub fn jpeg_floor(blocks: u64) -> u64 {
    blocks.div_ceil(8)
}

/// A JPEG decoded to gray: the luma of a YCbCr or gray picture as it is, other color spaces
/// (CMYK, YCCK) through RGB.
fn jpeg_gray(bytes: &[u8], gate: &Gate<'_>, held: &mut u64) -> Result<Gray, ScanStop> {
    use zune_jpeg::JpegDecoder;
    use zune_jpeg::zune_core::bytestream::ZCursor;
    use zune_jpeg::zune_core::colorspace::ColorSpace;
    use zune_jpeg::zune_core::options::DecoderOptions;

    let f = jpeg_facts(bytes)?;
    if let Some(kind) = jpeg_kind_not_read(f.sof, f.precision) {
        return Err(ScanStop::NotScanned(kind));
    }
    check_size(f.width, f.height, gate.limits.max_pixels)?;
    // The decoder's own size cap (16,384 a side by default) is lifted to what a JPEG can
    // hold: `max_pixels` and the room are the bounds.
    let options = DecoderOptions::default()
        .set_max_width(usize::from(u16::MAX))
        .set_max_height(usize::from(u16::MAX));
    let mut head = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    head.decode_headers().map_err(|_| ScanStop::Damaged)?;
    let (w, h) = head.dimensions().ok_or(ScanStop::Damaged)?;
    if (w as u64, h as u64) != (f.width, f.height) {
        return Err(ScanStop::Damaged);
    }
    let input = head.input_colorspace().ok_or(ScanStop::Damaged)?;
    let (out, channels) = match input {
        ColorSpace::YCbCr | ColorSpace::Luma => (ColorSpace::Luma, 1u64),
        _ => (ColorSpace::RGB, 3),
    };
    let blocks = jpeg_blocks(&f).ok_or(ScanStop::Damaged)?;
    let pixels = f.width * f.height;
    // The floor before the room: a file too small for its frame is damaged, whatever its
    // decode would need.
    if f.entropy < jpeg_floor(blocks) {
        return Err(ScanStop::Damaged);
    }
    // The output, a gray copy when it is RGB, and the coefficients of every block (64 of 2
    // bytes each), which the decoder holds whole for a progressive frame and for a frame
    // whose first scan does not hold every component.
    let mut decode = pixels * channels + if channels == 3 { pixels } else { 0 };
    if f.sof == 0xc2 || f.first_scan < f.sampling.len() {
        decode = decode.saturating_add(blocks.saturating_mul(128));
    }
    gate.admit(decode, pixels)?;
    // Not strict, with or without an end marker: strict decoding refuses real files and
    // stops no bomb. Data cut short is filled with gray, which cannot make a wrong code; the
    // floor and the room bound the work. A file without its end marker is named as maybe
    // cut (`Gray::may_be_cut`).
    let options = options.jpeg_set_out_colorspace(out);
    let (pixels_out, dims) = decode_closing(bytes, f.ends, |b| {
        crate::work::add(b.len() as u64 / BYTES_PER_STEP);
        let mut decoder = JpegDecoder::new_with_options(ZCursor::new(b), options);
        let out = decoder.decode()?;
        Ok((out, decoder.dimensions()))
    })
    .map_err(|_| ScanStop::Damaged)?;
    *held = pixels_out.capacity() as u64;
    if dims != Some((w, h)) || pixels_out.len() as u64 != pixels * channels {
        return Err(ScanStop::Damaged);
    }
    crate::work::add(pixels_out.len() as u64 / BYTES_PER_STEP);
    let gray = if channels == 1 {
        pixels_out
    } else {
        let mut g = vec![255u8; w * h];
        *held += g.capacity() as u64;
        row_to_gray(&pixels_out, 3, &mut g);
        g
    };
    Ok(Gray {
        gray,
        width: w as u32,
        height: h as u32,
        first_frame_only: false,
        one_layer_only: f.one_layer,
        may_be_cut: !f.ends,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each stop of the barcode reader keeps its own meaning, and its codes where it has any.
    #[test]
    fn stops_of_the_code_reader() {
        let scan = || barcodes::Scan::default();
        let map = |e, stopped: bool| {
            let (codes, why) = code_stop(e, &|| stopped);
            (codes.is_some(), why)
        };
        use barcodes::Stop;
        assert_eq!(map(Stop::Time(scan()), false), (true, ScanStop::Time));
        assert_eq!(
            map(Stop::Time(scan()), true),
            (true, ScanStop::CancelledDuring)
        );
        assert_eq!(
            map(Stop::TooLarge { pixels: 9, max: 8 }, false),
            (false, ScanStop::TooLarge { pixels: 9, max: 8 })
        );
        assert_eq!(map(Stop::BadSize, false), (false, ScanStop::BadSize));
        assert_eq!(map(Stop::Internal, false), (false, ScanStop::Internal));
    }

    #[test]
    fn cover_of_no_code_and_of_no_picture() {
        assert_eq!(code_cover(&[], 100, 100), [0.0, 0.0]);
        assert_eq!(code_cover(&[], 0, 0), [0.0, 0.0]);
    }

    /// The first frame header counts, with the length its components need.
    #[test]
    fn the_first_frame_header_counts() {
        let sof = |w: u8, more: u8| {
            let mut s = vec![0xff, 0xc0, 0, 11 + more, 8, 0, 8, 0, w, 1, 1, 0x11, 0];
            s.resize(s.len() + usize::from(more), 0);
            s
        };
        let scan = [0xff, 0xda, 0, 8, 1, 1, 0, 0, 63, 0];
        let file = |parts: &[&[u8]]| [&[0xff, 0xd8], &parts.concat()[..], &scan].concat();
        let two = file(&[&sof(16, 0), &sof(32, 0)]);
        assert_eq!(jpeg_facts(&two).ok().map(|f| f.width), Some(16));
        let long = file(&[&sof(16, 1)]);
        assert!(matches!(jpeg_facts(&long), Err(ScanStop::Damaged)));
        assert!(matches!(jpeg_facts(&file(&[])), Err(ScanStop::Damaged)));
    }

    /// A panic of a decoder is an internal error and not a damaged picture.
    #[test]
    fn a_panic_while_decoding_is_internal() {
        let bmp = {
            let mut b = b"BM".to_vec();
            b.resize(14, 0);
            b[10] = 54;
            for n in [40u32, 1, 1, 1 | 24 << 16, 0, 0, 0, 0, 0, 0] {
                b.extend(n.to_le_bytes());
            }
            b.extend([0; 4]);
            b
        };
        let gate = Gate {
            limits: &barcodes::Limits::default(),
            room: u64::MAX,
            take: &|_| panic!("a test"),
        };
        let s = scan_gated(&bmp, "image/bmp", &gate, &|| false);
        assert_eq!(s.stop, Some(ScanStop::Internal));
    }

    /// R4: a JPEG without its end marker whose data the decoder ran out of is decoded once
    /// more with an end marker after it; the second decode is counted as work. Other errors,
    /// and files that have their end marker, are not decoded again.
    #[test]
    fn exhausted_data_without_an_end_marker_is_decoded_once_more() {
        use zune_jpeg::errors::DecodeErrors;
        let calls = std::cell::Cell::new(0);
        let needs_marker = |b: &[u8]| {
            calls.set(calls.get() + 1);
            if b.ends_with(&[0xff, 0xd9]) {
                Ok(b.len())
            } else {
                Err(DecodeErrors::ExhaustedData)
            }
        };
        let bytes = vec![7u8; 640];
        let before = crate::work::work_steps().unwrap_or(0);
        assert_eq!(decode_closing(&bytes, false, needs_marker).ok(), Some(642));
        assert_eq!(calls.get(), 2);
        assert!(crate::work::work_steps().unwrap_or(10) - before >= 10);
        calls.set(0);
        assert!(decode_closing(&bytes, true, needs_marker).is_err());
        assert_eq!(calls.get(), 1);
        calls.set(0);
        let other = |_: &[u8]| -> Result<usize, DecodeErrors> {
            calls.set(calls.get() + 1);
            Err(DecodeErrors::FormatStatic("other"))
        };
        assert!(decode_closing(&bytes, false, other).is_err());
        assert_eq!(calls.get(), 1);
    }

    /// RFC 4648 section 10.
    #[test]
    fn base64_matches_the_rfc_vectors() {
        for (input, out) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(input.as_bytes()), out, "{input}");
        }
    }

    /// The deflate bound both ways: 1032 bytes of raw data can come from one byte; 1033
    /// cannot.
    #[test]
    fn png_floor_both_ways() {
        assert_eq!(1032u64.div_ceil(PNG_MAX_EXPANSION), 1);
        assert_eq!(1033u64.div_ceil(PNG_MAX_EXPANSION), 2);
    }

    /// One bit a block both ways: eight blocks fit one byte, nine need two.
    #[test]
    fn jpeg_floor_both_ways() {
        assert_eq!(jpeg_floor(8), 1);
        assert_eq!(jpeg_floor(9), 2);
    }

    /// The mapping of the decoder's errors: its own memory limit is a limit, the rest damage.
    #[test]
    fn png_errors_map_to_their_stop() {
        assert_eq!(
            png_stop(png::DecodingError::LimitsExceeded),
            ScanStop::DecoderLimit
        );
        assert_eq!(
            png_stop(png::DecodingError::IoError(
                std::io::ErrorKind::UnexpectedEof.into()
            )),
            ScanStop::Damaged
        );
    }

    /// The room both ways: a tile larger than the picture counts the picture's pixels.
    #[test]
    fn room_counts_the_decode_and_one_tile() {
        let limits = barcodes::Limits {
            tile_pixels: 100,
            ..barcodes::Limits::default()
        };
        let need = 1000 + 100 * BYTES_PER_TILE_PIXEL;
        assert_eq!(check_room(1000, 400, &limits, need), Ok(()));
        assert_eq!(
            check_room(1000, 400, &limits, need - 1),
            Err(ScanStop::OverRoom {
                need,
                room: need - 1
            })
        );
        assert_eq!(check_room(1000, 50, &limits, 1000 + 50 * 48), Ok(()));
    }

    /// The tiles follow the room as in the PDF reader.
    #[test]
    fn tiles_follow_the_room() {
        assert_eq!(limits_for(2 << 30).0.tile_pixels, MAX_TILE_PIXELS);
        assert_eq!(limits_for(2 << 30).1, 512 << 20);
        assert_eq!(limits_for(48 * 4 * 50_000).0.tile_pixels, 50_000);
        assert_eq!(limits_for(1 << 20).0.tile_pixels, MIN_TILE_PIXELS);
    }
}
