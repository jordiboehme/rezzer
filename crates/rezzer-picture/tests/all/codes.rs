// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The barcode scan of one PNG or JPEG: the size, the data floor and the memory room checked
//! before any decode, damaged pictures said, and the forms the decoders read.

use std::time::Duration;

use barcodes::Symbology;
use barcodes::encode::{self, Options};
use rezzer_picture::codes::{ScanClock, ScanStop, scan, scan_with};

use crate::pictures::*;

/// The work of this thread so far: this crate and the barcode decoder.
fn steps() -> (u64, u64) {
    (
        rezzer_picture::work_steps().unwrap_or(0),
        barcodes::work_steps().unwrap_or(0),
    )
}

#[test]
fn picture_over_max_pixels_is_not_decoded() {
    for (name, bytes, mime) in [
        ("png", qr_png(URL), "image/png"),
        ("jpeg", qr_jpeg(URL), "image/jpeg"),
    ] {
        let pixels = {
            let (_, w, h) = qr_gray(URL, if mime == "image/png" { 4 } else { 8 });
            u64::from(w) * u64::from(h)
        };
        // One pixel under the picture: not decoded, not scanned.
        let small = barcodes::Limits {
            max_pixels: pixels - 1,
            ..barcodes::Limits::default()
        };
        let before = steps();
        let s = scan(&bytes, mime, &small);
        let after = steps();
        assert!(s.codes.is_empty(), "{name}");
        assert_eq!(
            s.stop,
            Some(ScanStop::TooLarge {
                pixels,
                max: pixels - 1
            }),
            "{name}"
        );
        assert_eq!(after.1, before.1, "{name}: the decoder was not called");
        assert!(
            after.0 - before.0 < pixels / 256,
            "{name}: no decode work, {} steps",
            after.0 - before.0
        );
        // Exactly the picture: decoded and read.
        let fits = barcodes::Limits {
            max_pixels: pixels,
            ..barcodes::Limits::default()
        };
        let s = scan(&bytes, mime, &fits);
        assert_eq!(s.stop, None, "{name}");
        assert_eq!(s.codes.len(), 1, "{name}");
        assert_eq!(s.codes[0].text.as_deref(), Some(URL), "{name}");
    }
}

/// Carry 2: a header that says less than the data holds decodes only what the header says:
/// the decode never reads past its size, and nothing panics.
#[test]
fn a_header_smaller_than_its_data_decodes_only_its_size() {
    // The pixels of a QR code written under a header of 100 rows, fewer than half of them.
    let (gray, w, h) = qr_gray(URL, 8);
    assert!(h > 200, "{h}");
    let full = png_of(png::ColorType::Grayscale, &gray, w, h);
    let mut short = full.clone();
    short[20..24].copy_from_slice(&100u32.to_be_bytes());
    let crc = crc32(&short[12..29]);
    short[29..33].copy_from_slice(&crc.to_be_bytes());
    let tight = barcodes::Limits {
        max_pixels: u64::from(w) * 100,
        ..barcodes::Limits::default()
    };
    let s = scan(&short, "image/png", &tight);
    // The top 100 rows hold no whole code.
    assert!(s.codes.is_empty(), "{:?}", s.codes);
    assert!(
        matches!(s.stop, None | Some(ScanStop::Damaged)),
        "{:?}",
        s.stop
    );
    // The same for a JPEG whose frame says fewer rows.
    let jpeg = qr_jpeg(URL);
    let mut short = jpeg.clone();
    let sof = short
        .windows(2)
        .position(|w| w == [0xff, 0xc0])
        .expect("frame");
    short[sof + 5..sof + 7].copy_from_slice(&96u16.to_be_bytes());
    let s = scan(&short, "image/jpeg", &tight);
    assert!(s.codes.is_empty(), "{:?}", s.codes);
}

