// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Pictures from `data:` URLs and from parts (`cid:`, `Content-Location`) become assets: the
//! type from the bytes, one asset per part and per content, the blob bytes charged, safe ids
//! numbered across bodies, and every picture that gives no asset said.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

use htmlparts::Caps;
use rezzer_html::{Body, BodyInput, BodyState, Chrome, PartMiss, PartRef, PartResolver, read_body};
use rezzer_limits::{Budget, Limits};
use rezzer_model::{Asset, Block, Inline, LossReason, Severity};
use sha2::{Digest, Sha256};

/// A PNG of `w` by `h` pixels: signature, header chunk and end chunk (the sniff and the
/// header size read only these).
fn png(w: u32, h: u32) -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
    v.extend(13u32.to_be_bytes());
    v.extend(b"IHDR");
    v.extend(w.to_be_bytes());
    v.extend(h.to_be_bytes());
    v.extend([8, 6, 0, 0, 0]);
    v.extend([0, 0, 0, 0]);
    v.extend(0u32.to_be_bytes());
    v.extend(b"IEND");
    v.extend([0xae, 0x42, 0x60, 0x82]);
    v
}

fn jpeg() -> Vec<u8> {
    let mut v = vec![0xff, 0xd8, 0xff, 0xe0, 0, 16];
    v.extend(b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
    v.extend([0xff, 0xd9]);
    v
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

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Parts by written or resolved address; counts the calls.
#[derive(Default)]
struct Parts {
    by_address: BTreeMap<String, (String, String, Vec<u8>)>,
    cut: BTreeMap<String, u64>,
    calls: Cell<u64>,
    asked: RefCell<Vec<(String, String)>>,
}

impl Parts {
    fn with(mut self, address: &str, id: &str, mime: &str, bytes: Vec<u8>) -> Self {
        self.by_address
            .insert(address.into(), (id.into(), mime.into(), bytes));
        self
    }
}

impl PartResolver for Parts {
    fn resolve(&self, written: &str, resolved: &str) -> Result<PartRef<'_>, PartMiss> {
        self.calls.set(self.calls.get() + 1);
        if self.asked.borrow().len() < 16 {
            self.asked
                .borrow_mut()
                .push((written.to_owned(), resolved.to_owned()));
        }
        if let Some(size) = self.cut.get(written).or_else(|| self.cut.get(resolved)) {
            return Err(PartMiss::Cut {
                size: *size,
                part: written.to_owned(),
            });
        }
        let (id, mime, bytes) = self
            .by_address
            .get(written)
            .or_else(|| self.by_address.get(resolved))
            .ok_or(PartMiss::NotFound)?;
        Ok(PartRef {
            id: id.clone(),
            media_type: mime.clone(),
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

fn run(i: &BodyInput<'_>) -> Body {
    read_body(
        i,
        &mut BodyState::default(),
        &Budget::new(Limits::default()),
    )
}

fn read(html: &str) -> Body {
    let caps = Caps::default();
    run(&input(html.as_bytes(), &caps))
}

fn read_parts(html: &str, parts: &Parts) -> Body {
    let caps = Caps::default();
    let mut i = input(html.as_bytes(), &caps);
    i.resolver = Some(parts);
    run(&i)
}

/// Every block, sections, quotes and callouts looked into.
fn all_blocks(bs: &[Block]) -> Vec<&Block> {
    let mut out = Vec::new();
    let mut stack: Vec<&Block> = bs.iter().rev().collect();
    while let Some(b) = stack.pop() {
        out.push(b);
        match b {
            Block::Section { blocks, .. }
            | Block::Quote { blocks, .. }
            | Block::Callout { blocks, .. } => stack.extend(blocks.iter().rev()),
            _ => {}
        }
    }
    out
}

/// The asset ids of the media blocks, in order.
fn media(body: &Body) -> Vec<String> {
    all_blocks(&body.blocks)
        .into_iter()
        .filter_map(|b| match b {
            Block::Media { asset, .. } => Some(asset.clone()),
            _ => None,
        })
        .collect()
}

fn one_asset(body: &Body) -> &Asset {
    assert_eq!(body.assets.len(), 1, "{:?}", body.assets);
    &body.assets[0]
}

#[test]
fn data_png_becomes_an_asset_that_needs_vision() {
    let bytes = png(16, 16);
    let body = read(&format!(
        "<p>Before</p><p><img src=\"{}\" alt=\"Sales chart\" width=\"16\"></p>",
        data_url("image/png", &bytes)
    ));
    let a = one_asset(&body);
    assert_eq!(a.id, "pic1");
    assert_eq!(a.mime, "image/png");
    assert!(a.needs_vision);
    assert_eq!(a.alt.as_deref(), Some("Sales chart"));
    assert_eq!(a.sha256, hex(&bytes));
    assert_eq!(body.blobs.len(), 1);
    assert_eq!(
        (body.blobs[0].asset.as_str(), &body.blobs[0].bytes),
        ("pic1", &bytes)
    );
    // The picture stands alone: a media block in its place.
    assert!(matches!(
        body.blocks.as_slice(),
        [Block::Paragraph { .. }, Block::Media { asset, .. }] if asset == "pic1"
    ));
    let notes = &body.page.pictures;
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].kind, "data");
    assert_eq!(
        notes[0].target,
        format!("data:image/png;{} bytes", bytes.len())
    );
    assert_eq!(notes[0].alt.as_deref(), Some("Sales chart"));
    assert_eq!(notes[0].width.as_deref(), Some("16"));
    assert!(!body.cut);

    // Without extraction the asset is listed, its bytes are not kept.
    let caps = Caps::default();
    let html = format!("<img src=\"{}\">", data_url("image/png", &bytes));
    let mut i = input(html.as_bytes(), &caps);
    i.extract_assets = false;
    let body = run(&i);
    assert_eq!(one_asset(&body).sha256, hex(&bytes));
    assert!(body.blobs.is_empty());

    // White space around the address and the scheme in any case, as a browser reads it.
    let url = data_url("image/png", &bytes);
    for src in [
        format!(" {url}"),
        format!("\n\t{url} "),
        url.replacen("data:", "DATA:", 1),
        // URL parsing removes tab and newline anywhere, also inside the scheme.
        url.replacen("data:", "da\tta:", 1),
        url.replacen("data:", "d\nata:", 1),
    ] {
        let body = read(&format!("<img src=\"{src}\" alt=\"A\">"));
        assert_eq!(body.assets.len(), 1, "{src:?}: {:?}", body.losses);
        assert_eq!(body.page.pictures[0].kind, "data");
    }
}

#[test]
fn decorative_picture_does_not_need_vision() {
    let bytes = png(16, 16);
    let body = read(&format!(
        "<img src=\"{}\" alt=\"\">",
        data_url("image/png", &bytes)
    ));
    assert!(!one_asset(&body).needs_vision);
    assert_eq!(one_asset(&body).alt, None);
    let body = read(&format!(
        "<img src=\"{}\" role=\"presentation\" alt=\"Rule\">",
        data_url("image/png", &bytes)
    ));
    assert!(!one_asset(&body).needs_vision);
}

#[test]
fn data_url_over_the_cap_is_not_decoded() {
    let bytes = png(16, 16);
    let url = data_url("image/png", &bytes);
    let caps = Caps {
        max_data_url_bytes: url.len() - 1,
        ..Caps::default()
    };
    let html = format!("<p><img src=\"{url}\" alt=\"Sales chart\"></p>");
    let body = run(&input(html.as_bytes(), &caps));
    assert!(body.assets.is_empty());
    assert!(body.blobs.is_empty());
    assert!(!body.cut, "the element is kept: Info, not a cut");
    assert!(
        body.losses
            .iter()
            .any(|l| l.why == LossReason::Limit && l.severity == Severity::Info),
        "{:?}",
        body.losses
    );
    // The picture is marked where it stands, with its alt text; its payload is not stored.
    let [Block::Paragraph { inlines, .. }] = body.blocks.as_slice() else {
        panic!("{:?}", body.blocks)
    };
    assert!(matches!(
        inlines.as_slice(),
        [Inline::Image { target, alt, .. }] if target == "data:image/png" && alt == "Sales chart"
    ));
    let notes = &body.page.pictures;
    assert_eq!(notes.len(), 1);
    assert_eq!(
        (notes[0].kind.as_str(), notes[0].target.as_str()),
        ("data", "data:image/png")
    );
    assert_eq!(notes[0].alt.as_deref(), Some("Sales chart"));

    // At the cap it is decoded.
    let caps = Caps {
        max_data_url_bytes: url.len(),
        ..Caps::default()
    };
    let html = format!("<img src=\"{url}\">");
    assert_eq!(run(&input(html.as_bytes(), &caps)).assets.len(), 1);
}

#[test]
fn data_picture_payload_is_never_stored_as_text() {
    let bytes = png(16, 16);
    let payload = b64(&bytes);
    let body = read(&format!(
        "<p>x <a href=\"/y\"><img src=\"{0}\" srcset=\"{0} 2x\" alt=\"A\"></a></p>",
        data_url("image/png", &bytes)
    ));
    let json = serde_json::to_string(&(&body.blocks, &body.page, &body.embedded)).unwrap();
    assert!(!json.contains(&payload), "{json}");
    assert_eq!(
        body.page.pictures[0].sources,
        vec![format!("data:image/png;{} bytes", bytes.len())]
    );
}

#[test]
fn type_comes_from_the_bytes() {
    // Declared PNG, the bytes are a JPEG.
    let body = read(&format!("<img src=\"{}\">", data_url("image/png", &jpeg())));
    assert_eq!(one_asset(&body).mime, "image/jpeg");
    // SVG, percent-encoded.
    let body = read(
        "<img src=\"data:image/svg+xml,%3Csvg%20xmlns%3D%22http://www.w3.org/2000/svg%22%3E%3Crect%20width%3D%221%22/%3E%3C/svg%3E\">",
    );
    assert_eq!(one_asset(&body).mime, "image/svg+xml");
    // Bytes that are no picture type Rezzer knows: no asset, said, the picture marked.
    let body = read(&format!(
        "<p><img src=\"{}\" alt=\"Logo\"></p>",
        data_url("image/png", b"hello, not a picture")
    ));
    assert!(body.assets.is_empty());
    assert!(
        body.losses.iter().any(|l| l.what.contains("not a picture")),
        "{:?}",
        body.losses
    );
    assert!(matches!(
        body.blocks.as_slice(),
        [Block::Paragraph { inlines, .. }] if matches!(&inlines[..], [Inline::Image { alt, .. }] if alt == "Logo")
    ));
    // Each listed type.
    let cases: [(&[u8], &str); 8] = [
        (b"GIF89a\x10\0\x10\0\0\0\0", "image/gif"),
        (b"RIFF\x10\0\0\0WEBPVP8 ", "image/webp"),
        (b"\0\0\0\x1cftypavif\0\0\0\0", "image/avif"),
        (b"\xff\x0a\x00\x00", "image/jxl"),
        (b"\0\0\0\x0cJXL \r\n\x87\n", "image/jxl"),
        (b"BM\x3a\0\0\0\0\0\0\0\x36\0\0\0", "image/bmp"),
        (b"\0\0\x01\0\x01\0\x10\x10", "image/x-icon"),
        (
            // An SVG file must also parse and draw to be an asset (B7c fix round 1).
            b"\xef\xbb\xbf<?xml version=\"1.0\"?><!-- c --><svg \
              xmlns=\"http://www.w3.org/2000/svg\"><rect width=\"1\"/></svg>",
            "image/svg+xml",
        ),
    ];
    for (bytes, mime) in cases {
        let body = read(&format!("<img src=\"{}\">", data_url("image/png", bytes)));
        assert_eq!(one_asset(&body).mime, mime, "{bytes:?}");
    }
    // Near misses of the stricter signatures are no picture.
    let misses: [&[u8]; 6] = [
        b"BM\x3a\0\0\0\x01\0\0\0\x36\0\0\0",
        b"BM\x3a\0",
        b"\0\0\x01\0\0\0\x10\x10",
        b"<svgx/>",
        b"\0\0\0\x1cftypisom\0\0\0\0",
        b"<!-- open comment <svg/>",
    ];
    for bytes in misses {
        let body = read(&format!("<img src=\"{}\">", data_url("image/png", bytes)));
        assert!(body.assets.is_empty(), "{bytes:?}");
    }
}

#[test]
fn cid_picture_resolves_and_is_reported_used() {
    let bytes = png(16, 16);
    let parts = Parts::default().with(
        "cid:abc@x",
        "part-2",
        "application/octet-stream",
        bytes.clone(),
    );
    let body = read_parts("<p><img src=\"cid:abc@x\" alt=\"Logo\"></p>", &parts);
    let a = one_asset(&body);
    assert_eq!(a.mime, "image/png", "the type comes from the bytes");
    assert_eq!(a.sha256, hex(&bytes));
    assert_eq!(body.blobs[0].bytes, bytes);
    assert_eq!(body.used_parts, vec!["part-2".to_owned()]);
    assert_eq!(media(&body), vec!["pic1".to_owned()]);
    assert_eq!(body.page.pictures[0].kind, "part");
    assert_eq!(body.page.pictures[0].target, "cid:abc@x");
}

#[test]
fn content_location_picture_resolves() {
    let bytes = png(16, 16);
    let parts = Parts::default().with(
        "https://example.com/page/img/a.png",
        "part-3",
        "image/png",
        bytes.clone(),
    );
    let caps = Caps::default();
    let html = "<p><img src=\"img/a.png#view\"></p>";
    let mut i = input(html.as_bytes(), &caps);
    i.base = Some("https://example.com/page/index.html");
    i.resolver = Some(&parts);
    let body = run(&i);
    assert_eq!(one_asset(&body).sha256, hex(&bytes));
    assert_eq!(body.used_parts, vec!["part-3".to_owned()]);
    // Resolved against the base, its fragment stripped.
    assert_eq!(
        parts.asked.borrow()[0],
        (
            "img/a.png#view".to_owned(),
            "https://example.com/page/img/a.png".to_owned()
        )
    );
}

#[test]
fn cut_part_gives_a_limit_loss_at_the_picture() {
    let mut parts = Parts::default();
    parts.cut.insert("cid:big".into(), 99_000_000);
    let body = read_parts(
        "<p>Text</p><p><img src=\"cid:big\" alt=\"Big\"></p>",
        &parts,
    );
    assert!(body.assets.is_empty());
    assert!(body.used_parts.is_empty());
    assert!(!body.cut);
    let l = body
        .losses
        .iter()
        .find(|l| l.why == LossReason::Limit && l.what.contains("cid:big"))
        .unwrap_or_else(|| panic!("{:?}", body.losses));
    assert_eq!(l.severity, Severity::Info);
    assert!(l.what.contains("99000000 bytes"), "{}", l.what);
    assert_eq!(l.location, "picture 1", "at its picture: the first note");
    // The picture stays marked with its alt text.
    assert!(matches!(
        &body.blocks[1],
        Block::Paragraph { inlines, .. } if matches!(&inlines[..], [Inline::Image { target, alt, .. }] if target == "cid:big" && alt == "Big")
    ));
    assert_eq!(body.page.pictures[0].kind, "part");
}

#[test]
fn cut_part_loss_counts_every_place() {
    let mut parts = Parts::default();
    parts.cut.insert("cid:big".into(), 99_000_000);
    parts.cut.insert("cid:huge".into(), 120_000_000);
    let body = read_parts(
        "<p><img src=\"cid:big\"><img src=\"cid:big\"><img src=\"cid:huge\"></p>",
        &parts,
    );
    let l = body
        .losses
        .iter()
        .find(|l| l.what.contains("cid:big"))
        .unwrap_or_else(|| panic!("{:?}", body.losses));
    assert!(l.what.starts_with("3 pictures name 2 parts"), "{}", l.what);
    assert!(l.what.contains("cid:huge (120000000 bytes)"), "{}", l.what);
    assert_eq!(parts.calls.get(), 2, "each address is asked once");
    // Bytes that are no picture: every place counts too.
    let url = data_url("image/png", b"hello, not a picture");
    let body = read(&format!("<p><img src=\"{url}\"><img src=\"{url}\"></p>"));
    assert!(
        body.losses.iter().any(|l| l
            .what
            .starts_with("2 pictures hold bytes that are not a picture")),
        "{:?}",
        body.losses
    );
}

#[test]
fn missing_cid_is_part_missing() {
    let parts = Parts::default();
    let body = read_parts(
        "<p><img src=\"cid:gone\" alt=\"Gone\"><img src=\"cid:gone\"></p>",
        &parts,
    );
    assert!(body.assets.is_empty());
    let missing: Vec<_> = body
        .embedded
        .iter()
        .filter(|e| e.kind == "part-missing")
        .collect();
    assert_eq!(
        missing.len(),
        1,
        "one entry per address: {:?}",
        body.embedded
    );
    assert_eq!(missing[0].target.as_deref(), Some("cid:gone"));
    assert_eq!(body.page.pictures.len(), 2);
    assert!(body.page.pictures.iter().all(|n| n.kind == "part-missing"));
    // Without a resolver a cid: address names no part either.
    let body = read("<img src=\"cid:gone\">");
    assert_eq!(body.page.pictures[0].kind, "part-missing");
    // URL parsing removes tab and newline, also inside the scheme.
    for src in ["c\tid:gone", "ci\nd:gone", " \rcid:gone"] {
        let body = read(&format!("<img src=\"{src}\">"));
        assert_eq!(body.page.pictures.len(), 1, "{src:?}");
        assert_eq!(body.page.pictures[0].kind, "part-missing", "{src:?}");
    }
}

#[test]
fn unused_inline_part_is_not_in_used_parts() {
    let parts = Parts::default()
        .with("cid:a", "part-a", "image/png", png(16, 16))
        .with("cid:b", "part-b", "image/png", png(32, 32))
        .with("cid:c", "part-c", "image/png", png(48, 48));
    // b is never named, c only by a hidden picture.
    let body = read_parts(
        "<p><img src=\"cid:a\"></p><div hidden><img src=\"cid:c\"></div>",
        &parts,
    );
    assert_eq!(body.used_parts, vec!["part-a".to_owned()]);
    assert_eq!(body.assets.len(), 1);
    assert_eq!(parts.calls.get(), 1, "the hidden picture asks for nothing");
}

/// The work of reading a page that names one part `n` times.
fn refs_work(n: usize, part: &[u8]) -> (Body, u64, u64) {
    let parts = Parts::default().with("cid:x", "part-x", "image/png", part.to_vec());
    let html = "<img src=\"cid:x\" alt=\"X\">".repeat(n);
    let before = htmlparts::work_steps().unwrap_or(0) + rezzer_html::work_steps().unwrap_or(0);
    let body = read_parts(&html, &parts);
    let after = htmlparts::work_steps().unwrap_or(0) + rezzer_html::work_steps().unwrap_or(0);
    (body, after - before, parts.calls.get())
}

/// The work and resolver calls of `n` pictures with one relative address under a base of
/// about `base_len` bytes.
fn relative_work(n: usize, base_len: usize) -> (Body, u64, u64) {
    let dir = "d/".repeat(base_len / 2);
    let base = format!("https://example.com/{dir}index.html");
    let parts = Parts::default().with(
        &format!("https://example.com/{dir}a.png"),
        "part-a",
        "image/png",
        png(16, 16),
    );
    let html = "<img src=\"a.png\">".repeat(n);
    let caps = Caps::default();
    let mut i = input(html.as_bytes(), &caps);
    i.base = Some(&base);
    i.resolver = Some(&parts);
    let before = htmlparts::work_steps().unwrap_or(0) + rezzer_html::work_steps().unwrap_or(0);
    let body = run(&i);
    let after = htmlparts::work_steps().unwrap_or(0) + rezzer_html::work_steps().unwrap_or(0);
    (body, after - before, parts.calls.get())
}

#[test]
fn one_relative_address_many_times_is_resolved_once() {
    // A long base: resolving it again at each place would copy it each time.
    let (body, long, calls) = relative_work(100_000, 4000);
    assert_eq!(calls, 1);
    assert_eq!(body.assets.len(), 1);
    assert_eq!(body.used_parts, vec!["part-a".to_owned()]);
    assert_eq!(media(&body).len(), 100_000);
    let (_, short, _) = relative_work(100_000, 2);
    if htmlparts::work_steps().is_some() {
        // The base is copied a few times in all (the scan, one resolve), not per place.
        assert!(
            long <= short + 100_000,
            "long base {long}, short base {short}"
        );
    }
}

#[test]
fn same_part_many_times_is_one_asset() {
    // A large part: hashing or copying it once per reference would show in the work.
    let mut big = png(16, 16);
    big.resize(1 << 20, 0);
    let (body, work, calls) = refs_work(100_000, &big);
    assert_eq!(body.assets.len(), 1);
    assert_eq!(body.blobs.len(), 1);
    assert_eq!(body.used_parts, vec!["part-x".to_owned()]);
    assert_eq!(calls, 1, "the resolver is asked once per address");
    assert_eq!(media(&body).len(), 100_000);
    assert!(media(&body).iter().all(|m| m == "pic1"));
    // Linear: the work per reference is the same with a part of 1 MiB as with a small one,
    // and the bytes are paid once.
    let (_, small, _) = refs_work(100_000, &png(16, 16));
    if htmlparts::work_steps().is_some() {
        assert!(
            work <= small + (2 << 20),
            "work {work}, with a small part {small}"
        );
        let (_, tenth, _) = refs_work(10_000, &png(16, 16));
        assert!(small <= tenth * 12, "{small} vs {tenth}");
    }

    // The same data: URL many times, and the same bytes written two ways.
    let bytes = png(16, 16);
    let one = data_url("image/png", &bytes);
    let pct: String = bytes.iter().map(|b| format!("%{b:02X}")).collect();
    let html = format!(
        "{}<img src=\"data:image/png,{pct}\">",
        format!("<img src=\"{one}\">").repeat(1000)
    );
    let body = read(&html);
    assert_eq!(body.assets.len(), 1, "deduped by the hash of the bytes");
    assert_eq!(body.blobs.len(), 1);
    assert_eq!(media(&body).len(), 1001);
}

#[test]
fn every_asset_id_is_safe() {
    // The rule of rezzer-pipeline's safe_asset_id: 1 to 64 of [a-z0-9-].
    let safe = |id: &str| {
        (1..=64).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    let parts = Parts::default()
        .with("cid:A.B@Example.COM", "Part.2.2", "image/png", png(16, 16))
        .with(
            "cid:b",
            "part-b",
            "image/gif",
            b"GIF89a\x10\0\x10\0\0\0\0".to_vec(),
        );
    let html = format!(
        "<img src=\"cid:A.B@Example.COM\"><img src=\"cid:b\"><img src=\"{}\">",
        data_url("image/jpeg", &jpeg())
    );
    let caps = Caps::default();
    let mut i = input(html.as_bytes(), &caps);
    i.resolver = Some(&parts);
    i.asset_prefix = "m2-";
    let body = run(&i);
    let ids: Vec<&str> = body.assets.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, ["m2-pic1", "m2-pic2", "m2-pic3"]);
    assert!(ids.iter().all(|id| safe(id)), "{ids:?}");
    assert!(body.blobs.iter().all(|b| safe(&b.asset)));
}

#[test]
fn two_bodies_number_pictures_on() {
    let caps = Caps::default();
    let budget = Budget::new(Limits::default());
    let mut state = BodyState::default();
    let html1 = format!("<img src=\"{}\">", data_url("image/png", &png(16, 16)));
    let html2 = format!("<img src=\"{}\">", data_url("image/png", &png(32, 32)));
    let a = read_body(&input(html1.as_bytes(), &caps), &mut state, &budget);
    let b = read_body(&input(html2.as_bytes(), &caps), &mut state, &budget);
    assert_eq!(one_asset(&a).id, "pic1");
    assert_eq!(one_asset(&b).id, "pic2");
    assert_eq!(state.pictures, 2);
}

#[test]
fn chrome_pictures_keep_their_page_order_numbers() {
    let caps = Caps::default();
    let html = format!(
        "<body><nav><p><img src=\"{}\" alt=\"Nav\"></p><a href=\"/a\">A</a></nav>\
         <main><h1>Title</h1><p><img src=\"{}\" alt=\"Main\"></p></main></body>",
        data_url("image/png", &png(16, 16)),
        data_url("image/png", &png(32, 32))
    );
    let mut i = input(html.as_bytes(), &caps);
    i.chrome = Chrome::Move;
    let body = run(&i);
    let by_alt = |alt: &str| {
        body.assets
            .iter()
            .find(|a| a.alt.as_deref() == Some(alt))
            .map(|a| a.id.clone())
    };
    assert_eq!(by_alt("Nav").as_deref(), Some("pic1"));
    assert_eq!(by_alt("Main").as_deref(), Some("pic2"));
    // The main content comes first in the output, the numbers stay.
    assert_eq!(media(&body), vec!["pic2".to_owned(), "pic1".to_owned()]);
}

#[test]
fn hidden_picture_gives_no_asset() {
    let bytes = png(16, 16);
    let body = read(&format!(
        "<p>Shown</p><p hidden><img src=\"{0}\"></p><img src=\"{0}\" style=\"display:none\">",
        data_url("image/png", &bytes)
    ));
    assert!(body.assets.is_empty());
    assert!(body.page.pictures.is_empty());
}

#[test]
fn blob_bytes_are_charged_to_the_unpacked_budget() {
    let bytes = png(16, 16);
    let caps = Caps::default();
    let html = format!(
        "<p><img src=\"{}\" alt=\"A\"></p><p><img src=\"{}\" alt=\"B\"></p>",
        data_url("image/png", &bytes),
        data_url("image/png", &png(32, 32))
    );
    let limits = Limits {
        max_unpacked_bytes: bytes.len() as u64,
        ..Limits::default()
    };
    let body = read_body(
        &input(html.as_bytes(), &caps),
        &mut BodyState::default(),
        &Budget::new(limits),
    );
    assert_eq!(body.assets.len(), 1, "the first fits, the second is over");
    assert!(
        body.losses
            .iter()
            .any(|l| l.why == LossReason::Limit && l.what.contains("unpacked")),
        "{:?}",
        body.losses
    );
    // The second picture stays marked.
    assert!(matches!(
        body.blocks.last(),
        Some(Block::Paragraph { inlines, .. }) if matches!(&inlines[..], [Inline::Image { alt, .. }] if alt == "B")
    ));
}

#[test]
fn picture_inside_text_gets_its_media_after_the_paragraph() {
    let body = read(&format!(
        "<p>Our <img src=\"{}\" alt=\"logo\"> team</p>",
        data_url("image/png", &png(16, 16))
    ));
    assert!(
        matches!(
            body.blocks.as_slice(),
            [Block::Paragraph { .. }, Block::Media { asset, .. }] if asset == "pic1"
        ),
        "{:?}",
        body.blocks
    );
    // A figure: the caption is the asset's caption too.
    let body = read(&format!(
        "<figure><img src=\"{}\"><figcaption>Sales by year</figcaption></figure>",
        data_url("image/png", &png(16, 16))
    ));
    assert_eq!(one_asset(&body).caption.as_deref(), Some("Sales by year"));
    // In a table cell: the cell's media.
    let body = read(&format!(
        "<table><tr><th>Item</th><th>Picture</th></tr><tr><td>Cup</td><td><img src=\"{}\"></td></tr></table>",
        data_url("image/png", &png(16, 16))
    ));
    let Some(Block::Table { rows, .. }) = body.blocks.first() else {
        panic!("{:?}", body.blocks)
    };
    assert_eq!(rows[1][1].media.len(), 1);
    assert_eq!(rows[1][1].media[0].asset, "pic1");
}

#[test]
fn notes_keep_the_decorative_reasons_and_the_dropped_address() {
    let mut parts = Parts::default();
    parts.cut.insert("cid:big".into(), 99_000_000);
    // A decorative picture that gives no asset keeps the fact on its note.
    let body = read_parts(
        "<img src=\"cid:big\" alt=\"\" aria-hidden=\"true\">",
        &parts,
    );
    assert_eq!(body.page.pictures[0].decorative, vec!["alt", "aria-hidden"]);
    assert!(
        read("<img src=\"cid:x\">").page.pictures[0]
            .decorative
            .is_empty()
    );

    // A `src` dropped for its size: the srcset candidate is read, the drop is noted.
    let bytes = png(16, 16);
    let mut large = png(64, 64);
    large.resize(200, 0);
    let big = data_url("image/png", &large);
    let small = data_url("image/png", &bytes);
    let caps = Caps {
        max_data_url_bytes: small.len() + 4,
        ..Caps::default()
    };
    let html = format!("<img src=\"{big}\" srcset=\"{small} 1x\" alt=\"A\">");
    let body = run(&input(html.as_bytes(), &caps));
    assert_eq!(one_asset(&body).sha256, hex(&bytes));
    assert_eq!(
        body.page.pictures[0].dropped.as_deref(),
        Some("data:image/png")
    );
}

#[test]
fn the_cut_part_loss_is_at_the_first_picture_it_names() {
    let mut parts = Parts::default();
    parts.cut.insert("cid:big".into(), 99_000_000);
    let body = read_parts(
        "<p><img src=\"cid:x\"></p><p>Text</p><p><img src=\"cid:big\"><img src=\"cid:big\"></p>",
        &parts,
    );
    let l = body
        .losses
        .iter()
        .find(|l| l.what.contains("cid:big"))
        .unwrap_or_else(|| panic!("{:?}", body.losses));
    // The second note of the page is the first place; one line for both places.
    assert_eq!(l.location, "picture 2");
    assert!(
        l.what.starts_with("2 pictures name 1 part over"),
        "{}",
        l.what
    );
    assert_eq!(body.page.pictures[1].target, "cid:big");
}

#[test]
fn picture_addresses_count_against_the_page_total() {
    // Each picture lists a long srcset address; the page stores at most the total.
    let long = format!("https://e.example/{}", "a".repeat(2000));
    let one = format!(
        "<img src=\"{}\" srcset=\"{long} 2x\">",
        data_url("image/png", &png(16, 16))
    );
    let html = format!("{}<img src=\"cid:{}\">", one.repeat(10), "m".repeat(3000));
    let caps = Caps {
        max_address_bytes: 5000,
        ..Caps::default()
    };
    let body = run(&input(html.as_bytes(), &caps));
    let stored: usize = body
        .page
        .pictures
        .iter()
        .flat_map(|n| n.sources.iter().chain([&n.target]))
        .filter(|a| !a.starts_with("data:"))
        .map(String::len)
        .sum::<usize>()
        + body
            .embedded
            .iter()
            .filter_map(|e| e.target.as_ref())
            .map(String::len)
            .sum::<usize>();
    assert!(stored <= 5000, "{stored}");
    assert!(
        body.losses
            .iter()
            .any(|l| l.why == LossReason::Limit && l.what.contains("picture addresses")),
        "{:?}",
        body.losses
    );
    // The missing part is still listed, its address left out.
    let missing: Vec<_> = body
        .embedded
        .iter()
        .filter(|e| e.kind == "part-missing")
        .collect();
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].target, None);
}

#[test]
fn loss_texts_hold_no_double_spaces() {
    let caps = Caps {
        max_address_bytes: 10,
        ..Caps::default()
    };
    let mut parts = Parts::default();
    parts.cut.insert("cid:big".into(), 99_000_000);
    let html = format!(
        "<pre>a<img src=\"x.png\">b</pre><img src=\"cid:big\"><img src=\"cid:{}\">\
         <img src=\"{}\"><img src=\"data:image/png;base64,%%%\">",
        "m".repeat(40),
        data_url("image/png", b"no picture")
    );
    let mut i = input(html.as_bytes(), &caps);
    i.resolver = Some(&parts);
    let body = run(&i);
    assert!(body.losses.len() >= 4, "{:?}", body.losses);
    for l in &body.losses {
        assert!(!l.what.contains("  "), "{:?}", l.what);
    }
}

#[test]
fn same_bytes_are_charged_once_and_join_past_the_limit() {
    let bytes = png(16, 16);
    let pct: String = bytes.iter().map(|b| format!("%{b:02X}")).collect();
    // A, then other bytes B over the limit, then A written another way.
    let html = format!(
        "<p><img src=\"{}\" alt=\"A\"></p><p><img src=\"{}\" alt=\"B\"></p>\
         <p><img src=\"data:image/png,{pct}\" alt=\"A\"></p>",
        data_url("image/png", &bytes),
        data_url("image/png", &png(32, 32))
    );
    let caps = Caps::default();
    let limits = Limits {
        max_unpacked_bytes: bytes.len() as u64,
        ..Limits::default()
    };
    let body = read_body(
        &input(html.as_bytes(), &caps),
        &mut BodyState::default(),
        &Budget::new(limits),
    );
    assert_eq!(body.assets.len(), 1);
    assert_eq!(media(&body), vec!["pic1".to_owned(), "pic1".to_owned()]);
    let l = body
        .losses
        .iter()
        .find(|l| l.what.contains("unpacked"))
        .unwrap_or_else(|| panic!("{:?}", body.losses));
    assert!(l.what.contains("; 1 picture was"), "{}", l.what);
}

#[test]
fn equal_data_urls_are_decoded_and_hashed_once() {
    // The adapter's own work: a decode or hash per place would grow with the places.
    let mut bytes = png(16, 16);
    bytes.resize(64 << 10, 0);
    let url = data_url("image/png", &bytes);
    let work = |n: usize| {
        let html = format!("<img src=\"{url}\">").repeat(n);
        let before = rezzer_html::work_steps().unwrap_or(0);
        let body = read(&html);
        assert_eq!(body.assets.len(), 1);
        rezzer_html::work_steps().unwrap_or(0) - before
    };
    let (few, many) = (work(10), work(200));
    if rezzer_html::work_steps().is_some() {
        // One decode and hash is about 2 K steps; 190 more would be 380 K.
        assert!(many <= few + 190 * 200, "{few} vs {many}");
    }
}

#[test]
fn picture_sources_and_marks_count_against_the_total() {
    // The sources of a `picture` element, under a small total.
    let long = format!("https://e.example/{}", "a".repeat(2000));
    let one = format!(
        "<picture><source srcset=\"{long} 1x\"><img src=\"{}\"></picture>",
        data_url("image/png", &png(16, 16))
    );
    let caps = Caps {
        max_address_bytes: 3000,
        ..Caps::default()
    };
    let html = one.repeat(3);
    let body = run(&input(html.as_bytes(), &caps));
    let stored: usize = body
        .page
        .pictures
        .iter()
        .flat_map(|n| n.sources.iter())
        .chain(body.page.picture_sources.iter().flatten())
        .map(String::len)
        .sum();
    assert!(stored <= 3000, "{stored}");
    assert!(stored > 0);
    assert!(
        body.losses
            .iter()
            .any(|l| l.what.contains("picture addresses"))
    );

    // The mark of a picture without asset is a second copy of its address.
    let mut parts = Parts::default();
    let address = format!("cid:{}", "m".repeat(1200));
    parts.cut.insert(address.clone(), 99_000_000);
    // Kept once for the place (1,204 bytes) and stored in the note: 2,408 of 3,000.
    let caps = Caps {
        max_address_bytes: 3000,
        ..Caps::default()
    };
    let html = format!("<p><img src=\"{address}\" alt=\"Big\"></p>");
    let mut i = input(html.as_bytes(), &caps);
    i.resolver = Some(&parts);
    let body = run(&i);
    assert_eq!(body.page.pictures[0].target, address, "the note fits");
    assert!(
        matches!(
            body.blocks.as_slice(),
            [Block::Paragraph { inlines, .. }] if matches!(&inlines[..], [Inline::Text { text, .. }] if text == "Big")
        ),
        "the mark does not fit: {:?}",
        body.blocks
    );
}

#[test]
fn a_part_with_known_bytes_joins_without_a_charge() {
    let a = png(16, 16);
    let parts = Parts::default()
        .with("cid:a", "part-a", "image/png", a.clone())
        .with("cid:b", "part-b", "image/png", png(32, 32))
        .with("cid:c", "part-c", "image/png", a.clone());
    let caps = Caps::default();
    let html = "<p><img src=\"cid:a\"></p><p><img src=\"cid:b\"></p><p><img src=\"cid:c\"></p>";
    let mut i = input(html.as_bytes(), &caps);
    i.resolver = Some(&parts);
    let limits = Limits {
        max_unpacked_bytes: a.len() as u64,
        ..Limits::default()
    };
    let body = read_body(&i, &mut BodyState::default(), &Budget::new(limits));
    assert_eq!(body.assets.len(), 1);
    assert_eq!(media(&body), vec!["pic1".to_owned(), "pic1".to_owned()]);
    let l = body
        .losses
        .iter()
        .find(|l| l.what.contains("unpacked"))
        .unwrap_or_else(|| panic!("{:?}", body.losses));
    assert!(l.what.contains("; 1 picture was"), "{}", l.what);
    assert_eq!(
        body.used_parts,
        vec!["part-a".to_owned(), "part-c".to_owned()]
    );
}

#[test]
fn an_empty_caption_does_not_block_a_later_one() {
    let icon = data_url("image/png", &png(16, 16));
    let other = data_url("image/png", &png(32, 32));
    let body = read(&format!(
        "<figure><img src=\"{icon}\"><figcaption><img src=\"{other}\"> </figcaption></figure>\
         <figure><img src=\"{icon}\"><figcaption>The icon</figcaption></figure>"
    ));
    let a = body.assets.iter().find(|a| a.id == "pic1").unwrap();
    assert_eq!(a.caption.as_deref(), Some("The icon"));
}

/// A figure with `n` distinct pictures and one caption of about `len` bytes.
fn figure_of(n: u32, len: usize) -> String {
    let pics: String = (0..n)
        .map(|k| format!("<img src=\"{}\">", data_url("image/png", &png(16 + k, 16))))
        .collect();
    format!(
        "<figure><p>{pics}</p><figcaption>{}</figcaption></figure>",
        "word ".repeat(len / 5)
    )
}

#[test]
fn asset_captions_count_against_a_page_total() {
    let len = 10_000;
    let caption = |b: &Body| {
        b.assets
            .iter()
            .filter_map(|a| a.caption.as_ref())
            .map(String::len)
            .sum::<usize>()
    };
    let one_len = "word ".repeat(len / 5).trim().len();
    // At the total two captions fit; one byte less, the second is left off and said.
    for (cap, kept) in [(2 * one_len, 2), (2 * one_len - 1, 1)] {
        let caps = Caps {
            max_caption_bytes: cap,
            ..Caps::default()
        };
        let html = figure_of(2, len);
        let body = run(&input(html.as_bytes(), &caps));
        assert_eq!(body.assets.len(), 2);
        assert_eq!(caption(&body), kept * one_len, "{cap}");
        let said = body
            .losses
            .iter()
            .any(|l| l.why == LossReason::Limit && l.what.contains("captions"));
        assert_eq!(said, kept == 1, "{:?}", body.losses);
    }
    // Two sizes: the captions held stay under the total however many pictures.
    for n in [20, 80] {
        let caps = Caps {
            max_caption_bytes: 50_000,
            ..Caps::default()
        };
        let html = figure_of(n, len);
        let body = run(&input(html.as_bytes(), &caps));
        assert_eq!(body.assets.len(), n as usize);
        assert!(caption(&body) <= 50_000, "{n}: {}", caption(&body));
    }
}

#[test]
fn a_shared_caption_is_read_once() {
    // A caption of 20,000 inlines and about 40 KB: reading it costs a step per inline,
    // copying it about one per 64 bytes.
    let work = |n: u32| {
        let pics: String = (0..n)
            .map(|k| format!("<img src=\"{}\">", data_url("image/png", &png(16 + k, 16))))
            .collect();
        let html = format!(
            "<figure><p>{pics}</p><figcaption>{}</figcaption></figure>",
            "<b>w</b> ".repeat(20_000)
        );
        let before = rezzer_html::work_steps().unwrap_or(0);
        let body = read(&html);
        assert_eq!(body.assets.len(), n as usize);
        assert!(body.assets.iter().all(|a| a.caption.is_some()));
        rezzer_html::work_steps().unwrap_or(0) - before
    };
    let (few, many) = (work(10), work(100));
    if rezzer_html::work_steps().is_some() {
        // A copy is about 700 steps; a read per picture would add 20,000 more each.
        assert!(many <= few + 90 * 2000, "{few} vs {many}");
    }
}

#[test]
fn shared_sources_are_stored_once_per_picture_element() {
    // A nested picture between the imgs of the outer one: the outer list is made once.
    let long = format!("https://e.example/{}", "a".repeat(100_000));
    let work = |n: usize| {
        let html = format!(
            "<picture><source srcset=\"{long} 1x\">{}</picture>",
            format!(
                "<img src=\"{}\"><picture><source srcset=\"b.png\"><img src=\"{}\"></picture>",
                data_url("image/png", &png(16, 16)),
                data_url("image/png", &png(32, 32))
            )
            .repeat(n)
        );
        let before = rezzer_html::work_steps().unwrap_or(0);
        read(&html);
        rezzer_html::work_steps().unwrap_or(0) - before
    };
    let (few, many) = (work(10), work(100));
    if rezzer_html::work_steps().is_some() {
        // Making the stored list is about 1.6 K steps; again per img would add 140 K.
        assert!(many <= few + 90 * 500, "{few} vs {many}");
    }
}

#[test]
fn relative_pictures_resolve_against_a_base_within_a_bound() {
    // Under a base a relative picture is remote: its address is resolved (the 8 KB base is
    // copied) on the clock, and what is kept is charged to the address total, so the work
    // per picture stays bounded.
    let base = format!("https://e.example/{}/", "b".repeat(8000));
    let work = |n: usize, base: Option<&str>| {
        let html: String = (0..n).map(|k| format!("<img src=\"x{k}.png\">")).collect();
        let caps = Caps::default();
        let mut i = input(html.as_bytes(), &caps);
        i.base = base;
        let before = htmlparts::work_steps().unwrap_or(0) + rezzer_html::work_steps().unwrap_or(0);
        let body = run(&i);
        let steps =
            htmlparts::work_steps().unwrap_or(0) + rezzer_html::work_steps().unwrap_or(0) - before;
        (body, steps)
    };
    let (body, few) = work(500, Some(&base));
    assert_eq!(body.page.pictures[0].kind, "remote");
    let (_, many) = work(2000, Some(&base));
    if htmlparts::work_steps().is_some() {
        // Resolving and storing go over the resolved address a few times at a step a byte
        // (as for a link on that base): linear in the pictures, about 5 passes of the base.
        assert!(
            many <= few + 1500 * 8 * base.len() as u64,
            "{few} vs {many}"
        );
        assert!(many >= few, "{few} vs {many}");
    }
    // Without a base a relative picture is local and kept as written: no base is copied,
    // so the work per picture is that of a short address.
    let (body, few) = work(500, None);
    assert_eq!(body.page.pictures[0].kind, "local");
    assert_eq!(body.page.pictures[0].target, "x0.png");
    let (_, many) = work(2000, None);
    if htmlparts::work_steps().is_some() {
        assert!(many <= few + 1500 * 200, "{few} vs {many}");
    }
}

#[test]
fn a_picture_source_list_is_stored_once_per_page() {
    let html = "<picture><source srcset=\"a.png 1x, b.png 2x\"><img src=\"cid:x\" alt=1>\
                <img src=\"cid:y\" srcset=\"c.png 2x\"></picture>\
                <picture><img src=\"cid:z\"></picture>";
    let body = read(html);
    assert_eq!(
        body.page.picture_sources,
        vec![vec!["a.png".to_owned(), "b.png".to_owned()]]
    );
    let notes = &body.page.pictures;
    assert_eq!(notes.len(), 3);
    assert_eq!(notes[0].source_list, Some(0));
    assert_eq!(notes[1].source_list, Some(0));
    assert_eq!(notes[2].source_list, None);
    // The note keeps the img's own candidates only.
    assert!(notes[0].sources.is_empty());
    assert_eq!(notes[1].sources, vec!["c.png".to_owned()]);
}

#[test]
fn each_stored_address_costs_its_length_and_a_fixed_cost() {
    // Two own candidates of 10 bytes: each is charged 10 plus 40 (a `String` and its heap
    // block); the `data:` src is no stored address. At the total both fit; one byte less,
    // the second does not.
    let html = format!(
        "<img src=\"{}\" srcset=\"0123456789 1x, abcdefghij 2x\">",
        data_url("image/png", &png(16, 16))
    );
    for (total, kept) in [(2 * 50, 2), (2 * 50 - 1, 1)] {
        let caps = Caps {
            max_address_bytes: total,
            ..Caps::default()
        };
        let body = run(&input(html.as_bytes(), &caps));
        assert_eq!(body.page.pictures[0].sources.len(), kept, "{total}");
    }
}

/// A part resolver that cuts every part.
struct CutAll;

impl PartResolver for CutAll {
    fn resolve(&self, written: &str, _: &str) -> Result<PartRef<'_>, PartMiss> {
        Err(PartMiss::Cut {
            size: 99_000_000,
            part: written.to_owned(),
        })
    }
}

