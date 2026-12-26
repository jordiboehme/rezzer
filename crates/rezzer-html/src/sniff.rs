// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The type of an audio, video or caption file the page carries (spec 12.5), by positive
//! structure: a media asset is written only when the file's own container checks out, never
//! on a signature alone (review of B7c, fix round 3). Bytes an SVG reader may read (UTF-8 SVG,
//! or text in UTF-16 or UTF-32) are never a media file: they would be written uncleaned.

use pictureinfo::{Kind, ftyp_brand};

use crate::work;

/// True for text in UTF-16 or UTF-32: a byte order mark of either, or ASCII markup in either
/// form without one (`<` in the first code unit, as an XML reader detects the encoding).
pub(crate) fn wide_text(b: &[u8]) -> bool {
    let at = |sig: &[u8]| b.starts_with(sig);
    if at(&[0xff, 0xfe]) || at(&[0xfe, 0xff]) || at(&[0, 0, 0xfe, 0xff]) {
        return true;
    }
    // No mark: `<` as the first code unit of UTF-16 or UTF-32, either byte order. A first
    // `ftyp` box of 60 bytes starts with the same 4 bytes, but `ftyp` read as one UTF-32 unit
    // is above U+10FFFF, so such a file is no text.
    at(b"<\0") || at(b"\0<") || (at(b"\0\0\0<") && ftyp_brand(b).is_none())
}

/// An MPEG audio frame header at the start of `b`: its length in bytes and what the next
/// frame must share (version, layer, sample rate). Reserved values (version 01, layer 00,
/// bitrate index 15, sample rate index 3, emphasis 10) and free format (bitrate index 0,
/// whose length cannot be known) give `None`.
fn mpeg_frame(b: &[u8]) -> Option<(usize, (u8, u8, u8))> {
    const V1: [[u32; 15]; 3] = [
        [
            0, 32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448,
        ],
        [
            0, 32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384,
        ],
        [
            0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
        ],
    ];
    const V2: [[u32; 15]; 2] = [
        [
            0, 32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256,
        ],
        [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
    ];
    const RATES: [[u32; 3]; 3] = [
        [11025, 12000, 8000],
        [22050, 24000, 16000],
        [44100, 48000, 32000],
    ];
    let h = b.get(..4)?;
    if h[0] != 0xff || h[1] & 0xe0 != 0xe0 {
        return None;
    }
    let version = (h[1] >> 3) & 3; // 0: 2.5, 1: reserved, 2: 2, 3: 1
    let layer = (h[1] >> 1) & 3; // 0: reserved, 1: III, 2: II, 3: I
    let rate_i = (h[2] >> 2) & 3;
    let bit_i = usize::from(h[2] >> 4);
    if version == 1 || layer == 0 || rate_i == 3 || bit_i == 0 || bit_i == 15 || h[3] & 3 == 2 {
        return None;
    }
    let kbps = match (version, layer) {
        (3, 3) => V1[0][bit_i],
        (3, 2) => V1[1][bit_i],
        (3, _) => V1[2][bit_i],
        (_, 3) => V2[0][bit_i],
        _ => V2[1][bit_i],
    };
    let rate = RATES[usize::from(match version {
        0 => 0u8,
        2 => 1,
        _ => 2,
    })][usize::from(rate_i)];
    let pad = u32::from((h[2] >> 1) & 1);
    let bits = kbps * 1000;
    let len = match layer {
        3 => (12 * bits / rate + pad) * 4,
        1 if version != 3 => 72 * bits / rate + pad,
        _ => 144 * bits / rate + pad,
    };
    Some((len as usize, (version, layer, rate_i)))
}

/// An ADTS (AAC) frame header at the start of `b`: its length and its sample rate index.
fn adts_frame(b: &[u8]) -> Option<(usize, u8)> {
    let h = b.get(..7)?;
    if h[0] != 0xff || h[1] & 0xf6 != 0xf0 {
        return None;
    }
    let rate_i = (h[2] >> 2) & 0xf;
    let len = (usize::from(h[3] & 3) << 11) | (usize::from(h[4]) << 3) | usize::from(h[5] >> 5);
    let header = if h[1] & 1 == 1 { 7 } else { 9 };
    (rate_i < 13 && len >= header).then_some((len, rate_i))
}

/// Two frames in a row that agree, the first at the start.
fn two_frames<K: PartialEq>(b: &[u8], frame: impl Fn(&[u8]) -> Option<(usize, K)>) -> bool {
    let Some((len, key)) = frame(b) else {
        return false;
    };
    b.get(len..)
        .and_then(&frame)
        .is_some_and(|(_, next)| next == key)
}

/// MPEG audio: two frames in a row, or an ID3v2 tag (its size in four 7-bit bytes) followed
/// by one frame.
fn mpeg_audio(b: &[u8]) -> bool {
    if b.starts_with(b"ID3") {
        let Some(h) = b.get(..10) else {
            return false;
        };
        if h[6..10].iter().any(|&x| x >= 0x80) {
            return false;
        }
        let size = h[6..10]
            .iter()
            .fold(0usize, |n, &x| (n << 7) | usize::from(x));
        let footer = if h[5] & 0x10 != 0 { 10 } else { 0 };
        return b.get(10 + size + footer..).and_then(mpeg_frame).is_some();
    }
    two_frames(b, mpeg_frame)
}

/// An Ogg page: version 0, a known header type, and its segment table and body within the
/// bytes.
fn ogg(b: &[u8]) -> bool {
    if !b.starts_with(b"OggS") || b.get(4) != Some(&0) || b.get(5).is_none_or(|&t| t > 7) {
        return false;
    }
    let Some(&segs) = b.get(26) else {
        return false;
    };
    let Some(table) = b.get(27..27 + usize::from(segs)) else {
        return false;
    };
    work::add(table.len() as u64);
    let body: usize = table.iter().map(|&x| usize::from(x)).sum();
    27 + usize::from(segs) + body <= b.len()
}

/// FLAC: the first metadata block is a STREAMINFO of 34 bytes.
fn flac(b: &[u8]) -> bool {
    b.starts_with(b"fLaC")
        && b.get(4).is_some_and(|&t| t & 0x7f == 0)
        && b.get(5..8) == Some(&[0, 0, 34][..])
        && b.len() >= 8 + 34
}

/// WAV: a RIFF file of type WAVE whose chunks, walked from the start, reach a `fmt ` chunk
/// of at least 16 bytes; each chunk id is printable ASCII.
fn wav(b: &[u8]) -> bool {
    if !b.starts_with(b"RIFF") || b.get(8..12) != Some(b"WAVE") {
        return false;
    }
    let mut at = 12usize;
    while let Some(h) = b.get(at..at + 8) {
        work::add(1);
        if !h[..4].iter().all(|c| (0x20..0x7f).contains(c)) {
            return false;
        }
        let size = u32::from_le_bytes([h[4], h[5], h[6], h[7]]) as usize;
        if &h[..4] == b"fmt " {
            return size >= 16 && b.len() >= at + 8 + 16;
        }
        at = match at.checked_add(8 + size + (size & 1)) {
            Some(n) => n,
            None => return false,
        };
    }
    false
}

/// An EBML variable-size integer at the start of `b`: its length in bytes and its value
/// (the length marker taken out); `None` for a first byte of 0.
fn vint(b: &[u8]) -> Option<(usize, u64)> {
    let first = *b.first()?;
    let len = first.leading_zeros() as usize + 1;
    if len > 8 {
        return None;
    }
    let bytes = b.get(..len)?;
    let mut v = u64::from(first) & (0xff >> len);
    for &x in &bytes[1..] {
        v = (v << 8) | u64::from(x);
    }
    Some((len, v))
}

/// WebM or Matroska: an EBML header whose elements, read within it, name the document type
/// `webm` or `matroska`.
fn ebml(b: &[u8]) -> bool {
    if !b.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
        return false;
    }
    let Some((n, size)) = b.get(4..).and_then(vint) else {
        return false;
    };
    let start = 4 + n;
    let Some(header) = usize::try_from(size)
        .ok()
        .and_then(|s| b.get(start..start.checked_add(s)?))
    else {
        return false;
    };
    let mut at = 0;
    while at < header.len() {
        work::add(1);
        // An element id keeps its length marker.
        let Some((id_len, _)) = vint(&header[at..]) else {
            return false;
        };
        let id = &header[at..at + id_len];
        let Some((n, size)) = header.get(at + id_len..).and_then(vint) else {
            return false;
        };
        let body = at + id_len + n;
        let Some(end) = usize::try_from(size).ok().and_then(|s| body.checked_add(s)) else {
            return false;
        };
        let Some(value) = header.get(body..end) else {
            return false;
        };
        if id == [0x42, 0x82] {
            return value == b"webm" || value == b"matroska";
        }
        at = end;
    }
    false
}

