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
    let mut v = b"GIF89a".to_vec();
    v.extend(w.to_le_bytes());
    v.extend(h.to_le_bytes());
    v.extend([0, 0, 0, 0x3b]);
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
    let l = one_loss(&body, "next to the page", LossReason::NotImplemented);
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
    one_loss(&body, "pictures are relative", LossReason::Limit);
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
            },
            Block::Media {
                asset: "pic2".into(),
                alt: None,
                anchor: None,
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
    assert!(
        matches!(body.blocks.first(), Some(Block::Paragraph { inlines, .. })
            if matches!(&inlines[..], [Inline::Image { alt, .. }] if alt == "Go")),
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
        assert_eq!(
            losses_with(&body, "picture addresses were not stored").len(),
            1,
            "{total}"
        );
    }
}
