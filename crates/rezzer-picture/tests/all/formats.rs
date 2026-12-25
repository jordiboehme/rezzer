// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! GIF, WebP and BMP: each reads its codes, and each is checked against its size, its data
//! floor and the memory room before its decoder sees it.

use image::ExtendedColorType;
use image::codecs::{bmp::BmpEncoder, webp::WebPEncoder};
use rezzer_picture::codes::{ScanStop, Scanned, scan, scan_with};

use crate::pictures::*;

const GIF: &str = "image/gif";
const WEBP: &str = "image/webp";
const BMP: &str = "image/bmp";

fn read(bytes: &[u8], mime: &str) -> Scanned {
    scan(bytes, mime, &barcodes::Limits::default())
}

fn within(bytes: &[u8], mime: &str, room: u64) -> Scanned {
    scan_with(bytes, mime, &barcodes::Limits::default(), room, &|| false)
}

fn assert_reads(name: &str, bytes: &[u8], mime: &str) {
    let s = read(bytes, mime);
    assert_eq!(s.stop, None, "{name}");
    assert_eq!(s.codes.len(), 1, "{name}");
    assert_eq!(s.codes[0].text.as_deref(), Some(URL), "{name}");
}

fn rgb(gray: &[u8]) -> Vec<u8> {
    gray.iter().flat_map(|&g| [g, g, g]).collect()
}

fn lossless(gray: &[u8], w: u32, h: u32) -> Vec<u8> {
    let mut v = Vec::new();
    WebPEncoder::new_lossless(&mut v)
        .encode(&rgb(gray), w, h, ExtendedColorType::Rgb8)
        .expect("webp");
    v
}

fn lossy(data: &[u8], w: u32, h: u32, color: image_webp::ColorType) -> Vec<u8> {
    let mut v = Vec::new();
    let mut e = image_webp::WebPEncoder::new(&mut v);
    let mut p = image_webp::EncoderParams::default();
    p.use_lossy = true;
    p.lossy_quality = 95;
    e.set_params(p);
    e.encode(data, w, h, color).expect("webp");
    v
}

/// The first chunk of a WebP with a simple header.
fn picture_of(webp: &[u8]) -> &[u8] {
    &webp[12..]
}

/// A BMP of 24 bits a pixel.
fn bmp24(gray: &[u8], w: u32, h: u32) -> Vec<u8> {
    let mut v = Vec::new();
    BmpEncoder::new(&mut v)
        .encode(&rgb(gray), w, h, ExtendedColorType::Rgb8)
        .expect("bmp");
    v
}

/// The least room `bytes` is let in with, found by the needs the scan names.
fn need_of(bytes: &[u8], mime: &str) -> u64 {
    let mut room = 0;
    while let Some(ScanStop::OverRoom { need, .. }) = within(bytes, mime, room).stop {
        assert!(need > room);
        room = need;
    }
    room
}

#[test]
fn every_form_reads_its_code() {
    let (gray, w, h) = qr_gray(URL, 4);
    let (w16, h16) = (w as u16, h as u16);
    let dark_on_clear: Vec<u8> = gray
        .iter()
        .flat_map(|&g| if g == 0 { [0, 0, 0, 255] } else { [0, 0, 0, 0] })
        .collect();
    let mut clear = Vec::new();
    WebPEncoder::new_lossless(&mut clear)
        .encode(&dark_on_clear, w, h, ExtendedColorType::Rgba8)
        .expect("webp");
    for (name, bytes, mime) in [
        (
            "gif",
            gif_of((w16, h16), &[((0, 0), (w16, h16), &gray)]),
            GIF,
        ),
        ("lossless webp", lossless(&gray, w, h), WEBP),
        ("lossless webp on a clear ground", clear, WEBP),
        (
            "lossy webp",
            lossy(&rgb(&gray), w, h, image_webp::ColorType::Rgb8),
            WEBP,
        ),
        (
            "lossy webp with alpha",
            lossy(&dark_on_clear, w, h, image_webp::ColorType::Rgba8),
            WEBP,
        ),
        ("bmp", bmp24(&gray, w, h), BMP),
    ] {
        assert_reads(name, &bytes, mime);
    }
}