/// A QR code drawn on a transparent background (black on alpha 0, as many exports write it)
/// is read on white, as a browser shows it.
#[test]
fn transparent_png_is_read_on_white() {
    let (gray, w, h) = qr_gray(URL, 4);
    // Dark modules opaque black, light ones transparent black.
    let rgba: Vec<u8> = gray
        .iter()
        .flat_map(|&g| if g == 0 { [0, 0, 0, 255] } else { [0, 0, 0, 0] })
        .collect();
    let png = png_of(png::ColorType::Rgba, &rgba, w, h);
    let s = scan(&png, "image/png", &barcodes::Limits::default());
    assert_eq!(s.stop, None);
    assert_eq!(s.codes.len(), 1);
    assert_eq!(s.codes[0].text.as_deref(), Some(URL));
}

/// A code whose payload is no text keeps its bytes as base64, padding included: fixed
/// strings (RFC 4648 alphabet), not a second writer.
#[test]
fn byte_payload_is_kept_as_base64() {
    for (payload, expected) in [
        // Control bytes are no text.
        (vec![0x00u8], "AA=="),
        (vec![0x00, 0x01], "AAE="),
        (vec![0x00, 0xff, 0x80], "AP+A"),
        (
            vec![0x00, 0xff, 0x80, 0x01, 0x7f, 0xc3, 0x28, 0x10, 0x02],
            "AP+AAX/DKBAC",
        ),
    ] {
        let (gray, w, h) = encode::bytes(Symbology::QrCode, &payload, &Options::default())
            .expect("encode")
            .gray(4, 4, 0);
        let png = png_of(png::ColorType::Grayscale, &gray, w, h);
        let s = scan(&png, "image/png", &barcodes::Limits::default());
        assert_eq!(s.codes.len(), 1, "{payload:?}: {:?}", s.stop);
        assert_eq!(s.codes[0].text, None, "{payload:?}");
        assert_eq!(s.codes[0].base64.as_deref(), Some(expected), "{payload:?}");
        assert_eq!(s.codes[0].bytes, payload.len() as u64);
    }
}

/// The PNG forms code generators write: 1-bit gray, a palette with and without
/// transparency, 16-bit gray and interlaced 8-bit gray. Each reads the code.
#[test]
fn png_forms_of_code_generators_are_read() {
    let (gray, w, h) = qr_gray(URL, 4);
    let mut forms: Vec<(&str, Vec<u8>)> = Vec::new();
    // 1-bit gray, rows packed from the most significant bit.
    let row_bytes = w.div_ceil(8) as usize;
    let mut packed = vec![0u8; row_bytes * h as usize];
    for y in 0..h as usize {
        for x in 0..w as usize {
            if gray[y * w as usize + x] != 0 {
                packed[y * row_bytes + x / 8] |= 0x80 >> (x % 8);
            }
        }
    }
    let mut out = Vec::new();
    let mut e = png::Encoder::new(&mut out, w, h);
    e.set_color(png::ColorType::Grayscale);
    e.set_depth(png::BitDepth::One);
    let mut wr = e.write_header().expect("header");
    wr.write_image_data(&packed).expect("data");
    wr.finish().expect("finish");
    forms.push(("1-bit gray", out));
    // A palette of black and white, with no transparency and with a transparent white (which
    // is read on white).
    let index: Vec<u8> = gray.iter().map(|&g| u8::from(g != 0)).collect();
    for trns in [None, Some(vec![255u8, 0])] {
        let mut out = Vec::new();
        let mut e = png::Encoder::new(&mut out, w, h);
        e.set_color(png::ColorType::Indexed);
        e.set_depth(png::BitDepth::Eight);
        e.set_palette(vec![0u8, 0, 0, 255, 255, 255]);
        let name = if let Some(t) = trns {
            e.set_trns(t);
            "palette with transparency"
        } else {
            "palette"
        };
        let mut wr = e.write_header().expect("header");
        wr.write_image_data(&index).expect("data");
        wr.finish().expect("finish");
        forms.push((name, out));
    }
    // 16-bit gray, big-endian samples.
    let wide: Vec<u8> = gray.iter().flat_map(|&g| [g, g]).collect();
    let mut out = Vec::new();
    let mut e = png::Encoder::new(&mut out, w, h);
    e.set_color(png::ColorType::Grayscale);
    e.set_depth(png::BitDepth::Sixteen);
    let mut wr = e.write_header().expect("header");
    wr.write_image_data(&wide).expect("data");
    wr.finish().expect("finish");
    forms.push(("16-bit gray", out));
    // Interlaced (Adam7) 8-bit gray.
    forms.push((
        "interlaced",
        png_raw(w, h, 8, 0, 1, &adam7_rows(&gray, w, h)),
    ));
    // The hand writer itself, not interlaced, as a check of the writer.
    let plain: Vec<u8> = gray
        .chunks(w as usize)
        .flat_map(|r| std::iter::once(0).chain(r.iter().copied()))
        .collect();
    forms.push(("hand-written", png_raw(w, h, 8, 0, 0, &plain)));
    for (name, png) in forms {
        let s = scan(&png, "image/png", &barcodes::Limits::default());
        assert_eq!(s.stop, None, "{name}");
        assert_eq!(s.codes.len(), 1, "{name}");
        assert_eq!(s.codes[0].text.as_deref(), Some(URL), "{name}");
    }
}