#[test]
fn remote_pictures_share_the_address_total_with_links() {
    // Remote pictures are listed, noted and marked: their addresses are stored and charged
    // to the page's total like links. Under a small total the pictures fill it; the link
    // after them keeps its text, its target is counted as not stored.
    let parts = Parts::default();
    let html = format!(
        "<p>{}<a href=\"https://e.example/after\">after</a></p>",
        (0..200)
            .map(|k| format!("<img src=\"https://e.example/p{k}.png\">"))
            .collect::<String>()
    );
    let caps = Caps {
        max_address_bytes: 1000,
        ..Caps::default()
    };
    let mut i = input(html.as_bytes(), &caps);
    i.resolver = Some(&parts);
    let body = run(&i);
    assert_eq!(body.page.pictures.len(), 200);
    assert!(!body.page.pictures[0].target.is_empty());
    assert!(body.page.pictures[199].target.is_empty());
    assert!(body.page.link_list.is_empty());
    assert!(
        body.losses
            .iter()
            .any(|l| l.what.contains("1 link target") && l.why == LossReason::Limit),
        "{:?}",
        body.losses
    );
    // And with a part resolver that cuts every part, the notes past the total store nothing.
    let base = format!("https://e.example/{}/", "b".repeat(2000));
    let html: String = (0..50).map(|k| format!("<img src=\"x{k}.png\">")).collect();
    let mut i = input(html.as_bytes(), &caps);
    i.base = Some(&base);
    i.resolver = Some(&CutAll);
    let body = run(&i);
    assert_eq!(body.page.pictures.len(), 50);
    assert!(body.page.pictures.iter().all(|n| n.target.is_empty()));
}
