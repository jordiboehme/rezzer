// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! GIF (its first frame), WebP and BMP, decoded to gray through the `image` crate. A BMP of run
//! lengths is read here.
//!
//! The limits of `image` alone are not enough for bytes nobody trusts, so what a file states is
//! checked here first, from its own chunks. What its decoders (`image` 0.25.10, `gif` 0.14.2,
//! `image-webp` 0.2.5) allocate, from their source:
//!
//! - GIF: the canvas, the first frame as indexes and, when it does not fill the rows of the
//!   canvas, in RGBA, and the metadata before it. The
//!   canvas is the logical screen, also when the first frame is larger
//! - WebP: `max_alloc` is not used at all. A lossy picture is allocated at the size its `VP8 `
//!   chunk states before that is compared with the canvas, and each data partition at the size
//!   the file states before it is read. A lossless picture has up to 65,536 groups of prefix
//!   code tables, which can be several hundred times larger than their data. In a frame, the part
//!   behind an alpha plane is decoded as a lossy picture whatever its name is
//! - BMP: the canvas and one row
//!
//! So the size of every part that is decoded is read here, and all of the above counts in the
//! need that is checked against the room.

use std::io::Cursor;

use image::codecs::{bmp::BmpDecoder, gif::GifDecoder, webp::WebPDecoder};
use image::{ColorType, ImageDecoder, ImageError};
use pictureinfo::Kind;

use crate::codes::{BYTES_PER_STEP, Gate, Gray, ScanStop, check_size, gray_of, row_to_gray};
use crate::work;

/// The most pixels one byte of a GIF's image data can give, rounded up. Reason: a code of `w`
/// bits names one string of a table of at most `2^w` strings (GIF89a, appendix F), and a string
/// is at most as long as the table has entries, since each new one is an older one and one pixel
/// more. That is `2^w / w` pixels a bit, the most at the widest code of 12 bits: 4096 pixels
/// from 12 bits, 2730.7 a byte.
pub const GIF_MAX_EXPANSION: u64 = 2731;

/// The macroblocks (16 by 16 pixels) of a lossy WebP picture for which its data has at least one
/// byte. Reason: a key frame codes a luma and a chroma mode for each macroblock with fixed
/// probabilities (RFC 6386, 11.2 and 11.4). The likeliest first decision of the luma mode has a
/// probability of 145/256 and that of the chroma mode 142/256, about 0.8 bits each, so a
/// macroblock takes more than one bit.
pub const WEBP_MACROBLOCKS_PER_BYTE: u64 = 8;

/// Bytes of memory the prefix code tables of a lossless WebP picture take for one byte of its
/// data, at the most. Reason: the largest table for its data is a green code of 2048 symbols of
/// 11 bits each, which a file states in 66 bits (all lengths alike cost nothing). `image-webp`
/// makes a table of 2 KiB and a second one of 4 KiB of it. With four codes of one symbol, 4 bits
/// each, a group of 10.25 bytes takes these 6 KiB and 280 bytes for itself, up to 840 while the
/// list of the groups grows: 681 bytes a byte. Every other mix is under it. For files made to
/// take memory the bound is nearly tight (up to 650 were measured); for normal pictures it is 25
/// to 100 times too high. Only a parser of the group picture could tell the two apart.
const WEBP_TABLE_BYTES: u64 = 700;

/// The most bytes `image-webp` allocates for a partition of a lossy picture before it finds that
/// the data is not there: the size is a number of 24 bits.
const WEBP_PARTITION_BYTES: u64 = 1 << 24;

/// Memory of a decoder that does not grow with the picture: the string table of a GIF (4096
/// entries), a BMP's palette, the colour cache of a WebP (2048 colours, once for each of its
/// small pictures).
const FIXED_BYTES: u64 = 1 << 17;

/// The longest side of a BMP that `image` decodes.
const BMP_MAX_SIDE: u64 = 0xffff;

/// The size of the picture `b` from its header. No header, no decode.
fn size_of(b: &[u8], kind: Kind, gate: &Gate<'_>) -> Result<(u64, u64), ScanStop> {
    let h = pictureinfo::header(b, kind).ok_or(ScanStop::BadSize)?;
    check_size(h.width, h.height, gate.limits.max_pixels)?;
    Ok((h.width, h.height))
}

