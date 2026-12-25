// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `read_picture`: the facts of a picture, its codes, and how the search for them ended.

use std::time::Duration;

use image::ExtendedColorType;
use image::codecs::{bmp::BmpEncoder, webp::WebPEncoder};
use rezzer_limits::{Budget, CancelToken, Clock, Limits};
use rezzer_model::{CodeScan, PixelColour};
use rezzer_picture::codes::ScanStop;
use rezzer_picture::{PictureRead, ScanLimits, read_picture};

use crate::pictures::*;

fn read_with(bytes: &[u8], budget: &Budget) -> PictureRead {
    read_picture(bytes, &mut ScanLimits::for_budget(budget), budget).expect("a picture")
}

fn read(bytes: &[u8]) -> PictureRead {
    read_with(bytes, &Budget::new(Limits::default()))
}

fn why(p: &PictureRead) -> &str {
    match &p.facts.codes {
        CodeScan::NotScanned { why } => why,
        other => panic!("{other:?}"),
    }
}

fn cover(p: &PictureRead) -> [f32; 2] {
    match p.facts.codes {
        CodeScan::Read { cover } => cover,
        ref other => panic!("{other:?}"),
    }
}

/// A picture of one letter as a QR code of 29 modules with its quiet zone, 10 pixels each.
fn small_code() -> (Vec<u8>, u32, u32) {
    let (gray, w, h) = qr_gray("x", 10);
    assert_eq!((w, h), (290, 290));
    (gray, w, h)
}

fn gray_png(gray: &[u8], w: u32, h: u32) -> Vec<u8> {
    png_of(png::ColorType::Grayscale, gray, w, h)
}

/// A code of 116 by 116 pixels.
fn code_png(text: &str) -> Vec<u8> {
    let (gray, w, h) = qr_gray(text, 4);
    gray_png(&gray, w, h)
}

/// The same code of 232 by 232 pixels: the JPEG writer of the tests takes whole blocks of 8.
fn block_code() -> (Vec<u8>, u32, u32) {
    qr_gray("x", 8)
}

/// Gray noise without a code.
fn noise(w: u32, h: u32) -> Vec<u8> {
    let mut x = 1u32;
    (0..w * h)
        .map(|_| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            100 + (x >> 24) as u8 % 100
        })
        .collect()
}

#[test]
fn qr_png_is_read_and_fills() {
    let (gray, w, h) = small_code();
    let p = read(&gray_png(&gray, w, h));
    assert_eq!(p.mime, "image/png");
    assert_eq!(p.codes.len(), 1);
    assert_eq!(p.codes[0].text.as_deref(), Some("x"));
    assert_eq!(p.stop, None);
    let c = cover(&p);
    assert!(c.iter().all(|&s| s > 0.6 && s < 0.9), "{c:?}");
    assert_eq!((p.facts.width, p.facts.height), (Some(290), Some(290)));
    assert_eq!(p.facts.bit_depth, Some(8));
    assert_eq!(p.facts.colour, Some(PixelColour::Gray));
}

#[test]
fn qr_in_a_corner_of_a_photo_is_read_and_does_not_fill() {
    let (code, cw, ch) = qr_gray("x", 2);
    // Small enough to be searched far within the 10 s one picture may take.
    let (w, h) = (480u32, 320u32);
    let mut gray = noise(w, h);
    for (row, line) in code.chunks(cw as usize).enumerate() {
        let at = (row + 20) * w as usize + 30;
        gray[at..at + cw as usize].copy_from_slice(line);
    }
    assert_eq!(ch, 58);
    let p = read(&gray_png(&gray, w, h));
    assert_eq!(p.codes.len(), 1);
    let c = cover(&p);
    assert!(c.iter().all(|&s| s > 0.0 && s < 0.4), "{c:?}");
    assert!(c[1] > c[0], "the same side of a wider picture: {c:?}");
}

#[test]
fn a_photo_without_a_code_says_none_found() {
    let p = read(&gray_png(&noise(300, 200), 300, 200));
    assert_eq!(p.facts.codes, CodeScan::NoneFound);
    assert!(p.codes.is_empty());
}

