// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Barcodes and QR codes in the PNG and JPEG pictures a page carries: read once per asset,
//! the size checked from the header before any decode, damaged pictures said, and pictures of
//! other kinds said as not scanned, each at its picture's place.

use std::collections::BTreeMap;
use std::time::Duration;

use barcodes::Symbology;
use barcodes::encode::{self, Options};
use htmlparts::Caps;
use rezzer_html::codes::{ScanClock, ScanStop, scan, scan_with};
use rezzer_html::{Body, BodyInput, BodyState, Chrome, PartMiss, PartRef, PartResolver, read_body};
use rezzer_limits::{Budget, CancelToken, Clock, Limits};
use rezzer_model::{Loss, LossReason, Severity};

const URL: &str = "https://example.org/q/7Kd2";

// ---------------------------------------------------------------------------------------------
// Pictures built in the test.

/// The gray pixels of a QR code holding `text`, `px` pixels a module, 4 modules of quiet zone.
fn qr_gray(text: &str, px: u32) -> (Vec<u8>, u32, u32) {
    encode::text(Symbology::QrCode, text, &Options::default())
        .expect("encode")
        .gray(px, 4, 0)
}

/// A PNG of the given color type and samples.
fn png_of(color: png::ColorType, data: &[u8], w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::new();
    let mut e = png::Encoder::new(&mut out, w, h);
    e.set_color(color);
    e.set_depth(png::BitDepth::Eight);
    let mut writer = e.write_header().expect("header");
    writer.write_image_data(data).expect("data");
    writer.finish().expect("finish");
    out
}

/// A gray PNG of a QR code holding `text`.
fn qr_png(text: &str) -> Vec<u8> {
    let (gray, w, h) = qr_gray(text, 4);
    png_of(png::ColorType::Grayscale, &gray, w, h)
}

/// Writes bits most significant first, with the byte stuffing of JPEG entropy data.
#[derive(Default)]
struct Bits {
    out: Vec<u8>,
    acc: u32,
    n: u32,
}

impl Bits {
    fn put(&mut self, code: u32, len: u32) {
        for i in (0..len).rev() {
            self.acc = (self.acc << 1) | ((code >> i) & 1);
            self.n += 1;
            if self.n == 8 {
                let b = self.acc as u8;
                self.out.push(b);
                if b == 0xff {
                    self.out.push(0);
                }
                self.acc = 0;
                self.n = 0;
            }
        }
    }

    fn flush(&mut self) {
        while self.n != 0 {
            self.put(1, 1);
        }
    }
}

/// A baseline gray JPEG of `gray` (`w` and `h` multiples of 8, each 8 by 8 block flat): every
/// block is its DC value and an end of block, with the standard DC table and a one-code AC
/// table. Exact, so the code in it reads as written.
fn jpeg_gray(gray: &[u8], w: u32, h: u32) -> Vec<u8> {
    jpeg_gray_eob(gray, w, h, false)
}

/// `jpeg_gray`, and with `long_eob` an AC table whose one-bit code `0` is a coefficient
/// (run 0, size 1) and whose end of block is `10`, as real tables are: data that runs out
/// then reads as coefficients and not as ends of blocks.
fn jpeg_gray_eob(gray: &[u8], w: u32, h: u32, long_eob: bool) -> Vec<u8> {
    assert!(w.is_multiple_of(8) && h.is_multiple_of(8));
    let mut v = vec![0xff, 0xd8];
    // Quantization: 8 for DC (a flat block's DC is 8 times its level), 1 for the rest.
    v.extend([0xff, 0xdb, 0, 67, 0, 8]);
    v.extend([1u8; 63]);
    // Frame: 8 bits, height, width, one component, no subsampling, table 0.
    v.extend([0xff, 0xc0, 0, 11, 8]);
    v.extend((h as u16).to_be_bytes());
    v.extend((w as u16).to_be_bytes());
    v.extend([1, 1, 0x11, 0]);
    // The standard luminance DC table.
    let dc_bits = [0u8, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
    v.extend([0xff, 0xc4, 0, 31, 0x00]);
    v.extend(dc_bits);
    v.extend(0u8..12);
    if long_eob {
        v.extend([0xff, 0xc4, 0, 21, 0x10, 1, 1]);
        v.extend([0u8; 14]);
        v.extend([0x01, 0x00]);
    } else {
        // An AC table with one code: end of block, `0`.
        v.extend([0xff, 0xc4, 0, 20, 0x10, 1]);
        v.extend([0u8; 15]);
        v.push(0x00);
    }
    // Scan: one component, tables 0 and 0, full spectrum.
    v.extend([0xff, 0xda, 0, 8, 1, 1, 0x00, 0, 63, 0]);
    // The codes of the standard DC table by category.
    let dc: [(u32, u32); 12] = [
        (0b00, 2),
        (0b010, 3),
        (0b011, 3),
        (0b100, 3),
        (0b101, 3),
        (0b110, 3),
        (0b1110, 4),
        (0b11110, 5),
        (0b111110, 6),
        (0b1111110, 7),
        (0b11111110, 8),
        (0b111111110, 9),
    ];
    let mut bits = Bits::default();
    let mut prev = 0i32;
    for by in 0..h / 8 {
        for bx in 0..w / 8 {
            let level = i32::from(gray[(by * 8 * w + bx * 8) as usize]) - 128;
            let diff = level - prev;
            prev = level;
            let cat = 32 - diff.unsigned_abs().leading_zeros();
            let (code, len) = dc[cat as usize];
            bits.put(code, len);
            if cat > 0 {
                let value = if diff >= 0 {
                    diff as u32
                } else {
                    (diff + (1 << cat) - 1) as u32
                };
                bits.put(value, cat);
            }
            if long_eob {
                bits.put(0b10, 2);
            } else {
                bits.put(0, 1);
            }
        }
    }
    bits.flush();
    v.extend(bits.out);
    v.extend([0xff, 0xd9]);
    v
}

/// A JPEG of a QR code holding `text`, 8 pixels a module so each block is flat.
fn qr_jpeg(text: &str) -> Vec<u8> {
    let (gray, w, h) = qr_gray(text, 8);
    jpeg_gray(&gray, w, h)
}

/// A GIF of `w` by `h` with a global colour table of two entries and one frame.
fn gif(w: u16, h: u16, shade: u8) -> Vec<u8> {
    let mut v = b"GIF89a".to_vec();
    v.extend(w.to_le_bytes());
    v.extend(h.to_le_bytes());
    v.extend([0x80, 0, 0]);
    v.extend([shade, 0, 0, 255, 255, 255]);
    v.push(0x2c);
    v.extend([0, 0, 0, 0]);
    v.extend(w.to_le_bytes());
    v.extend(h.to_le_bytes());
    v.extend([0, 2, 2, 0x4c, 0x01, 0, 0x3b]);
    v
}

/// A PNG header of `w` by `h` (RGBA, 8 bits) with a correct CRC and no image data.
fn png_header_only(w: u32, h: u32) -> Vec<u8> {
    let mut chunk = b"IHDR".to_vec();
    chunk.extend(w.to_be_bytes());
    chunk.extend(h.to_be_bytes());
    chunk.extend([8, 6, 0, 0, 0]);
    let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
    v.extend(13u32.to_be_bytes());
    v.extend(&chunk);
    v.extend(crc32(&chunk).to_be_bytes());
    v
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut c = 0xffff_ffffu32;
    for &b in bytes {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = if c & 1 != 0 {
                (c >> 1) ^ 0xedb8_8320
            } else {
                c >> 1
            };
        }
    }
    !c
}