/// The pixels of `decoder`, whose picture must be `w` by `h`, as gray on white. With `solid`, a
/// picture that is transparent everywhere is read as if it had no transparency.
fn to_gray(
    mut decoder: impl ImageDecoder,
    (w, h): (u64, u64),
    gate: &Gate<'_>,
    held: &mut u64,
    solid: bool,
) -> Result<Gray, ScanStop> {
    let (width, height) = decoder.dimensions();
    if (u64::from(width), u64::from(height)) != (w, h) {
        return Err(ScanStop::Damaged);
    }
    let channels = match decoder.color_type() {
        ColorType::Rgb8 => 3,
        ColorType::Rgba8 => 4,
        _ => return Err(ScanStop::Damaged),
    };
    // A second bound next to the need checked before: the decoder's own.
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(width);
    limits.max_image_height = Some(height);
    limits.max_alloc = Some(gate.room);
    decoder.set_limits(limits).map_err(image_stop)?;
    let pixels = width as usize * height as usize;
    let mut out = vec![0u8; pixels * channels];
    *held = out.capacity() as u64;
    decoder.read_image(&mut out).map_err(image_stop)?;
    work::add(out.len() as u64 / BYTES_PER_STEP);
    if solid && channels == 4 {
        let (pixels, _) = out.as_chunks_mut::<4>();
        if pixels.iter().all(|px| px[3] == 0) {
            pixels.iter_mut().for_each(|px| px[3] = 255);
        }
    }
    let mut gray = vec![255u8; pixels];
    *held += gray.capacity() as u64;
    row_to_gray(&out, channels, &mut gray);
    Ok(Gray {
        gray,
        width,
        height,
        first_frame_only: false,
        one_layer_only: false,
        may_be_cut: false,
    })
}

fn image_stop(e: ImageError) -> ScanStop {
    match e {
        ImageError::Limits(_) => ScanStop::DecoderLimit,
        _ => ScanStop::Damaged,
    }
}

fn u16le(b: &[u8], at: usize) -> Option<u64> {
    let x = b.get(at..)?.first_chunk()?;
    Some(u64::from(u16::from_le_bytes(*x)))
}

fn u24le(b: &[u8], at: usize) -> Option<u64> {
    let [x, y, z] = *b.get(at..)?.first_chunk()?;
    Some(u64::from(u32::from_le_bytes([x, y, z, 0])))
}

fn u32le(b: &[u8], at: usize) -> Option<u64> {
    let x = b.get(at..)?.first_chunk()?;
    Some(u64::from(u32::from_le_bytes(*x)))
}

/// What the blocks of a GIF say before it is decoded.
#[derive(Default)]
struct GifFacts {
    /// Where the descriptor of the first frame stands, and where its data ends.
    start: usize,
    end: usize,
    /// The pixels of the first frame.
    pixels: u64,
    /// Its left and right edge and its lower one on the canvas.
    sides: (u64, u64),
    bottom: u64,
    /// Bytes of image data of the first frame, as far as the file holds them.
    data: u64,
    /// Another frame follows.
    more: bool,
}

/// Walks the data blocks from `at` to the empty one that ends them: where that one ends and the
/// bytes of the others, as far as the file holds them.
fn gif_data(b: &[u8], mut at: usize) -> (usize, u64) {
    let mut data = 0;
    while let Some(&n) = b.get(at) {
        work::add(1);
        at += 1;
        if n == 0 {
            break;
        }
        data += b.len().saturating_sub(at).min(usize::from(n)) as u64;
        at += usize::from(n);
    }
    (at.min(b.len()), data)
}

/// The bytes of the colour table that `flags` announces.
fn gif_table(flags: u8) -> usize {
    if flags & 0x80 != 0 {
        3 << ((flags & 7) + 1)
    } else {
        0
    }
}

