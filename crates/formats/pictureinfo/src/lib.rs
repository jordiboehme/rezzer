// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Picture types by signature and picture facts from the header, for bytes that nobody
//! trusts.
//!
//! [`sniff`] names the type of a picture by the signature in its first bytes. [`header`]
//! reads width, height, bit depth and colour from the picture's own header. Neither decodes
//! a pixel, opens a file or allocates.
//!
//! What a header does not give is `None`, never a guess.
//!
//! ```
//! use pictureinfo::{Kind, header, sniff};
//!
//! let gif = b"GIF89a\x20\0\x10\0\0\0\0\x2c\0\0\0\0\x20\0\x10\0\0";
//! assert_eq!(sniff(gif), Some(Kind::Gif));
//! let h = header(gif, Kind::Gif).unwrap();
//! assert_eq!((h.width, h.height), (32, 16));
//! ```

#![forbid(unsafe_code)]

mod header;
mod work;

pub use header::{Colour, Header, JpegSegment, header, jpeg_segments};
pub use work::work_steps;

/// A picture type [`sniff`] knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Png,
    Jpeg,
    Gif,
    WebP,
    Avif,
    JpegXl,
    Bmp,
    Ico,
    Svg,
}

impl Kind {
    /// Every kind, in the order [`sniff`] asks for its signature. SVG is first: bytes an SVG
    /// reader accepts are never typed as another picture, so a caller that cleans SVG always
    /// gets to clean them.
    pub const ALL: [Kind; 9] = [
        Kind::Svg,
        Kind::Png,
        Kind::Jpeg,
        Kind::Gif,
        Kind::WebP,
        Kind::Avif,
        Kind::JpegXl,
        Kind::Bmp,
        Kind::Ico,
    ];

    /// The media type, for example `image/png`.
    pub fn mime(self) -> &'static str {
        match self {
            Kind::Png => "image/png",
            Kind::Jpeg => "image/jpeg",
            Kind::Gif => "image/gif",
            Kind::WebP => "image/webp",
            Kind::Avif => "image/avif",
            Kind::JpegXl => "image/jxl",
            Kind::Bmp => "image/bmp",
            Kind::Ico => "image/x-icon",
            Kind::Svg => "image/svg+xml",
        }
    }

    /// Whether the picture is made of pixels: every kind but SVG.
    pub fn raster(self) -> bool {
        self != Kind::Svg
    }

    /// Whether `b` starts with the signature of this kind. The signature alone: a caller that
    /// needs more of the header, or has to tell a text that starts with `GIF89a` from a
    /// picture, checks that itself.
    pub fn signs(self, b: &[u8]) -> bool {
        let at = |i: usize, sig: &[u8]| b.get(i..i + sig.len()) == Some(sig);
        match self {
            Kind::Svg => svg_start(b).is_some(),
            Kind::Png => at(0, b"\x89PNG\r\n\x1a\n"),
            Kind::Jpeg => at(0, &[0xff, 0xd8, 0xff]),
            Kind::Gif => at(0, b"GIF87a") || at(0, b"GIF89a"),
            Kind::WebP => at(0, b"RIFF") && at(8, b"WEBP"),
            Kind::Avif => matches!(ftyp_brand(b), Some(b"avif" | b"avis")),
            // A bare codestream, or the box-format file.
            Kind::JpegXl => at(0, &[0xff, 0x0a]) || at(0, b"\0\0\0\x0cJXL \r\n\x87\n"),
            // "BM" alone is too weak: after the file size stand two reserved fields of zero.
            Kind::Bmp => at(0, b"BM") && at(6, &[0, 0, 0, 0]),
            // An icon directory: reserved 0, type 1, at least one picture. A box-format file
            // whose first box is 256 bytes starts with the same 4 bytes.
            Kind::Ico => {
                at(0, &[0, 0, 1, 0])
                    && b.get(4..6).is_some_and(|n| n != [0, 0])
                    && ftyp_brand(b).is_none()
            }
        }
    }
}

/// The picture type of `b` by its signature: the first of [`Kind::ALL`] that signs it.
/// `None` for anything else.
pub fn sniff(b: &[u8]) -> Option<Kind> {
    Kind::ALL.into_iter().find(|kind| kind.signs(b))
}