/// The type of an audio, video or caption file by its own structure (see the module); `None`
/// for anything else, so bytes of no such type give no asset. `kind` is the element (`audio`
/// or `video`): it tells the audio and video forms of one container apart (WebM, Ogg, MP4),
/// which the bytes alone do not. A caption track (`track`) is WebVTT only.
pub(crate) fn media_type(b: &[u8], kind: &str, track: bool) -> Option<&'static str> {
    if Kind::Svg.signs(b) || wide_text(b) {
        return None;
    }
    if track {
        let rest = b.strip_prefix(b"\xef\xbb\xbf").unwrap_or(b);
        let after = rest.strip_prefix(b"WEBVTT")?;
        return matches!(after.first(), None | Some(b' ' | b'\t' | b'\n' | b'\r'))
            .then_some("text/vtt");
    }
    let audio = kind == "audio";
    let pick = |a: &'static str, v: &'static str| Some(if audio { a } else { v });
    if let Some(brand) = ftyp_brand(b) {
        return match brand {
            // AVIF is a picture in the same box format.
            b"avif" | b"avis" => None,
            b"M4A " | b"M4B " => Some("audio/mp4"),
            b"qt  " => Some("video/quicktime"),
            _ => pick("audio/mp4", "video/mp4"),
        };
    }
    if ebml(b) {
        return pick("audio/webm", "video/webm");
    }
    if ogg(b) {
        return pick("audio/ogg", "video/ogg");
    }
    if flac(b) {
        return Some("audio/flac");
    }
    if wav(b) {
        return Some("audio/wav");
    }
    if mpeg_audio(b) {
        return Some("audio/mpeg");
    }
    if two_frames(b, adts_frame) {
        return Some("audio/aac");
    }
    None
}