/// Walks the blocks of a GIF up to its second frame. `None` when there is no whole descriptor
/// of a first one.
fn gif_facts(b: &[u8]) -> Option<GifFacts> {
    let mut at = 13 + gif_table(*b.get(10)?);
    let mut first: Option<GifFacts> = None;
    loop {
        work::add(1);
        match b.get(at) {
            Some(0x2c) => {
                if let Some(f) = &mut first {
                    f.more = true;
                    return first;
                }
                let (x, y) = (u16le(b, at + 1)?, u16le(b, at + 3)?);
                let (w, h) = (u16le(b, at + 5)?, u16le(b, at + 7)?);
                // The descriptor, its colour table and the first code size.
                let (end, data) = gif_data(b, at + 11 + gif_table(*b.get(at + 9)?));
                first = Some(GifFacts {
                    start: at,
                    end,
                    pixels: w * h,
                    sides: (x, x + w),
                    bottom: y + h,
                    data,
                    more: false,
                });
                at = end;
            }
            Some(0x21) => at = gif_data(b, at + 2).0,
            _ => return first,
        }
    }
}

/// The first frame of a GIF, on its canvas.
pub(crate) fn gif_gray(b: &[u8], gate: &Gate<'_>, held: &mut u64) -> Result<Gray, ScanStop> {
    let (w, h) = size_of(b, Kind::Gif, gate)?;
    let f = gif_facts(b).ok_or(ScanStop::Damaged)?;
    if f.data < f.pixels.div_ceil(GIF_MAX_EXPANSION) {
        return Err(ScanStop::Damaged);
    }
    // Browsers make the canvas as large as a larger first frame, and so does the header;
    // `image` cuts the frame to the screen, and a code with it. A copy of the first frame with
    // the larger screen in it is read then.
    let larger = (u16le(b, 6), u16le(b, 8)) != (Some(w), Some(h));
    let pixels = w * h;
    // A frame that fills the rows of its canvas is decoded right into it.
    let apart = f.sides != (0, w) || f.bottom > h;
    // The canvas, the frame's indexes, the frame in RGBA, the metadata before it (grown by
    // doubling) and the copy.
    let need = 4 * pixels
        + f.pixels
        + if apart { 4 * f.pixels } else { 0 }
        + 3 * f.start as u64
        + if larger { f.end as u64 } else { 0 }
        + FIXED_BYTES;
    gate.admit_apart(need, pixels)?;
    work::add(f.end as u64 / BYTES_PER_STEP);
    let copy = larger.then(|| {
        let mut c = b[..f.end].to_vec();
        c[6..8].copy_from_slice(&(w as u16).to_le_bytes());
        c[8..10].copy_from_slice(&(h as u16).to_le_bytes());
        c
    });
    let decoder = GifDecoder::new(Cursor::new(copy.as_deref().unwrap_or(b))).map_err(image_stop)?;
    let mut gray = to_gray(decoder, (w, h), gate, held, false)?;
    gray.first_frame_only = f.more;
    Ok(gray)
}

/// What the chunks of a WebP say before it is decoded.
#[derive(Default)]
struct WebpFacts {
    /// The animation flag of the extended header, and the frames.
    animated: bool,
    frames: u32,
    /// The size of the first frame of an animation.
    frame: Option<(u64, u64)>,
    /// The lossy pictures that may be decoded: the size each one states itself, the bytes it
    /// has, and whether it stands in the first frame.
    lossy: Vec<((u64, u64), u64, bool)>,
    /// Of the lossless pictures and the alpha planes that may be decoded: how many, and the
    /// bytes they have.
    lossless: u64,
    lossless_bytes: u64,
    /// Flags of the extended header for a chunk that is not there. The decoder refuses such a
    /// file; viewers show it.
    idle: u8,
}

/// Flags of the extended header of a WebP.
const WEBP_ANIMATED: u8 = 0x02;
const WEBP_XMP: u8 = 0x04;
const WEBP_EXIF: u8 = 0x08;
const WEBP_ALPHA: u8 = 0x10;

/// Where those flags stand: behind `RIFF`, the size, `WEBP`, `VP8X` and its size.
const WEBP_FLAGS_AT: usize = 20;

