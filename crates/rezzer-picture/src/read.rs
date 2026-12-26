// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! One picture from its bytes: its type, its facts and the codes in it.

use pictureinfo::{Colour, Kind};
use rezzer_limits::Budget;
use rezzer_model::{Barcode, CodeScan, PictureFacts, PixelColour};
use sha2::{Digest, Sha256};

use crate::codes::{
    self, BYTES_PER_STEP, Gate, ScanClock, ScanStop, Scanned, kind_not_scanned, limits_for,
};
use crate::work;

/// What bounds the code scans of one read. Made once, at the read's first picture, and passed
/// with each: all scans of the read share its time.
#[derive(Debug, Clone)]
pub struct ScanLimits {
    /// The time all scans of the read may take together, and one of them.
    pub clock: ScanClock,
    /// The limits of the barcode reader. Its `time` is replaced for each picture by what
    /// `clock` gives.
    pub codes: barcodes::Limits,
    /// Bytes of memory for the decode and the scan of one picture.
    pub room: u64,
}

impl ScanLimits {
    /// The limits for a read with `budget` whose first scan starts now. One reading of the
    /// clock.
    pub fn for_budget(budget: &Budget) -> ScanLimits {
        let limits = budget.limits();
        let (codes, room) = limits_for(limits.max_memory_bytes);
        ScanLimits {
            clock: ScanClock::new(limits.max_time, budget.elapsed()),
            codes,
            room,
        }
    }
}

/// What the bytes of a picture say.
#[derive(Debug, Clone, PartialEq)]
pub struct PictureRead {
    /// The type its signature names.
    pub mime: &'static str,
    /// Size, depth and colour as the header states them, the hash of the bytes as identity,
    /// and how the search for codes ended.
    pub facts: PictureFacts,
    /// The codes read, also when the search was cut short.
    pub codes: Vec<Barcode>,
    /// A code is in the picture that could not be read.
    pub code_unread: bool,
    /// Why the search did not run or did not end, with its numbers; `facts.codes` has the same
    /// in words.
    pub stop: Option<ScanStop>,
    /// The picture has more frames, which were not searched.
    pub first_frame_only: bool,
    /// Only the first layer of a hierarchical JPEG was read. It may be a smaller version of the
    /// picture: `facts` has no size then, and the cover of the codes is a share of the layer.
    pub one_layer_only: bool,
    /// The data of the picture may be cut short, so a part of it may not have been searched.
    pub may_be_cut: bool,
    /// The picture holds more codes than the limit; the rest are not in `codes`.
    pub capped: bool,
    /// The picture is very long, and the time for reading it again in shorter parts was used up:
    /// a code may be missing.
    pub parts_left_out: bool,
}

/// Reads one picture: `None` when `bytes` do not start as a picture of a known type.
///
/// Nothing is decoded before its size is checked against the pixel limit, the data against the
/// size, and the memory against the room. The size is that of the header, or else the one the
/// decoder goes by. The gray pixels of a decode count as unpacked bytes of `budget`; a picture
/// that does not fit is not decoded and takes nothing. A search that the time or a cancel cut
/// short is noted in `budget`, since its result depends on the machine's load. `limits` keep what
/// the parts of very long pictures took.
pub fn read_picture(bytes: &[u8], limits: &mut ScanLimits, budget: &Budget) -> Option<PictureRead> {
    let kind = pictureinfo::sniff(bytes)?;
    let header = pictureinfo::header(bytes, kind);
    work::add(bytes.len() as u64 / BYTES_PER_STEP);
    let mut facts = PictureFacts {
        identity: Some(format!(
            "sha256:{}",
            rezzer_model::text::hex(&Sha256::digest(bytes))
        )),
        ..PictureFacts::default()
    };
    if let Some(h) = header {
        facts.width = u32::try_from(h.width).ok();
        facts.height = u32::try_from(h.height).ok();
        facts.bit_depth = h.bit_depth;
        facts.colour = h.colour.map(colour);
    }
    let scanned = match kind {
        // Not a picture of pixels: no search is due.
        Kind::Svg => None,
        _ => Some(search(bytes, kind, header.is_some(), limits, budget)),
    };
    if let Some(s) = &scanned {
        facts.codes = outcome(s);
    }
    let s = scanned.unwrap_or_default();
    Some(PictureRead {
        mime: kind.mime(),
        facts,
        codes: s.codes,
        code_unread: s.code_unread,
        stop: s.stop,
        first_frame_only: s.first_frame_only,
        one_layer_only: s.one_layer_only,
        may_be_cut: s.may_be_cut,
        capped: s.capped,
        parts_left_out: s.parts_left_out,
    })
}

