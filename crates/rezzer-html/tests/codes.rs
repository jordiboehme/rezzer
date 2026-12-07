// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Barcodes and QR codes in the PNG and JPEG pictures a page carries: read once per asset,
//! the size checked from the header before any decode, damaged pictures said, and pictures of
//! other kinds said as not scanned, each at its picture's place.

use std::collections::BTreeMap;

use barcodes::Symbology;
use barcodes::encode::{self, Options};
use htmlparts::Caps;
use rezzer_html::codes::{ScanStop, scan};
use rezzer_html::{Body, BodyInput, BodyState, Chrome, PartMiss, PartRef, PartResolver, read_body};
use rezzer_limits::{Budget, CancelToken, Limits};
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
    // An AC table with one code: end of block, `0`.
    v.extend([0xff, 0xc4, 0, 20, 0x10, 1]);
    v.extend([0u8; 15]);
    v.push(0x00);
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
            bits.put(0, 1);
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

/// Carry 5: one loss per asset at its own picture, never one per reference.
#[test]
fn not_scanned_losses_are_one_per_asset_at_its_picture() {
    let a = data_url("image/gif", &gif(40, 40, 0));
    let b = data_url("image/gif", &gif(40, 40, 9));
    let png = data_url("image/png", &qr_png(URL));
    let html = format!(
        "<p><img src=\"{png}\" alt=p></p><p><img src=\"{a}\" alt=a></p>\
         <p><img src=\"{a}\" alt=a></p><p><img src=\"{b}\" alt=b></p><p><img src=\"{a}\" alt=a></p>"
    );
    let body = read(&html);
    assert_eq!(body.assets.len(), 3);
    let places: Vec<&str> = code_losses(&body)
        .iter()
        .map(|l| l.location.as_str())
        .collect();
    assert_eq!(places, vec!["picture 2", "picture 4"], "{:?}", body.losses);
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
    for (name, bytes, mime) in [
        ("png", png[..png.len() / 2].to_vec(), "image/png"),
        ("jpeg", jpeg[..jpeg.len() / 2].to_vec(), "image/jpeg"),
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

/// A code whose payload is no text keeps its bytes as base64.
#[test]
fn byte_payload_is_kept_as_base64() {
    let payload: Vec<u8> = vec![0x00, 0xff, 0x80, 0x01, 0x7f, 0xc3, 0x28, 0x10, 0x02];
    let (gray, w, h) = encode::bytes(Symbology::QrCode, &payload, &Options::default())
        .expect("encode")
        .gray(4, 4, 0);
    let png = png_of(png::ColorType::Grayscale, &gray, w, h);
    let s = scan(&png, "image/png", &barcodes::Limits::default());
    assert_eq!(s.codes.len(), 1, "{:?}", s.stop);
    assert_eq!(s.codes[0].text, None);
    assert_eq!(s.codes[0].base64.as_deref(), Some(b64(&payload).as_str()));
    assert_eq!(s.codes[0].bytes, payload.len() as u64);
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
