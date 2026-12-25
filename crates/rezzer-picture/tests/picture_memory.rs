// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What the decoders of GIF, WebP and BMP really allocate against the need the scan checks
//! before them. In its own test binary: it installs a counting allocator. The counters are per
//! thread, so tests that run side by side do not see each other's allocations.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use image::ExtendedColorType;
use image::codecs::webp::WebPEncoder;
use rezzer_picture::codes::{ScanStop, scan_with};

#[path = "support/pictures.rs"]
mod pictures;
use pictures::*;

const GIF: &str = "image/gif";
const WEBP: &str = "image/webp";
const BMP: &str = "image/bmp";

thread_local! {
    static CURRENT: Cell<isize> = const { Cell::new(0) };
    static PEAK: Cell<isize> = const { Cell::new(0) };
}

fn add(n: isize) {
    let _ = CURRENT.try_with(|c| {
        let now = c.get() + n;
        c.set(now);
        let _ = PEAK.try_with(|p| p.set(p.get().max(now)));
    });
}

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        add(l.size() as isize);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        add(-(l.size() as isize));
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        // The old and the new block may both be there while the bytes are copied.
        add(new as isize);
        add(-(l.size() as isize));
        unsafe { System.realloc(p, l, new) }
    }
}

#[global_allocator]
static A: Counting = Counting;

/// The live heap peak above the level at the call, in bytes, while `f` runs.
fn peak_heap<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let base = CURRENT.with(|c| c.get());
    PEAK.with(|p| p.set(base));
    let out = f();
    let peak = PEAK.with(|p| p.get());
    (out, (peak - base).max(0) as usize)
}

/// Tiles of a sixteenth of the picture and a caller that stops at once: the scan takes less than
/// any decoder does, so the need and the peak are those of the decoder.
fn decode(bytes: &[u8], mime: &str, room: u64) -> Option<ScanStop> {
    let kind = pictureinfo::sniff(bytes);
    let pixels = kind
        .and_then(|k| pictureinfo::header(bytes, k))
        .map_or(0, |h| h.width.saturating_mul(h.height));
    let limits = barcodes::Limits {
        tile_pixels: (pixels / 16).max(1),
        ..barcodes::Limits::default()
    };
    scan_with(bytes, mime, &limits, room, &|| true).stop
}

/// An animated WebP of 16 by 16 pixels whose one frame has an alpha plane and then a chunk
/// `name` with a lossy picture of `side` by `side`. The decoder reads that chunk as a lossy
/// picture whatever its name is, and at the size that stands in it.
fn alpha_then(name: &[u8; 4], side: u16) -> Vec<u8> {
    let mut picture = webp_lossy_head(side, side, 210);
    // The first partition has 50 bytes.
    picture[..3].copy_from_slice(&[0x50, 0x06, 0]);
    let parts = [webp_part(b"ALPH", &[0; 257]), webp_part(name, &picture)].concat();
    webp_file(&[
        webp_canvas(2 | 16, 16, 16),
        webp_part(b"ANIM", &[0; 6]),
        webp_frame((0, 0), (16, 16), &parts),
    ])
}

/// The need of `bytes` and the peak of its decode; `None` when it is refused before.
fn need_and_peak(bytes: &[u8], mime: &str) -> Option<(u64, u64)> {
    let mut need = 0;
    while let Some(ScanStop::OverRoom { need: n, .. }) = decode(bytes, mime, need) {
        need = n;
    }
    let (_, peak) = peak_heap(|| decode(bytes, mime, need));
    (need > 0).then_some((need, peak as u64))
}

fn lossless(gray: &[u8], w: u32, h: u32) -> Vec<u8> {
    let rgb: Vec<u8> = gray.iter().flat_map(|&g| [g, g, g]).collect();
    let mut v = Vec::new();
    WebPEncoder::new_lossless(&mut v)
        .encode(&rgb, w, h, ExtendedColorType::Rgb8)
        .expect("webp");
    v
}

