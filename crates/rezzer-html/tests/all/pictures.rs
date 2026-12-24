// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Spacers, tracking pixels, remote and local pictures, and where pictures stand: a picture
//! alone is a media block in its place, a picture inside text leaves a mark there and its
//! media block follows the paragraph, and the text around a picture that left the line reads
//! with one space.

use std::cell::Cell;
use std::collections::BTreeMap;

use htmlparts::Caps;
use rezzer_html::{Body, BodyInput, BodyState, Chrome, PartMiss, PartRef, PartResolver, read_body};
use rezzer_limits::{Budget, Limits};
use rezzer_model::{Anchor, Block, Embedded, Inline, LossReason, Severity, plain_text};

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

/// A GIF of `w` by `h` (logical screen), no colour table, trailer.
fn gif(w: u16, h: u16) -> Vec<u8> {
    gif_frame(b"GIF89a", (w, h), (w, h))
}

/// A GIF with a logical screen, a global colour table of two entries, a graphic control
/// extension and a first frame of its own size.
fn gif_frame(version: &[u8; 6], screen: (u16, u16), frame: (u16, u16)) -> Vec<u8> {
    let mut v = version.to_vec();
    v.extend(screen.0.to_le_bytes());
    v.extend(screen.1.to_le_bytes());
    v.extend([0x80, 0, 0]);
    v.extend([0, 0, 0, 255, 255, 255]);
    v.extend([0x21, 0xf9, 4, 0, 0, 0, 0, 0]);
    v.push(0x2c);
    v.extend([0, 0, 0, 0]);
    v.extend(frame.0.to_le_bytes());
    v.extend(frame.1.to_le_bytes());
    v.extend([0, 2, 2, 0x4c, 0x01, 0, 0x3b]);
    v
}

fn riff(chunk: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut v = b"RIFF".to_vec();
    v.extend((4 + 8 + body.len() as u32).to_le_bytes());
    v.extend(b"WEBP");
    v.extend(chunk);
    v.extend((body.len() as u32).to_le_bytes());
    v.extend(body);
    v
}

/// A lossy WebP: frame tag, start code, 14-bit width and height.
fn webp_vp8(w: u16, h: u16) -> Vec<u8> {
    let mut b = vec![0x10, 0x02, 0x00, 0x9d, 0x01, 0x2a];
    b.extend(w.to_le_bytes());
    b.extend(h.to_le_bytes());
    riff(b"VP8 ", &b)
}

/// A lossless WebP: signature, then width - 1 and height - 1 in 14 bits each.
fn webp_vp8l(w: u32, h: u32) -> Vec<u8> {
    let bits = (w - 1) | ((h - 1) << 14);
    let mut b = vec![0x2f];
    b.extend(bits.to_le_bytes());
    riff(b"VP8L", &b)
}

/// An extended WebP: flags, reserved, canvas width - 1 and height - 1 in 24 bits each.
fn webp_vp8x(w: u32, h: u32) -> Vec<u8> {
    let mut b = vec![0, 0, 0, 0];
    b.extend(&(w - 1).to_le_bytes()[..3]);
    b.extend(&(h - 1).to_le_bytes()[..3]);
    riff(b"VP8X", &b)
}

/// A BMP with an info header (a negative height is a top-down picture).
fn bmp(w: i32, h: i32) -> Vec<u8> {
    let mut v = b"BM".to_vec();
    v.extend(70u32.to_le_bytes());
    v.extend([0, 0, 0, 0]);
    v.extend(54u32.to_le_bytes());
    v.extend(40u32.to_le_bytes());
    v.extend(w.to_le_bytes());
    v.extend(h.to_le_bytes());
    v.extend(1u16.to_le_bytes());
    v.extend(24u16.to_le_bytes());
    v.extend([0; 24]);
    v
}

/// A BMP with the old core header (16-bit width and height).
fn bmp_core(w: u16, h: u16) -> Vec<u8> {
    let mut v = b"BM".to_vec();
    v.extend(40u32.to_le_bytes());
    v.extend([0, 0, 0, 0]);
    v.extend(26u32.to_le_bytes());
    v.extend(12u32.to_le_bytes());
    v.extend(w.to_le_bytes());
    v.extend(h.to_le_bytes());
    v.extend(1u16.to_le_bytes());
    v.extend(24u16.to_le_bytes());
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

fn data_url(bytes: &[u8]) -> String {
    format!("data:image/png;base64,{}", b64(bytes))
}

/// Parts by address; counts the calls.
#[derive(Default)]
struct Parts {
    by_address: BTreeMap<String, (String, Vec<u8>)>,
    calls: Cell<u64>,
}

impl Parts {
    fn with(mut self, address: &str, id: &str, bytes: Vec<u8>) -> Self {
        self.by_address.insert(address.into(), (id.into(), bytes));
        self
    }
}

impl PartResolver for Parts {
    fn resolve(&self, written: &str, resolved: &str) -> Result<PartRef<'_>, PartMiss> {
        self.calls.set(self.calls.get() + 1);
        let (id, bytes) = self
            .by_address
            .get(written)
            .or_else(|| self.by_address.get(resolved))
            .ok_or(PartMiss::NotFound)?;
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

/// The losses whose text holds `word`.
fn losses_with<'a>(body: &'a Body, word: &str) -> Vec<&'a rezzer_model::Loss> {
    body.losses
        .iter()
        .filter(|l| l.what.contains(word))
        .collect()
}

/// The one loss whose text holds `word`, checked for its reason and severity Info.
fn one_loss<'a>(body: &'a Body, word: &str, why: LossReason) -> &'a rezzer_model::Loss {
    let found = losses_with(body, word);
    assert_eq!(found.len(), 1, "{word}: {:?}", body.losses);
    assert_eq!(found[0].why, why, "{:?}", found[0]);
    assert_eq!(found[0].severity, Severity::Info, "{:?}", found[0]);
    found[0]
}