#[test]
fn each_decoder_reads_the_same_code() {
    let (gray, w, h) = block_code();
    let rgb: Vec<u8> = gray.iter().flat_map(|&g| [g, g, g]).collect();
    let size = (w as u16, h as u16);
    let (mut webp, mut bmp) = (Vec::new(), Vec::new());
    WebPEncoder::new_lossless(&mut webp)
        .encode(&rgb, w, h, ExtendedColorType::Rgb8)
        .expect("webp");
    BmpEncoder::new(&mut bmp)
        .encode(&rgb, w, h, ExtendedColorType::Rgb8)
        .expect("bmp");
    let png = read(&gray_png(&gray, w, h));
    for (mime, bytes) in [
        ("image/jpeg", jpeg_gray(&gray, w, h)),
        ("image/gif", gif_of(size, &[((0, 0), size, &gray)])),
        ("image/webp", webp),
        ("image/bmp", bmp),
    ] {
        let p = read(&bytes);
        assert_eq!(p.mime, mime);
        assert_eq!(p.codes, png.codes, "{mime}");
        assert_eq!(
            (p.facts.width, p.facts.height),
            (Some(w), Some(h)),
            "{mime}"
        );
        let (a, b) = (cover(&p), cover(&png));
        for k in 0..2 {
            assert!((a[k] - b[k]).abs() < 0.03, "{mime}: {a:?} {b:?}");
        }
    }
}

#[test]
fn no_decoder_types_say_not_scanned() {
    let mut avif = 24u32.to_be_bytes().to_vec();
    avif.extend(b"ftypavif\0\0\0\0avifmif1");
    for (bytes, mime, words) in [
        (&avif[..], "image/avif", "no decoder for AVIF"),
        (
            &[0xff, 0x0a, 0, 0][..],
            "image/jxl",
            "no decoder for JPEG XL",
        ),
        (
            &[
                0, 0, 1, 0, 1, 0, 16, 16, 0, 0, 1, 0, 32, 0, 4, 0, 0, 0, 22, 0, 0, 0, 1, 2, 3, 4,
            ][..],
            "image/x-icon",
            "no decoder for ICO",
        ),
    ] {
        let p = read(bytes);
        assert_eq!(p.mime, mime);
        assert_eq!(why(&p), words);
    }
}