/// A JPEG wider than the decoder's own default cap of 16,384 pixels is decoded: the pixel
/// limit is the one bound.
#[test]
fn a_jpeg_wider_than_16384_is_decoded() {
    let (w, h) = (16_392u32, 8u32);
    let jpeg = jpeg_gray(&vec![255u8; (w * h) as usize], w, h);
    let s = scan(&jpeg, "image/jpeg", &barcodes::Limits::default());
    assert_eq!(s.stop, None);
    assert!(s.codes.is_empty());
}

/// Finding 1, JPEG data floor: one bit a block at the least (T.81: each block of a DC scan
/// is at least one Huffman code of one bit or more). At the floor it decodes; one byte under
/// it is refused before any pixel is decoded.
#[test]
fn jpeg_data_floor_both_ways() {
    let (w, h) = (512, 512);
    let floor = blocks(w, h) / 8;
    let at = scan(
        &jpeg_dc_floor(w, h, floor),
        "image/jpeg",
        &barcodes::Limits::default(),
    );
    assert_eq!(at.stop, None);
    let before = steps();
    let under = scan(
        &jpeg_dc_floor(w, h, floor - 1),
        "image/jpeg",
        &barcodes::Limits::default(),
    );
    let after = steps();
    assert_eq!(under.stop, Some(ScanStop::Damaged));
    assert_eq!(after.1, before.1, "no decoder call");
    assert!(after.0 - before.0 < 100, "{} steps", after.0 - before.0);
}

/// Finding 1: a JPEG of 150 bytes that says 10,000 by 10,000 is refused before the decode
/// (the floor is 195,313 entropy bytes), as is one of four components.
#[test]
fn a_tiny_jpeg_of_a_huge_frame_is_refused_before_decoding() {
    for (name, bytes) in [
        ("gray", jpeg_dc_floor(10_000, 10_000, 8)),
        ("baseline", {
            let mut j = jpeg_gray(&[255u8; 64], 8, 8);
            let sof = j.windows(2).position(|w| w == [0xff, 0xc0]).expect("frame");
            j[sof + 5..sof + 9].copy_from_slice(&[0x27, 0x10, 0x27, 0x10]);
            j
        }),
    ] {
        let before = steps();
        let s = scan(&bytes, "image/jpeg", &barcodes::Limits::default());
        let after = steps();
        assert_eq!(s.stop, Some(ScanStop::Damaged), "{name}");
        assert_eq!(after.1, before.1, "{name}");
        assert!(after.0 - before.0 < 100, "{name}: {}", after.0 - before.0);
        assert!(s.held < 4096, "{name}: {}", s.held);
    }
}