fn embedded_of<'a>(body: &'a Body, kind: &str) -> Vec<&'a Embedded> {
    body.embedded.iter().filter(|e| e.kind == kind).collect()
}

fn media_count(body: &Body) -> usize {
    body.blocks
        .iter()
        .filter(|b| matches!(b, Block::Media { .. }))
        .count()
}

/// The text of the first paragraph.
fn first_text(body: &Body) -> String {
    match body.blocks.first() {
        Some(Block::Paragraph { inlines, .. }) => plain_text(inlines),
        other => panic!("{other:?}"),
    }
}

#[test]
fn spacer_by_its_own_header_both_ways() {
    // At 2 pixels or less in width or height the picture is a spacer; at 3 it is a picture.
    let cases: Vec<(Vec<u8>, bool)> = vec![
        (png(2, 2), true),
        (png(3, 3), false),
        (png(2, 300), true),
        (png(300, 2), true),
        (png(3, 300), false),
        (png(300, 3), false),
        (png(1, 1), true),
        (gif(2, 2), true),
        (gif(3, 3), false),
        (gif(300, 1), true),
        (webp_vp8(2, 2), true),
        (webp_vp8(3, 3), false),
        (webp_vp8l(2, 50), true),
        (webp_vp8l(3, 50), false),
        (webp_vp8x(50, 2), true),
        (webp_vp8x(50, 3), false),
        (bmp(2, 2), true),
        (bmp(3, 3), false),
        (bmp(3, -2), true),
        (bmp(3, -3), false),
        (bmp_core(2, 9), true),
        (bmp_core(3, 9), false),
    ];
    for (bytes, spacer) in cases {
        let body = read(&format!(
            "<p><img src=\"{}\" alt=\"x\"></p>",
            data_url(&bytes)
        ));
        if spacer {
            assert!(body.assets.is_empty(), "{bytes:?}");
            assert!(body.blobs.is_empty(), "{bytes:?}");
            assert_eq!(body.page.counts.spacers, 1, "{bytes:?}");
            assert_eq!(media_count(&body), 0, "{bytes:?}");
            one_loss(&body, "spacer", LossReason::Unsupported);
        } else {
            assert_eq!(body.assets.len(), 1, "{bytes:?}");
            assert_eq!(body.page.counts.spacers, 0, "{bytes:?}");
            assert!(losses_with(&body, "spacer").is_empty(), "{bytes:?}");
        }
    }
    // A header too short to give a size is no evidence: the picture is kept.
    for bytes in [
        b"GIF89a".to_vec(),
        b"\x89PNG\r\n\x1a\n".to_vec(),
        b"RIFF\x10\0\0\0WEBPVP8 ".to_vec(),
        b"BM\x3a\0\0\0\0\0\0\0\x36\0\0\0".to_vec(),
    ] {
        let body = read(&format!("<img src=\"{}\">", data_url(&bytes)));
        assert_eq!(body.assets.len(), 1, "{bytes:?}");
        assert_eq!(body.page.counts.spacers, 0, "{bytes:?}");
    }
    // Every place counts; the address is read once.
    let one = data_url(&gif(1, 1));
    let body = read(&format!(
        "<p>a<img src=\"{one}\">b<img src=\"{one}\">c<img src=\"{one}\">d</p>"
    ));
    assert_eq!(body.page.counts.spacers, 3);
    assert!(
        one_loss(&body, "spacer", LossReason::Unsupported)
            .what
            .contains('3')
    );
    // A spacer is no picture that needs vision: no note, no mark, no blob.
    assert!(body.page.pictures.is_empty());
    assert_eq!(first_text(&body), "abcd");
    // A spacer part is read (used), not an asset, and never charged as unpacked bytes.
    let parts = Parts::default().with("cid:s", "part-s", png(1, 1));
    let caps = Caps::default();
    let html = "<p><img src=\"cid:s\"></p>";
    let mut i = input(html.as_bytes(), &caps);
    i.resolver = Some(&parts);
    let body = read_body(
        &i,
        &mut BodyState::default(),
        &Budget::new(Limits {
            max_unpacked_bytes: 1,
            ..Limits::default()
        }),
    );
    assert!(body.assets.is_empty());
    assert_eq!(body.page.counts.spacers, 1);
    assert_eq!(body.used_parts, vec!["part-s".to_owned()]);
    assert!(
        losses_with(&body, "unpacked").is_empty(),
        "{:?}",
        body.losses
    );
}