/// A chunk of a WebP: its name, where its body starts, the bytes of it that the file holds, and
/// where the next chunk starts.
fn webp_chunk(b: &[u8], at: usize) -> Option<([u8; 4], usize, u64, usize)> {
    work::add(1);
    let name = *b.get(at..)?.first_chunk()?;
    let size = usize::try_from(u32le(b, at + 4)?).ok()?;
    let body = at + 8;
    let held = b.len().saturating_sub(body).min(size) as u64;
    Some((
        name,
        body,
        held,
        body.checked_add(size)?.checked_add(size % 2)?,
    ))
}

impl WebpFacts {
    /// Takes in a chunk of picture data.
    fn take(&mut self, b: &[u8], name: [u8; 4], body: usize, held: u64, frame: bool) -> Option<()> {
        match &name {
            b"VP8 " => {
                let size = (u16le(b, body + 6)? & 0x3fff, u16le(b, body + 8)? & 0x3fff);
                self.lossy.push((size, held, frame));
            }
            b"VP8L" | b"ALPH" => {
                self.lossless += 1;
                self.lossless_bytes += held;
            }
            _ => {}
        }
        Some(())
    }
}

/// Walks the chunks of a WebP as the decoder does. `None` when a part that would be decoded has
/// no whole header or is not what the decoder takes it for.
fn webp_facts(b: &[u8]) -> Option<WebpFacts> {
    let mut f = WebpFacts::default();
    let (name, body, held, mut at) = webp_chunk(b, 12)?;
    if &name != b"VP8X" {
        f.take(b, name, body, held, false)?;
        return Some(f);
    }
    let flags = *b.get(body)?;
    f.animated = flags & WEBP_ANIMATED != 0;
    // The first chunk of each kind counts, up to the size the file states for itself. (The
    // decoder looks 10 bytes further, and so does this.)
    let end = at as u64 + u32le(b, 4)?.saturating_sub(12);
    let mut seen: Vec<[u8; 4]> = Vec::new();
    while (at as u64) < end
        && let Some((name, body, held, next)) = webp_chunk(b, at)
    {
        at = next;
        match &name {
            b"ANMF" => {
                f.frames = f.frames.saturating_add(1);
                if f.frames == 1 {
                    f.frame = Some((u24le(b, body + 6)? + 1, u24le(b, body + 9)? + 1));
                    f.frame_parts(b, body + 16, next)?;
                }
            }
            b"VP8 " | b"VP8L" | b"ALPH" | b"EXIF" | b"XMP " if !seen.contains(&name) => {
                seen.push(name);
                // An animation has its pictures in its frames only.
                if !f.animated {
                    f.take(b, name, body, held, false)?;
                }
            }
            _ => {}
        }
    }
    for (flag, chunk) in [(WEBP_EXIF, b"EXIF"), (WEBP_XMP, b"XMP ")] {
        if !seen.contains(chunk) {
            f.idle |= flags & flag;
        }
    }
    // A lossy picture alone. A lossless one holds its alpha channel itself.
    if !f.animated && f.lossless == 0 {
        f.idle |= flags & WEBP_ALPHA;
    }
    Some(f)
}

impl WebpFacts {
    /// Takes in the parts of the first frame, which stand from `at` to `end`: one picture, or an
    /// alpha plane and the lossy picture it belongs to.
    fn frame_parts(&mut self, b: &[u8], at: usize, end: usize) -> Option<()> {
        let Some((first, body, held, next)) = webp_chunk(b, at) else {
            return Some(());
        };
        self.take(b, first, body, held, true)?;
        // The decoder takes what stands behind an alpha plane for a lossy picture, whatever its
        // name is and also behind the end of the frame.
        let second = webp_chunk(b, next).filter(|_| next < end);
        if self.animated && &first == b"ALPH" {
            second.filter(|s| &s.0 == b"VP8 ")?;
        }
        // Without the animation flag the decoder looks for the pictures by their names.
        if (!self.animated || &first == b"ALPH")
            && let Some((name, body, held, _)) = second
        {
            self.take(b, name, body, held, true)?;
        }
        Some(())
    }
}