/// Finding 1, PNG data floor: deflate gives at most 258 bytes for a length and distance pair
/// of two one-bit codes (RFC 1951 3.2.5 and 3.2.7), so the image data holds at least the
/// raw size / 1032 bytes. A real picture packed as tight as the encoder can decodes; the same
/// header with less data than the floor is refused before any decode.
#[test]
fn png_data_floor_both_ways() {
    let (w, h) = (2000u32, 2000u32);
    let white = vec![255u8; (w * h) as usize];
    let mut tight = Vec::new();
    let mut e = png::Encoder::new(&mut tight, w, h);
    e.set_color(png::ColorType::Grayscale);
    e.set_depth(png::BitDepth::Eight);
    e.set_compression(png::Compression::High);
    let mut wr = e.write_header().expect("header");
    wr.write_image_data(&white).expect("data");
    wr.finish().expect("finish");
    let s = scan(&tight, "image/png", &barcodes::Limits::default());
    assert_eq!(s.stop, None, "{} bytes", tight.len());
    // Image data one byte under the floor, (2000 * 2000) / 1032 = 3876 bytes: a valid zlib
    // stream of one stored block (11 bytes of framing) whose rows decode until they end.
    let floor = (u64::from(w) * u64::from(h)).div_ceil(1032) as usize;
    let raw = vec![0u8; floor - 1 - 11];
    let cut = png_raw(w, h, 8, 0, 0, &raw);
    let before = steps();
    let s = scan(&cut, "image/png", &barcodes::Limits::default());
    let after = steps();
    assert_eq!(s.stop, Some(ScanStop::Damaged));
    assert_eq!(after.1, before.1);
    assert!(after.0 - before.0 < 100, "{}", after.0 - before.0);
    assert_eq!(s.held, 0);
}

/// Finding 1: the gray buffer of a PNG grows with the rows that arrive: a 10,000 by 1,000
/// header over data for less than one row holds about one row, not ten million bytes.
#[test]
fn png_gray_buffer_grows_with_the_rows() {
    let (w, h) = (10_000u32, 1_000u32);
    // Stored deflate data of a row and a half: past the floor (9,690 bytes).
    let raw = vec![0u8; 15_000];
    let png = png_raw(w, h, 8, 0, 0, &raw);
    let s = scan(&png, "image/png", &barcodes::Limits::default());
    assert_eq!(s.stop, Some(ScanStop::Damaged));
    assert!(
        s.held >= u64::from(w) && s.held <= 2 * u64::from(w),
        "{}",
        s.held
    );
}

/// Finding 2: the scan time of a read, as the PDF reader has it: a quarter of the read's time
/// in all, ending an eighth before its end, at most min(10 s, max_time / 12) a picture, and
/// never more than what is left.
#[test]
fn scan_clock_follows_the_read() {
    let s = Duration::from_secs;
    let c = ScanClock::new(s(120), s(0));
    assert_eq!(c.next(s(0)), Ok(s(10)));
    // Near the end of the quarter, the time left bounds the picture.
    assert_eq!(c.next(s(25)), Ok(s(5)));
    assert_eq!(c.next(s(30)), Err("scan time"));
    // Past the read's own limit it is the read's time.
    assert_eq!(c.next(s(121)), Err("time"));
    // A short read: 12 s gives 1 s a picture and 3 s in all.
    let c = ScanClock::new(s(12), s(0));
    assert_eq!(c.next(s(0)), Ok(s(1)));
    assert_eq!(
        c.next(Duration::from_millis(2500)),
        Ok(Duration::from_millis(500))
    );
    assert_eq!(c.next(s(3)), Err("scan time"));
    // Scans that start late end an eighth before the read's end: at 100 s of 120, 5 s.
    let c = ScanClock::new(s(120), s(100));
    assert_eq!(c.next(s(104)), Ok(s(1)));
    assert_eq!(c.next(s(105)), Err("scan time"));
    // A read with no time left scans nothing.
    let c = ScanClock::new(s(0), Duration::from_nanos(1));
    assert_eq!(c.next(Duration::from_nanos(1)), Err("time"));
}