#[test]
fn remote_tracking_pixel_is_counted() {
    let body = read(
        "<p>Hello <img src=\"https://t.example/p.gif?u=1\" width=\"1\" height=\"1\"> world</p>",
    );
    assert_eq!(body.page.counts.tracking_pixels, 1);
    // Not listed one by one: no note, no entry, nothing in the text.
    assert!(body.page.pictures.is_empty());
    assert!(body.embedded.is_empty());
    assert_eq!(first_text(&body), "Hello world");
    let l = one_loss(&body, "tracking", LossReason::Unsupported);
    assert!(l.what.contains("1 tracking"), "{}", l.what);
    assert!(
        losses_with(&body, "not fetched").is_empty(),
        "{:?}",
        body.losses
    );
    // The size is read by the HTML rules for dimensions: white space before, a unit after.
    for (w, h) in [(" 1", "1"), ("1px", "1px"), ("1.0", "1")] {
        let body = read(&format!(
            "<img src=\"https://t.example/p.gif\" width=\"{w}\" height=\"{h}\">"
        ));
        assert_eq!(body.page.counts.tracking_pixels, 1, "{w} {h}");
    }
    // Anything else is a remote picture, listed.
    for attrs in [
        "width=\"1\" height=\"2\"",
        "width=\"2\" height=\"1\"",
        "width=\"1\"",
        "height=\"1\"",
        "width=\"1%\" height=\"1%\"",
        "width=\"0\" height=\"0\"",
        "width=\"1.5\" height=\"1\"",
    ] {
        let body = read(&format!("<img src=\"https://t.example/p.gif\" {attrs}>"));
        assert_eq!(body.page.counts.tracking_pixels, 0, "{attrs}");
        assert_eq!(embedded_of(&body, "remote-resource").len(), 1, "{attrs}");
    }
    // Only a remote picture is a tracking pixel: a local 1 by 1 is listed.
    let body = read("<img src=\"p.gif\" width=\"1\" height=\"1\">");
    assert_eq!(body.page.counts.tracking_pixels, 0);
    assert_eq!(embedded_of(&body, "local-resource").len(), 1);
    // A tracking pixel first and the same address shown later: listed once, for the shown one.
    let body = read(
        "<img src=\"https://t.example/p.gif\" width=1 height=1>\
         <p><img src=\"https://t.example/p.gif\" alt=\"P\"></p>",
    );
    assert_eq!(body.page.counts.tracking_pixels, 1);
    assert_eq!(embedded_of(&body, "remote-resource").len(), 1);
    assert_eq!(body.page.pictures.len(), 1);
}

#[test]
fn saved_complete_page_pictures_stay_local_and_relative() {
    let html = "<!-- saved from url=(0029)https://www.example.com/page -->\n\
                <html><head><title>Saved</title></head><body>\
                <p><img src=\"./Page_files/x.png\" alt=\"Chart\" title=\"Sales\"></p>\
                <p>See <img src=\"./Page_files/a%20b.png\" alt=\"two\"> here.</p>\
                <p><img src=\"./Page_files/x.png\"></p>\
                <p><img src=\"file:///C:/pics/y.png\" alt=\"Y\"></p>\
                </body></html>";
    let body = read(html);
    // The saved-from address is provenance, not the base: nothing is resolved against it.
    assert!(body.page.source_url.is_some());
    assert_eq!(body.page.base, None);
    let Some(Block::Paragraph { inlines, .. }) = body.blocks.first() else {
        panic!("{:?}", body.blocks)
    };
    assert_eq!(
        inlines,
        &vec![Inline::Image {
            target: "./Page_files/x.png".into(),
            alt: "Chart".into(),
            title: Some("Sales".into()),
        }]
    );
    let targets: Vec<(&str, &str)> = body
        .page
        .pictures
        .iter()
        .map(|n| (n.target.as_str(), n.kind.as_str()))
        .collect();
    assert_eq!(
        targets,
        [
            ("./Page_files/x.png", "local"),
            ("./Page_files/a%20b.png", "local"),
            ("./Page_files/x.png", "local"),
            ("file:///C:/pics/y.png", "local"),
        ]
    );
    // Listed once per address, as written, the detail percent-decoded.
    let listed: Vec<(Option<&str>, Option<&str>)> = embedded_of(&body, "local-resource")
        .iter()
        .map(|e| (e.target.as_deref(), e.detail.as_deref()))
        .collect();
    assert_eq!(
        listed,
        [
            (Some("./Page_files/x.png"), Some("./Page_files/x.png")),
            (Some("./Page_files/a%20b.png"), Some("./Page_files/a b.png")),
            (Some("file:///C:/pics/y.png"), Some("file:///C:/pics/y.png")),
        ]
    );
    assert!(embedded_of(&body, "remote-resource").is_empty());
    let l = one_loss(&body, "relative to the page", LossReason::NotImplemented);
    assert!(l.what.contains("4 pictures"), "{}", l.what);
    assert_eq!(l.location, "picture 1");
}

#[test]
fn remote_pictures_stay_marked_and_are_listed() {
    let html = "<p><img src=\"https://e.example/a.png\" alt=\"A\" title=\"Big A\"></p>\
                <p><img src=\"//cdn.example/b.png\" alt=\"B\"></p>\
                <p><img src=\"https://e.example/a.png\" alt=\"A again\"></p>";
    let body = read(html);
    let images: Vec<&Inline> = body
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::Paragraph { inlines, .. } => inlines.first(),
            _ => None,
        })
        .collect();
    assert_eq!(
        images[0],
        &Inline::Image {
            target: "https://e.example/a.png".into(),
            alt: "A".into(),
            title: Some("Big A".into()),
        }
    );
    assert!(
        matches!(images[1], Inline::Image { target, .. } if target == "//cdn.example/b.png"),
        "{images:?}"
    );
    let kinds: Vec<&str> = body.page.pictures.iter().map(|n| n.kind.as_str()).collect();
    assert_eq!(kinds, ["remote", "remote", "remote"]);
    let listed: Vec<Option<&str>> = embedded_of(&body, "remote-resource")
        .iter()
        .map(|e| e.target.as_deref())
        .collect();
    assert_eq!(
        listed,
        [Some("https://e.example/a.png"), Some("//cdn.example/b.png")]
    );
    let l = one_loss(&body, "not fetched", LossReason::NotImplemented);
    assert!(l.what.contains("3 pictures"), "{}", l.what);
    // A base address makes a relative address remote; without one it is local.
    let body = read("<head><base href=\"https://x.example/d/\"></head><p><img src=\"a.png\"></p>");
    assert_eq!(body.page.pictures[0].kind, "remote");
    assert_eq!(body.page.pictures[0].target, "https://x.example/d/a.png");
    assert_eq!(
        embedded_of(&body, "remote-resource")[0].target.as_deref(),
        Some("https://x.example/d/a.png")
    );
    let body = read("<p><img src=\"a.png\"></p>");
    assert_eq!(body.page.pictures[0].kind, "local");
    assert_eq!(body.page.pictures[0].target, "a.png");
    // With parts, an address no part has is remote or local by the same rule.
    let parts = Parts::default();
    let caps = Caps::default();
    let html = "<p><img src=\"https://e.example/a.png\"></p><p><img src=\"x.png\"></p>";
    let mut i = input(html.as_bytes(), &caps);
    i.resolver = Some(&parts);
    let body = run(&i);
    let kinds: Vec<&str> = body.page.pictures.iter().map(|n| n.kind.as_str()).collect();
    assert_eq!(kinds, ["remote", "local"]);
}