/// A WebP, of an animation the first frame.
///
/// A lossy picture has a data floor ([`WEBP_MACROBLOCKS_PER_BYTE`]). A lossless one has none:
/// a picture of one colour takes no bit a pixel, whatever its size, so 40 bytes can truly hold
/// 16,384 by 16,384 pixels. The pixel limit and the room alone bound it.
pub(crate) fn webp_gray(b: &[u8], gate: &Gate<'_>, held: &mut u64) -> Result<Gray, ScanStop> {
    let (w, h) = size_of(b, Kind::WebP, gate)?;
    let f = webp_facts(b).ok_or(ScanStop::Damaged)?;
    let pixels = w * h;
    let frame = match f.frame {
        Some((x, y)) if f.animated => {
            if x > w || y > h {
                return Err(ScanStop::Damaged);
            }
            (x, y)
        }
        _ => (w, h),
    };
    let frame_pixels = frame.0 * frame.1;
    // The output, which is as large as the canvas.
    let mut need = 4 * pixels + FIXED_BYTES;
    if f.animated {
        // The canvas of the animation and the frame that is laid on it.
        need += 4 * pixels + 4 * frame_pixels;
    }
    for &((x, y), bytes, in_frame) in &f.lossy {
        // The decoder allocates the size that stands here, so it must be the size checked.
        if (x, y) != if in_frame { frame } else { (w, h) } {
            return Err(ScanStop::Damaged);
        }
        let (columns, rows) = (x.div_ceil(16), y.div_ceil(16));
        if bytes < (columns * rows).div_ceil(WEBP_MACROBLOCKS_PER_BYTE) {
            return Err(ScanStop::Damaged);
        }
        // A luma plane and two chroma planes of whole macroblocks, their borders, the
        // partitions (read by doubling, then copied) and one that is not there.
        need += columns * rows * 384 + columns * 128 + 4 * bytes + WEBP_PARTITION_BYTES;
    }
    // Each in RGBA with one plane more, its small pictures (two transforms and the groups, 14
    // bytes for a block of 4 by 4 pixels) and its prefix code tables.
    let blocks = w.div_ceil(4) * h.div_ceil(4);
    need += f.lossless * (5 * pixels + 14 * blocks + FIXED_BYTES)
        + f.lossless_bytes.saturating_mul(WEBP_TABLE_BYTES);
    // A copy without the flags for chunks that are not there.
    if f.idle != 0 {
        need += b.len() as u64;
    }
    gate.admit_apart(need, pixels)?;
    work::add(b.len() as u64 / BYTES_PER_STEP);
    let copy = (f.idle != 0).then(|| {
        let mut c = b.to_vec();
        c[WEBP_FLAGS_AT] &= !f.idle;
        c
    });
    let mut decoder =
        WebPDecoder::new(Cursor::new(copy.as_deref().unwrap_or(b))).map_err(image_stop)?;
    if decoder.has_animation() {
        // What the first frame does not cover is white, as on a white page: black next to a
        // code would hide it.
        decoder
            .set_background_color(image::Rgba([255; 4]))
            .map_err(image_stop)?;
    }
    let mut gray = to_gray(decoder, (w, h), gate, held, false)?;
    gray.first_frame_only = f.animated && f.frames > 1;
    Ok(gray)
}

/// The kind of a BMP that `image` does not read, by its header.
fn bmp_kind_not_read(header: u64, compression: u64, (w, h): (u64, u64)) -> Option<&'static str> {
    Some(match compression {
        _ if !matches!(header, 12 | 40 | 52 | 56 | 108 | 124) => "BMP with an unusual header",
        4 => "BMP with JPEG data",
        5 => "BMP with PNG data",
        6 => "BMP with alpha masks",
        11..=13 => "CMYK BMP",
        _ if w.max(h) > BMP_MAX_SIDE => "BMP of more than 65,535 pixels a side",
        _ => return None,
    })
}