/// The parts of very long pictures take no time from any scan: every picture of a read gets the
/// time it gets without them, however much they take, and all of it ends before the read does.
#[test]
fn the_parts_of_long_pictures_take_nothing_from_later_scans() {
    let s = Duration::from_secs;
    // What each picture's own scan and its parts would take, in seconds.
    let pictures = [
        (3, 9),
        (4, 2),
        (9, 30),
        (1, 0),
        (6, 6),
        (4, 4),
        (2, 1),
        (5, 0),
        (3, 1),
    ];
    let read = |with_parts: bool, start: u64| {
        let max = s(120);
        let mut clock = ScanClock::new(max, s(start));
        let mut at = s(start);
        let mut in_parts = Duration::ZERO;
        let mut given = Vec::new();
        for (own, parts) in pictures {
            let time = clock.next(at);
            given.push(time);
            let Ok(time) = time else { continue };
            at += time.min(s(own));
            if with_parts {
                let took = s(parts).min(clock.parts());
                clock.spent_on_parts(took);
                at += took;
                in_parts += took;
            }
        }
        (given, at, in_parts)
    };
    for start in [0, 70, 88, 100] {
        let (alone, end, _) = read(false, start);
        let (given, later, in_parts) = read(true, start);
        assert_eq!(given, alone, "first scan at {start} s");
        assert_eq!(in_parts, s(5), "a 24th of the read");
        assert_eq!(later, end + in_parts);
        assert!(later < s(120), "{later:?}");
    }
    assert!(read(false, 0).0.contains(&Err("scan time")), "not used up");
    // Never past the read's own end, whatever a last call took.
    let mut clock = ScanClock::new(s(120), s(100));
    clock.spent_on_parts(s(60));
    assert_eq!(clock.parts(), Duration::ZERO);
    assert_eq!(clock.next(s(120)), Err("scan time"));
}

/// A very long picture whose parts have no time is read as a whole, and says that they are
/// missing; the time of the read holds what they took.
#[test]
fn a_long_picture_without_time_for_its_parts_says_so() {
    let (w, h) = (32_736u32, 20u32);
    let bars: Vec<u8> = (0..w * h)
        .map(|i| if (i % w) % 40 < 4 { 0 } else { 255 })
        .collect();
    let png = png_of(png::ColorType::Grayscale, &bars, w, h);
    let limits = |parts: u64| barcodes::Limits {
        time: Duration::from_secs(60),
        parts_time: Duration::from_secs(parts),
        ..barcodes::Limits::default()
    };
    let s = scan(&png, "image/png", &limits(0));
    assert_eq!((s.stop, s.parts_left_out), (None, true));
    let s = scan(&png, "image/png", &limits(60));
    assert_eq!((s.stop, s.parts_left_out), (None, false));
    assert!(s.parts_time > Duration::ZERO);
}

/// Finding 2: a cancel reaches a running scan through the stop the decoder asks for.
#[test]
fn a_cancel_stops_a_running_scan() {
    let s = scan_with(
        &qr_png(URL),
        "image/png",
        &barcodes::Limits::default(),
        u64::MAX,
        &|| true,
    );
    // A cancel seen inside the scan is its own stop: the codes read until then are kept.
    assert_eq!(s.stop, Some(ScanStop::CancelledDuring));
    assert!(s.codes.is_empty());
}

/// Finding 5: a scan out of time is a Time stop that keeps what it found; zero time ends it
/// before the first decoder call.
#[test]
fn a_scan_out_of_time_is_a_time_stop() {
    let limits = barcodes::Limits {
        time: Duration::ZERO,
        ..barcodes::Limits::default()
    };
    let s = scan(&qr_png(URL), "image/png", &limits);
    assert_eq!(s.stop, Some(ScanStop::Time));
    assert!(s.codes.is_empty());
}

/// Finding 3: a whole JPEG without its end marker is decoded (strictly) and read; one cut
/// short without it is damaged; a thumbnail in an APP1 segment with its own end marker does
/// not make a cut picture whole.
#[test]
fn jpeg_without_end_marker() {
    let jpeg = qr_jpeg(URL);
    let whole = jpeg[..jpeg.len() - 2].to_vec();
    let s = scan(&whole, "image/jpeg", &barcodes::Limits::default());
    assert_eq!(s.stop, None);
    assert_eq!(s.codes.len(), 1);
    assert_eq!(s.codes[0].text.as_deref(), Some(URL));
    // Ruling of fix round 2: every JPEG decodes non-strict. A cut file over its floor is
    // scanned (strict decoding refused it); the gray the decoder fills in cannot make a
    // wrong code.
    let cut = jpeg[..jpeg.len() * 3 / 4].to_vec();
    let s = scan(&cut, "image/jpeg", &barcodes::Limits::default());
    assert_eq!(s.stop, None);
    assert!(s.codes.iter().all(|c| c.text.as_deref() == Some(URL)));
}