#[test]
fn a_picture_under_a_base_that_was_not_used_keeps_its_alt_text() {
    // A base longer than the address cap is not used: where a relative picture is is not
    // known, so it gets no address; its alt text stays, and it is counted.
    let caps = Caps {
        max_link_bytes: 64,
        ..Caps::default()
    };
    let html = format!(
        "<head><base href=\"https://e.example/{}/\"></head><p>A <img src=\"a.png\" alt=\"cat\"> \
         sits</p>",
        "d".repeat(100)
    );
    let body = run(&input(html.as_bytes(), &caps));
    assert_eq!(first_text(&body), "A cat sits");
    assert!(body.page.pictures.is_empty());
    assert!(embedded_of(&body, "local-resource").is_empty());
    one_loss(&body, "relative to a base address", LossReason::Limit);
}

#[test]
fn icon_inside_a_sentence_keeps_the_sentence_whole() {
    let icon = data_url(&png(16, 16));
    let body = read(&format!(
        "<p>Press <img src=\"{icon}\" alt=\"the gear\"> to open the settings.</p>"
    ));
    assert_eq!(
        body.blocks,
        vec![
            Block::Paragraph {
                inlines: vec![
                    Inline::plain("Press "),
                    Inline::AnchorMark {
                        anchor: Anchor("pic1".into())
                    },
                    Inline::plain("to open the settings."),
                ],
                role: None,
                anchor: None,
            },
            Block::Media {
                asset: "pic1".into(),
                alt: None,
                anchor: Some(Anchor("pic1".into())),
                place: None,
            },
        ]
    );
    // In a heading the mark stands in the heading's text.
    let body = read(&format!("<h2><img src=\"{icon}\"> Settings</h2>"));
    assert!(
        matches!(&body.blocks[..], [Block::Heading { inlines, .. }, Block::Media { .. }]
            if matches!(&inlines[..], [Inline::AnchorMark { .. }, Inline::Text { text, .. }] if text == "Settings")),
        "{:?}",
        body.blocks
    );
    // The text around a picture that left the line reads with one space: in emphasis, in a
    // link, and for a spacer and a tracking pixel too.
    let spacer = data_url(&gif(1, 1));
    for (html, text) in [
        (
            format!("<p><em>Our <img src=\"{icon}\"> team</em></p>"),
            "Our team",
        ),
        (
            format!("<p><a href=\"https://e.example/\">Our <img src=\"{icon}\"> team</a></p>"),
            "Our team",
        ),
        (
            format!("<p>Our <img src=\"{spacer}\"> team</p>"),
            "Our team",
        ),
        (
            "<p>Our <img src=\"https://t.example/p\" width=1 height=1> team</p>".to_owned(),
            "Our team",
        ),
        (
            format!("<p>Our <img src=\"{icon}\"> <img src=\"{spacer}\"> team</p>"),
            "Our team",
        ),
        // A no-break space is shown: it stays.
        (
            format!("<p>Our&nbsp;<img src=\"{icon}\"> team</p>"),
            "Our\u{a0} team",
        ),
        // No space on one side: nothing to join.
        (format!("<p>Our<img src=\"{icon}\"> team</p>"), "Our team"),
    ] {
        assert_eq!(first_text(&read(&html)), text, "{html}");
    }
    // The same picture twice in text: one anchor, given to the first media block.
    let body = read(&format!(
        "<p>A <img src=\"{icon}\"> b</p><p>C <img src=\"{icon}\"> d</p>"
    ));
    let anchors: Vec<Option<&Anchor>> = body
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::Media { anchor, .. } => Some(anchor.as_ref()),
            _ => None,
        })
        .collect();
    assert_eq!(anchors, [Some(&Anchor("pic1".into())), None]);
    // In a table cell the picture is the cell's media, with no mark in the cell's text.
    let body = read(&format!(
        "<table><tr><th>A</th><th>B</th></tr><tr><td>x <img src=\"{icon}\"> y</td><td>z</td></tr></table>"
    ));
    let Some(Block::Table { rows, .. }) = body.blocks.first() else {
        panic!("{:?}", body.blocks)
    };
    assert_eq!(rows[1][0].media.len(), 1);
    assert_eq!(plain_text(&rows[1][0].inlines), "x y");
    assert!(
        !rows[1][0]
            .inlines
            .iter()
            .any(|i| matches!(i, Inline::AnchorMark { .. }))
    );
    // In a table caption: no mark is taken for the table's anchor.
    let body = read(&format!(
        "<table><caption>Cap <img src=\"{icon}\"> tion</caption><tr><th>A</th></tr><tr><td>1</td></tr></table>"
    ));
    assert!(
        matches!(&body.blocks[..], [Block::Table { anchor, caption: Some(c), .. }, Block::Media { anchor: None, .. }]
            if c == "Cap tion" && anchor.as_ref().is_none_or(|a| a.0 != "pic1")),
        "{:?}",
        body.blocks
    );
}