/// A BMP. Its plain rows have a size of their own, which is the data floor. Run lengths have
/// none: a mark of two bytes ends the picture anywhere, and what is missing is white.
pub(crate) fn bmp_gray(b: &[u8], gate: &Gate<'_>, held: &mut u64) -> Result<Gray, ScanStop> {
    let (w, h) = size_of(b, Kind::Bmp, gate)?;
    let field = |at: usize| u32le(b, at).ok_or(ScanStop::Damaged);
    let header = field(14)?;
    let (bits, compression) = if header == 12 {
        (u16le(b, 24), 0)
    } else {
        (u16le(b, 28), field(30)?)
    };
    if let Some(kind) = bmp_kind_not_read(header, compression, (w, h)) {
        return Err(ScanStop::NotScanned(kind));
    }
    let bits = bits.ok_or(ScanStop::Damaged)?;
    // Behind the file header and this one, which three masks follow when it has no place for
    // them.
    let masks = if compression == 3 && header == 40 {
        12
    } else {
        0
    };
    if field(10)? < 14 + header + masks {
        return Err(ScanStop::Damaged);
    }
    if matches!(compression, 1 | 2) {
        return bmp_runs(b, (w, h), bits, gate, held);
    }
    // Each row fills whole groups of 4 bytes.
    let row = (w * bits).div_ceil(32) * 4;
    if matches!(compression, 0 | 3) && (b.len() as u64).saturating_sub(field(10)?) < row * h {
        return Err(ScanStop::Damaged);
    }
    let pixels = w * h;
    gate.admit_apart(4 * pixels + row + FIXED_BYTES, pixels)?;
    work::add(b.len() as u64 / BYTES_PER_STEP);
    let decoder = BmpDecoder::new(Cursor::new(b)).map_err(image_stop)?;
    // Some programs write an alpha channel and leave it 0 everywhere. Browsers show such a
    // picture without transparency.
    to_gray(decoder, (w, h), gate, held, true)
}

/// A BMP of run lengths, of 8 or 4 bits a pixel. `image` reads them too, but pixels that the
/// file leaves out (an early end of a row or of the picture, a jump) come out black there. In
/// viewers they are white, and black next to a code would hide it.
fn bmp_runs(
    b: &[u8],
    (w, h): (u64, u64),
    bits: u64,
    gate: &Gate<'_>,
    held: &mut u64,
) -> Result<Gray, ScanStop> {
    let field = |at: usize| u32le(b, at).ok_or(ScanStop::Damaged);
    let four = field(30)? == 2;
    // Rows from the top down (a height under 0) are not allowed here.
    let top_down = field(22)? > i32::MAX as u64;
    if bits != if four { 4 } else { 8 } || top_down {
        return Err(ScanStop::Damaged);
    }
    let colours = match field(46)? {
        0 => 1 << bits,
        n if n <= 1 << bits => n as usize,
        _ => return Err(ScanStop::Damaged),
    };
    // Blue, green, red and a spare byte each. Colours that are not there are black.
    let mut palette = [0u8; 256];
    let table = b.get(14 + field(14)? as usize..).unwrap_or_default();
    for (level, c) in palette
        .iter_mut()
        .zip(table.as_chunks::<4>().0)
        .take(colours)
    {
        *level = gray_of(&[c[2], c[1], c[0]]);
    }
    gate.admit_apart(w * h, w * h)?;
    let (width, height) = (w as usize, h as usize);
    let mut gray = vec![255u8; width * height];
    *held = gray.capacity() as u64;
    let data = b.get(field(10)? as usize..).unwrap_or_default();
    bmp_expand(data, (width, height), four, &palette, &mut gray).ok_or(ScanStop::Damaged)?;
    Ok(Gray {
        gray,
        width: w as u32,
        height: h as u32,
        first_frame_only: false,
        one_layer_only: false,
        may_be_cut: false,
    })
}