/// A thumbnail (a whole small JPEG with data and an end marker) inside APP1 is skipped by
/// its length: the floor counts the picture's own scan, so a frame of no data after it is
/// damaged.
#[test]
fn a_thumbnail_does_not_feed_the_floor() {
    let thumb = qr_jpeg(URL);
    let mut app1 = vec![0xff, 0xe1];
    app1.extend(((2 + 6 + thumb.len()) as u16).to_be_bytes());
    app1.extend(b"Exif\0\0");
    app1.extend(&thumb);
    let bomb = jpeg_dc_floor(2_000, 2_000, 8);
    let mut j = vec![0xff, 0xd8];
    j.extend(&app1);
    j.extend(&bomb[2..]);
    let before = steps();
    let s = scan(&j, "image/jpeg", &barcodes::Limits::default());
    assert_eq!(s.stop, Some(ScanStop::Damaged));
    assert_eq!(steps().1, before.1);
}

/// N1: only entropy bytes count for the floor: bytes after the end marker and marker
/// segments between the data (COM padding) do not.
#[test]
fn padding_does_not_feed_the_jpeg_floor() {
    // 10,000 by 10,000 needs 195,313 entropy bytes.
    let mut zeros = jpeg_dc_floor(10_000, 10_000, 8);
    zeros.extend(vec![0u8; 195_400]);
    let mut com = jpeg_dc_floor(10_000, 10_000, 8);
    let eoi = com.len() - 2;
    let mut pad = Vec::new();
    for _ in 0..4 {
        pad.extend([0xff, 0xfe]);
        pad.extend(65_000u16.to_be_bytes());
        pad.extend(vec![b'x'; 64_998]);
    }
    com.splice(eoi..eoi, pad);
    for (name, j) in [("zeros after the end", zeros), ("COM padding", com)] {
        let before = steps();
        let s = scan(&j, "image/jpeg", &barcodes::Limits::default());
        let after = steps();
        assert_eq!(s.stop, Some(ScanStop::Damaged), "{name}");
        assert_eq!(after.1, before.1, "{name}");
        assert_eq!(s.held, 0, "{name}");
    }
    // Restart markers and stuffed bytes inside the data: a stuffed FF 00 is one byte.
    let (w, h) = (512, 512);
    let floor = w * h / 64 / 8;
    let at = jpeg_dc_floor(w as u32, h as u32, floor);
    assert_eq!(
        scan(&at, "image/jpeg", &barcodes::Limits::default()).stop,
        None
    );
}

/// N3: junk bytes between header segments are skipped, as libjpeg and the decoder do.
#[test]
fn junk_between_jpeg_segments_is_skipped() {
    let jpeg = qr_jpeg(URL);
    // After the quantization table (SOI 2 bytes, DQT 69 bytes).
    let mut j = jpeg[..71].to_vec();
    j.extend([0, 0, 0, 0]);
    j.extend(&jpeg[71..]);
    let s = scan(&j, "image/jpeg", &barcodes::Limits::default());
    assert_eq!(s.stop, None);
    assert_eq!(s.codes.len(), 1);
}

/// N4: the floor comes before the room: a tiny file of a huge frame is damaged, whatever
/// its decode would need.
#[test]
fn the_floor_is_checked_before_the_room() {
    let bomb = jpeg_dc_floor(10_000, 10_000, 8);
    let s = scan_with(
        &bomb,
        "image/jpeg",
        &barcodes::Limits::default(),
        1_000,
        &|| false,
    );
    assert_eq!(s.stop, Some(ScanStop::Damaged));
    let png = png_header_only(10_000, 10_000);
    let s = scan_with(
        &png,
        "image/png",
        &barcodes::Limits::default(),
        1_000,
        &|| false,
    );
    assert_eq!(s.stop, Some(ScanStop::Damaged));
}