#[test]
fn a_frame_larger_than_its_screen_is_read_whole() {
    // Browsers draw such a GIF at the size of the frame; `image` alone cuts it to 8 by 8.
    let (gray, w, h) = qr_gray(URL, 4);
    let size = (w as u16, h as u16);
    let g = gif_of((8, 8), &[((0, 0), size, &gray)]);
    assert_reads("gif", &g, GIF);
    // Also with bytes and frames behind the first one.
    let g = gif_of((8, 8), &[((0, 0), size, &gray), ((0, 0), size, &gray)]);
    let s = read(&g, GIF);
    assert_eq!(s.codes.len(), 1);
    assert!(s.first_frame_only);
}

#[test]
fn a_frame_smaller_than_its_screen_stands_on_white() {
    // The code without its quiet zone: on black it would not be found.
    let (gray, w, h) = qr_gray(URL, 4);
    let edge = 16usize;
    let (cw, ch) = (w as usize - 2 * edge, h as usize - 2 * edge);
    let cut: Vec<u8> = gray
        .chunks(w as usize)
        .skip(edge)
        .take(ch)
        .flat_map(|r| r[edge..edge + cw].iter().copied())
        .collect();
    let screen = (cw as u16 + 80, ch as u16 + 80);
    let g = gif_of(screen, &[((40, 40), (cw as u16, ch as u16), &cut)]);
    assert_reads("gif", &g, GIF);
    let canvas = (cw as u32 + 80, ch as u32 + 80);
    let picture = lossless(&cut, cw as u32, ch as u32);
    let anim = webp_part(b"ANIM", &[0; 6]);
    for flags in [2, 2 | 16] {
        let v = webp_file(&[
            webp_canvas(flags, canvas.0, canvas.1),
            anim.clone(),
            webp_frame((40, 40), (cw as u32, ch as u32), picture_of(&picture)),
        ]);
        assert_reads("webp", &v, WEBP);
        assert!(!read(&v, WEBP).first_frame_only, "one frame is all of it");
    }
}

#[test]
fn later_frames_are_not_read_and_that_is_said() {
    let (gray, w, h) = qr_gray(URL, 4);
    let white = vec![255u8; gray.len()];
    let size = (w as u16, h as u16);
    let g = gif_of(size, &[((0, 0), size, &white), ((0, 0), size, &gray)]);
    let v = webp_file(&[
        webp_canvas(2, w, h),
        webp_part(b"ANIM", &[0; 6]),
        webp_frame((0, 0), (w, h), picture_of(&lossless(&white, w, h))),
        webp_frame((0, 0), (w, h), picture_of(&lossless(&gray, w, h))),
    ]);
    for (bytes, mime) in [(g, GIF), (v, WEBP)] {
        let s = read(&bytes, mime);
        assert_eq!(s.stop, None, "{mime}");
        assert!(s.codes.is_empty(), "{mime}");
        assert!(s.first_frame_only, "{mime}");
    }
    let one = gif_of(size, &[((0, 0), size, &white)]);
    assert!(!read(&one, GIF).first_frame_only);
}