#[test]
fn an_svg_is_not_searched_and_other_bytes_are_no_picture() {
    let p = read(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>");
    assert_eq!(p.mime, "image/svg+xml");
    assert_eq!(p.facts.codes, CodeScan::NotTried);
    assert_eq!(p.stop, None);
    let budget = Budget::new(Limits::default());
    let mut limits = ScanLimits::for_budget(&budget);
    assert_eq!(read_picture(b"plain words", &mut limits, &budget), None);
    assert_eq!(read_picture(b"", &mut limits, &budget), None);
}

#[test]
fn huge_header_is_not_decoded() {
    let png = png_header_only(65_535, 65_535);
    let before = rezzer_picture::work_steps().unwrap_or(0);
    let p = read(&png);
    let steps = rezzer_picture::work_steps().unwrap_or(0) - before;
    assert!(steps < 100, "{steps}");
    assert_eq!(why(&p), "over the pixel limit");
    assert_eq!(p.facts.width, Some(65_535));
}

/// Text that starts like a GIF is of that type, but nothing in it is decoded. The unpacked
/// bytes do not move.
#[test]
fn no_header_no_decode() {
    let budget = Budget::new(Limits::default());
    let left = budget.unpacked_left();
    let p = read_with(b"GIF89a is the name of a format", &budget);
    assert_eq!(p.mime, "image/gif");
    assert_eq!(p.facts.width, None);
    assert_eq!(why(&p), "the picture size is not readable");
    assert_eq!(budget.unpacked_left(), left);
}

/// Bytes that belong to no segment stand before a marker of some JPEGs: the header is found
/// behind them, as the decoder finds it, and the code is read.
#[test]
fn a_jpeg_with_bytes_between_its_segments_is_read() {
    let (gray, w, h) = block_code();
    let jpeg = jpeg_gray(&gray, w, h);
    let first = 4 + usize::from(u16::from_be_bytes([jpeg[4], jpeg[5]])) - 2;
    let with = |junk: &[u8]| {
        let mut j = jpeg.clone();
        j.splice(first + 2..first + 2, junk.iter().copied());
        j
    };
    for junk in [&[0u8; 5][..], &[0xff, 0], &[0xff, 0, 7, 0xff, 0xff]] {
        let p = read(&with(junk));
        assert_eq!((p.facts.width, p.facts.height), (Some(w), Some(h)));
        assert_eq!(p.codes.len(), 1, "{junk:?}: {:?}", p.stop);
    }
    // Behind a restart or a second start no header is looked for: no size, no decode.
    for stop in [0xd0, 0xd8] {
        let p = read(&with(&[0xff, stop]));
        assert_eq!(why(&p), "the picture size is not readable");
        assert!(p.codes.is_empty());
    }
}

/// `jpeg` as the first layer of a hierarchical JPEG of 1024 by 1024 pixels.
fn first_layer(jpeg: &[u8]) -> Vec<u8> {
    let head = [0xff, 0xde, 0, 11, 8, 4, 0, 4, 0, 1, 1, 0x11, 0];
    [&jpeg[..2], &head, &jpeg[2..]].concat()
}

/// The first frame of a hierarchical JPEG may be a smaller version of the picture. A code in it
/// is read, as in 0.2.1. Its size is not the picture's, so none is reported, and the cover is a
/// share of the layer.
#[test]
fn a_code_in_the_first_layer_of_a_hierarchical_jpeg_is_read() {
    let (gray, w, h) = block_code();
    let plain = read(&jpeg_gray(&gray, w, h));
    let p = read(&first_layer(&jpeg_gray(&gray, w, h)));
    let f = &p.facts;
    assert_eq!((f.width, f.height, f.bit_depth), (None, None, None));
    assert_eq!(f.colour, None);
    assert_eq!((p.codes.len(), &p.stop), (1, &None));
    assert_eq!(p.codes, plain.codes);
    assert_eq!(cover(&p), cover(&plain));
    assert!(p.one_layer_only && !plain.one_layer_only);
    // Behind the frame header the segment says nothing about that frame.
    let mut late = jpeg_gray(&gray, w, h);
    let scan = late.windows(2).position(|x| x == [0xff, 0xda]);
    let at = scan.expect("a scan");
    late.splice(at..at, first_layer(&late)[2..15].to_vec());
    let p = read(&late);
    assert_eq!((p.facts.width, p.codes.len()), (Some(w), 1));
    assert!(!p.one_layer_only);
}

/// No code in the layer says nothing about the finished picture.
#[test]
fn a_layer_without_a_code_does_not_say_that_the_picture_has_none() {
    let white = jpeg_gray(&[255; 64 * 64], 64, 64);
    assert_eq!(read(&white).facts.codes, CodeScan::NoneFound);
    let p = read(&first_layer(&white));
    assert_eq!(why(&p), "only one layer of the picture was read");
    assert_eq!((p.stop, p.one_layer_only), (None, true));
}

/// The layer passes the same checks as a picture before its decode.
#[test]
fn a_layer_is_checked_like_a_picture() {
    let (gray, w, h) = block_code();
    let layer = first_layer(&jpeg_gray(&gray, w, h));
    let sof = layer
        .windows(2)
        .position(|x| x == [0xff, 0xc0])
        .expect("a frame header");
    let sized = |side: u16| {
        let mut v = layer.clone();
        v[sof + 5..sof + 7].copy_from_slice(&side.to_be_bytes());
        v[sof + 7..sof + 9].copy_from_slice(&side.to_be_bytes());
        why(&read(&v)).to_string()
    };
    assert_eq!(sized(0), "the picture size is not readable");
    assert_eq!(sized(0xffff), "over the pixel limit");
    assert_eq!(sized(9_000), "the picture does not decode");
    let budget = Budget::new(Limits::default());
    let mut limits = ScanLimits {
        room: 1000,
        ..ScanLimits::for_budget(&budget)
    };
    let p = read_picture(&layer, &mut limits, &budget).expect("a picture");
    assert_eq!(why(&p), "over the memory limit");
}

/// A code whose place the decoder does not give covers a share that is not known: none is
/// claimed, so nobody takes the photo around it for a picture of a code.
#[test]
fn a_code_without_a_place_does_not_fill_the_photo() {
    use barcodes::{Symbology, encode};
    let m = encode::text(Symbology::DataMatrix, "AB12", &encode::Options::default());
    let (code, cw, _) = m.expect("a code").gray(1, 2, 0);
    let (w, h) = (300u32, 200u32);
    let mut gray = vec![200u8; (w * h) as usize];
    for (row, line) in code.chunks(cw as usize).enumerate() {
        let at = (row + 100) * w as usize + 150;
        gray[at..at + cw as usize].copy_from_slice(line);
    }
    let p = read(&gray_png(&gray, w, h));
    assert_eq!(p.codes.len(), 1);
    assert_eq!(cover(&p), [0.0, 0.0]);
}

#[test]
fn cover_counts_what_the_codes_take() {
    let code = |bounds, placed| barcodes::Code {
        symbology: barcodes::Symbology::QrCode,
        payload: barcodes::Payload::Text("x".into()),
        bytes: 1,
        bounds,
        placed,
    };
    let near = |got: [f32; 2], want: [f32; 2]| {
        let ok = got.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.001);
        assert!(ok, "{got:?} is not {want:?}");
    };
    let cover = |codes: &[barcodes::Code]| rezzer_picture::code_cover(codes, 100, 200);
    near(cover(&[code([10, 20, 60, 120], true)]), [0.5, 0.5]);
    // Side by side, the right one first: what lies between them is no code.
    let (left, right) = (code([0, 0, 40, 200], true), code([60, 0, 100, 200], true));
    near(cover(&[right.clone(), left.clone()]), [0.8, 1.0]);
    // One on the other counts once.
    near(cover(&[left.clone(), left.clone()]), [0.4, 1.0]);
    near(
        cover(&[left.clone(), code([20, 0, 60, 200], true)]),
        [0.6, 1.0],
    );
    // In opposite corners: they take 2 % of the picture, and so do the shares.
    let corners = [code([0, 0, 10, 20], true), code([90, 180, 100, 200], true)];
    let c = cover(&corners);
    near(c, [0.1414, 0.1414]);
    // Four along the diagonal are above, below or beside everything and take a quarter.
    let steps: Vec<_> = (0..4)
        .map(|k| code([25 * k, 50 * k, 25 * k + 25, 50 * k + 50], true))
        .collect();
    near(cover(&steps), [0.5, 0.5]);
    // Without a place it does not count, beside another one or alone.
    let lost = code([0, 0, 100, 200], false);
    near(
        cover(&[lost.clone(), code([10, 20, 60, 120], true)]),
        [0.5, 0.5],
    );
    near(cover(&[lost]), [0.0, 0.0]);
    // A box past the edge ends at the edge.
    near(cover(&[code([50, 100, 400, 400], true)]), [0.5, 0.5]);
    near(cover(&[code([300, 0, 400, 200], true)]), [0.0, 0.0]);
}

