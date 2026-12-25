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
    read_picture(bytes, &ScanLimits::for_budget(budget), budget).expect("a picture")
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
    let (w, h) = (1200u32, 800u32);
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
    let limits = ScanLimits::for_budget(&budget);
    assert_eq!(read_picture(b"plain words", &limits, &budget), None);
    assert_eq!(read_picture(b"", &limits, &budget), None);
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

/// No size, no decode: also for a JPEG whose own decoder would find its header behind bytes that
/// do not belong there.
#[test]
fn a_jpeg_whose_header_is_not_found_is_not_decoded() {
    let (gray, w, h) = block_code();
    let mut jpeg = jpeg_gray(&gray, w, h);
    let first = 4 + usize::from(u16::from_be_bytes([jpeg[4], jpeg[5]])) - 2;
    jpeg.splice(first + 2..first + 2, [0u8; 5]);
    let codes = barcodes::Limits::default();
    let direct = rezzer_picture::codes::scan(&jpeg, "image/jpeg", &codes);
    assert_eq!(direct.codes.len(), 1, "{:?}", direct.stop);
    let p = read(&jpeg);
    assert_eq!(why(&p), "the picture size is not readable");
    assert!(p.codes.is_empty());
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
    let limits = ScanLimits::for_budget(&over);
    let p = read_picture(&png, &limits, &over).expect("a picture");
    assert_eq!(why(&p), "time limit");
    assert_eq!(p.facts.width, Some(116), "the facts stay");
    assert!(over.time_stopped());

    // The time of all scans is a quarter of 12 s: the second picture is past it.
    let shared = timed(12 * second, second);
    let limits = ScanLimits::for_budget(&shared);
    let p = read_picture(&png, &limits, &shared).expect("a picture");
    assert_eq!(p.codes.len(), 1);
    assert!(!shared.time_stopped());
    let p = read_picture(&png, &limits, &shared).expect("a picture");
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
    let p = read_picture(&png, &limits, &budget).expect("a picture");
    assert_eq!((p.codes.len(), p.capped), (2, false));
    let c = cover(&p);
    assert!(c[0] > 0.92 && c[1] < 0.9, "both codes count: {c:?}");
    limits.codes.max_codes = 1;
    let p = read_picture(&png, &limits, &budget).expect("a picture");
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