#[test]
fn picture_alone_is_media_in_place() {
    let icon = data_url(&png(16, 16));
    let other = data_url(&png(17, 17));
    let body = read(&format!(
        "<p>Before</p><p> <img src=\"{icon}\" alt=\"Chart\"> </p><img src=\"{other}\"><p>After</p>"
    ));
    assert_eq!(
        body.blocks,
        vec![
            Block::paragraph(vec![Inline::plain("Before")]),
            Block::Media {
                asset: "pic1".into(),
                alt: None,
                anchor: None,
                place: None,
            },
            Block::Media {
                asset: "pic2".into(),
                alt: None,
                anchor: None,
                place: None,
            },
            Block::paragraph(vec![Inline::plain("After")]),
        ]
    );
    // Two pictures alone in one paragraph, with a line break between: two media blocks.
    let body = read(&format!(
        "<p><img src=\"{icon}\"><br><img src=\"{other}\"></p>"
    ));
    assert!(
        matches!(&body.blocks[..], [Block::Media { .. }, Block::Media { .. }]),
        "{:?}",
        body.blocks
    );
    // A heading that shows only a picture: the picture in its place, no empty heading.
    let body = read(&format!("<h2><img src=\"{icon}\"></h2><p>Text</p>"));
    assert!(
        matches!(
            &body.blocks[..],
            [Block::Media { anchor: None, .. }, Block::Paragraph { .. }]
        ),
        "{:?}",
        body.blocks
    );
}

#[test]
fn a_picture_with_no_address_keeps_its_alt_text() {
    let body = read("<p>Our <img alt=\"Logo\"> team</p>");
    assert_eq!(first_text(&body), "Our Logo team");
    // A lazy loading page: the address is in an attribute that is not read; said once.
    let body = read(
        "<p><img data-src=\"a.png\" alt=\"Lazy\"></p><p><img data-src=\"b.png\" alt=\"Two\"></p>",
    );
    assert_eq!(first_text(&body), "Lazy");
    let l = one_loss(&body, "no address", LossReason::NotImplemented);
    assert!(l.what.contains("2 pictures"), "{}", l.what);
    // An address that is only white space is none.
    let body = read("<p>A <img src=\"  \" alt=\"B\"> c</p>");
    assert_eq!(first_text(&body), "A B c");
}

#[test]
fn an_input_of_type_image_is_a_picture() {
    let body = read(
        "<form><p><input type=\"image\" src=\"https://e.example/go.png\" alt=\"Go\"></p></form>",
    );
    assert_eq!(body.page.pictures.len(), 1);
    assert_eq!(body.page.pictures[0].kind, "remote");
    // The mark of its form field, then the picture.
    assert!(
        matches!(body.blocks.first(), Some(Block::Paragraph { inlines, .. })
            if matches!(&inlines[..], [Inline::AnchorMark { anchor }, Inline::Image { alt, .. }]
                if alt == "Go" && anchor.0 == "field:form1/field1")),
        "{:?}",
        body.blocks
    );
    let body = read(&format!(
        "<input type=\"image\" src=\"{}\" alt=\"Send\">",
        data_url(&png(16, 16))
    ));
    assert_eq!(body.assets.len(), 1);
    assert_eq!(body.assets[0].alt.as_deref(), Some("Send"));
}

#[test]
fn remote_and_local_addresses_count_against_the_page_total() {
    // Each listed address is a stored copy: under a small total the later ones are counted
    // in the limit loss, and the pictures keep their alt text.
    let html: String = (0..100)
        .map(|k| format!("<p><img src=\"https://e.example/p{k:03}.png\" alt=\"p{k}\"></p>"))
        .collect();
    let caps = Caps {
        max_address_bytes: 2000,
        ..Caps::default()
    };
    let body = run(&input(html.as_bytes(), &caps));
    let listed = embedded_of(&body, "remote-resource").len();
    assert!(listed > 0 && listed < 100, "{listed}");
    one_loss(
        &body,
        "picture addresses were not stored",
        LossReason::Limit,
    );
    // Every picture still shows its alt text.
    let texts: Vec<String> = body
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::Paragraph { inlines, .. } => Some(plain_text(inlines)),
            _ => None,
        })
        .collect();
    assert_eq!(texts.len(), 100);
    assert_eq!(texts[99], "p99");
}

#[test]
fn a_listed_address_costs_its_entry_both_ways() {
    // One remote address of 23 bytes: kept for its notes (23 + 40), then listed (23 + 40
    // for the address and 160 for the rest of the entry). At that total it is listed; one
    // byte less, it is not, and that is counted.
    let html = "<p><img src=\"https://e.example/a.png\"></p>";
    for (total, listed) in [(63 + 223, 1), (63 + 223 - 1, 0)] {
        let caps = Caps {
            max_address_bytes: total,
            ..Caps::default()
        };
        let body = run(&input(html.as_bytes(), &caps));
        assert_eq!(
            embedded_of(&body, "remote-resource").len(),
            listed,
            "{total}"
        );
        assert_eq!(losses_with(&body, "picture address").len(), 1, "{total}");
    }
}