#[test]
fn unpacked_limit_refuses_the_decode() {
    let (gray, w, h) = small_code();
    let png = gray_png(&gray, w, h);
    let budget = |max_unpacked_bytes| {
        Budget::new(Limits {
            max_unpacked_bytes,
            ..Limits::default()
        })
    };
    let pixels = u64::from(w * h);
    let tight = budget(pixels - 1);
    let p = read_with(&png, &tight);
    assert_eq!(why(&p), "over the unpacked limit");
    assert!(p.codes.is_empty());
    // What was refused takes nothing: a smaller picture still fits.
    assert_eq!(tight.unpacked_left(), pixels - 1);
    assert_eq!(read_with(&code_png("y"), &tight).codes.len(), 1);
    let enough = budget(pixels);
    assert_eq!(read_with(&png, &enough).codes.len(), 1);
    assert_eq!(enough.unpacked_left(), 0, "the gray pixels are counted");
    assert_eq!(why(&read_with(&png, &enough)), "over the unpacked limit");
}

/// The other kinds count their pixels too.
#[test]
fn each_decoder_counts_its_pixels() {
    let (gray, w, h) = block_code();
    let size = (w as u16, h as u16);
    let rgb: Vec<u8> = gray.iter().flat_map(|&g| [g, g, g]).collect();
    let mut webp = Vec::new();
    WebPEncoder::new_lossless(&mut webp)
        .encode(&rgb, w, h, ExtendedColorType::Rgb8)
        .expect("webp");
    for bytes in [
        jpeg_gray(&gray, w, h),
        gif_of(size, &[((0, 0), size, &gray)]),
        webp,
    ] {
        let budget = Budget::new(Limits::default());
        let left = budget.unpacked_left();
        let p = read_with(&bytes, &budget);
        assert_eq!(
            left - budget.unpacked_left(),
            u64::from(w * h),
            "{}",
            p.mime
        );
    }
}