/// The data floor both ways: with no room at all, a file at its floor is asked for its room and
/// a file one byte under it is damaged.
#[test]
fn data_floors_both_ways() {
    let gif = |data: usize| {
        let mut v = b"GIF89a".to_vec();
        let side = 2000u16.to_le_bytes();
        for _ in 0..2 {
            v.extend(side);
        }
        v.extend([0x80, 0, 0, 0, 0, 0, 255, 255, 255, 0x2c, 0, 0, 0, 0]);
        for _ in 0..2 {
            v.extend(side);
        }
        v.extend([0, 2]);
        for block in vec![0u8; data].chunks(255) {
            v.push(block.len() as u8);
            v.extend(block);
        }
        v.extend([0, 0x3b]);
        v
    };
    // 4,000,000 pixels, at most 4096 for each 12 bits.
    let gif_floor = 1465;
    assert_eq!(4_000_000u64.div_ceil(2731), gif_floor as u64);
    // 1600 by 1600 pixels are 10,000 macroblocks, 8 a byte.
    let webp = |n| webp_file(&[webp_part(b"VP8 ", &webp_lossy_head(1600, 1600, n))]);
    let framed = |n| {
        let picture = webp_part(b"VP8 ", &webp_lossy_head(1600, 1600, n));
        webp_file(&[
            webp_canvas(2, 1600, 1600),
            webp_part(b"ANIM", &[0; 6]),
            webp_frame((0, 0), (1600, 1600), &picture),
        ])
    };
    // Rows of 5 pixels in 24 bits fill 16 bytes, in 1 bit 4 bytes.
    let bmp = |n: usize| bmp_of((5, 3), 24, 0, &vec![0; n], n);
    let bmp1 = |n: usize| bmp_of((5, -3), 1, 0, &vec![0; 8 + n], n);
    for (name, mime, at, under) in [
        ("gif", GIF, gif(gif_floor), gif(gif_floor - 1)),
        ("webp", WEBP, webp(1250), webp(1249)),
        ("animated webp", WEBP, framed(1250), framed(1249)),
        ("bmp", BMP, bmp(48), bmp(47)),
        ("bmp of 1 bit", BMP, bmp1(12), bmp1(11)),
    ] {
        let s = within(&at, mime, 0);
        assert!(
            matches!(s.stop, Some(ScanStop::OverRoom { .. })),
            "{name}: {:?}",
            s.stop
        );
        assert_eq!(
            within(&under, mime, 0).stop,
            Some(ScanStop::Damaged),
            "{name}"
        );
    }
}

/// Pictures that may truly have next to no data are decoded: a lossless WebP of one colour and
/// a BMP of run lengths that ends at once.
#[test]
fn forms_without_a_floor_are_decoded() {
    let white = vec![255u8; 1_000_000];
    let one = lossless(&white, 1000, 1000);
    assert!(one.len() < 1000, "{}", one.len());
    let palette = [0u8; 1024];
    let mut rest = palette.to_vec();
    rest.extend([0, 1]);
    let rle = bmp_of((1000, 1000), 8, 1, &rest, 2);
    for (name, bytes, mime) in [("webp", one, WEBP), ("bmp", rle, BMP)] {
        let s = read(&bytes, mime);
        assert_eq!(s.stop, None, "{name}");
        assert!(s.held >= 4_000_000, "{name}: {}", s.held);
    }
}

#[test]
fn the_room_is_checked_both_ways() {
    let (gray, w, h) = qr_gray(URL, 4);
    let size = (w as u16, h as u16);
    for (name, bytes, mime) in [
        ("gif", gif_of(size, &[((0, 0), size, &gray)]), GIF),
        ("lossless webp", lossless(&gray, w, h), WEBP),
        (
            "lossy webp",
            lossy(&rgb(&gray), w, h, image_webp::ColorType::Rgb8),
            WEBP,
        ),
        ("bmp", bmp24(&gray, w, h), BMP),
    ] {
        let need = need_of(&bytes, mime);
        assert_eq!(within(&bytes, mime, need).codes.len(), 1, "{name}");
        let s = within(&bytes, mime, need - 1);
        let room = need - 1;
        assert_eq!(s.stop, Some(ScanStop::OverRoom { need, room }), "{name}");
        assert_eq!(s.held, 0, "{name}");
    }
}