/// Writes the runs of `data` into `gray`, whose rows stand in the file from the bottom up.
/// `None` when a command is cut or leaves the picture, and when the data ends before the last
/// row is full and no mark says that this is meant.
fn bmp_expand(
    data: &[u8],
    (w, h): (usize, usize),
    four: bool,
    palette: &[u8; 256],
    gray: &mut [u8],
) -> Option<()> {
    // The colour of pixel `k` of a row of indexes, two of 4 bits in a byte.
    let level = |bytes: &[u8], k: usize| {
        let index = match (four, k % 2) {
            (false, _) => bytes[k],
            (true, 0) => bytes[k / 2] >> 4,
            (true, _) => bytes[k / 2] & 15,
        };
        palette[usize::from(index)]
    };
    let (mut at, mut x, mut y) = (0, 0, 0);
    while let Some(&[count, value]) = data.get(at..)?.first_chunk() {
        work::add(1);
        at += 2;
        let count = usize::from(count);
        // The pixels from here to the end of the row.
        let rest = h.checked_sub(y + 1).map(|row| row * w + x..row * w + w);
        match (count, value) {
            (0, 0) => (x, y) = (0, y + 1),
            (0, 1) => return Some(()),
            (0, 2) => {
                let &[right, up] = data.get(at..)?.first_chunk()?;
                at += 2;
                x += usize::from(right);
                y += usize::from(up);
                if x > w || y >= h {
                    return None;
                }
            }
            // Pixels as they are, filled up to 2 bytes.
            (0, n) => {
                let n = usize::from(n);
                let size = if four { n.div_ceil(2) } else { n };
                let bytes = data.get(at..at + size)?;
                at += size.next_multiple_of(2);
                let row = gray.get_mut(rest?)?.get_mut(..n)?;
                for (k, px) in row.iter_mut().enumerate() {
                    *px = level(bytes, k);
                }
                x += n;
            }
            // One colour, or two in turn. What does not fit into the row is dropped.
            _ => {
                let row = gray.get_mut(rest?)?;
                let n = count.min(row.len());
                for (k, px) in row[..n].iter_mut().enumerate() {
                    *px = level(&[value; 2], if four { k % 2 } else { 0 });
                }
                x += n;
            }
        }
    }
    (y >= h || (y + 1 == h && x == w)).then_some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each command of the run lengths, pixel by pixel. The rows stand from the bottom up, and
    /// white (255) is what the file leaves out.
    #[test]
    fn run_lengths_give_their_pixels() {
        let palette = std::array::from_fn(|i| (i % 25) as u8 * 10);
        let expand = |four, data: &[u8]| {
            let mut gray = [255u8; 10];
            bmp_expand(data, (5, 2), four, &palette, &mut gray).map(|()| gray)
        };
        let o = 255;
        // A run, a jump of one, a run cut at the end of the row; then pixels as they are.
        let data = [2, 7, 0, 2, 1, 0, 9, 3, 0, 0, 0, 3, 1, 2, 3, 0, 0, 1];
        let rows = [10, 20, 30, o, o, 70, 70, o, 30, 30];
        assert_eq!(expand(false, &data), Some(rows));
        // Two colours in turn, each run from its first one; an odd count of pixels as they are.
        let data = [3, 0x12, 1, 0x34, 0, 0, 0, 5, 0x12, 0x34, 0x50, 0, 0, 1];
        let rows = [10, 20, 30, 40, 50, 10, 20, 10, 30, o];
        assert_eq!(expand(true, &data), Some(rows));
        // A jump up and right.
        let rows = [o, o, o, 20, o, o, o, o, o, o];
        assert_eq!(expand(false, &[0, 2, 3, 1, 1, 2, 0, 1]), Some(rows));
    }

    /// The decoder has the room as its own limit too: here a frame that does not fill its
    /// canvas, whose pixels take 4 bytes each.
    #[test]
    fn the_decoder_has_a_limit_of_its_own() {
        let mut gif = b"GIF89a\x04\0\x01\0\x80\0\0\0\0\0\xff\xff\xff".to_vec();
        gif.extend(b"\x2c\0\0\0\0\x02\0\x01\0\0\x02\x02\x04\x0a\0\x3b");
        let read = |room| {
            let gate = Gate {
                limits: &barcodes::Limits::default(),
                room,
                take: &|_| true,
            };
            let decoder = GifDecoder::new(Cursor::new(&gif)).expect("a gif");
            to_gray(decoder, (4, 1), &gate, &mut 0, false).map(|g| g.gray.len())
        };
        assert_eq!(read(8), Ok(4));
        assert_eq!(read(7), Err(ScanStop::DecoderLimit));
    }
}