fn lossy(w: u32, h: u32, alpha: bool) -> Vec<u8> {
    let color = if alpha {
        image_webp::ColorType::Rgba8
    } else {
        image_webp::ColorType::Rgb8
    };
    let n = w as usize * h as usize * if alpha { 4 } else { 3 };
    let data: Vec<u8> = (0..n).map(|k| (k * k / 7) as u8).collect();
    let mut v = Vec::new();
    let mut e = image_webp::WebPEncoder::new(&mut v);
    let mut p = image_webp::EncoderParams::default();
    p.use_lossy = true;
    e.set_params(p);
    e.encode(&data, w, h, color).expect("webp");
    v
}

fn animated(picture: &[u8], w: u32, h: u32) -> Vec<u8> {
    webp_file(&[
        webp_canvas(2 | 16, w, h),
        webp_part(b"ANIM", &[0; 6]),
        webp_frame((0, 0), (w, h), &picture[12..]),
    ])
}

/// Writes bits, the lowest first.
#[derive(Default)]
struct Bits(Vec<u8>, usize);

impl Bits {
    fn put(&mut self, value: u32, n: usize) {
        for k in 0..n {
            if self.1 == 0 {
                self.0.push(0);
            }
            let bit = ((value >> k) & 1) as u8;
            *self.0.last_mut().expect("a byte") |= bit << self.1;
            self.1 = (self.1 + 1) % 8;
        }
    }

    /// A code of one symbol, which then takes no bit in the data.
    fn one_symbol(&mut self, symbol: u32) {
        self.put(1, 1);
        self.put(0, 1);
        self.put(u32::from(symbol > 1), 1);
        self.put(symbol, if symbol > 1 { 8 } else { 1 });
    }
}

/// A lossless WebP of 64 by 64 pixels with `groups` groups of prefix codes, each with the
/// largest tables its few bytes can ask for.
fn many_code_groups(groups: u32) -> Vec<u8> {
    let mut b = Bits::default();
    b.put(0x2f, 8);
    b.put(63, 14);
    b.put(63, 14);
    b.put(0, 4);
    // No transform, a colour cache of 11 bits, and groups for blocks of 4 by 4 pixels.
    b.put(0, 1);
    b.put(1, 1);
    b.put(11, 4);
    b.put(1, 1);
    b.put(0, 3);
    // The picture of the group numbers: no cache, every pixel names the last group.
    b.put(0, 1);
    b.one_symbol((groups - 1) & 0xff);
    b.one_symbol((groups - 1) >> 8);
    for _ in 0..3 {
        b.one_symbol(0);
    }
    for _ in 0..groups {
        // The green code: 15 lengths of the code of lengths, of which only that of 11 is used;
        // 2048 symbols, each with a code of 11 bits.
        b.put(0, 1);
        b.put(11, 4);
        for k in 0..15 {
            b.put(u32::from(k == 14), 3);
        }
        b.put(1, 1);
        b.put(5, 3);
        b.put(2046, 12);
        for _ in 0..4 {
            b.one_symbol(0);
        }
    }
    b.0.resize(b.0.len() + 4096 * 2, 0);
    webp_file(&[webp_part(b"VP8L", &b.0)])
}

#[test]
fn the_need_covers_the_peak_and_is_near_it() {
    let (w, h) = (1200u32, 900u32);
    let noise: Vec<u8> = (0..u64::from(w * h))
        .map(|k| (k * k / 11 % 251) as u8)
        .collect();
    let size = (w as u16, h as u16);
    let still = lossless(&noise, w, h);
    let flat = lossless(&vec![255; noise.len()], w, h);
    let rows = 3 * noise.len();
    let bmp24 = bmp_of((w as i32, h as i32), 24, 0, &vec![9; rows], rows);
    let mut big_note = gif_of(size, &[((0, 0), size, &noise)]);
    let mut note = vec![0x21, 0xff, 11];
    note.extend(b"XMP DataXMP");
    for _ in 0..40_000 {
        note.push(255);
        note.extend([7; 255]);
    }
    note.push(0);
    big_note.splice(19..19, note);
    let inside = gif_of((1300, 950), &[((9, 9), size, &noise)]);
    let larger = gif_of((8, 8), &[((0, 0), size, &noise)]);
    // The least share of the need that is really used. It is low where the need has to allow
    // for data that this file does not have.
    for (name, bytes, mime, share) in [
        ("gif", gif_of(size, &[((0, 0), size, &noise)]), GIF, 0.8),
        ("gif, a frame inside", inside, GIF, 0.8),
        ("gif, a larger frame", larger, GIF, 0.8),
        ("gif, a large note", big_note, GIF, 0.6),
        ("webp, one colour", flat.clone(), WEBP, 0.4),
        (
            "webp, one colour, animated",
            animated(&flat, w, h),
            WEBP,
            0.4,
        ),
        ("webp, lossless", still.clone(), WEBP, 0.0),
        (
            "webp, lossless, animated",
            animated(&still, w, h),
            WEBP,
            0.0,
        ),
        ("webp, lossy", lossy(w, h, false), WEBP, 0.2),
        ("webp, lossy with alpha", lossy(w, h, true), WEBP, 0.0),
        ("webp, many groups", many_code_groups(5000), WEBP, 0.75),
        ("bmp", bmp24, BMP, 0.75),
    ] {
        let (need, peak) = need_and_peak(&bytes, mime).expect(name);
        println!("{name}: {} bytes, need {need}, peak {peak}", bytes.len());
        assert!(peak <= need, "{name}: peak {peak} over the need {need}");
        assert!(
            peak as f64 >= share * need as f64,
            "{name}: need {need} far over {peak}"
        );
    }
}