#[test]
fn memory_limit_refuses_the_decode() {
    let (gray, w, h) = small_code();
    let size = (w as u16, h as u16);
    for bytes in [
        gray_png(&gray, w, h),
        gif_of(size, &[((0, 0), size, &gray)]),
    ] {
        let budget = Budget::new(Limits {
            max_memory_bytes: 1 << 20,
            ..Limits::default()
        });
        let left = budget.unpacked_left();
        let p = read_with(&bytes, &budget);
        assert_eq!(why(&p), "over the memory limit");
        assert!(matches!(p.stop, Some(ScanStop::OverRoom { .. })));
        assert_eq!(budget.unpacked_left(), left, "nothing was unpacked");
    }
}

fn timed(max: Duration, step: Duration) -> Budget {
    let limits = Limits {
        max_time: max,
        ..Limits::default()
    };
    Budget::with_clock(limits, CancelToken::default(), Clock::steps(step))
}

#[test]
fn a_time_stop_is_said_and_noted() {
    let second = Duration::from_secs(1);
    let png = code_png("x");

    // The time of the read is over before the picture.
    let over = timed(second, second);
    let mut limits = ScanLimits::for_budget(&over);
    let p = read_picture(&png, &mut limits, &over).expect("a picture");
    assert_eq!(why(&p), "time limit");
    assert_eq!(p.facts.width, Some(116), "the facts stay");
    assert!(over.time_stopped());

    // The time of all scans is a quarter of 12 s: the second picture is past it.
    let shared = timed(12 * second, second);
    let mut limits = ScanLimits::for_budget(&shared);
    let p = read_picture(&png, &mut limits, &shared).expect("a picture");
    assert_eq!(p.codes.len(), 1);
    assert!(!shared.time_stopped());
    let p = read_picture(&png, &mut limits, &shared).expect("a picture");
    assert_eq!(why(&p), "time limit for code scans");
    assert!(shared.time_stopped());

    // One picture may take a twelfth of 12 ns: the scan itself is cut.
    let short = timed(Duration::from_nanos(12), Duration::ZERO);
    let p = read_with(&png, &short);
    assert_eq!(p.stop, Some(ScanStop::Time));
    assert_eq!(why(&p), "time limit");
    assert!(short.time_stopped());
}

#[test]
fn a_cancel_is_said_and_noted_wherever_it_comes() {
    let png = code_png("x");
    let mut stops = Vec::new();
    for questions in 0..4 {
        let budget = Budget::with_cancel(Limits::default(), CancelToken::after(questions));
        let p = read_with(&png, &budget);
        if p.stop.is_some() {
            assert_eq!(why(&p), "cancelled");
            assert!(budget.time_stopped());
            stops.extend(p.stop);
        }
    }
    assert!(stops.contains(&ScanStop::Stopped("cancelled")), "{stops:?}");
    assert!(stops.contains(&ScanStop::CancelledDuring), "{stops:?}");
}