/// The inlines of the first paragraph.
fn first_line(body: &Body) -> &[Inline] {
    match body.blocks.first() {
        Some(Block::Paragraph { inlines, .. }) => inlines,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_spacer_or_tracking_pixel_keeps_a_non_empty_alt() {
    let spacer = data_url(&png(1, 1));
    for html in [
        format!("<p>Price <img src=\"{spacer}\" alt=\"5 stars\"> here</p>"),
        "<p>Price <img src=\"https://t.example/p.gif\" width=1 height=1 alt=\"5 stars\"> here</p>"
            .to_owned(),
    ] {
        let body = read(&html);
        assert_eq!(first_text(&body), "Price 5 stars here", "{html}");
        assert!(body.page.pictures.is_empty(), "{html}");
        let l = one_loss(&body, "alt text is kept", LossReason::Unsupported);
        assert!(!l.what.contains("show nothing"), "{}", l.what);
    }
    // An empty alt drops, with one space.
    let body = read(&format!(
        "<p>Price <img src=\"{spacer}\" alt=\"\"> here</p>"
    ));
    assert_eq!(first_text(&body), "Price here");
    // A 1 by 1 picture button keeps its label.
    let body = read(
        "<form><p><input type=image src=\"https://x.example/go.png\" alt=\"Go\" width=1 height=1></p></form>",
    );
    assert_eq!(first_text(&body), "Go");
    assert_eq!(body.page.counts.tracking_pixels, 1);
}

#[test]
fn only_http_https_and_host_addresses_are_remote() {
    for (src, kind) in [
        ("http://e.example/a.png", "remote"),
        ("https://e.example/a.png", "remote"),
        ("//e.example/a.png", "remote"),
        ("a.png", "local"),
        ("file:///C:/a.png", "local"),
        ("C:\\pics\\x.png", "local"),
        ("c:/pics/x.png", "local"),
    ] {
        let body = read(&format!("<p><img src=\"{src}\" alt=\"W\"></p>"));
        assert_eq!(body.page.pictures.len(), 1, "{src}");
        assert_eq!(body.page.pictures[0].kind, kind, "{src}");
        assert_eq!(
            body.page.pictures[0].target,
            src.replace("\\\\", "\\"),
            "{src}"
        );
    }
    // Any other scheme names no picture to fetch: the alt stays, no note, no entry.
    for src in [
        "mailto:a@b.example",
        "tel:123",
        "ftp://e.example/a.png",
        "data2:x",
    ] {
        let body = read(&format!("<p>x <img src=\"{src}\" alt=\"W\"> y</p>"));
        assert_eq!(first_text(&body), "x W y", "{src}");
        assert!(body.page.pictures.is_empty(), "{src}");
        assert!(body.embedded.is_empty(), "{src}");
        one_loss(&body, "cannot be used", LossReason::Unsupported);
    }
}

#[test]
fn unusable_addresses_keep_their_alt_text() {
    let body = read(
        "<p>a <img src=\"javascript:x()\" alt=\"J\"> b <img src=\"about:blank\" alt=\"Ab\"> c \
         <img src=\"https://u:p@[bad/x.png\" alt=\"L\"> d</p>",
    );
    assert_eq!(first_text(&body), "a J b Ab c L d");
    assert!(body.page.pictures.is_empty());
    assert!(body.embedded.is_empty());
    let l = one_loss(&body, "cannot be used", LossReason::Unsupported);
    assert!(l.what.starts_with("3 pictures"), "{}", l.what);
}

#[test]
fn a_zero_size_is_a_broken_picture_not_a_spacer() {
    for bytes in [png(0, 0), png(0, 50), gif(50, 0)] {
        let body = read(&format!(
            "<p>a <img src=\"{}\" alt=\"Z\"> b</p>",
            data_url(&bytes)
        ));
        assert_eq!(body.page.counts.spacers, 0, "{bytes:?}");
        assert!(body.assets.is_empty(), "{bytes:?}");
        assert_eq!(first_text(&body), "a Z b", "{bytes:?}");
        // Its own clause: no address reason is named for it.
        let l = one_loss(&body, "size of 0", LossReason::Unsupported);
        assert!(
            l.what.starts_with("1 picture cannot be drawn"),
            "{}",
            l.what
        );
        assert!(!l.what.contains("address"), "{}", l.what);
    }
    // With an unusable address too: one loss, each reason with its own count.
    let body = read(&format!(
        "<p>a <img src=\"{}\" alt=\"Z\"> b <img src=\"about:blank\" alt=\"A\"> \
         <img src=\"tel:1\" alt=\"T\"></p>",
        data_url(&png(0, 0))
    ));
    let l = one_loss(&body, "size of 0", LossReason::Unsupported);
    assert!(
        l.what.starts_with("2 pictures cannot be used")
            && l.what.contains("; 1 picture cannot be drawn"),
        "{}",
        l.what
    );
}

#[test]
fn a_gif_is_sized_by_its_screen_and_its_first_frame() {
    // A screen of 1 by 1 with a frame of 200 by 100: a browser shows 200 by 100.
    for version in [b"GIF89a", b"GIF87a"] {
        let body = read(&format!(
            "<img src=\"{}\">",
            data_url(&gif_frame(version, (1, 1), (200, 100)))
        ));
        assert_eq!(body.assets.len(), 1);
        assert_eq!(body.page.counts.spacers, 0);
    }
    // Both 1 by 1: a spacer. A large screen with a small frame: not.
    let body = read(&format!(
        "<img src=\"{}\">",
        data_url(&gif_frame(b"GIF89a", (1, 1), (1, 1)))
    ));
    assert_eq!(body.page.counts.spacers, 1);
    let body = read(&format!(
        "<img src=\"{}\">",
        data_url(&gif_frame(b"GIF89a", (200, 100), (1, 1)))
    ));
    assert_eq!(body.page.counts.spacers, 0);
    // No frame found: no evidence of a spacer.
    let mut no_frame = b"GIF89a".to_vec();
    no_frame.extend([1, 0, 1, 0, 0, 0, 0, 0x3b]);
    let body = read(&format!("<img src=\"{}\">", data_url(&no_frame)));
    assert_eq!(body.page.counts.spacers, 0);
    assert_eq!(body.assets.len(), 1);
}

#[test]
fn a_local_detail_is_decoded_only_when_it_says_the_same() {
    for (src, detail) in [
        ("a%20b.png", "a b.png"),
        ("caf%C3%A9.png", "caf\u{e9}.png"),
        ("a%2Fb.png", "a%2Fb.png"),
        ("a%5cb.png", "a%5cb.png"),
        ("x%FF.png", "x%FF.png"),
        ("x%0Ay.png", "x%0Ay.png"),
        ("x%00y.png", "x%00y.png"),
        ("%2e%2e/x.png", "../x.png"),
    ] {
        let body = read(&format!("<img src=\"{src}\">"));
        let e = embedded_of(&body, "local-resource");
        assert_eq!(e.len(), 1, "{src}");
        assert_eq!(e[0].target.as_deref(), Some(src), "{src}");
        assert_eq!(e[0].detail.as_deref(), Some(detail), "{src}");
    }
}

#[test]
fn the_remote_loss_says_how_many_are_listed() {
    let html: String = (0..100)
        .map(|k| format!("<p><img src=\"https://e.example/p{k:03}.png\" alt=\"p\"></p>"))
        .collect();
    let caps = Caps {
        max_address_bytes: 2000,
        ..Caps::default()
    };
    let body = run(&input(html.as_bytes(), &caps));
    let listed = embedded_of(&body, "remote-resource").len();
    let l = one_loss(&body, "not fetched", LossReason::NotImplemented);
    assert!(
        l.what.contains("100 pictures")
            && l.what.contains(&format!("{listed} addresses are listed"))
            && l.what.contains("left out of the list"),
        "{}",
        l.what
    );
    // All listed: no word of leaving out. Same for local.
    let body = read("<p><img src=\"a.png\"></p><p><img src=\"a.png\"></p>");
    let l = one_loss(&body, "relative to the page", LossReason::NotImplemented);
    assert!(
        l.what.contains("2 pictures") && l.what.contains("1 address is listed"),
        "{}",
        l.what
    );
    assert!(!l.what.contains("left out"), "{}", l.what);
}

#[test]
fn a_summary_picture_follows_the_summary_line() {
    let icon = data_url(&png(16, 16));
    let body = read(&format!(
        "<details><summary>Open <img src=\"{icon}\"></summary><p>one</p><p>two</p></details>"
    ));
    let Some(Block::Callout { title, blocks, .. }) = body.blocks.first() else {
        panic!("{:?}", body.blocks)
    };
    assert_eq!(title.as_deref(), Some("Open"));
    assert!(
        matches!(&blocks[..], [Block::Media { asset, .. }, Block::Paragraph { .. }, Block::Paragraph { .. }] if asset == "pic1"),
        "{blocks:?}"
    );
}

#[test]
fn a_link_around_only_a_picture_keeps_text() {
    // A spacer or tracking pixel with no alt: the link shows its address.
    for img in [
        format!("<img src=\"{}\">", data_url(&png(1, 1))),
        "<img src=\"https://t.example/p\" width=1 height=1>".to_owned(),
    ] {
        let body = read(&format!(
            "<p>x <a href=\"https://e.example/\">{img}</a> y</p>"
        ));
        let line = first_line(&body);
        assert!(
            line.iter().any(|i| matches!(i, Inline::Link { inlines, .. }
                if plain_text(inlines) == "https://e.example/")),
            "{line:?}"
        );
        assert_eq!(first_text(&body), "x https://e.example/ y");
    }
    // A linked picture alone: the link keeps the mark and the alt text, the media follows
    // the paragraph and is the mark's target.
    let icon = data_url(&png(16, 16));
    let body = read(&format!(
        "<p><a href=\"https://e.example/\"><img src=\"{icon}\" alt=\"Home\"></a></p>"
    ));
    assert_eq!(
        body.blocks,
        vec![
            Block::paragraph(vec![Inline::Link {
                target: "https://e.example/".into(),
                title: None,
                internal: false,
                wiki: false,
                inlines: vec![
                    Inline::AnchorMark {
                        anchor: Anchor("pic1".into())
                    },
                    Inline::plain("Home"),
                ],
            }]),
            Block::Media {
                asset: "pic1".into(),
                alt: None,
                anchor: Some(Anchor("pic1".into())),
                place: None,
            },
        ]
    );
    // With no alt: the link's address.
    let body = read(&format!(
        "<p><a href=\"https://e.example/\"><img src=\"{icon}\"></a></p>"
    ));
    assert_eq!(first_text(&body), "https://e.example/");
}

#[test]
fn at_the_element_cap_no_mark_is_left_without_its_media() {
    let icon = data_url(&png(16, 16));
    let html = format!("<p>a <img src=\"{icon}\"> b</p>{}", "<p>c</p>".repeat(20));
    let caps = Caps::default();
    for max in 1..40 {
        let body = read_body(
            &input(html.as_bytes(), &caps),
            &mut BodyState::default(),
            &Budget::new(Limits {
                max_elements: max,
                ..Limits::default()
            }),
        );
        let mut marks = Vec::new();
        let mut media = Vec::new();
        // Every element written was charged: blocks, inlines and picture notes.
        let written = body.blocks.len()
            + body
                .blocks
                .iter()
                .map(|b| match b {
                    Block::Paragraph { inlines, .. } => inlines.len(),
                    _ => 0,
                })
                .sum::<usize>()
            + body.page.pictures.len();
        assert!(written as u64 <= max, "{max}: {written} {:?}", body.blocks);
        for b in &body.blocks {
            match b {
                Block::Paragraph { inlines, .. } => {
                    marks.extend(inlines.iter().filter_map(|i| match i {
                        Inline::AnchorMark { anchor } => Some(anchor.0.clone()),
                        _ => None,
                    }))
                }
                Block::Media {
                    anchor: Some(a), ..
                } => media.push(a.0.clone()),
                _ => {}
            }
        }
        assert!(
            marks.iter().all(|m| media.contains(m)),
            "{max}: {:?}",
            body.blocks
        );
    }
}

#[test]
fn the_unpinned_decisions_hold() {
    // Three written forms of one address under a base: listed once.
    let body = read(
        "<head><base href=\"https://x.example/d/\"></head><p><img src=\"a.png\"></p>\
         <p><img src=\"./a.png\"></p><p><img src=\"https://x.example/d/a.png\"></p>",
    );
    assert_eq!(body.page.pictures.len(), 3);
    assert_eq!(embedded_of(&body, "remote-resource").len(), 1);
    // `01` is 1.
    let body = read("<img src=\"https://t.example/p\" width=\"01\" height=\"01\">");
    assert_eq!(body.page.counts.tracking_pixels, 1);
    // An empty src takes the first srcset candidate.
    let body = read("<img src=\"\" srcset=\"s.png 2x\">");
    assert_eq!(body.page.pictures[0].target, "s.png");
    assert_eq!(body.page.pictures[0].kind, "local");
    // Code text is never trimmed after a picture.
    let spacer = data_url(&png(1, 1));
    let body = read(&format!("<p>a <img src=\"{spacer}\"><code> c</code></p>"));
    assert!(
        first_line(&body)
            .iter()
            .any(|i| matches!(i, Inline::Code { text } if text.starts_with(' '))),
        "{:?}",
        body.blocks
    );
    // A title equal to the alt is not repeated.
    let body = read("<p><img src=\"https://e.example/a.png\" alt=\"A\" title=\"A\"></p>");
    assert!(
        matches!(first_line(&body), [Inline::Image { title: None, .. }]),
        "{:?}",
        body.blocks
    );
    // A line break after a removed picture: the line reads "a", a break, "b". The walk
    // already drops white space at the start of a line, so the Gap reset at a break shows
    // no difference here (an equivalent mutation); this pins the read.
    let body = read(&format!("<p>a <img src=\"{spacer}\"><br> b</p>"));
    assert_eq!(
        first_line(&body),
        &[Inline::plain("a "), Inline::LineBreak, Inline::plain("b")]
    );
}

#[test]
fn a_local_detail_keeps_format_and_separator_characters_as_written() {
    for src in [
        "a%E2%80%AEb.png",
        "a%E2%80%A8b.png",
        "a%E2%80%A9b.png",
        "a%E2%80%8Bb.png",
        "a%EF%BB%BFb.png",
        "a%E2%81%A6b.png",
        "a%D8%9Cb.png",
    ] {
        let body = read(&format!("<img src=\"{src}\">"));
        let e = embedded_of(&body, "local-resource");
        assert_eq!(e[0].detail.as_deref(), Some(src), "{src}");
    }
    // A letter outside ASCII is decoded.
    let body = read("<img src=\"%E2%82%AC.png\">");
    assert_eq!(
        embedded_of(&body, "local-resource")[0].detail.as_deref(),
        Some("\u{20ac}.png")
    );
}

#[test]
fn a_cut_of_one_kind_is_said_only_in_its_own_loss() {
    // Remote addresses fill the total first: the remote loss says the rest were left out;
    // the local loss, whose one address was also cut, says it too. Then the other way.
    let remote: String = (0..60)
        .map(|k| format!("<p><img src=\"https://e.example/p{k:03}.png\"></p>"))
        .collect();
    let caps = Caps {
        max_address_bytes: 2000,
        ..Caps::default()
    };
    // Only remote pictures cut, a local one listed before them.
    let html = format!("<p><img src=\"a.png\"></p>{remote}");
    let body = run(&input(html.as_bytes(), &caps));
    let r = one_loss(&body, "not fetched", LossReason::NotImplemented);
    assert!(r.what.contains("left out"), "{}", r.what);
    let l = one_loss(&body, "relative to the page", LossReason::NotImplemented);
    assert!(!l.what.contains("left out"), "{}", l.what);
    // Only local pictures cut, a remote one listed before them.
    let local: String = (0..60)
        .map(|k| format!("<p><img src=\"p{k:03}.png\"></p>"))
        .collect();
    let html = format!("<p><img src=\"https://e.example/a.png\"></p>{local}");
    let body = run(&input(html.as_bytes(), &caps));
    let r = one_loss(&body, "not fetched", LossReason::NotImplemented);
    assert!(!r.what.contains("left out"), "{}", r.what);
    let l = one_loss(&body, "relative to the page", LossReason::NotImplemented);
    assert!(l.what.contains("left out"), "{}", l.what);
}

/// An address from a root (`/w/x.png`) names a path from the root of the site or disk the
/// page came from, not a file next to the page: the loss says so apart. A relative address
/// keeps the next-to-the-page reason; a scheme relative `//host` address is remote.
#[test]
fn a_local_address_from_the_root_has_its_own_reason() {
    let l = |html: &str| {
        let body = read(html);
        one_loss(&body, "not read;", LossReason::NotImplemented)
            .what
            .clone()
    };
    let near = l("<p><img src=\"Page_files/x.png\" alt=\"X\"></p>");
    assert!(
        near.starts_with(
            "1 picture at an address relative to the page or on the machine that saved it"
        ),
        "{near}"
    );
    assert!(!near.contains("root"), "{near}");
    let root = l("<p><img src=\"/w/x.png\" alt=\"X\"><img src=\"/w/y.png\" alt=\"Y\"></p>");
    assert!(
        root.starts_with(
            "2 pictures at addresses from the root of the site or disk the page came from \
             (starting with \"/\") are not read"
        ),
        "{root}"
    );
    let both = l("<p><img src=\"a.png\" alt=\"A\"><img src=\"/b.png\" alt=\"B\"></p>");
    assert!(
        both.starts_with(
            "2 pictures (1 at an address relative to the page or on the machine that saved it, \
             1 at an address from the root"
        ),
        "{both}"
    );
    let body = read("<p><img src=\"//cdn.example/b.png\" alt=\"B\"></p>");
    assert!(losses_with(&body, "root").is_empty(), "{:?}", body.losses);
}