/// 552 bytes that once took 402 MB: the size in the second part of the frame was not checked.
#[test]
fn a_part_behind_an_alpha_plane_is_checked_whatever_its_name() {
    for name in [b"VP8 ", b"VP8L", b"JUNK"] {
        let bytes = alpha_then(name, 16_383);
        assert_eq!(bytes.len(), 552);
        let (stop, peak) = peak_heap(|| decode(&bytes, WEBP, u64::MAX));
        assert!(peak < 4096, "{name:?}: {peak}");
        assert_eq!(stop, Some(ScanStop::Damaged), "{name:?}");
    }
    // A frame that ends with its alpha plane: what stands behind the frame is not its picture.
    let mut parts = webp_part(b"ALPH", &[0; 257]);
    let frame = webp_frame((0, 0), (16, 16), &parts);
    parts = webp_part(b"VP8 ", &webp_lossy_head(16, 16, 210));
    let anim = webp_part(b"ANIM", &[0; 6]);
    let apart = webp_file(&[webp_canvas(2 | 16, 16, 16), anim, frame, parts]);
    assert_eq!(decode(&apart, WEBP, 0), Some(ScanStop::Damaged));
    // The right name and size go on to the room.
    let whole = decode(&alpha_then(b"VP8 ", 16), WEBP, 0);
    assert!(matches!(whole, Some(ScanStop::OverRoom { .. })));
}

/// Whatever a changed file states, its decode stays within the need checked before, and a file
/// that is refused allocates next to nothing.
#[test]
fn changed_files_stay_within_their_need() {
    let (gray, w, h) = qr_gray("x", 1);
    let size = (w as u16, h as u16);
    let still = lossless(&gray, w, h);
    let rows = 4 * gray.len();
    let files = [
        (gif_of(size, &[((0, 0), size, &gray)]), GIF),
        (gif_of((8, 8), &[((0, 0), size, &gray)]), GIF),
        (still.clone(), WEBP),
        (animated(&still, w, h), WEBP),
        (lossy(w, h, false), WEBP),
        (lossy(w, h, true), WEBP),
        (many_code_groups(3), WEBP),
        (alpha_then(b"VP8 ", 16), WEBP),
        (animated(&lossy(w, h, true)[18..], w, h), WEBP),
        (
            bmp_of((w as i32, h as i32), 32, 0, &vec![9; rows], rows),
            BMP,
        ),
    ];
    for (k, (bytes, mime)) in files.iter().enumerate() {
        for at in 0..bytes.len().min(if k == 7 { 552 } else { 120 }) {
            for v in [0, 1, 0x40, 0x7f, 0xff] {
                let mut b = bytes.clone();
                b[at] = v;
                let refused = peak_heap(|| decode(&b, mime, 0)).1;
                assert!(refused < 4096, "file {k}, byte {at} = {v}: {refused}");
                if let Some((need, peak)) = need_and_peak(&b, mime) {
                    assert!(
                        peak <= need,
                        "file {k}, byte {at} = {v}: {peak} over {need}"
                    );
                }
            }
        }
    }
}