/// The largest first `ftyp` box taken for an ISO box-format file (AVIF, MP4, QuickTime), in
/// bytes. Reason: the box holds a major brand, a version and 4 bytes per compatible brand;
/// real files list a handful of brands (well under 100 bytes), so 4096 leaves room for a
/// thousand. It refuses text: any 4 printable bytes read as a size are far above it (`<!--`
/// is over 1,000,000,000), so bytes that only put `ftyp` at offset 4 (an SVG comment) are
/// never typed by it.
const MAX_FTYP_BYTES: u32 = 4096;

/// The major brand of an ISO box-format file, for example `avif`, `isom` or `qt  `: the first
/// box is `ftyp` with a sane size (at least 16 bytes, a whole number of 4-byte brands, at most
/// 4096 bytes). AVIF shares this form with MP4 and QuickTime, so a caller that types those
/// asks here too.
pub fn ftyp_brand(b: &[u8]) -> Option<&[u8]> {
    let size = u32::from_be_bytes(b.get(..4)?.try_into().ok()?);
    (b.get(4..8) == Some(b"ftyp") && (16..=MAX_FTYP_BYTES).contains(&size) && size % 4 == 0)
        .then(|| b.get(8..12))
        .flatten()
}

/// Bytes of an SVG file looked at for its root element. Reason: a declaration, a doctype and
/// a few comments come before `<svg` in real files, a long licence comment among them, well
/// within this; a file that hides its root further is not taken for SVG, which is the safe
/// side.
const SVG_PROBE: usize = 4096;

/// The length of `s` up to and with the first `end`.
fn skip_to(s: &[u8], end: &[u8]) -> Option<usize> {
    s.windows(end.len())
        .position(|w| w == end)
        .map(|p| p + end.len())
}

/// The length of the doctype `s` starts with, and whether it has an internal subset. A `>`
/// ends it only outside its quoted strings and outside its internal subset (`[` to `]`),
/// where declarations, comments and instructions stand (XML 1.0, 2.8). One pass; `None` when
/// any of these is left open.
fn doctype(s: &[u8]) -> Option<(usize, bool)> {
    let mut at = 0;
    let mut subset = false;
    let mut seen = false;
    loop {
        let rest = &s[at..];
        at += match *rest.first()? {
            quote @ (b'"' | b'\'') => 1 + skip_to(&rest[1..], &[quote])?,
            b'<' if subset && rest.starts_with(b"<!--") => 4 + skip_to(&rest[4..], b"-->")?,
            b'<' if subset && rest.starts_with(b"<?") => skip_to(rest, b"?>")?,
            b'[' => {
                subset = true;
                seen = true;
                1
            }
            b']' => {
                subset = false;
                1
            }
            b'>' if !subset => return Some((at + 1, seen)),
            _ => 1,
        };
    }
}

/// Whether `b` is an SVG file ([`Kind::Svg`] signs it) whose doctype has an internal subset
/// (`<!DOCTYPE svg [ ... ]>`), where a file can declare entities of its own. Some XML parsers
/// do not read one, so a caller can tell such a file from a damaged one. A bracket in a comment or
/// in an identifier of the doctype is no subset.
pub fn svg_has_internal_subset(b: &[u8]) -> bool {
    svg_start(b) == Some(true)
}

/// Whether the bytes start (after a byte order mark, white space, an XML declaration or
/// processing instructions, comments and a doctype) with an `svg` element whose name ends
/// within [`SVG_PROBE`] bytes: `None` when they do not, else whether a doctype before it has an
/// internal subset.
fn svg_start(file: &[u8]) -> Option<bool> {
    let b = &file[..file.len().min(SVG_PROBE)];
    let mut s = b.strip_prefix(b"\xef\xbb\xbf").unwrap_or(b);
    let mut subset = false;
    loop {
        s = s.trim_ascii_start();
        let next = if s.starts_with(b"<?") {
            skip_to(s, b"?>")?
        } else if s.starts_with(b"<!--") {
            skip_to(s, b"-->")?
        } else if s.starts_with(b"<!") {
            let (len, seen) = doctype(s)?;
            subset |= seen;
            len
        } else {
            let svg = s.starts_with(b"<svg")
                // A name that ends with the probe is told from a longer one by the one byte
                // behind it; there is none where the file ends.
                && s.get(4)
                    .or_else(|| file.get(SVG_PROBE))
                    .is_none_or(|c| c.is_ascii_whitespace() || matches!(c, b'>' | b'/'));
            return svg.then_some(subset);
        };
        s = &s[next..];
    }
}