/// Each part a decoder allocates for counts in the need.
#[test]
fn the_need_counts_what_the_decoders_allocate() {
    let side = 2000u32;
    let pixels = u64::from(side) * u64::from(side);
    let white = vec![255u8; pixels as usize];
    // The scan alone: the gray pixels and one tile.
    let scan_only = pixels + pixels * 48;
    let tight = barcodes::Limits {
        tile_pixels: 10_000,
        ..barcodes::Limits::default()
    };
    let need = |bytes: &[u8], mime: &str| {
        let mut room = 0;
        while let Some(ScanStop::OverRoom { need, .. }) =
            scan_with(bytes, mime, &tight, room, &|| true).stop
        {
            room = need;
        }
        room
    };
    let s16 = (side as u16, side as u16);
    let gif = need(&gif_of(s16, &[((0, 0), s16, &white)]), GIF);
    // Canvas and frame in RGBA, the indexes, the gray pixels.
    assert!(gif >= 10 * pixels, "{gif}");
    // A frame larger than the screen is read from a copy.
    let large = gif_of((8, 8), &[((0, 0), s16, &white)]);
    let copy = need(&large, GIF) - gif;
    assert_eq!(copy, large.len() as u64 - 1, "all but the end mark");
    // The output, the decoder's own picture with a plane more, the gray pixels, and the small
    // pictures of 14 bytes a block of 4 by 4 pixels.
    let still = need(&lossless(&white, side, side), WEBP);
    assert!(still >= 10 * pixels + 14 * (pixels / 16), "{still}");
    let picture = lossless(&white, side, side);
    let moving = webp_file(&[
        webp_canvas(2, side, side),
        webp_part(b"ANIM", &[0; 6]),
        webp_frame((0, 0), (side, side), picture_of(&picture)),
    ]);
    // The canvas and the frame of an animation come on top.
    assert_eq!(need(&moving, WEBP), still + 8 * pixels);
    let lossy = need(
        &lossy(&rgb(&white), side, side, image_webp::ColorType::Rgb8),
        WEBP,
    );
    assert!(lossy >= 5 * pixels + pixels * 3 / 2 + (1 << 24), "{lossy}");
    let bmp = need(&bmp24(&white, side, side), BMP);
    assert!((5 * pixels..6 * pixels).contains(&bmp), "{bmp}");
    assert!(scan_only > gif, "the decoder is gone when the scan runs");
    assert_eq!(need_of(&bmp24(&white, side, side), BMP), scan_only);
}

#[test]
fn a_size_over_the_pixel_limit_is_not_decoded() {
    let gif = gif_of((65_535, 65_535), &[((0, 0), (1, 1), &[0])]);
    // A canvas of 65,536 by 65,536 around a picture of one pixel.
    let webp = webp_file(&[
        webp_canvas(0, 65_536, 65_536),
        picture_of(&lossless(&[0], 1, 1)).to_vec(),
    ]);
    let bmp = bmp_of((60_000, -60_000), 24, 0, &[0; 8], 8);
    for (bytes, mime) in [(gif, GIF), (webp, WEBP), (bmp, BMP)] {
        let before = rezzer_picture::work_steps().unwrap_or(0);
        let s = read(&bytes, mime);
        let steps = rezzer_picture::work_steps().unwrap_or(0) - before;
        assert!(
            matches!(
                s.stop,
                Some(ScanStop::TooLarge {
                    max: 100_000_000,
                    ..
                })
            ),
            "{mime}: {:?}",
            s.stop
        );
        assert!(steps < 100, "{mime}: {steps}");
        assert_eq!(s.held, 0, "{mime}");
    }
}

/// The size that stands in the part that is decoded must be the size that was checked.
#[test]
fn a_part_with_another_size_than_the_picture_is_damaged() {
    let big = webp_part(b"VP8 ", &webp_lossy_head(16_000, 16_000, 200_000));
    let small = lossless(&[255; 64], 8, 8);
    let anim = webp_part(b"ANIM", &[0; 6]);
    for (name, bytes) in [
        ("still", webp_file(&[webp_canvas(0, 8, 8), big.clone()])),
        (
            "in a frame",
            webp_file(&[
                webp_canvas(2, 8, 8),
                anim.clone(),
                webp_frame((0, 0), (8, 8), &big),
            ]),
        ),
        (
            "a frame larger than the canvas",
            webp_file(&[
                webp_canvas(2, 8, 8),
                anim,
                webp_frame((0, 0), (16_000, 16_000), picture_of(&small)),
            ]),
        ),
        (
            "behind an alpha plane",
            webp_file(&[webp_canvas(16, 8, 8), webp_part(b"ALPH", &[0; 65]), big]),
        ),
    ] {
        // With no room at all: damaged is found before the room is asked.
        assert_eq!(
            within(&bytes, WEBP, 0).stop,
            Some(ScanStop::Damaged),
            "{name}"
        );
    }
}

