// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Width, height, bit depth and colour from the header of a picture.

use crate::Kind;
use crate::work;

/// What the header of a picture says. A width or height of 0 is given as written: such a
/// picture cannot be drawn. Both are the stored ones: an EXIF orientation that turns the
/// picture is not applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub width: u64,
    pub height: u64,
    /// Bits of one sample: of one channel, or of one palette index. `None` when the header
    /// does not say it, or the channels differ.
    pub bit_depth: Option<u8>,
    /// `None` when the header does not say it.
    pub colour: Option<Colour>,
}

/// How the samples of a picture make a colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Colour {
    Gray,
    GrayAlpha,
    /// Three channels. A JPEG with three components counts here: it holds a colour picture,
    /// whichever colour space its samples are in.
    Rgb,
    Rgba,
    /// Each sample is an index into a colour table.
    Indexed,
    /// Four components of a JPEG.
    Cmyk,
}

/// What the header of `b`, a picture of type `kind`, says. `None` when `b` is not of that type
/// ([`Kind::signs`]), when the header is too short or broken before its size, and for the
/// types whose header is not read (AVIF, JPEG XL, ICO, SVG).
///
/// - PNG: the `IHDR` chunk
/// - JPEG: the first frame header (SOF), found by the lengths of the segments before it
/// - GIF: the logical screen, made larger by a larger first frame, as browsers draw it
/// - WebP: the first chunk, `VP8 `, `VP8L` or `VP8X`; the size only
/// - BMP: the old core header and the info headers; bit depth and colour only for plain pixels
///   and run lengths, not for channels given by masks
pub fn header(b: &[u8], kind: Kind) -> Option<Header> {
    if !kind.signs(b) {
        return None;
    }
    match kind {
        Kind::Png => png(b),
        Kind::Jpeg => jpeg(b),
        Kind::Gif => gif(b),
        Kind::WebP => webp(b),
        Kind::Bmp => bmp(b),
        Kind::Avif | Kind::JpegXl | Kind::Ico | Kind::Svg => None,
    }
}

fn u16le(b: &[u8], i: usize) -> Option<u64> {
    let x = b.get(i..)?.first_chunk()?;
    Some(u64::from(u16::from_le_bytes(*x)))
}

fn u16be(b: &[u8], i: usize) -> Option<u64> {
    let x = b.get(i..)?.first_chunk()?;
    Some(u64::from(u16::from_be_bytes(*x)))
}

fn u24le(b: &[u8], i: usize) -> Option<u64> {
    let [x, y, z] = *b.get(i..)?.first_chunk()?;
    Some(u64::from(u32::from_le_bytes([x, y, z, 0])))
}

fn u32le(b: &[u8], i: usize) -> Option<u64> {
    let x = b.get(i..)?.first_chunk()?;
    Some(u64::from(u32::from_le_bytes(*x)))
}

fn u32be(b: &[u8], i: usize) -> Option<u64> {
    let x = b.get(i..)?.first_chunk()?;
    Some(u64::from(u32::from_be_bytes(*x)))
}

/// A signed 32-bit value without its sign.
fn i32le_abs(b: &[u8], i: usize) -> Option<u64> {
    let x = b.get(i..)?.first_chunk()?;
    Some(u64::from(i32::from_le_bytes(*x).unsigned_abs()))
}

/// A header that gives the size only.
fn size(width: u64, height: u64) -> Header {
    Header {
        width,
        height,
        bit_depth: None,
        colour: None,
    }
}

fn png(b: &[u8]) -> Option<Header> {
    // The first chunk is the header: its length and name, then width, height, bit depth and
    // colour type.
    if b.get(12..16) != Some(b"IHDR") {
        return None;
    }
    // Bit depth and colour type count only as a pair PNG allows (ISO/IEC 15948, table 11.1).
    let pair = match b.get(24..26) {
        Some(&[depth @ (1 | 2 | 4 | 8 | 16), 0]) => Some((depth, Colour::Gray)),
        Some(&[depth @ (8 | 16), 2]) => Some((depth, Colour::Rgb)),
        Some(&[depth @ (1 | 2 | 4 | 8), 3]) => Some((depth, Colour::Indexed)),
        Some(&[depth @ (8 | 16), 4]) => Some((depth, Colour::GrayAlpha)),
        Some(&[depth @ (8 | 16), 6]) => Some((depth, Colour::Rgba)),
        _ => None,
    };
    Some(Header {
        width: u32be(b, 16)?,
        height: u32be(b, 20)?,
        bit_depth: pair.map(|(depth, _)| depth),
        colour: pair.map(|(_, colour)| colour),
    })
}

