// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Barcodes and QR codes in the PNG and JPEG pictures a page carries: read once per asset,
//! the size checked from the header before any decode, damaged pictures said, and pictures of
//! other kinds said as not scanned, each at its picture's place.

use std::collections::BTreeMap;
use std::time::Duration;

use htmlparts::Caps;
use rezzer_html::{Body, BodyInput, BodyState, Chrome, PartMiss, PartRef, PartResolver, read_body};
use rezzer_limits::{Budget, CancelToken, Clock, Limits};
use rezzer_model::{Loss, LossReason, Severity};
use rezzer_picture::codes::{ScanStop, scan, scan_with};

#[path = "../../../rezzer-picture/tests/support/pictures.rs"]
mod pictures;

use pictures::*;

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

/// The work of this thread so far: the HTML crates with the picture crate, and the barcode decoder.
fn steps() -> (u64, u64) {
    (
        htmlparts::work_steps().unwrap_or(0)
            + rezzer_html::work_steps().unwrap_or(0)
            + rezzer_picture::work_steps().unwrap_or(0),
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