/// N5: the gray buffer of a full PNG never holds more than the picture.
#[test]
fn png_gray_buffer_stops_at_the_picture() {
    let (gray, w, h) = qr_gray(URL, 4);
    let s = scan(
        &png_of(png::ColorType::Grayscale, &gray, w, h),
        "image/png",
        &barcodes::Limits::default(),
    );
    assert_eq!(s.codes.len(), 1);
    assert_eq!(s.held, u64::from(w) * u64::from(h));
}

/// N9 (MF5): image data exactly at the PNG floor is decoded (here two rows arrive before
/// the data ends); one byte under it is not.
#[test]
fn png_exactly_at_the_floor_is_decoded() {
    // 1000 by 2077 gray: ceil(2,077,000 / 1032) = 2013 bytes; a stored stream of two rows
    // (2 x 1001 bytes) is 2002 + 11 = 2013 bytes.
    let (w, h) = (1_000u32, 2_077u32);
    assert_eq!((u64::from(w) * u64::from(h)).div_ceil(1032), 2013);
    let at = png_raw(w, h, 8, 0, 0, &vec![0u8; 2002]);
    let s = scan(&at, "image/png", &barcodes::Limits::default());
    assert_eq!(s.stop, Some(ScanStop::Damaged));
    assert!(s.held >= u64::from(w), "{}", s.held);
    let under = png_raw(w, h, 8, 0, 0, &vec![0u8; 2001]);
    let s = scan(&under, "image/png", &barcodes::Limits::default());
    assert_eq!(s.stop, Some(ScanStop::Damaged));
    assert_eq!(s.held, 0);
}

/// The need of a JPEG as `scan_with` reports it with no room.
fn need_of(j: &[u8]) -> u64 {
    match scan_with(j, "image/jpeg", &barcodes::Limits::default(), 0, &|| false).stop {
        Some(ScanStop::OverRoom { need, room: 0 }) => need,
        other => panic!("{other:?}"),
    }
}

/// N2 and N9 (MF7): a sequential JPEG whose first scan holds fewer components than the
/// frame, and a progressive one, hold the coefficients of every block (128 bytes a block):
/// the room counts them, both ways.
#[test]
fn coefficients_count_in_the_room() {
    let (gray, w, h) = qr_gray(URL, 8);
    let flat = vec![128u8; gray.len()];
    let blocks = u64::from(w / 8) * u64::from(h / 8);
    let interleaved = jpeg_planes(&[&gray, &flat, &flat], w, h, None);
    let separate = jpeg_separate_scans(&[&gray, &flat, &flat], w, h);
    let s = scan(&separate, "image/jpeg", &barcodes::Limits::default());
    assert_eq!(s.codes.len(), 1, "{:?}", s.stop);
    assert_eq!(need_of(&separate), need_of(&interleaved) + 3 * blocks * 128);
    let need = need_of(&separate);
    let limits = barcodes::Limits::default();
    assert_eq!(
        scan_with(&separate, "image/jpeg", &limits, need, &|| false).stop,
        None
    );
    assert_eq!(
        scan_with(&separate, "image/jpeg", &limits, need - 1, &|| false).stop,
        Some(ScanStop::OverRoom {
            need,
            room: need - 1
        })
    );
    // Progressive: the DC-only floor picture against a baseline gray of the same size.
    let progressive = jpeg_dc_floor(w, h, (blocks as usize).div_ceil(8));
    let baseline = jpeg_gray(&vec![128u8; gray.len()], w, h);
    assert_eq!(need_of(&progressive), need_of(&baseline) + blocks * 128);
}