fn b64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for k in 0..4 {
            if k <= c.len() {
                out.push(T[(n >> (18 - 6 * k) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn data_url(mime: &str, bytes: &[u8]) -> String {
    format!("data:{mime};base64,{}", b64(bytes))
}

// ---------------------------------------------------------------------------------------------
// Reading.

/// Parts by address; the token is cancelled when the part named `cancel_at` is asked for.
#[derive(Default)]
struct Parts {
    by_address: BTreeMap<String, (String, Vec<u8>)>,
    cancel_at: Option<(String, CancelToken)>,
}

impl Parts {
    fn with(mut self, address: &str, id: &str, bytes: Vec<u8>) -> Self {
        self.by_address.insert(address.into(), (id.into(), bytes));
        self
    }
}

impl PartResolver for Parts {
    fn resolve(&self, written: &str, _resolved: &str) -> Result<PartRef<'_>, PartMiss> {
        if let Some((at, token)) = &self.cancel_at
            && at == written
        {
            token.cancel();
        }
        let (id, bytes) = self.by_address.get(written).ok_or(PartMiss::NotFound)?;
        Ok(PartRef {
            id: id.clone(),
            media_type: "image/png".into(),
            charset: None,
            bytes,
            location: None,
        })
    }
}

fn input<'a>(bytes: &'a [u8], caps: &'a Caps) -> BodyInput<'a> {
    BodyInput {
        bytes,
        name: "page.html",
        transport_charset: None,
        declared_mime: None,
        base: None,
        resolver: None,
        container: "archive",
        anchor_prefix: "",
        asset_prefix: "",
        loss_prefix: "",
        chrome: Chrome::Off,
        extract_assets: true,
        caps,
    }
}

fn read_with(html: &str, parts: Option<&Parts>, extract: bool, budget: &Budget) -> Body {
    let caps = Caps::default();
    let mut i = input(html.as_bytes(), &caps);
    i.resolver = parts.map(|p| p as &dyn PartResolver);
    i.extract_assets = extract;
    read_body(&i, &mut BodyState::default(), budget)
}

fn read(html: &str) -> Body {
    read_with(html, None, true, &Budget::new(Limits::default()))
}

/// The losses that speak of codes.
fn code_losses(body: &Body) -> Vec<&Loss> {
    body.losses
        .iter()
        .filter(|l| l.what.contains("for codes") || l.what.contains("barcode"))
        .collect()
}

/// The work of this thread so far: the HTML crates and the barcode decoder.
fn steps() -> (u64, u64) {
    (
        htmlparts::work_steps().unwrap_or(0) + rezzer_html::work_steps().unwrap_or(0),
        barcodes::work_steps().unwrap_or(0),
    )
}

// ---------------------------------------------------------------------------------------------
// The brief's tests.

#[test]
fn qr_code_in_a_data_png_is_read() {
    let html = format!(
        "<p><img src=\"{}\" alt=\"Pay here\"></p>",
        data_url("image/png", &qr_png(URL))
    );
    // With and without the blob: codes are facts either way.
    for extract in [true, false] {
        let body = read_with(&html, None, extract, &Budget::new(Limits::default()));
        assert_eq!(body.assets.len(), 1, "{extract}");
        let a = &body.assets[0];
        assert_eq!(a.codes.len(), 1, "{extract}: {:?}", body.losses);
        assert_eq!(a.codes[0].symbology, "QR Code");
        assert_eq!(a.codes[0].text.as_deref(), Some(URL));
        assert_eq!(a.codes[0].bytes, URL.len() as u64);
        assert!(!a.code_unread);
        // Carry 4: reading a code changes no vision decision.
        assert!(a.needs_vision, "{extract}");
        assert!(code_losses(&body).is_empty(), "{:?}", body.losses);
    }
}

#[test]
fn qr_code_in_a_data_jpeg_is_read() {
    let jpeg = qr_jpeg(URL);
    let html = format!(
        "<p><img src=\"{}\" alt=\"Pay here\"></p>",
        data_url("image/jpeg", &jpeg)
    );
    let body = read(&html);
    assert_eq!(body.assets.len(), 1);
    let a = &body.assets[0];
    assert_eq!(a.mime, "image/jpeg");
    assert_eq!(a.codes.len(), 1, "{:?}", body.losses);
    assert_eq!(a.codes[0].symbology, "QR Code");
    assert_eq!(a.codes[0].text.as_deref(), Some(URL));
    assert!(code_losses(&body).is_empty(), "{:?}", body.losses);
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

#[test]
fn gif_gets_the_not_scanned_loss() {
    let html = format!(
        "<p><img src=\"{}\" alt=\"logo\"></p>",
        data_url("image/gif", &gif(40, 40, 0))
    );
    let body = read(&html);
    assert_eq!(body.assets.len(), 1);
    let losses = code_losses(&body);
    assert_eq!(losses.len(), 1, "{:?}", body.losses);
    let l = losses[0];
    assert!(
        l.what.contains("pictures of a kind not scanned for codes"),
        "{l:?}"
    );
    assert!(l.what.contains("GIF"), "{l:?}");
    assert_eq!(l.why, LossReason::Unsupported);
    assert_eq!(l.severity, Severity::Info);
    assert_eq!(l.location, "picture 1");
    assert!(!body.cut);
}

// ---------------------------------------------------------------------------------------------
// The carries' tests.

/// Carry 5 and the ruling of fix round 1: a fact about a kind is one loss for the kind,
/// with the count and the picture numbers, at the first picture of that kind; never one
/// per reference.
#[test]
fn not_scanned_losses_are_one_per_kind_with_the_pictures() {
    let a = data_url("image/gif", &gif(40, 40, 0));
    let b = data_url("image/gif", &gif(40, 40, 9));
    let png = data_url("image/png", &qr_png(URL));
    let html = format!(
        "<p><img src=\"{png}\" alt=p></p><p><img src=\"{a}\" alt=a></p>\
         <p><img src=\"{a}\" alt=a></p><p><img src=\"{b}\" alt=b></p><p><img src=\"{a}\" alt=a></p>"
    );
    let body = read(&html);
    assert_eq!(body.assets.len(), 3);
    let losses = code_losses(&body);
    assert_eq!(losses.len(), 1, "{:?}", body.losses);
    assert_eq!(losses[0].location, "picture 2");
    assert!(losses[0].what.contains("2 GIF pictures"), "{:?}", losses[0]);
    assert!(losses[0].what.contains("pictures 2, 4"), "{:?}", losses[0]);
}

/// Thirty inline SVG icons give one loss that names thirty pictures, the first ten by
/// number.
#[test]
fn many_svg_icons_give_one_loss() {
    let icons: String = (1..=30)
        .map(|i| {
            format!(
                "<p><svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\">\
                 <rect width=\"{i}\" height=\"10\"/></svg></p>"
            )
        })
        .collect();
    let body = read(&icons);
    assert_eq!(body.assets.len(), 30, "{:?}", body.losses);
    let losses = code_losses(&body);
    assert_eq!(losses.len(), 1, "{:?}", body.losses);
    let l = losses[0];
    assert_eq!(l.location, "picture 1");
    assert!(l.what.contains("30 SVG pictures"), "{l:?}");
    assert!(
        l.what
            .contains("pictures 1, 2, 3, 4, 5, 6, 7, 8, 9, 10 and 20 more"),
        "{l:?}"
    );
    assert_eq!(l.why, LossReason::Unsupported);
}

/// Carry 5 in a mail body: the location keeps the body's prefix.
#[test]
fn not_scanned_loss_keeps_the_body_prefix() {
    let html = format!(
        "<p><img src=\"{}\" alt=\"logo\"></p>",
        data_url("image/gif", &gif(40, 40, 0))
    );
    let caps = Caps::default();
    let mut i = input(html.as_bytes(), &caps);
    i.loss_prefix = "body/html";
    let body = read_body(
        &i,
        &mut BodyState::default(),
        &Budget::new(Limits::default()),
    );
    let losses = code_losses(&body);
    assert_eq!(losses.len(), 1, "{:?}", body.losses);
    assert_eq!(losses[0].location, "body/html: picture 1");
}

/// Every kind other than PNG and JPEG gets the not-scanned loss, an inline SVG too.
#[test]
fn other_kinds_get_the_not_scanned_loss() {
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\">\
               <rect width=\"10\" height=\"10\"/></svg>";
    let bmp = {
        let mut v = b"BM".to_vec();
        v.extend(70u32.to_le_bytes());
        v.extend([0, 0, 0, 0]);
        v.extend(54u32.to_le_bytes());
        v.extend(40u32.to_le_bytes());
        v.extend(16i32.to_le_bytes());
        v.extend(16i32.to_le_bytes());
        v.extend(1u16.to_le_bytes());
        v.extend(24u16.to_le_bytes());
        v.extend([0; 24]);
        v
    };
    for (kind, html) in [
        ("SVG", format!("<p>{svg}</p>")),
        (
            "SVG",
            format!(
                "<p><img src=\"{}\" alt=s></p>",
                data_url("image/svg+xml", svg.as_bytes())
            ),
        ),
        (
            "BMP",
            format!("<p><img src=\"{}\" alt=s></p>", data_url("image/bmp", &bmp)),
        ),
    ] {
        let body = read(&html);
        assert_eq!(body.assets.len(), 1, "{kind}: {:?}", body.losses);
        let losses = code_losses(&body);
        assert_eq!(losses.len(), 1, "{kind}: {:?}", body.losses);
        assert!(losses[0].what.contains(kind), "{:?}", losses[0]);
        assert_eq!(losses[0].why, LossReason::Unsupported);
    }
}

/// Carry 2: a header over the limit is not decoded, said at its picture, in a few steps.
#[test]
fn a_header_over_the_pixel_limit_is_said_without_decoding() {
    // 20,000 by 20,000 is 400,000,000 pixels, over the 100,000,000 a scan may take.
    let bytes = png_header_only(20_000, 20_000);
    let html = format!(
        "<p><img src=\"{}\" alt=big></p>",
        data_url("image/png", &bytes)
    );
    let before = steps();
    let body = read(&html);
    let after = steps();
    assert_eq!(body.assets.len(), 1);
    let losses = code_losses(&body);
    assert_eq!(losses.len(), 1, "{:?}", body.losses);
    assert_eq!(losses[0].location, "picture 1");
    assert_eq!(losses[0].why, LossReason::Limit);
    assert!(losses[0].what.contains("400000000"), "{:?}", losses[0]);
    assert_eq!(after.1, before.1);
    assert!(after.0 - before.0 < 1_000, "{} steps", after.0 - before.0);
}

/// Carry 2: data cut short gives a Damaged loss, never a panic, for both kinds.
#[test]
fn truncated_pictures_are_damaged() {
    let png = qr_png(URL);
    let jpeg = qr_jpeg(URL);
    // A JPEG cut ten bytes into its data, under its floor. (A JPEG cut over its floor is
    // decoded, see `jpeg_without_end_marker`.)
    let sos = jpeg
        .windows(2)
        .position(|w| w == [0xff, 0xda])
        .expect("scan");
    for (name, bytes, mime) in [
        ("png", png[..png.len() / 2].to_vec(), "image/png"),
        ("jpeg", jpeg[..sos + 10 + 10].to_vec(), "image/jpeg"),
        // A PNG cut inside its header chunk.
        ("png head", png[..30].to_vec(), "image/png"),
        // A JPEG of only its start.
        ("jpeg head", jpeg[..4].to_vec(), "image/jpeg"),
    ] {
        let s = scan(&bytes, mime, &barcodes::Limits::default());
        assert!(s.codes.is_empty(), "{name}");
        assert_eq!(s.stop, Some(ScanStop::Damaged), "{name}");
    }
    let html = format!(
        "<p><img src=\"{}\" alt=cut></p>",
        data_url("image/png", &png[..png.len() / 2])
    );
    let body = read(&html);
    let losses = code_losses(&body);
    assert_eq!(losses.len(), 1, "{:?}", body.losses);
    assert_eq!(losses[0].why, LossReason::Damaged);
    assert_eq!(losses[0].severity, Severity::Info);
    assert_eq!(losses[0].location, "picture 1");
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

/// The steps (HTML, decoder) of a page that names two parts holding `pic` `n` times each and
/// the same bytes once as a `data:` URL: one asset; its codes when it is a PNG.
fn refs_work(pic: &[u8], mime: &str, n: usize) -> (u64, u64) {
    let parts = Parts::default().with("cid:a", "part-a", pic.to_vec()).with(
        "cid:b",
        "part-b",
        pic.to_vec(),
    );
    let url = data_url(mime, pic);
    let html = format!(
        "<p><img src=\"{url}\" alt=c></p>{}",
        "<p><img src=\"cid:a\" alt=a><img src=\"cid:b\" alt=b></p>".repeat(n)
    );
    let before = steps();
    let body = read_with(&html, Some(&parts), true, &Budget::new(Limits::default()));
    let after = steps();
    assert_eq!(body.assets.len(), 1, "{mime} {n}");
    let codes = usize::from(mime == "image/png");
    assert_eq!(body.assets[0].codes.len(), codes, "{mime} {n}");
    // One loss at most, for the one asset.
    assert!(code_losses(&body).len() <= 1, "{:?}", body.losses);
    (after.0 - before.0, after.1 - before.1)
}

/// Carry 3: one picture named many times is decoded and scanned once.
#[test]
fn one_picture_named_many_times_is_scanned_once() {
    let (gray, w, h) = qr_gray(URL, 8);
    let png = png_of(png::ColorType::Grayscale, &gray, w, h);
    let (png1, scan1) = refs_work(&png, "image/png", 1);
    let (png8, scan8) = refs_work(&png, "image/png", 8);
    assert!(scan1 > 0, "the decoder ran");
    assert_eq!(scan8, scan1, "the decoder ran once for the one content");
    // A picture that is not scanned, named as often: the references cost the same, so the
    // growth of the PNG page over it is no second decode.
    let gif = gif(40, 40, 0);
    let (gif1, _) = refs_work(&gif, "image/gif", 1);
    let (gif8, _) = refs_work(&gif, "image/gif", 8);
    let decode_once = scan_steps(&png);
    assert!(
        decode_once >= u64::from(w) * u64::from(h) / 64,
        "{decode_once}"
    );
    let png_growth = png8 - png1;
    let gif_growth = gif8 - gif1;
    assert!(
        png_growth.abs_diff(gif_growth) < decode_once / 4,
        "png {png1} -> {png8}, gif {gif1} -> {gif8}, a decode is {decode_once}"
    );
}

/// The HTML steps one scan of `png` counts.
fn scan_steps(png: &[u8]) -> u64 {
    let before = steps();
    let _ = scan(png, "image/png", &barcodes::Limits::default());
    steps().0 - before.0
}

/// Carry 6: cancel is checked between assets. A read cancelled after the first picture does
/// not scan the second, and says so at its picture.
#[test]
fn cancel_is_checked_between_assets() {
    let token = CancelToken::default();
    let mut parts = Parts::default().with("cid:a", "part-a", qr_png(URL)).with(
        "cid:b",
        "part-b",
        qr_png("https://example.org/q/other"),
    );
    parts.cancel_at = Some(("cid:b".into(), token.clone()));
    let budget = Budget::with_cancel(Limits::default(), token);
    let before = steps();
    let body = read_with(
        "<p><img src=\"cid:a\" alt=a></p><p><img src=\"cid:b\" alt=b></p>",
        Some(&parts),
        true,
        &budget,
    );
    let after = steps();
    assert_eq!(body.assets.len(), 2, "{:?}", body.losses);
    assert_eq!(body.assets[0].codes.len(), 1);
    assert!(body.assets[1].codes.is_empty());
    let losses = code_losses(&body);
    assert_eq!(losses.len(), 1, "{:?}", body.losses);
    assert_eq!(losses[0].location, "picture 2");
    assert!(losses[0].what.contains("cancelled"), "{:?}", losses[0]);
    // One scan ran: the decoder's steps are those of the first picture alone.
    let alone = {
        let b = steps();
        let _ = scan(&qr_png(URL), "image/png", &barcodes::Limits::default());
        steps().1 - b.1
    };
    assert_eq!(after.1 - before.1, alone);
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

/// Media assets are not pictures: no scan and no not-scanned loss.
#[test]
fn media_assets_get_no_code_loss() {
    let mut wav = b"RIFF".to_vec();
    wav.extend(36u32.to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend([1, 0, 1, 0, 0x44, 0xac, 0, 0, 0x88, 0x58, 1, 0, 2, 0, 16, 0]);
    let html = format!("<audio src=\"{}\"></audio>", data_url("audio/wav", &wav));
    let body = read(&html);
    assert_eq!(body.assets.len(), 1, "{:?}", body.losses);
    assert!(code_losses(&body).is_empty(), "{:?}", body.losses);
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

/// A PNG of the IHDR fields and the filtered rows `raw` (each row a filter byte and its
/// samples), its data in stored deflate blocks: written by hand, so interlaced pictures can
/// be made too.
fn png_raw(w: u32, h: u32, depth: u8, color: u8, interlace: u8, raw: &[u8]) -> Vec<u8> {
    fn chunk(out: &mut Vec<u8>, name: &[u8; 4], body: &[u8]) {
        out.extend((body.len() as u32).to_be_bytes());
        let mut c = name.to_vec();
        c.extend(body);
        out.extend(&c);
        out.extend(crc32(&c).to_be_bytes());
    }
    let mut ihdr = w.to_be_bytes().to_vec();
    ihdr.extend(h.to_be_bytes());
    ihdr.extend([depth, color, 0, 0, interlace]);
    let mut z = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(65_535).collect();
    for (i, b) in blocks.iter().enumerate() {
        z.push(u8::from(i + 1 == blocks.len()));
        z.extend((b.len() as u16).to_le_bytes());
        z.extend((!(b.len() as u16)).to_le_bytes());
        z.extend(*b);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in raw {
        a = (a + u32::from(x)) % 65_521;
        b = (b + a) % 65_521;
    }
    z.extend(((b << 16) | a).to_be_bytes());
    let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut v, b"IHDR", &ihdr);
    chunk(&mut v, b"IDAT", &z);
    chunk(&mut v, b"IEND", &[]);
    v
}

/// The Adam7 passes of an 8-bit gray picture, each row with filter 0.
fn adam7_rows(gray: &[u8], w: u32, h: u32) -> Vec<u8> {
    let passes = [
        (0, 0, 8, 8),
        (4, 0, 8, 8),
        (0, 4, 4, 8),
        (2, 0, 4, 4),
        (0, 2, 2, 4),
        (1, 0, 2, 2),
        (0, 1, 1, 2),
    ];
    let mut out = Vec::new();
    for (x0, y0, dx, dy) in passes {
        if x0 >= w || y0 >= h {
            continue;
        }
        for y in (y0..h).step_by(dy as usize) {
            out.push(0);
            for x in (x0..w).step_by(dx as usize) {
                out.push(gray[(y * w + x) as usize]);
            }
        }
    }
    out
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

/// Carry 2 for JPEG: a frame over the pixel limit is said at its picture without a decode.
#[test]
fn a_jpeg_frame_over_the_pixel_limit_is_said_without_decoding() {
    let mut jpeg = qr_jpeg(URL);
    let sof = jpeg
        .windows(2)
        .position(|w| w == [0xff, 0xc0])
        .expect("frame");
    jpeg[sof + 5..sof + 9].copy_from_slice(&[0xff, 0xff, 0xff, 0xff]);
    let html = format!(
        "<p><img src=\"{}\" alt=big></p>",
        data_url("image/jpeg", &jpeg)
    );
    let before = steps();
    let body = read(&html);
    let after = steps();
    assert_eq!(body.assets.len(), 1);
    let losses = code_losses(&body);
    assert_eq!(losses.len(), 1, "{:?}", body.losses);
    assert_eq!(losses[0].location, "picture 1");
    assert_eq!(losses[0].why, LossReason::Limit);
    assert!(losses[0].what.contains("4294836225"), "{:?}", losses[0]);
    assert_eq!(after.1, before.1);
}

// ---------------------------------------------------------------------------------------------
// Fix round 1.

/// A JPEG of flat 8 by 8 blocks of one level per component and block, baseline (DC and end
/// of block each), all components interleaved without subsampling, with an Adobe marker of
/// `transform` when given (0: CMYK, 2: YCCK).
fn jpeg_planes(planes: &[&[u8]], w: u32, h: u32, adobe: Option<u8>) -> Vec<u8> {
    assert!(w.is_multiple_of(8) && h.is_multiple_of(8));
    let n = planes.len() as u8;
    let mut v = vec![0xff, 0xd8];
    if let Some(t) = adobe {
        v.extend([0xff, 0xee, 0, 14]);
        v.extend(b"Adobe");
        v.extend([0, 100, 0, 0, 0, 0, t]);
    }
    v.extend([0xff, 0xdb, 0, 67, 0, 8]);
    v.extend([1u8; 63]);
    v.extend([0xff, 0xc0]);
    v.extend((8 + 3 * u16::from(n)).to_be_bytes());
    v.push(8);
    v.extend((h as u16).to_be_bytes());
    v.extend((w as u16).to_be_bytes());
    v.push(n);
    for c in 0..n {
        v.extend([c + 1, 0x11, 0]);
    }
    let dc_bits = [0u8, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
    v.extend([0xff, 0xc4, 0, 31, 0x00]);
    v.extend(dc_bits);
    v.extend(0u8..12);
    v.extend([0xff, 0xc4, 0, 20, 0x10, 1]);
    v.extend([0u8; 15]);
    v.push(0x00);
    v.extend([0xff, 0xda]);
    v.extend((6 + 2 * u16::from(n)).to_be_bytes());
    v.push(n);
    for c in 0..n {
        v.extend([c + 1, 0x00]);
    }
    v.extend([0, 63, 0]);
    let dc: [(u32, u32); 12] = [
        (0b00, 2),
        (0b010, 3),
        (0b011, 3),
        (0b100, 3),
        (0b101, 3),
        (0b110, 3),
        (0b1110, 4),
        (0b11110, 5),
        (0b111110, 6),
        (0b1111110, 7),
        (0b11111110, 8),
        (0b111111110, 9),
    ];
    let mut bits = Bits::default();
    let mut prev = vec![0i32; planes.len()];
    for by in 0..h / 8 {
        for bx in 0..w / 8 {
            for (c, plane) in planes.iter().enumerate() {
                let level = i32::from(plane[(by * 8 * w + bx * 8) as usize]) - 128;
                let diff = level - prev[c];
                prev[c] = level;
                let cat = 32 - diff.unsigned_abs().leading_zeros();
                let (code, len) = dc[cat as usize];
                bits.put(code, len);
                if cat > 0 {
                    let value = if diff >= 0 {
                        diff as u32
                    } else {
                        (diff + (1 << cat) - 1) as u32
                    };
                    bits.put(value, cat);
                }
                bits.put(0, 1);
            }
        }
    }
    bits.flush();
    v.extend(bits.out);
    v.extend([0xff, 0xd9]);
    v
}

/// A progressive gray JPEG of `w` by `h` with one DC scan whose only code, category 0, is
/// one bit: `data` entropy bytes (the full picture needs one bit a block), then an end
/// marker. The smallest data a whole picture can have.
fn jpeg_dc_floor(w: u32, h: u32, data: usize) -> Vec<u8> {
    jpeg_dc_data(w, h, &vec![0u8; data])
}

/// `jpeg_dc_floor` with `data` as the scan's bytes, as written.
fn jpeg_dc_data(w: u32, h: u32, data: &[u8]) -> Vec<u8> {
    let mut v = vec![0xff, 0xd8, 0xff, 0xdb, 0, 67, 0, 8];
    v.extend([1u8; 63]);
    v.extend([0xff, 0xc2, 0, 11, 8]);
    v.extend((h as u16).to_be_bytes());
    v.extend((w as u16).to_be_bytes());
    v.extend([1, 1, 0x11, 0]);
    v.extend([0xff, 0xc4, 0, 20, 0x00, 1]);
    v.extend([0u8; 15]);
    v.push(0);
    v.extend([0xff, 0xda, 0, 8, 1, 1, 0x00, 0, 0, 0]);
    v.extend(data);
    v.extend([0xff, 0xd9]);
    v
}

/// The blocks of a gray picture of `w` by `h`.
fn blocks(w: u32, h: u32) -> usize {
    (w.div_ceil(8) * h.div_ceil(8)) as usize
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

/// Finding 1: the memory room, a quarter of `max_memory_bytes` as in the PDF reader. A
/// picture whose decode and scan need more is not decoded; at exactly its need it is.
#[test]
fn memory_room_both_ways() {
    let png = qr_png(URL);
    let need = match scan_with(&png, "image/png", &barcodes::Limits::default(), 0, &|| {
        false
    })
    .stop
    {
        Some(ScanStop::OverRoom { need, room: 0 }) => need,
        other => panic!("{other:?}"),
    };
    let s = scan_with(
        &png,
        "image/png",
        &barcodes::Limits::default(),
        need,
        &|| false,
    );
    assert_eq!(s.stop, None);
    assert_eq!(s.codes.len(), 1);
    let s = scan_with(
        &png,
        "image/png",
        &barcodes::Limits::default(),
        need - 1,
        &|| false,
    );
    assert_eq!(
        s.stop,
        Some(ScanStop::OverRoom {
            need,
            room: need - 1
        })
    );
    assert!(s.codes.is_empty());
    // Through a read with 1 MiB of memory: a room of 256 KiB, a Limit loss at the picture.
    let html = format!("<p><img src=\"{}\" alt=q></p>", data_url("image/png", &png));
    let limits = Limits {
        max_memory_bytes: 1 << 20,
        ..Limits::default()
    };
    let body = read_with(&html, None, true, &Budget::new(limits));
    let losses = code_losses(&body);
    assert_eq!(losses.len(), 1, "{:?}", body.losses);
    assert_eq!(losses[0].location, "picture 1");
    assert_eq!(losses[0].why, LossReason::Limit);
    assert!(losses[0].what.contains("262144"), "{:?}", losses[0]);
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

/// Finding 2: when the scan time runs out, the pictures after it get one loss with their
/// count, the read is not cut, and the rest of the page is read. A step clock moves at each
/// reading, so the run-out depends on the work, not on the machine.
#[test]
fn used_up_scan_time_is_one_loss_with_a_count() {
    let pics: String = (0..20)
        .map(|i| {
            format!(
                "<p><img src=\"{}\" alt=q{i}></p>",
                data_url("image/png", &qr_png(&format!("https://example.org/q/{i}")))
            )
        })
        .collect();
    let html = format!("{pics}<p>after the pictures</p>");
    // A first read on a clock that never runs out counts the readings of the whole read,
    // every picture scanned. The second gives the read that many seconds, a second a reading:
    // the read itself never runs out, while the scans end an eighth before its end.
    let dry = Clock::steps(Duration::from_nanos(1));
    let all = read_with(
        &html,
        None,
        true,
        &Budget::with_clock(Limits::default(), CancelToken::default(), dry.clone()),
    );
    assert!(all.assets.iter().all(|a| a.codes.len() == 1));
    let limits = Limits {
        max_time: Duration::from_secs(dry.reads()),
        ..Limits::default()
    };
    let budget = Budget::with_clock(
        limits,
        CancelToken::default(),
        Clock::steps(Duration::from_secs(1)),
    );
    let body = read_with(&html, None, true, &budget);
    assert_eq!(body.assets.len(), 20, "{:?}", body.losses);
    let scanned = body.assets.iter().filter(|a| !a.codes.is_empty()).count();
    let losses = code_losses(&body);
    assert_eq!(losses.len(), 1, "{:?}", body.losses);
    let l = losses[0];
    let unscanned = 20 - scanned;
    assert!(scanned > 0 && unscanned > 0, "{scanned}");
    assert!(
        l.what
            .contains(&format!("{unscanned} pictures were not scanned")),
        "{l:?}"
    );
    assert!(l.what.contains("time for barcode scans"), "{l:?}");
    assert_eq!(l.location, format!("picture {}", scanned + 1));
    assert_eq!(l.why, LossReason::Limit);
    assert!(!body.cut, "{:?}", body.losses);
    assert!(budget.time_stopped());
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

/// Finding 4: a cancel before nineteen scans is one loss that names nineteen pictures.
#[test]
fn a_cancel_before_many_scans_is_one_loss() {
    let token = CancelToken::default();
    let mut parts = Parts::default();
    for i in 0..20 {
        parts = parts.with(
            &format!("cid:p{i}"),
            &format!("part-{i}"),
            qr_png(&format!("https://example.org/c/{i}")),
        );
    }
    parts.cancel_at = Some(("cid:p1".into(), token.clone()));
    let html: String = (0..20)
        .map(|i| format!("<p><img src=\"cid:p{i}\" alt=p{i}></p>"))
        .collect();
    let budget = Budget::with_cancel(Limits::default(), token);
    let body = read_with(&html, Some(&parts), true, &budget);
    assert_eq!(body.assets.len(), 20, "{:?}", body.losses);
    let losses = code_losses(&body);
    assert_eq!(losses.len(), 1, "{:?}", body.losses);
    assert_eq!(losses[0].location, "picture 2");
    assert!(
        losses[0].what.contains("cancelled before 19 pictures"),
        "{:?}",
        losses[0]
    );
}

/// Finding 2: a read with no time scans nothing and says so at the first picture.
#[test]
fn a_read_with_no_time_left_scans_nothing() {
    let html = format!(
        "<p><img src=\"{}\" alt=q></p>",
        data_url("image/png", &qr_png(URL))
    );
    let limits = Limits {
        max_time: Duration::ZERO,
        ..Limits::default()
    };
    let budget = Budget::with_clock(
        limits,
        CancelToken::default(),
        Clock::steps(Duration::from_millis(1)),
    );
    let body = read_with(&html, None, true, &budget);
    assert_eq!(body.assets.len(), 1, "{:?}", body.losses);
    assert!(body.assets[0].codes.is_empty());
    let losses = code_losses(&body);
    assert_eq!(losses.len(), 1, "{:?}", body.losses);
    assert_eq!(losses[0].location, "picture 1");
    assert!(
        losses[0].what.contains("reached its time limit"),
        "{:?}",
        losses[0]
    );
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

/// A baseline YCbCr JPEG whose components come in separate scans, as `cjpeg -scans`
/// writes it: one scan a component, each block DC and end of block.
fn jpeg_separate_scans(planes: &[&[u8]], w: u32, h: u32) -> Vec<u8> {
    let n = planes.len() as u8;
    let mut v = vec![0xff, 0xd8, 0xff, 0xdb, 0, 67, 0, 8];
    v.extend([1u8; 63]);
    v.extend([0xff, 0xc0]);
    v.extend((8 + 3 * u16::from(n)).to_be_bytes());
    v.push(8);
    v.extend((h as u16).to_be_bytes());
    v.extend((w as u16).to_be_bytes());
    v.push(n);
    for c in 0..n {
        v.extend([c + 1, 0x11, 0]);
    }
    v.extend([0xff, 0xc4, 0, 31, 0x00]);
    v.extend([0u8, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0]);
    v.extend(0u8..12);
    v.extend([0xff, 0xc4, 0, 20, 0x10, 1]);
    v.extend([0u8; 15]);
    v.push(0x00);
    let dc: [(u32, u32); 12] = [
        (0b00, 2),
        (0b010, 3),
        (0b011, 3),
        (0b100, 3),
        (0b101, 3),
        (0b110, 3),
        (0b1110, 4),
        (0b11110, 5),
        (0b111110, 6),
        (0b1111110, 7),
        (0b11111110, 8),
        (0b111111110, 9),
    ];
    for (c, plane) in planes.iter().enumerate() {
        v.extend([0xff, 0xda, 0, 8, 1, c as u8 + 1, 0x00, 0, 63, 0]);
        let mut bits = Bits::default();
        let mut prev = 0i32;
        for by in 0..h / 8 {
            for bx in 0..w / 8 {
                let level = i32::from(plane[(by * 8 * w + bx * 8) as usize]) - 128;
                let diff = level - prev;
                prev = level;
                let cat = 32 - diff.unsigned_abs().leading_zeros();
                let (code, len) = dc[cat as usize];
                bits.put(code, len);
                if cat > 0 {
                    let value = if diff >= 0 {
                        diff as u32
                    } else {
                        (diff + (1 << cat) - 1) as u32
                    };
                    bits.put(value, cat);
                }
                bits.put(0, 1);
            }
        }
        bits.flush();
        v.extend(bits.out);
    }
    v.extend([0xff, 0xd9]);
    v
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

/// N7: the loss of a JPEG kind does not say that JPEG pictures are read.
#[test]
fn jpeg_kind_loss_says_which_jpegs_are_read() {
    let jpeg = qr_jpeg(URL);
    let sof = jpeg
        .windows(2)
        .position(|w| w == [0xff, 0xc0])
        .expect("frame");
    let mut j = jpeg.clone();
    j[sof + 1] = 0xc3;
    let body = read(&format!(
        "<p><img src=\"{}\" alt=q></p>",
        data_url("image/jpeg", &j)
    ));
    let losses = code_losses(&body);
    assert_eq!(losses.len(), 1, "{:?}", body.losses);
    assert!(
        losses[0]
            .what
            .contains("only baseline and progressive 8-bit JPEG and PNG pictures"),
        "{:?}",
        losses[0]
    );
    assert!(
        !losses[0].what.contains("only PNG and JPEG"),
        "{:?}",
        losses[0]
    );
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

/// Minor 6: valid JPEGs of a kind the decoder does not read are not scanned, said as their
/// kind, never as damaged.
#[test]
fn jpeg_kinds_the_decoder_does_not_read_are_unsupported() {
    let jpeg = qr_jpeg(URL);
    let sof = jpeg
        .windows(2)
        .position(|w| w == [0xff, 0xc0])
        .expect("frame");
    for (name, marker, precision) in [
        ("lossless JPEG", 0xc3u8, 8u8),
        ("arithmetic-coded JPEG", 0xc9, 8),
        ("hierarchical JPEG", 0xc5, 8),
        ("12-bit JPEG", 0xc1, 12),
    ] {
        let mut j = jpeg.clone();
        j[sof + 1] = marker;
        j[sof + 4] = precision;
        let s = scan(&j, "image/jpeg", &barcodes::Limits::default());
        assert_eq!(s.stop, Some(ScanStop::NotScanned(name)), "{name}");
    }
    let html = format!(
        "<p><img src=\"{}\" alt=q></p>",
        data_url("image/jpeg", &{
            let mut j = jpeg.clone();
            j[sof + 1] = 0xc3;
            j
        })
    );
    let body = read(&html);
    let losses = code_losses(&body);
    assert_eq!(losses.len(), 1, "{:?}", body.losses);
    assert_eq!(losses[0].why, LossReason::Unsupported);
    assert!(losses[0].what.contains("lossless JPEG"), "{:?}", losses[0]);
}

/// Minor 7: an animated PNG is scanned in its first frame only, and that is said.
#[test]
fn later_frames_of_an_animated_png_are_named() {
    let (gray, w, h) = qr_gray(URL, 4);
    let white = vec![255u8; gray.len()];
    let mut out = Vec::new();
    let mut e = png::Encoder::new(&mut out, w, h);
    e.set_color(png::ColorType::Grayscale);
    e.set_depth(png::BitDepth::Eight);
    e.set_animated(2, 0).expect("animated");
    let mut wr = e.write_header().expect("header");
    wr.write_image_data(&white).expect("frame 1");
    wr.write_image_data(&gray).expect("frame 2");
    wr.finish().expect("finish");
    let s = scan(&out, "image/png", &barcodes::Limits::default());
    assert!(s.codes.is_empty());
    assert!(s.first_frame_only);
    let html = format!("<p><img src=\"{}\" alt=a></p>", data_url("image/png", &out));
    let body = read(&html);
    let losses = code_losses(&body);
    assert_eq!(losses.len(), 1, "{:?}", body.losses);
    assert_eq!(losses[0].location, "picture 1");
    assert_eq!(losses[0].why, LossReason::Unsupported);
    assert!(losses[0].what.contains("first frame"), "{:?}", losses[0]);
}

/// The losses of a page with one JPEG picture that tell it may be cut.
fn cut_losses(jpeg: &[u8]) -> (Body, usize) {
    let body = read(&format!(
        "<p><img src=\"{}\" alt=q></p>",
        data_url("image/jpeg", jpeg)
    ));
    let n = body
        .losses
        .iter()
        .filter(|l| {
            l.what
                .contains("ends without its end marker and may be cut")
        })
        .count();
    (body, n)
}

/// R1: a JPEG cut short (no end marker) is scanned, makes no wrong code and is named as
/// maybe cut.
#[test]
fn a_cut_jpeg_is_scanned_and_named() {
    let jpeg = qr_jpeg(URL);
    let (body, n) = cut_losses(&jpeg[..jpeg.len() * 3 / 4]);
    assert_eq!(n, 1, "{:?}", body.losses);
    let l = body
        .losses
        .iter()
        .find(|l| l.what.contains("may be cut"))
        .expect("loss");
    assert_eq!(l.location, "picture 1");
    assert_eq!(l.why, LossReason::Damaged);
    assert!(
        body.assets[0]
            .codes
            .iter()
            .all(|c| c.text.as_deref() == Some(URL))
    );
}

/// R1: a whole JPEG without its end marker is read, and named as maybe cut ("may be").
#[test]
fn a_whole_jpeg_without_its_end_marker_is_named() {
    let jpeg = qr_jpeg(URL);
    let (body, n) = cut_losses(&jpeg[..jpeg.len() - 2]);
    assert_eq!(n, 1, "{:?}", body.losses);
    assert_eq!(body.assets[0].codes.len(), 1);
}

/// R1: a whole JPEG with its end marker is not named.
#[test]
fn a_whole_jpeg_is_not_named_as_cut() {
    let (body, n) = cut_losses(&qr_jpeg(URL));
    assert_eq!(n, 0, "{:?}", body.losses);
    assert_eq!(body.assets[0].codes.len(), 1);
}

/// R1: data after the end marker (zeros, bytes that look like markers, an `ftyp` box) does
/// not make a JPEG maybe cut.
#[test]
fn trailing_data_does_not_make_a_jpeg_cut() {
    let jpeg = qr_jpeg(URL);
    let mut ftyp = 24u32.to_be_bytes().to_vec();
    ftyp.extend(b"ftypisom\0\0\x02\0isommp41");
    for tail in [
        vec![0u8; 300],
        vec![0xff, 0xe1, 0xff, 0xda, 0x12, 0x34],
        ftyp,
    ] {
        let mut j = jpeg.clone();
        j.extend(&tail);
        let (body, n) = cut_losses(&j);
        assert_eq!(n, 0, "{:?}", body.losses);
        assert_eq!(body.assets[0].codes.len(), 1);
    }
}

/// A baseline gray JPEG of `w` by `h` whose first scan is empty and whose second scan holds
/// `data` (`second`), or the other way round: one-bit DC and AC codes.
fn jpeg_two_scans(w: u32, h: u32, data: usize, second: bool) -> Vec<u8> {
    let mut v = vec![0xff, 0xd8, 0xff, 0xdb, 0, 67, 0, 8];
    v.extend([1u8; 63]);
    v.extend([0xff, 0xc0, 0, 11, 8]);
    v.extend((h as u16).to_be_bytes());
    v.extend((w as u16).to_be_bytes());
    v.extend([1, 1, 0x11, 0]);
    for class in [0x00, 0x10] {
        v.extend([0xff, 0xc4, 0, 20, class, 1]);
        v.extend([0u8; 15]);
        v.push(0);
    }
    let sos = [0xff, 0xda, 0, 8, 1, 1, 0x00, 0, 63, 0];
    v.extend(sos);
    if !second {
        v.extend(vec![0u8; data]);
    }
    v.extend(sos);
    if second {
        v.extend(vec![0u8; data]);
    }
    v.extend([0xff, 0xd9]);
    v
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

/// R5: a cancel that lands inside a scan, through a whole read: that picture's loss says
/// so, and the picture after it is told as not scanned for the cancel.
#[test]
fn a_cancel_inside_a_scan_through_a_read() {
    let html: String = (0..2)
        .map(|i| {
            format!(
                "<p><img src=\"{}\" alt=q{i}></p>",
                data_url("image/png", &qr_png(&format!("https://example.org/k/{i}")))
            )
        })
        .collect();
    // The cancel moves one question later each round until it lands inside the first scan.
    let mut found = None;
    for n in 0..5_000 {
        let budget = Budget::with_cancel(Limits::default(), CancelToken::after(n));
        let body = read_with(&html, None, true, &budget);
        if body
            .losses
            .iter()
            .any(|l| l.what.contains("cancelled while the picture was scanned"))
        {
            found = Some(body);
            break;
        }
    }
    let body = found.expect("a cancel inside a scan");
    let losses = code_losses(&body);
    assert_eq!(losses.len(), 2, "{:?}", body.losses);
    assert_eq!(losses[0].location, "picture 1");
    assert!(
        losses[0]
            .what
            .contains("cancelled while the picture was scanned")
    );
    assert_eq!(losses[1].location, "picture 2");
    assert!(
        losses[1].what.contains("cancelled before 1 picture"),
        "{:?}",
        losses[1]
    );
}
