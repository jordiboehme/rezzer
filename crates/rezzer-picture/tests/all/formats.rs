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
    // Its alpha plane and its lossy picture, as the parts of a frame.
    let soft = lossy(&dark_on_clear, w, h, image_webp::ColorType::Rgba8);
    let animated = webp_file(&[
        webp_canvas(2 | 16, w, h),
        webp_part(b"ANIM", &[0; 6]),
        webp_frame((0, 0), (w, h), &soft[30..]),
    ]);
    assert_eq!(
        (&soft[30..34], &animated[68..72]),
        (&b"ALPH"[..], &b"ALPH"[..])
    );
    for (name, bytes, mime) in [
        ("animated webp with alpha", animated, WEBP),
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
        ("lossy webp with alpha", soft, WEBP),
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
    // The last block says that it has 255 bytes: what the file holds counts.
    let cut = |data: usize| {
        let mut v = gif(data.next_multiple_of(255));
        v.truncate(v.len() - 2 - (data.next_multiple_of(255) - data));
        v
    };
    // Two bytes a pixel, with masks behind the header.
    let masks = |n: usize| bmp_of((5, 3), 16, 3, &vec![0; 12 + n], n);
    for (name, mime, at, under) in [
        ("cut gif", GIF, cut(gif_floor), cut(gif_floor - 1)),
        ("bmp with masks", BMP, masks(36), masks(35)),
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
        assert!(s.held >= 1_000_000, "{name}: {}", s.held);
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
    // The canvas in RGBA, the indexes, the gray pixels.
    assert!((6 * pixels..7 * pixels).contains(&gif), "{gif}");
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
    // A frame that does not fill the rows of its canvas is decoded on its own first.
    let part = gif_of((side as u16 + 1, side as u16), &[((0, 0), s16, &white)]);
    assert!(need(&part, GIF) >= gif + 4 * pixels);
    // Each byte of a lossy picture counts four times.
    let head = |n| webp_file(&[webp_part(b"VP8 ", &webp_lossy_head(1600, 1600, n))]);
    assert_eq!(need(&head(5000), WEBP) - need(&head(3000), WEBP), 4 * 2000);
    // So is one that starts right of the edge, and one that ends below the canvas.
    let white = vec![255; pixels as usize];
    for (corner, size) in [((1, 0), (s16.0 - 1, s16.1)), ((0, 2), (s16.0, s16.1 - 1))] {
        let area = usize::from(size.0) * usize::from(size.1);
        let part = gif_of(s16, &[(corner, size, &white[..area])]);
        assert!(need(&part, GIF) > gif + 3 * pixels, "{corner:?}");
    }
    // Without the animation flag, the parts of a frame are decoded by their names.
    let named = |parts: &[u8]| {
        let soft = webp_part(b"VP8 ", &webp_lossy_head(16, 16, 40));
        let frame = webp_frame((0, 0), (16, 16), parts);
        need(&webp_file(&[webp_canvas(0, 16, 16), soft, frame]), WEBP)
    };
    let part = |name| webp_part(name, &[0; 5000]);
    let both = named(&[part(b"JUNK"), part(b"VP8L")].concat());
    let none = named(&[part(b"JUNK"), part(b"JUNK")].concat());
    assert!(both >= none + 700 * 5000);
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

/// Pixels that a BMP of run lengths leaves out are white in viewers. Black, as `image` fills
/// them, hides the code, and the result said that there is none.
#[test]
fn pixels_left_out_of_a_bmp_are_white() {
    let (gray, w, h) = qr_gray(URL, 4);
    for four in [false, true] {
        for whole in [false, true] {
            let name = format!("four bits: {four}, whole: {whole}");
            assert_reads(&name, &bmp_runs(&gray, w, h, four, whole), BMP);
        }
    }
    // The room counts, as for every picture.
    let bytes = bmp_runs(&gray, w, h, false, false);
    assert!(need_of(&bytes, BMP) > 40 * u64::from(w * h));
    // A colour past those the header counts is black, whatever stands in its place.
    let mut few = bytes.clone();
    few[46] = 1;
    few[58..62].fill(255);
    assert_reads("one colour of two", &few, BMP);
    // Whole rows left out at the top by an early end of the file, and below by a jump.
    let mut up = bytes[..54 + 1024].to_vec();
    up[22..26].copy_from_slice(&(h + 300).to_le_bytes());
    up.extend([0, 2, 0, 200]);
    up.extend(&bytes[54 + 1024..]);
    assert_reads("a picture of more rows", &up, BMP);
}

/// The commands of a BMP of run lengths, on a picture of 5 by 2 pixels: what is cut or runs out
/// of the picture is damaged.
#[test]
fn run_lengths_of_a_bmp_stay_in_the_picture() {
    let read_runs = |bits: u16, data: &[u8]| {
        let mut rest = vec![0u8; 4 << bits];
        rest.extend(data);
        let compression = if bits == 8 { 1 } else { 2 };
        read(&bmp_of((5, 2), bits, compression, &rest, data.len()), BMP).stop
    };
    let damaged = || Some(ScanStop::Damaged);
    for (name, bits, data, stop) in [
        ("the end at once", 8, &[0, 1][..], None),
        ("runs", 8, &[5, 0, 0, 0, 5, 0, 0, 1], None),
        ("no end mark", 8, &[5, 0, 0, 0, 5, 0], None),
        (
            "a run past the row is cut",
            8,
            &[9, 0, 0, 0, 5, 0, 0, 1],
            None,
        ),
        (
            "plain pixels, filled to 2 bytes",
            8,
            &[0, 5, 0, 0, 0, 0, 0, 0, 0, 1],
            None,
        ),
        ("plain pixels of 4 bits", 4, &[0, 5, 0, 0, 0, 0, 0, 1], None),
        ("no data", 8, &[], damaged()),
        (
            "the last row is not full",
            8,
            &[5, 0, 0, 0, 4, 0],
            damaged(),
        ),
        ("a cut command", 8, &[5, 0, 0, 0, 0], damaged()),
        (
            "plain pixels past the row",
            8,
            &[0, 6, 0, 0, 0, 0, 0, 0, 0, 1],
            damaged(),
        ),
        ("cut plain pixels", 8, &[0, 5, 0, 0, 0], damaged()),
        ("a jump past the row", 8, &[0, 2, 6, 0, 0, 1], damaged()),
        ("a jump past the top", 8, &[0, 2, 0, 2, 0, 1], damaged()),
        ("a jump to the last row", 8, &[0, 2, 5, 1, 0, 1], None),
    ] {
        assert_eq!(read_runs(bits, data), stop, "{name}");
    }
    // The bits must be those of the compression, and such a picture stands on its head only.
    let blank = |size, bits, compression, colours: u32| {
        let mut rest = [0; 1026];
        rest[1025] = 1;
        let mut b = bmp_of(size, bits, compression, &rest, 2);
        b[46..50].copy_from_slice(&colours.to_le_bytes());
        read(&b, BMP).stop
    };
    assert_eq!(blank((5, 2), 8, 1, 0), None);
    assert_eq!(blank((5, 2), 4, 2, 16), None);
    assert_eq!(blank((5, 2), 4, 1, 0), damaged());
    assert_eq!(blank((5, 2), 8, 2, 0), damaged());
    assert_eq!(blank((5, -2), 8, 1, 0), damaged());
    // No more colours than the bits can name.
    assert_eq!(blank((5, 2), 4, 2, 17), damaged());
    assert_eq!(blank((5, 2), 8, 1, 257), damaged());
}

/// The pixels of a BMP start behind its headers. A smaller offset would read the header as
/// pixels.
#[test]
fn bmp_pixels_start_behind_the_headers() {
    let (gray, w, h) = qr_gray(URL, 4);
    let bmp = bmp24(&gray, w, h);
    assert_eq!(bmp[10], 54);
    let with = |b: &[u8], offset: u8| {
        let mut b = b.to_vec();
        b[10] = offset;
        read(&b, BMP).stop
    };
    assert_eq!(with(&bmp, 54), None);
    assert_eq!(with(&bmp, 53), Some(ScanStop::Damaged));
    assert_eq!(with(&bmp, 0), Some(ScanStop::Damaged));
    // Three masks belong to the headers of a picture that has them.
    let mut rest = Vec::new();
    for mask in [0x00ff_0000u32, 0xff00, 0xff] {
        rest.extend(mask.to_le_bytes());
    }
    rest.extend([255; 4 * 8 * 8]);
    let masks = bmp_of((8, 8), 32, 3, &rest, 4 * 8 * 8);
    assert_eq!(masks[10], 66);
    assert_eq!(with(&masks, 66), None);
    assert_eq!(with(&masks, 65), Some(ScanStop::Damaged));
}

/// A flag for a chunk that is not there: viewers show such a WebP.
#[test]
fn a_webp_with_a_flag_for_a_missing_chunk_is_read() {
    let (gray, w, h) = qr_gray(URL, 4);
    // Bytes behind the picture data, so that the decoder and not the scan needs the most.
    let small = lossless(&gray, w, h);
    let data = [&picture_of(&small)[8..], &[0; 4000]].concat();
    let still = webp_file(&[webp_part(b"VP8L", &data)]);
    let soft = lossy(&rgb(&gray), w, h, image_webp::ColorType::Rgb8);
    let anim = [
        webp_part(b"ANIM", &[0; 6]),
        webp_frame((0, 0), (w, h), picture_of(&still)),
    ]
    .concat();
    let file = |flags, parts: &[u8]| webp_file(&[webp_canvas(flags, w, h), parts.to_vec()]);
    for (name, flags, parts) in [
        ("exif", 8, picture_of(&still)),
        ("xmp", 4, picture_of(&still)),
        ("alpha, lossless", 16, picture_of(&still)),
        ("exif, lossy", 8, picture_of(&soft)),
        ("alpha, lossy", 16, picture_of(&soft)),
        ("all of them", 4 | 8 | 16 | 32, picture_of(&soft)),
        ("exif, animated", 2 | 8, &anim[..]),
    ] {
        assert_reads(name, &file(flags, parts), WEBP);
        // The copy without the flag counts in the need.
        let clean = file(flags & 2, parts);
        let more = need_of(&file(flags, parts), WEBP) - need_of(&clean, WEBP);
        let copy = if name == "alpha, lossless" {
            0
        } else {
            clean.len() as u64
        };
        assert_eq!(more, copy, "{name}");
    }
    // With the chunk there, nothing is copied.
    let exif = webp_part(b"EXIF", &[1, 2]);
    let whole = file(8, &[picture_of(&still), &exif].concat());
    let bare = file(0, &[picture_of(&still), &exif].concat());
    assert_reads("exif with its chunk", &whole, WEBP);
    assert_eq!(need_of(&whole, WEBP), need_of(&bare, WEBP));
}

/// Only what the decoder reads counts: the first chunk of each kind in a still picture, the
/// first frame in an animation, and nothing behind the end the file states.
#[test]
fn chunks_the_decoder_does_not_read_do_not_count() {
    let (gray, w, h) = qr_gray(URL, 4);
    let still = lossless(&gray, w, h);
    let soft = lossy(&rgb(&gray), w, h, image_webp::ColorType::Rgb8);
    let big = webp_part(b"VP8 ", &webp_lossy_head(16_000, 16_000, 40));
    let anim = webp_part(b"ANIM", &[0; 6]);
    let frame = webp_frame((0, 0), (w, h), picture_of(&still));
    let mut behind = webp_file(&[webp_canvas(0, w, h), picture_of(&still).to_vec()]);
    // The decoder looks 10 bytes behind the end.
    behind.extend(webp_part(b"JUNK", &[0; 10]));
    behind.extend(&big);
    for (name, bytes) in [
        (
            "a second lossy picture",
            webp_file(&[
                webp_canvas(0, w, h),
                picture_of(&soft).to_vec(),
                big.clone(),
            ]),
        ),
        (
            "a picture behind the frame",
            webp_file(&[webp_canvas(2, w, h), anim, frame, big]),
        ),
        ("a picture behind the end", behind),
    ] {
        assert_reads(name, &bytes, WEBP);
    }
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