/// Finding 5: CMYK (Adobe transform 0) and YCCK (transform 2) JPEGs are read through RGB.
/// Adobe files store ink inverted (255 is no ink), as the decoder reads them.
#[test]
fn cmyk_and_ycck_jpegs_are_read() {
    let (gray, w, h) = qr_gray(URL, 8);
    let flat = |v: u8| vec![v; gray.len()];
    let (c, m, y) = (flat(255), flat(255), flat(255));
    let cmyk = jpeg_planes(&[&c, &m, &y, &gray], w, h, Some(0));
    let (cb, cr, k) = (flat(128), flat(128), flat(255));
    let ycck = jpeg_planes(&[&gray, &cb, &cr, &k], w, h, Some(2));
    for (name, j) in [("cmyk", cmyk), ("ycck", ycck)] {
        let s = scan(&j, "image/jpeg", &barcodes::Limits::default());
        assert_eq!(s.stop, None, "{name}");
        assert_eq!(s.codes.len(), 1, "{name}");
        assert_eq!(s.codes[0].text.as_deref(), Some(URL), "{name}");
    }
}

/// Finding 5: gray with alpha on a transparent background, and a red code on white (luma
/// weights), are read.
#[test]
fn gray_alpha_and_red_pngs_are_read() {
    let (gray, w, h) = qr_gray(URL, 4);
    let ga: Vec<u8> = gray
        .iter()
        .flat_map(|&g| if g == 0 { [0, 255] } else { [0, 0] })
        .collect();
    let red: Vec<u8> = gray
        .iter()
        .flat_map(|&g| if g == 0 { [255, 0, 0] } else { [255, 255, 255] })
        .collect();
    for (name, png) in [
        (
            "gray alpha",
            png_of(png::ColorType::GrayscaleAlpha, &ga, w, h),
        ),
        ("red", png_of(png::ColorType::Rgb, &red, w, h)),
    ] {
        let s = scan(&png, "image/png", &barcodes::Limits::default());
        assert_eq!(s.stop, None, "{name}");
        assert_eq!(s.codes.len(), 1, "{name}");
    }
}

/// R2: in a sequential frame whose first scan holds every component, the decoder stops at
/// the first marker after that scan, so data of a later scan does not feed the floor.
#[test]
fn a_later_scan_of_a_full_first_scan_does_not_feed_the_floor() {
    let (w, h) = (512u32, 512u32);
    let floor = blocks(w, h) / 8;
    let first = jpeg_two_scans(w, h, floor, false);
    let s = scan_with(
        &first,
        "image/jpeg",
        &barcodes::Limits::default(),
        0,
        &|| false,
    );
    assert!(
        matches!(s.stop, Some(ScanStop::OverRoom { .. })),
        "{:?}",
        s.stop
    );
    let later = jpeg_two_scans(w, h, floor, true);
    let s = scan_with(
        &later,
        "image/jpeg",
        &barcodes::Limits::default(),
        0,
        &|| false,
    );
    assert_eq!(s.stop, Some(ScanStop::Damaged));
    // The reviewer's f8: 10,000 by 10,000 with 195,400 bytes in the second scan.
    let f8 = jpeg_two_scans(10_000, 10_000, 195_400, true);
    let before = steps();
    let s = scan(&f8, "image/jpeg", &barcodes::Limits::default());
    assert_eq!(s.stop, Some(ScanStop::Damaged));
    assert_eq!(steps().1, before.1);
}

/// R3: a stuffed `FF 00` counts one entropy byte and a restart marker none, both ways: at
/// the floor the room is asked (the floor passed), one byte under it the file is damaged.
#[test]
fn stuffed_bytes_and_restarts_count_as_written() {
    let (w, h) = (512u32, 512u32);
    let floor = blocks(w, h) / 8;
    let data = |pairs: usize| {
        let mut d = Vec::new();
        for i in 0..pairs {
            d.extend([0xff, 0x00, 0xff, 0xd0 + (i % 8) as u8]);
        }
        d
    };
    let at = jpeg_dc_data(w, h, &data(floor));
    let s = scan_with(&at, "image/jpeg", &barcodes::Limits::default(), 0, &|| {
        false
    });
    assert!(
        matches!(s.stop, Some(ScanStop::OverRoom { .. })),
        "{:?}",
        s.stop
    );
    let under = jpeg_dc_data(w, h, &data(floor - 1));
    let s = scan_with(
        &under,
        "image/jpeg",
        &barcodes::Limits::default(),
        0,
        &|| false,
    );
    assert_eq!(s.stop, Some(ScanStop::Damaged));
}