#[test]
fn bmp_kinds_that_are_not_read_are_named() {
    let (gray, w, h) = qr_gray(URL, 4);
    let bmp = bmp24(&gray, w, h);
    let with = |at: usize, v: u8| {
        let mut b = bmp.clone();
        b[at] = v;
        b
    };
    let wide = bmp_of((70_000, 1), 1, 0, &[0; 8760], 8752);
    for (name, bytes) in [
        ("BMP with an unusual header", with(14, 64)),
        ("BMP with JPEG data", with(30, 4)),
        ("BMP with PNG data", with(30, 5)),
        ("BMP with alpha masks", with(30, 6)),
        ("CMYK BMP", with(30, 11)),
        ("BMP of more than 65,535 pixels a side", wide),
    ] {
        assert_eq!(read(&bytes, BMP).stop, Some(ScanStop::NotScanned(name)));
    }
    // The side `image` still takes goes to the decoder and on to the scan.
    let edge = bmp_of((65_535, 1), 1, 0, &[0; 8200], 8192);
    let s = read(&edge, BMP);
    assert!(s.held > 0, "{:?}", s.stop);
}

/// A BMP whose alpha channel is 0 everywhere is shown without transparency by browsers. With
/// one pixel that is not, the channel counts.
#[test]
fn an_empty_alpha_channel_of_a_bmp_is_no_transparency() {
    let (gray, w, h) = qr_gray(URL, 4);
    let make = |first: u8| {
        let mut v = b"BM".to_vec();
        let rest: Vec<u8> = gray.iter().flat_map(|&g| [g, g, g, 0]).collect();
        v.extend((122 + rest.len() as u32).to_le_bytes());
        v.extend([0; 4]);
        v.extend(122u32.to_le_bytes());
        v.extend(108u32.to_le_bytes());
        v.extend(w.to_le_bytes());
        v.extend((-(h as i32)).to_le_bytes());
        v.extend([1, 0, 32, 0, 3, 0, 0, 0]);
        v.extend([0; 20]);
        for mask in [0x00ff_0000u32, 0xff00, 0xff, 0xff00_0000] {
            v.extend(mask.to_le_bytes());
        }
        v.resize(122, 0);
        v.extend(rest);
        v[125] = first;
        v
    };
    assert_reads("all 0", &make(0), BMP);
    let s = read(&make(255), BMP);
    assert_eq!(s.stop, None);
    assert!(s.codes.is_empty());
}

/// A text that starts like a GIF has no size to check, so nothing of it is decoded.
#[test]
fn no_header_no_decode() {
    for (bytes, mime) in [
        (&b"GIF89a is the name of a format"[..], GIF),
        (b"RIFF\0\0\0\0WEBPnone", WEBP),
        (b"BM\0\0\0\0\0\0\0\0", BMP),
    ] {
        let s = read(bytes, mime);
        assert_eq!(s.stop, Some(ScanStop::BadSize), "{mime}");
    }
}

/// Files cut or changed at any place end in a result, never in a panic.
#[test]
fn broken_files_end_in_a_result() {
    let (gray, w, h) = qr_gray("x", 1);
    let size = (w as u16, h as u16);
    let picture = lossless(&gray, w, h);
    let files = [
        (gif_of(size, &[((0, 0), size, &gray)]), GIF),
        (picture.clone(), WEBP),
        (lossy(&rgb(&gray), w, h, image_webp::ColorType::Rgb8), WEBP),
        (
            webp_file(&[
                webp_canvas(2, w, h),
                webp_part(b"ANIM", &[0; 6]),
                webp_frame((0, 0), (w, h), picture_of(&picture)),
            ]),
            WEBP,
        ),
        (bmp24(&gray, w, h), BMP),
    ];
    let quick = barcodes::Limits {
        max_codes: 0,
        ..barcodes::Limits::default()
    };
    for (bytes, mime) in files {
        for at in 0..bytes.len().min(400) {
            let cut = scan(&bytes[..at], mime, &quick);
            assert!(cut.stop.is_some() || at > 20, "{mime} cut at {at}");
            for v in [0, 1, 0x7f, 0xff] {
                let mut b = bytes.clone();
                b[at] = v;
                let _ = scan(&b, mime, &quick);
            }
        }
    }
}

/// A panic below the scan, here in the caller's own stop, ends as an internal error.
#[test]
fn a_panic_does_not_leave_the_crate() {
    let (gray, w, h) = qr_gray(URL, 4);
    let limits = barcodes::Limits::default();
    let s = scan_with(&bmp24(&gray, w, h), BMP, &limits, u64::MAX, &|| {
        panic!("a test")
    });
    assert_eq!(s.stop, Some(ScanStop::Internal));
}