/// The first frame header. Each segment before it is skipped by its own length, so the walk is
/// one pass over the bytes. `None` when a scan or the end comes first, and where a marker
/// should stand and none does: bytes behind that are not known to be markers.
fn jpeg(b: &[u8]) -> Option<Header> {
    // After the start marker FF D8.
    let mut at = 2usize;
    loop {
        work::add(1);
        if *b.get(at)? != 0xff {
            return None;
        }
        match *b.get(at + 1)? {
            // A fill byte: any number of FF may stand before a marker (ITU T.81, B.1.1.2).
            0xff => at += 1,
            // TEM, a marker without a length.
            0x01 => at += 2,
            // SOF0 to SOF15; C4 (DHT), C8 (JPG) and CC (DAC) are other segments.
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => {
                // Length, precision, height, width, number of components.
                let length = u16be(b, at + 2)?;
                let components = b.get(at + 9).copied();
                // 8 bytes and 3 for each component (ITU T.81, B.2.2). With another length
                // these are not the fields of a frame header.
                let whole = match components {
                    Some(n) => n > 0 && length == 8 + 3 * u64::from(n),
                    None => length >= 8,
                };
                if !whole {
                    return None;
                }
                let height = u16be(b, at + 5)?;
                let width = u16be(b, at + 7)?;
                // A height of 0 is not the height: a DNL segment behind the first scan gives
                // it (ITU T.81, B.2.2 and B.2.5).
                if height == 0 {
                    return None;
                }
                return Some(Header {
                    width,
                    height,
                    // Precisions the processes allow (ITU T.81, table B.2).
                    bit_depth: b.get(at + 4).copied().filter(|d| (2..=16).contains(d)),
                    colour: match components {
                        Some(1) => Some(Colour::Gray),
                        Some(3) => Some(Colour::Rgb),
                        Some(4) => Some(Colour::Cmyk),
                        _ => None,
                    },
                });
            }
            // DHP: a hierarchical JPEG. Its first frame is a smaller version of the picture
            // (ITU T.81, annex J).
            0xde => return None,
            // A stuffed zero is no marker; a restart, a start, the end or a scan before any
            // frame header leaves none to find.
            0x00 | 0xd0..=0xda => return None,
            _ => {
                let len = usize::try_from(u16be(b, at + 2)?).ok()?;
                // The length counts its own two bytes. A broken one under 2 ends the walk: the
                // next step then looks at the length itself, which is no `FF`.
                at += 2 + len;
            }
        }
    }
}

/// The logical screen, made larger by a larger first frame.
fn gif(b: &[u8]) -> Option<Header> {
    let (frame_width, frame_height) = gif_frame(b)?;
    Some(Header {
        width: u16le(b, 6)?.max(frame_width),
        height: u16le(b, 8)?.max(frame_height),
        // The tables of each frame can differ in size, so no one depth is given.
        bit_depth: None,
        colour: Some(Colour::Indexed),
    })
}

/// The size of a GIF's first frame: the global colour table and the extension blocks before
/// the first image descriptor are skipped by their own lengths, so the scan is one pass over
/// the bytes. `None` when no descriptor is found (no evidence of a size).
fn gif_frame(b: &[u8]) -> Option<(u64, u64)> {
    let flags = *b.get(10)?;
    let mut at = 13usize;
    if flags & 0x80 != 0 {
        at += 3 << ((flags & 7) + 1);
    }
    loop {
        work::add(1);
        match *b.get(at)? {
            0x2c => return Some((u16le(b, at + 5)?, u16le(b, at + 7)?)),
            0x21 => {
                // An extension: its label, then data blocks each led by its length, to a 0.
                at += 2;
                loop {
                    work::add(1);
                    let n = usize::from(*b.get(at)?);
                    at += 1 + n;
                    if n == 0 {
                        break;
                    }
                }
            }
            _ => return None,
        }
    }
}

fn webp(b: &[u8]) -> Option<Header> {
    match b.get(12..16)? {
        // Lossy: a frame tag, the start code, then 14 bits each.
        b"VP8 " if b.get(23..26) == Some(&[0x9d, 0x01, 0x2a]) => {
            Some(size(u16le(b, 26)? & 0x3fff, u16le(b, 28)? & 0x3fff))
        }
        // Lossless: a signature byte, then width - 1 and height - 1 in 14 bits each.
        b"VP8L" if b.get(20) == Some(&0x2f) => {
            let v = u32le(b, 21)?;
            Some(size((v & 0x3fff) + 1, ((v >> 14) & 0x3fff) + 1))
        }
        // Extended: the canvas, width - 1 and height - 1 in 24 bits each.
        b"VP8X" => Some(size(u24le(b, 24)? + 1, u24le(b, 27)? + 1)),
        _ => None,
    }
}

fn bmp(b: &[u8]) -> Option<Header> {
    let (width, height, bits, compression) = match u32le(b, 14)? {
        // The old core header: 16-bit width and height, always plain pixels of 1, 4, 8 or 24
        // bits.
        12 => (
            u16le(b, 18)?,
            u16le(b, 20)?,
            u16le(b, 24).filter(|bits| matches!(bits, 1 | 4 | 8 | 24)),
            Some(0),
        ),
        // The info headers, 40 bytes and more: a signed width and height (a negative height is
        // top-down).
        40.. => (
            i32le_abs(b, 18)?,
            i32le_abs(b, 22)?,
            u16le(b, 28),
            u32le(b, 30),
        ),
        _ => return None,
    };
    // The header counts the bits of a whole pixel. What they mean depends on the compression:
    // with masks (3 and 6) each channel has its own bits and there may be an alpha channel,
    // and a picture of its own (4 JPEG, 5 PNG) has its own header.
    let (bit_depth, colour) = match (bits, compression) {
        // Plain pixels, or run lengths of palette indexes.
        (Some(1), Some(0)) => (Some(1), Some(Colour::Indexed)),
        (Some(2), Some(0)) => (Some(2), Some(Colour::Indexed)),
        (Some(4), Some(0 | 2)) => (Some(4), Some(Colour::Indexed)),
        (Some(8), Some(0 | 1)) => (Some(8), Some(Colour::Indexed)),
        // 5 bits a channel, the highest bit unused.
        (Some(16), Some(0)) => (Some(5), Some(Colour::Rgb)),
        // The fourth byte of 32 bits is unused.
        (Some(24 | 32), Some(0)) => (Some(8), Some(Colour::Rgb)),
        _ => (None, None),
    };
    Some(Header {
        width,
        height,
        bit_depth,
        colour,
    })
}