/// Searches the codes of a picture of pixels, or says why not.
fn search(
    bytes: &[u8],
    kind: Kind,
    sized: bool,
    limits: &mut ScanLimits,
    budget: &Budget,
) -> Scanned {
    let mime = kind.mime();
    if let Some(name) = kind_not_scanned(mime) {
        return Scanned::stopped(ScanStop::NotScanned(name), 0);
    }
    // No size that a check can be made with, no decode.
    if !sized && !codes::has_facts(bytes, kind) {
        return Scanned::stopped(ScanStop::BadSize, 0);
    }
    if let Err(hit) = budget.check_time() {
        return Scanned::stopped(ScanStop::Stopped(hit.limit), 0);
    }
    let time = match limits.clock.next(budget.elapsed()) {
        Ok(t) => t,
        Err(limit) => {
            budget.note_time_stop();
            return Scanned::stopped(ScanStop::Stopped(limit), 0);
        }
    };
    let codes = barcodes::Limits {
        time,
        parts_time: limits.clock.parts(),
        ..limits.codes
    };
    let gate = Gate {
        limits: &codes,
        room: limits.room,
        // Asked first: adding what does not fit would refuse everything after it too.
        take: &|n| budget.unpacked_left() >= n && budget.add_unpacked(n).is_ok(),
    };
    let s = codes::scan_gated(bytes, mime, &gate, &|| budget.is_cancelled());
    limits.clock.spent_on_parts(s.parts_time);
    if s.parts_left_out || matches!(s.stop, Some(ScanStop::Time | ScanStop::CancelledDuring)) {
        budget.note_time_stop();
    }
    s
}

/// How the search ended. A search that did not see all of the picture never says that there is
/// no code.
fn outcome(s: &Scanned) -> CodeScan {
    let why = match &s.stop {
        Some(stop) => stop_words(stop),
        None if !s.codes.is_empty() => return CodeScan::Read { cover: s.cover },
        None if s.parts_left_out => "the time for very long pictures was used up".to_string(),
        None if s.one_layer_only => "only one layer of the picture was read".to_string(),
        None if s.may_be_cut => "the picture may be cut".to_string(),
        None if s.first_frame_only => "only the first frame was scanned".to_string(),
        None => return CodeScan::NoneFound,
    };
    CodeScan::NotScanned { why }
}

fn stop_words(stop: &ScanStop) -> String {
    match stop {
        ScanStop::NotScanned(name) => return format!("no decoder for {name}"),
        ScanStop::TooLarge { .. } => "over the pixel limit",
        ScanStop::OverRoom { .. } => "over the memory limit",
        ScanStop::DecoderLimit => "over the memory limit of the decoder",
        ScanStop::OverUnpacked => "over the unpacked limit",
        ScanStop::BadSize => "the picture size is not readable",
        ScanStop::Damaged => "the picture does not decode",
        ScanStop::Stopped("cancelled") | ScanStop::CancelledDuring => "cancelled",
        ScanStop::Stopped("scan time") => "time limit for code scans",
        ScanStop::Stopped(_) | ScanStop::Time => "time limit",
        ScanStop::Internal => "internal error",
    }
    .to_string()
}

fn colour(c: Colour) -> PixelColour {
    match c {
        Colour::Gray => PixelColour::Gray,
        Colour::GrayAlpha => PixelColour::GrayAlpha,
        Colour::Rgb => PixelColour::Rgb,
        Colour::Rgba => PixelColour::Rgba,
        Colour::Indexed => PixelColour::Indexed,
        Colour::Cmyk => PixelColour::Cmyk,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A very long picture that was not read again in parts never says that it has no code.
    #[test]
    fn parts_left_out_are_not_no_code() {
        let s = Scanned {
            parts_left_out: true,
            ..Scanned::default()
        };
        let why = "the time for very long pictures was used up".to_string();
        assert_eq!(outcome(&s), CodeScan::NotScanned { why });
    }

    /// Every stop has its words, and none of them is empty.
    #[test]
    fn every_stop_says_why() {
        for (stop, words) in [
            (ScanStop::NotScanned("AVIF"), "no decoder for AVIF"),
            (
                ScanStop::TooLarge { pixels: 2, max: 1 },
                "over the pixel limit",
            ),
            (
                ScanStop::OverRoom { need: 2, room: 1 },
                "over the memory limit",
            ),
            (
                ScanStop::DecoderLimit,
                "over the memory limit of the decoder",
            ),
            (ScanStop::OverUnpacked, "over the unpacked limit"),
            (ScanStop::BadSize, "the picture size is not readable"),
            (ScanStop::Damaged, "the picture does not decode"),
            (ScanStop::Stopped("cancelled"), "cancelled"),
            (ScanStop::CancelledDuring, "cancelled"),
            (ScanStop::Stopped("scan time"), "time limit for code scans"),
            (ScanStop::Stopped("time"), "time limit"),
            (ScanStop::Time, "time limit"),
            (ScanStop::Internal, "internal error"),
        ] {
            let s = Scanned {
                stop: Some(stop),
                ..Scanned::default()
            };
            assert_eq!(outcome(&s), CodeScan::NotScanned { why: words.into() });
        }
    }
}