/// A search that did not see the whole picture never says there is no code.
#[test]
fn a_part_searched_is_not_none_found() {
    let white = vec![255u8; 104 * 104];
    let size = (104u16, 104u16);
    let frame = ((0, 0), size, &white[..]);
    let p = read(&gif_of(size, &[frame, frame]));
    assert_eq!(why(&p), "only the first frame was scanned");
    assert!(p.first_frame_only);
    assert_eq!(
        read(&gif_of(size, &[frame])).facts.codes,
        CodeScan::NoneFound
    );

    let mut jpeg = jpeg_gray(&white, 104, 104);
    assert_eq!(read(&jpeg).facts.codes, CodeScan::NoneFound);
    jpeg.truncate(jpeg.len() - 2);
    let p = read(&jpeg);
    assert_eq!(why(&p), "the picture may be cut");
    assert!(p.may_be_cut);

    // A code that was read counts, and the flag stays.
    let (gray, w, h) = block_code();
    let mut jpeg = jpeg_gray(&gray, w, h);
    jpeg.truncate(jpeg.len() - 2);
    let p = read(&jpeg);
    assert!(matches!(p.facts.codes, CodeScan::Read { .. }));
    assert!(p.may_be_cut);
}

#[test]
fn a_picture_that_does_not_decode_says_so() {
    let mut png = code_png("x");
    png.truncate(60);
    assert_eq!(why(&read(&png)), "the picture does not decode");
}

#[test]
fn more_codes_than_the_limit_are_said() {
    let (gray, w, h) = small_code();
    let (other, ..) = qr_gray("y", 10);
    let side = w as usize;
    let pair: Vec<u8> = gray
        .chunks(side)
        .zip(other.chunks(side))
        .flat_map(|(a, b)| a.iter().chain(b).copied())
        .collect();
    let png = gray_png(&pair, 2 * w, h);
    let budget = Budget::new(Limits::default());
    let mut limits = ScanLimits::for_budget(&budget);
    let p = read_picture(&png, &mut limits, &budget).expect("a picture");
    assert_eq!((p.codes.len(), p.capped), (2, false));
    let c = cover(&p);
    assert!(
        c.iter().all(|&s| s > 0.8 && s < 0.9),
        "both codes count: {c:?}"
    );
    limits.codes.max_codes = 1;
    let p = read_picture(&png, &mut limits, &budget).expect("a picture");
    assert_eq!((p.codes.len(), p.capped), (1, true));
}

#[test]
fn identity_is_the_sha256_of_the_bytes() {
    // The hash of `GIF89a` as `shasum -a 256` gives it.
    let p = read(b"GIF89a");
    assert_eq!(p.facts.identity.as_deref(), Some(GIF89A_SHA256));
    assert_ne!(read(b"GIF89a ").facts.identity, p.facts.identity);
}

const GIF89A_SHA256: &str =
    "sha256:610f5ae4d76e332636a17bd357fd6ce99029316a99d320280d4d77a746bf29e8";

/// The parts of very long pictures take their time from the read's own small pool. When it is
/// used up the picture is not said to have no code, and the read is noted as cut by time.
#[test]
fn a_very_long_picture_uses_the_pool_of_the_read() {
    let (w, h) = (32_736u32, 20u32);
    let bars: Vec<u8> = (0..w * h)
        .map(|i| if (i % w) % 40 < 4 { 0 } else { 255 })
        .collect();
    let png = gray_png(&bars, w, h);
    // Time enough for the parts on any machine.
    let budget = Budget::new(Limits {
        max_time: Duration::from_secs(2_400),
        ..Limits::default()
    });
    let mut limits = ScanLimits::for_budget(&budget);
    let pool = limits.clock.parts();
    let p = read_picture(&png, &mut limits, &budget).expect("a picture");
    assert!(!p.parts_left_out && !budget.time_stopped());
    let left = limits.clock.parts();
    assert!(left < pool);
    limits.clock.spent_on_parts(left);
    let p = read_picture(&png, &mut limits, &budget).expect("a picture");
    assert!(p.parts_left_out && budget.time_stopped());
    assert_eq!(why(&p), "the time for very long pictures was used up");
}
