// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! MHTML pages (RFC 2557, spec 4.5): the root page read with its parts, the archive's facts
//! in the page facet, and the archives Rezzer cannot read. Every archive is built here.

use std::sync::Arc;

use rezzer_html::{BodyInput, BodyState, Chrome, MimeResolver, PartMiss, PartResolver, read_body};
use rezzer_limits::{Budget, Limits};
use rezzer_model::{
    Block, Bytes, Completeness, Confidence, Detection, Document, FormatId, Inline, LossReason,
    ReadOptions, ReadOutcome, Reader, Severity, Source, plain_text,
};
use rezzer_read_html::HtmlReader;

/// A PNG of `w` by `h` with an empty IDAT: enough for the picture checks.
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

/// Base64 (RFC 4648) in lines of 76 characters, as MHTML writers write it.
fn base64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    let mut lines = String::new();
    for (i, c) in out.chars().enumerate() {
        if i > 0 && i % 76 == 0 {
            lines.push_str("\r\n");
        }
        lines.push(c);
    }
    lines
}

const BOUNDARY: &str = "----MultipartBoundary--Xq3Lk9----";

/// One part: its header lines and its body as written (already transfer-encoded).
struct Part {
    headers: Vec<String>,
    body: String,
}

fn part(headers: &[&str], body: &str) -> Part {
    Part {
        headers: headers.iter().map(|h| h.to_string()).collect(),
        body: body.to_string(),
    }
}

/// An archive: the top header lines (the multipart type added), the parts, CRLF line ends.
fn archive(top: &[&str], parts: &[Part]) -> Vec<u8> {
    let mut s = String::new();
    for h in top {
        s.push_str(h);
        s.push_str("\r\n");
    }
    s.push_str("MIME-Version: 1.0\r\n");
    s.push_str(&format!(
        "Content-Type: multipart/related;\r\n\ttype=\"text/html\";\r\n\tboundary=\"{BOUNDARY}\"\r\n\r\n"
    ));
    for p in parts {
        s.push_str(&format!("--{BOUNDARY}\r\n"));
        for h in &p.headers {
            s.push_str(h);
            s.push_str("\r\n");
        }
        s.push_str("\r\n");
        s.push_str(&p.body);
        s.push_str("\r\n");
    }
    s.push_str(&format!("--{BOUNDARY}--\r\n"));
    s.into_bytes()
}

fn source(bytes: &[u8]) -> Source {
    Source {
        path: None,
        name: "page.mhtml".into(),
        mime: None,
        bytes: Bytes::Owned(Arc::new(bytes.to_vec())),
        sha256: "00".repeat(32),
        size: bytes.len() as u64,
        format: FormatId::Mhtml,
        detection: Detection {
            confidence: Confidence::Certain,
            evidence: "mhtml".into(),
        },
        modified: None,
        created: None,
        downloaded_from: None,
        file_tags: Vec::new(),
    }
}

fn read(bytes: &[u8]) -> ReadOutcome {
    HtmlReader.read(
        &source(bytes),
        &ReadOptions::default(),
        &Budget::new(Limits::default()),
    )
}

fn texts(blocks: &[Block], out: &mut Vec<String>) {
    for b in blocks {
        match b {
            Block::Heading { inlines, .. } | Block::Paragraph { inlines, .. } => {
                out.push(plain_text(inlines));
            }
            Block::Section { blocks, .. } => texts(blocks, out),
            _ => {}
        }
    }
}

fn body_texts(doc: &Document) -> Vec<String> {
    let mut out = Vec::new();
    texts(&doc.body, &mut out);
    out
}

fn media_count(blocks: &[Block]) -> usize {
    blocks
        .iter()
        .map(|b| match b {
            Block::Media { .. } => 1,
            Block::Section { blocks, .. } => media_count(blocks),
            _ => 0,
        })
        .sum()
}

fn page(out: &ReadOutcome) -> &rezzer_model::Page {
    out.document.facets.page.as_ref().expect("the page facet")
}

fn loss_texts(out: &ReadOutcome) -> Vec<String> {
    out.document
        .losses
        .iter()
        .map(|l| format!("{:?} {:?} {}: {}", l.severity, l.why, l.location, l.what))
        .collect()
}

/// The Chrome form: `Saved by Blink`, a quoted-printable root with soft breaks and `=3D`,
/// a base64 PNG named by a relative address, and a frame part named by `cid:`.
fn chrome_form() -> Vec<u8> {
    let root = "<!DOCTYPE html><html><head><meta charset=3D\"utf-8\"><title>Field notes</t=\r\n\
itle></head><body><main><h1 class=3D\"t\">Field notes</h1><p>Caf=C3=A9 and a =\r\n\
map.</p><p><img src=3D\"pics/a.png\" alt=3D\"A chart\"></p><iframe src=3D\"cid:frame=\r\n\
-2F1A@mhtml.blink\" title=3D\"Map\"></iframe></main></body></html>";
    archive(
        &[
            "From: <Saved by Blink>",
            "Snapshot-Content-Location: https://user:secret@example.org/notes/",
            "Subject: Field notes (saved)",
            "Date: Tue, 28 Oct 2026 09:12:44 +0100",
        ],
        &[
            part(
                &[
                    "Content-Type: text/html",
                    "Content-ID: <frame-0A1B@mhtml.blink>",
                    "Content-Transfer-Encoding: quoted-printable",
                    "Content-Location: https://example.org/notes/",
                ],
                root,
            ),
            part(
                &[
                    "Content-Type: image/png",
                    "Content-Transfer-Encoding: base64",
                    "Content-Location: https://example.org/notes/pics/a.png",
                ],
                &base64(&png(40, 30)),
            ),
            part(
                &[
                    "Content-Type: text/html",
                    "Content-ID: <frame-2F1A@mhtml.blink>",
                    "Content-Transfer-Encoding: quoted-printable",
                    "Content-Location: https://maps.example.org/embed?x=1",
                ],
                "<html><body><p>Frame text that is never read</p></body></html>",
            ),
        ],
    )
}

#[test]
fn chrome_form_mhtml_reads_root_pictures_and_frame_listing() {
    let out = read(&chrome_form());
    assert_eq!(
        out.completeness,
        Completeness::Complete,
        "{:?}",
        loss_texts(&out)
    );
    let doc = &out.document;
    let texts = body_texts(doc);
    assert_eq!(texts[..2], ["Field notes", "Café and a map."], "{texts:?}");
    assert_eq!(doc.properties.title.as_deref(), Some("Field notes"));
    // The picture part is an asset, shown in the body.
    assert_eq!(doc.assets.len(), 1, "{:?}", doc.assets);
    assert_eq!(doc.assets[0].mime, "image/png");
    assert_eq!(media_count(&doc.body), 1);
    // The frame part is listed with its Content-Location, never read.
    let frame = doc
        .facets
        .embedded
        .iter()
        .find(|e| e.kind == "iframe")
        .expect("the frame is listed");
    assert_eq!(
        frame.target.as_deref(),
        Some("https://maps.example.org/embed?x=1")
    );
    assert!(
        frame
            .detail
            .as_deref()
            .unwrap_or("")
            .contains("archive part"),
        "{frame:?}"
    );
    let json = serde_json::to_string(doc).unwrap();
    assert!(!json.contains("Frame text that is never read"));
    // No login detail of any address is kept.
    assert!(!json.contains("secret"), "{json}");
    let p = page(&out);
    let mhtml = p.mhtml.as_ref().expect("the archive facts");
    assert_eq!(mhtml.parts, 3);
    assert_eq!(mhtml.unused_parts, 0);
    assert_eq!(
        mhtml.root_location.as_deref(),
        Some("https://example.org/notes/")
    );
    let src = p.source_url.as_ref().expect("the saved-from address");
    assert_eq!(src.url, "https://example.org/notes/");
    assert_eq!(src.from, "mhtml");
    let saved = p.saved.as_ref().expect("the save record");
    assert_eq!(saved.tool.as_deref(), Some("Chromium"));
    assert_eq!(saved.date.as_deref(), Some("2026-10-28T09:12:44+01:00"));
    assert_eq!(
        saved.date_written.as_deref(),
        Some("Tue, 28 Oct 2026 09:12:44 +0100")
    );
    assert_eq!(p.base.as_deref(), Some("https://example.org/notes/"));
    assert_eq!(doc.source.format, FormatId::Mhtml);
}

#[test]
fn word_form_mhtml_without_from() {
    let root = "<html xmlns:o=3D\"urn:schemas-microsoft-com:office:office\"><head>\r\n\
<meta http-equiv=3DContent-Type content=3D\"text/html; charset=3Dwindows-1252\">\r\n\
<title>Report</title></head><body lang=3DEN-US><p class=3DMsoNormal>Caf=E9 report=\r\n\
<o:p></o:p></p><p><img width=3D40 height=3D30 src=3D\"report_files/image001.png\" =\r\n\
alt=3D\"Logo\"></p></body></html>";
    let bytes = archive(
        &[],
        &[
            part(
                &[
                    "Content-Location: file:///C:/D3A1B2C4/report.htm",
                    "Content-Transfer-Encoding: quoted-printable",
                    "Content-Type: text/html; charset=\"windows-1252\"",
                ],
                root,
            ),
            part(
                &[
                    "Content-Location: file:///C:/D3A1B2C4/report_files/image001.png",
                    "Content-Transfer-Encoding: base64",
                    "Content-Type: image/png",
                ],
                &base64(&png(40, 30)),
            ),
            part(
                &[
                    "Content-Location: file:///C:/D3A1B2C4/report_files/filelist.xml",
                    "Content-Transfer-Encoding: quoted-printable",
                    "Content-Type: text/xml; charset=\"utf-8\"",
                ],
                "<xml><o:MainFile HRef=3D\"../report.htm\"/></xml>",
            ),
        ],
    );
    let out = read(&bytes);
    assert_eq!(
        out.completeness,
        Completeness::Complete,
        "{:?}",
        loss_texts(&out)
    );
    let doc = &out.document;
    assert!(
        body_texts(doc).iter().any(|t| t == "Café report"),
        "{:?}",
        body_texts(doc)
    );
    assert_eq!(doc.source.encoding.as_deref(), Some("windows-1252"));
    assert_eq!(page(&out).encoding_from, "transport");
    // The picture is found by its Content-Location, resolved against the root's.
    assert_eq!(doc.assets.len(), 1, "{:?}", loss_texts(&out));
    let p = page(&out);
    // No From and no Date: nothing says who saved the page or when.
    assert_eq!(p.saved, None);
    // A file address is no saved-from address, and the path of the saving machine is not
    // kept as the root's location.
    assert_eq!(p.source_url, None);
    let mhtml = p.mhtml.as_ref().expect("the archive facts");
    assert_eq!(mhtml.parts, 3);
    assert_eq!(mhtml.unused_parts, 1);
    assert_eq!(mhtml.root_location, None);
    let json = serde_json::to_string(doc).unwrap();
    assert!(!json.contains("D3A1B2C4"), "{json}");
}

#[test]
fn unused_parts_are_counted() {
    let root = "<html><head><link rel=3D\"stylesheet\" href=3D\"site.css\"></head><body>\
<p>Text</p><img src=3D\"a.png\" alt=3D\"A\"></body></html>";
    let parts = vec![
        part(
            &[
                "Content-Type: text/html",
                "Content-Transfer-Encoding: quoted-printable",
                "Content-Location: https://example.org/",
            ],
            root,
        ),
        part(
            &[
                "Content-Type: text/css",
                "Content-Location: https://example.org/site.css",
            ],
            "p { color: black }",
        ),
        part(
            &[
                "Content-Type: image/png",
                "Content-Transfer-Encoding: base64",
                "Content-Location: https://example.org/a.png",
            ],
            &base64(&png(40, 30)),
        ),
        part(
            &[
                "Content-Type: image/png",
                "Content-Transfer-Encoding: base64",
                "Content-Location: https://example.org/unused.png",
            ],
            &base64(&png(50, 30)),
        ),
        part(
            &[
                "Content-Type: font/woff2",
                "Content-Transfer-Encoding: base64",
                "Content-Location: https://example.org/font.woff2",
            ],
            &base64(b"wOF2 font bytes"),
        ),
    ];
    let out = read(&archive(&["From: <Saved by Blink>"], &parts));
    let mhtml = page(&out).mhtml.clone().expect("the archive facts");
    assert_eq!(mhtml.parts, 5);
    // The style sheet and the picture are used; the second picture and the font are not.
    assert_eq!(mhtml.unused_parts, 2, "{:?}", loss_texts(&out));
    // Unused parts are counted, not losses.
    assert!(
        out.document
            .losses
            .iter()
            .all(|l| !l.what.contains("unused")),
        "{:?}",
        loss_texts(&out)
    );
}

/// The save record of an archive whose `Date` is `date`.
fn saved_with(date: &str) -> rezzer_model::SavedBy {
    let header = format!("Date: {date}");
    let out = read(&archive(
        &["From: <Saved by Blink>", &header],
        &[part(&["Content-Type: text/html"], "<p>x</p>")],
    ));
    page(&out).saved.clone().expect("a save record")
}

#[test]
fn save_date_is_rfc3339() {
    for (written, rfc3339) in [
        (
            "Tue, 28 Oct 2026 09:12:44 +0100",
            Some("2026-10-28T09:12:44+01:00"),
        ),
        // No weekday, a one-digit day, no seconds, an unknown zone offset.
        ("3 Nov 2026 10:00 -0000", Some("2026-11-03T10:00:00-00:00")),
        // An obsolete zone name and a comment.
        (
            "Wed, 01 Jan 2025 00:00:00 GMT (UTC)",
            Some("2025-01-01T00:00:00+00:00"),
        ),
        (
            "Wed, 1 Jan 2025 08:30:00 EST",
            Some("2025-01-01T08:30:00-05:00"),
        ),
        (
            "Thu, 29 Feb 2024 12:00:00 +0530",
            Some("2024-02-29T12:00:00+05:30"),
        ),
        // A day the calendar does not have, and no date at all: written only.
        ("Sun, 29 Feb 2026 12:00:00 +0000", None),
        ("Tue, 28 Oct 2026 25:00:00 +0100", None),
        ("yesterday", None),
    ] {
        let saved = saved_with(written);
        assert_eq!(saved.date.as_deref(), rfc3339, "{written}");
        assert_eq!(saved.date_written.as_deref(), Some(written));
        assert_eq!(saved.tool.as_deref(), Some("Chromium"));
    }
}

#[test]
fn only_a_saved_by_record_names_a_tool() {
    let tool = |from: &str| {
        let header = format!("From: {from}");
        let out = read(&archive(
            &[&header],
            &[part(&["Content-Type: text/html"], "<p>x</p>")],
        ));
        page(&out).saved.as_ref().and_then(|s| s.tool.clone())
    };
    assert_eq!(tool("<Saved by Blink>").as_deref(), Some("Chromium"));
    assert_eq!(
        tool("<Saved by Windows Internet Explorer 8>").as_deref(),
        Some("Windows Internet Explorer 8")
    );
    // A mail address is no tool, and is never kept.
    assert_eq!(tool("Jane Doe <jane@example.org>"), None);
}

/// The one Error loss of a failed read.
fn failed_loss(out: &ReadOutcome) -> &rezzer_model::Loss {
    assert_eq!(
        out.completeness,
        Completeness::Failed,
        "{:?}",
        loss_texts(out)
    );
    let errors: Vec<_> = out
        .document
        .losses
        .iter()
        .filter(|l| l.severity == Severity::Error)
        .collect();
    assert_eq!(errors.len(), 1, "{:?}", loss_texts(out));
    errors[0]
}

#[test]
fn no_html_root_fails_with_a_loss() {
    // Only a picture: no page to read.
    let out = read(&archive(
        &["From: <Saved by Blink>"],
        &[part(
            &[
                "Content-Type: image/png",
                "Content-Transfer-Encoding: base64",
            ],
            &base64(&png(40, 30)),
        )],
    ));
    let loss = failed_loss(&out);
    assert_eq!(loss.why, LossReason::Damaged);
    assert!(loss.what.contains("no HTML"), "{}", loss.what);
    assert!(out.document.body.is_empty());

    // An HTML root whose transfer encoding is unknown: its bytes cannot be read.
    let out = read(&archive(
        &[],
        &[part(
            &[
                "Content-Type: text/html",
                "Content-Transfer-Encoding: x-rot13",
            ],
            "<p>Gur grkg</p>",
        )],
    ));
    assert_eq!(failed_loss(&out).why, LossReason::Damaged);

    // No MIME message at all.
    let out = read(b"\x00\x01 not a mime message");
    assert_eq!(failed_loss(&out).why, LossReason::Damaged);
}

#[test]
fn subject_is_the_title_fallback() {
    let with = |body: &str| {
        read(&archive(
            &["Subject: =?utf-8?q?Caf=C3=A9_notes?="],
            &[part(&["Content-Type: text/html"], body)],
        ))
    };
    let out = with("<p>No title, no heading.</p>");
    let p = &out.document.properties;
    assert_eq!(p.title.as_deref(), Some("Café notes"));
    assert_eq!(p.title_from.as_deref(), Some("mhtml subject"));
    // A first heading comes before the subject.
    let out = with("<h1>Heading</h1><p>Text.</p>");
    let p = &out.document.properties;
    assert_eq!(p.title.as_deref(), Some("Heading"));
    assert_eq!(p.title_from.as_deref(), Some("first heading"));
}

#[test]
fn mime_problems_are_info_losses() {
    // A multipart that never closes: read to its end, said once.
    let mut bytes = archive(
        &[],
        &[part(&["Content-Type: text/html"], "<p>Kept text.</p>")],
    );
    let close = format!("--{BOUNDARY}--\r\n");
    bytes.truncate(bytes.len() - close.len());
    let out = read(&bytes);
    assert_eq!(out.completeness, Completeness::Complete);
    assert!(body_texts(&out.document).iter().any(|t| t == "Kept text."));
    let mime: Vec<_> = out
        .document
        .losses
        .iter()
        .filter(|l| l.location.starts_with("mhtml"))
        .collect();
    assert!(
        mime.iter().any(|l| l.what.contains("no closing delimiter")),
        "{:?}",
        loss_texts(&out)
    );
    for l in mime {
        assert_eq!((l.severity, l.why), (Severity::Info, LossReason::Damaged));
    }
}

#[test]
fn a_picture_part_whose_bytes_contradict_its_type_is_no_picture() {
    let root = "<p>Text</p><img src=3D\"a.png\" alt=3D\"Svg in png\">\
<img src=3D\"b.png\" alt=3D\"Text in png\"><img src=3D\"c.svg\" alt=3D\"Real svg\">";
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\">\
<rect width=\"10\" height=\"10\"/></svg>";
    let parts = vec![
        part(
            &[
                "Content-Type: text/html",
                "Content-Transfer-Encoding: quoted-printable",
                "Content-Location: https://example.org/",
            ],
            root,
        ),
        part(
            &[
                "Content-Type: image/png",
                "Content-Location: https://example.org/a.png",
            ],
            svg,
        ),
        part(
            &[
                "Content-Type: image/png",
                "Content-Location: https://example.org/b.png",
            ],
            "GIF89a, said the note, is a picture header",
        ),
        part(
            &[
                "Content-Type: image/svg+xml",
                "Content-Location: https://example.org/c.svg",
            ],
            svg,
        ),
    ];
    let out = read(&archive(&[], &parts));
    let doc = &out.document;
    // Only the SVG part declared as SVG is a picture.
    assert_eq!(doc.assets.len(), 1, "{:?}", doc.assets);
    assert_eq!(doc.assets[0].mime, "image/svg+xml");
    let texts = loss_texts(&out);
    assert!(
        texts
            .iter()
            .any(|t| t.contains("2 pictures name parts whose bytes contradict their declared")),
        "{texts:?}"
    );
    // Their alt text stays.
    let md: String = body_texts(doc).join("\n");
    assert!(
        md.contains("Svg in png") && md.contains("Text in png"),
        "{md}"
    );
}

#[test]
fn a_saved_password_value_appears_nowhere() {
    let root = "<form><input type=3D\"password\" name=3D\"pw\" value=3D\"hunter2-mhtml\">\
<input type=3D\"hidden\" name=3D\"csrf\" value=3D\"tok-77-mhtml\"></form><p>Form page</p>";
    let out = read(&archive(
        &["From: <Saved by Blink>"],
        &[part(
            &[
                "Content-Type: text/html",
                "Content-Transfer-Encoding: quoted-printable",
            ],
            root,
        )],
    ));
    let json = serde_json::to_string(&out.document).unwrap();
    assert!(json.contains("Form page"));
    for secret in ["hunter2-mhtml", "tok-77-mhtml"] {
        assert!(!json.contains(secret), "{secret}");
    }
}

/// A message read by mimeparts for the resolver tests.
fn message(bytes: &[u8], caps: &mimeparts::Caps) -> mimeparts::Message {
    mimeparts::parse(bytes, caps).expect("a MIME message")
}

#[test]
fn mime_resolver_finds_parts_and_says_why_it_does_not() {
    let bytes = archive(
        &[],
        &[
            part(
                &[
                    "Content-Type: text/html",
                    "Content-Location: https://e.org/",
                ],
                "<p>x</p>",
            ),
            part(
                &[
                    "Content-Type: image/png",
                    "Content-ID: <pic@e.org>",
                    "Content-Transfer-Encoding: base64",
                    "Content-Location: https://e.org/a.png",
                ],
                &base64(&png(40, 30)),
            ),
        ],
    );
    let msg = message(&bytes, &mimeparts::Caps::default());
    let r = MimeResolver { message: &msg };
    let by_location = r.resolve("a.png", "https://e.org/a.png").expect("found");
    assert_eq!(by_location.id, "2");
    assert_eq!(by_location.media_type, "image/png");
    assert_eq!(by_location.bytes, &png(40, 30)[..]);
    assert_eq!(by_location.location, Some("https://e.org/a.png"));
    assert_eq!(r.resolve("cid:pic@e.org", "cid:pic@e.org").unwrap().id, "2");
    assert_eq!(
        r.resolve("b.png", "https://e.org/b.png").unwrap_err(),
        PartMiss::NotFound
    );
    // A part over the size cap is found without its bytes.
    let small = mimeparts::Caps {
        max_part_bytes: 10,
        ..mimeparts::Caps::default()
    };
    let msg = message(&bytes, &small);
    let r = MimeResolver { message: &msg };
    assert_eq!(
        r.resolve("a.png", "https://e.org/a.png").unwrap_err(),
        PartMiss::Cut {
            size: png(40, 30).len() as u64,
            part: "2".into(),
        }
    );
}

/// The footnote reference ids of a list of blocks.
fn note_refs(blocks: &[Block], out: &mut Vec<String>) {
    fn of(list: &[Inline], out: &mut Vec<String>) {
        for i in list {
            match i {
                Inline::FootnoteRef { id } => out.push(id.clone()),
                Inline::Link { inlines, .. } => of(inlines, out),
                _ => {}
            }
        }
    }
    for b in blocks {
        match b {
            Block::Paragraph { inlines, .. } | Block::Heading { inlines, .. } => of(inlines, out),
            Block::Section { blocks, .. } => note_refs(blocks, out),
            _ => {}
        }
    }
}

#[test]
fn two_bodies_of_one_message_keep_their_notes_apart_by_prefix() {
    // What the mail reader does with two HTML parts of one message: one state, a prefix each.
    let body = |t: &str| {
        format!(
            "<p>{t}<a href=3D\"#note-1\" role=3D\"doc-noteref\">1</a>.</p>\
             <aside id=3D\"note-1\" role=3D\"doc-footnote\"><p>Note of {t}.</p></aside>"
        )
    };
    let qp = [
        "Content-Type: text/html",
        "Content-Transfer-Encoding: quoted-printable",
    ];
    let bytes = archive(&[], &[part(&qp, &body("one")), part(&qp, &body("two"))]);
    let msg = message(&bytes, &mimeparts::Caps::default());
    let resolver = MimeResolver { message: &msg };
    let caps = htmlparts::Caps::default();
    let budget = Budget::new(Limits::default());
    let mut state = BodyState::default();
    let mut refs = Vec::new();
    for (part, prefix) in msg.parts.iter().zip(["m1/", "m2/"]) {
        let input = BodyInput {
            bytes: part.bytes().expect("bytes"),
            name: "",
            transport_charset: None,
            declared_mime: Some("text/html"),
            base: None,
            resolver: Some(&resolver),
            container: "archive",
            anchor_prefix: prefix,
            asset_prefix: "",
            loss_prefix: "",
            chrome: Chrome::Off,
            extract_assets: false,
            caps: &caps,
        };
        note_refs(&read_body(&input, &mut state, &budget).blocks, &mut refs);
    }
    assert_eq!(refs, ["m1/note-1", "m2/note-1"]);
}

/// The work of reading an archive with `n` pictures in use and `n` parts not used.
fn archive_work(n: usize) -> u64 {
    let mut root = String::from("<h1>Many</h1>");
    let mut parts = Vec::new();
    for i in 0..n {
        root.push_str(&format!(
            "<p>Text {i}<img src=3D\"p{i}.png\" alt=3D\"P{i}\"></p>"
        ));
    }
    parts.push(part(
        &[
            "Content-Type: text/html",
            "Content-Transfer-Encoding: quoted-printable",
            "Content-Location: https://example.org/",
        ],
        &root,
    ));
    for i in 0..n {
        let w = 40 + i as u32;
        // `p<i>` is used by the page, `u<i>` is not.
        for name in ["p", "u"] {
            let location = format!("Content-Location: https://example.org/{name}{i}.png");
            parts.push(part(
                &[
                    "Content-Type: image/png",
                    "Content-Transfer-Encoding: base64",
                    &location,
                ],
                &base64(&png(w, 30)),
            ));
        }
    }
    let bytes = archive(&["From: <Saved by Blink>"], &parts);
    let steps = || {
        mimeparts::work_steps().unwrap_or(0)
            + htmlparts::work_steps().unwrap_or(0)
            + rezzer_html::work_steps().unwrap_or(0)
            + rezzer_read_html::work_steps().unwrap_or(0)
    };
    let before = steps();
    let out = read(&bytes);
    let after = steps();
    let mhtml = page(&out).mhtml.clone().expect("the archive facts");
    assert_eq!(mhtml.parts as usize, 2 * n + 1);
    assert_eq!(mhtml.unused_parts as usize, n);
    assert_eq!(out.document.assets.len(), n);
    after - before
}

#[test]
fn counted_work_is_linear_in_the_parts() {
    let small = archive_work(300);
    let big = archive_work(600);
    if mimeparts::work_steps().is_some() {
        assert!(small > 0);
        eprintln!("300 parts: {small} steps, 600 parts: {big} steps");
        assert!(big <= small * 9 / 4, "{small} -> {big}");
    }
}

#[test]
fn a_reference_finds_its_part_in_the_serialised_form_of_its_address() {
    let root = "<p>T</p><img src=3D\"a b.png\" alt=3D\"Space\"><img src=3D\"=C3=BC.png\" \
alt=3D\"Umlaut\"><img src=3D\"c.png\" alt=3D\"Host case\"><img src=3D\"d%20e.png\" \
alt=3D\"Already encoded\"><img src=3D\"f/g.png\" alt=3D\"Other path\">";
    let picture = |location: &str, w: u32| {
        part(
            &[
                "Content-Type: image/png",
                "Content-Transfer-Encoding: base64",
                &format!("Content-Location: {location}"),
            ],
            &base64(&png(w, 30)),
        )
    };
    let out = read(&archive(
        &[],
        &[
            part(
                &[
                    "Content-Type: text/html; charset=utf-8",
                    "Content-Transfer-Encoding: quoted-printable",
                    "Content-Location: https://example.org/p/",
                ],
                root,
            ),
            picture("https://example.org/p/a%20b.png", 41),
            picture("https://example.org/p/%C3%BC.png", 42),
            picture("https://EXAMPLE.org/p/c.png", 43),
            picture("https://example.org/p/d%20e.png", 44),
            // `f/g.png` is another address than `f%2Fg.png`: not found.
            picture("https://example.org/p/f%2Fg.png", 45),
        ],
    ));
    assert_eq!(out.document.assets.len(), 4, "{:?}", loss_texts(&out));
    let mhtml = page(&out).mhtml.clone().expect("the archive facts");
    assert_eq!(mhtml.unused_parts, 1);
}

/// A root page with one picture `cid:p@x`, then `rest` as written (parts with delimiters).
fn with_picture_part(rest: &str) -> ReadOutcome {
    let mut s = format!(
        "MIME-Version: 1.0\r\nContent-Type: multipart/related; type=\"text/html\"; \
         boundary=\"{BOUNDARY}\"\r\n\r\n--{BOUNDARY}\r\nContent-Type: text/html\r\n\r\n\
         <p>T</p><img src=\"cid:p@x\" alt=\"Pic\"><link rel=\"stylesheet\" href=\"cid:s@x\">\r\n"
    );
    s.push_str(rest);
    s.push_str(&format!("--{BOUNDARY}--\r\n"));
    read(s.as_bytes())
}

/// The picture and style sheet losses of a read (the archive's own losses left out).
fn part_losses(out: &ReadOutcome) -> Vec<String> {
    out.document
        .losses
        .iter()
        .filter(|l| l.location != "mhtml")
        .map(|l| l.what.clone())
        .collect()
}

#[test]
fn a_part_without_bytes_is_named_with_its_reason() {
    // An unknown transfer encoding.
    let out = with_picture_part(&format!(
        "--{BOUNDARY}\r\nContent-Type: image/png\r\nContent-ID: <p@x>\r\n\
         Content-Transfer-Encoding: x-weird\r\n\r\nabc\r\n"
    ));
    let losses = part_losses(&out);
    assert!(
        losses
            .iter()
            .any(|l| l.contains("cannot be decoded") && l.contains("cid:p@x")),
        "{losses:?}"
    );
    assert!(
        !losses.iter().any(|l| l.contains("size limit")),
        "{losses:?}"
    );

    // A header block over the header limit (256 KiB), with a `Content-*` field past the
    // cut (a part whose `Content-*` fields were all read before the cut is read).
    let out = with_picture_part(&format!(
        "--{BOUNDARY}\r\nContent-Type: image/png\r\nContent-ID: <p@x>\r\nX-Pad: {}\r\n\
         Content-Transfer-Encoding: base64\r\n\r\nabc\r\n",
        "p".repeat(300 << 10)
    ));
    let losses = part_losses(&out);
    assert!(
        losses
            .iter()
            .any(|l| l.contains("header block") && l.contains("cid:p@x")),
        "{losses:?}"
    );

    // Nested deeper than 4 levels: found by its Content-ID, not listed as missing.
    let mut rest = format!("--{BOUNDARY}\r\n");
    for l in 1..=5 {
        rest.push_str(&format!(
            "Content-Type: multipart/related; boundary=\"b{l}\"\r\n\r\n--b{l}\r\n"
        ));
    }
    rest.push_str(
        "Content-Type: image/png\r\nContent-ID: <p@x>\r\nContent-Transfer-Encoding: base64\r\n\r\n",
    );
    rest.push_str(&base64(&png(40, 30)));
    rest.push_str("\r\n");
    for l in (1..=5).rev() {
        rest.push_str(&format!("--b{l}--\r\n"));
    }
    let out = with_picture_part(&rest);
    let losses = part_losses(&out);
    assert!(
        losses
            .iter()
            .any(|l| l.contains("nested deeper than 4 levels") && l.contains("cid:p@x")),
        "{losses:?}"
    );
    assert!(
        !out.document
            .facets
            .embedded
            .iter()
            .any(|e| e.kind == "part-missing"),
        "{:?}",
        out.document.facets.embedded
    );

    // A style sheet part that cannot be decoded says so too.
    let out = with_picture_part(&format!(
        "--{BOUNDARY}\r\nContent-Type: text/css\r\nContent-ID: <s@x>\r\n\
         Content-Transfer-Encoding: x-weird\r\n\r\np{{}}\r\n"
    ));
    let losses = part_losses(&out);
    assert!(
        losses
            .iter()
            .any(|l| l.contains("style sheet") && l.contains("cannot be decoded")),
        "{losses:?}"
    );
}

#[test]
fn the_root_content_language_is_the_last_language_candidate() {
    let with = |body: &str| {
        read(&archive(
            &[],
            &[part(
                &["Content-Type: text/html", "Content-Language: de, en"],
                body,
            )],
        ))
        .document
        .properties
        .language
    };
    assert_eq!(with("<p>Text</p>").as_deref(), Some("de"));
    assert_eq!(
        with("<html lang=\"fr\"><body><p>Texte</p></body></html>").as_deref(),
        Some("fr")
    );
    assert_eq!(
        with("<head><meta http-equiv=\"Content-Language\" content=\"es\"></head><p>x</p>")
            .as_deref(),
        Some("es")
    );
}

/// An archive whose page is followed by a multipart nested too deep to be opened; `inner`
/// is the text of its innermost multipart's parts.
fn deep_archive(inner: &str, page: &str) -> String {
    let mut rest = format!("--{BOUNDARY}\r\n");
    for l in 1..=5 {
        rest.push_str(&format!(
            "Content-Type: multipart/related; boundary=\"b{l}\"\r\n\r\n--b{l}\r\n"
        ));
    }
    rest.push_str(inner);
    for l in (1..=5).rev() {
        rest.push_str(&format!("--b{l}--\r\n"));
    }
    let mut s = format!(
        "MIME-Version: 1.0\r\nContent-Type: multipart/related; type=\"text/html\"; \
         boundary=\"{BOUNDARY}\"\r\n\r\n--{BOUNDARY}\r\nContent-Type: text/html\r\n\
         Content-Location: https://example.org/\r\n\r\n{page}\r\n"
    );
    s.push_str(&rest);
    s.push_str(&format!("--{BOUNDARY}--\r\n"));
    s
}

#[test]
fn names_past_the_cap_inside_an_unopened_multipart_are_a_named_loss() {
    let cap = mimeparts::Caps::default().max_parts;
    let names = |n: usize| {
        (0..n)
            .map(|k| format!("Content-Type: image/png\r\nContent-ID: <i{k}@x>\r\n\r\nx\r\n"))
            .collect::<Vec<_>>()
            .join("--b5\r\n")
    };
    let said = |n: usize| {
        let out = read(deep_archive(&names(n), "<p>T</p>").as_bytes());
        out.document
            .losses
            .iter()
            .any(|l| l.location == "mhtml" && l.what.contains("part names"))
    };
    assert!(!said(cap));
    assert!(said(cap + 1));
    // The loss counts names, and says what a reference of each kind reads as.
    let out = read(deep_archive(&names(cap + 2), "<p>T</p>").as_bytes());
    let loss = out
        .document
        .losses
        .iter()
        .find(|l| l.location == "mhtml" && l.what.contains("part names"))
        .unwrap();
    assert_eq!(
        loss.what,
        format!(
            "the multiparts that were not opened hold more than {cap} part names (Content-ID \
             and Content-Location); 2 more were not kept, so a cid: reference to one of them \
             reads as a missing part and an address reference as a remote address"
        )
    );
}

#[test]
fn boundaries_past_the_cap_inside_an_unopened_multipart_are_a_named_loss() {
    let cap = mimeparts::Caps::default().max_parts;
    // The multipart not opened is the one of `b4`; it declares `b5`, and each block inside
    // opens its own nested multipart (`n0` ...): with its own boundary that is `n + 2`.
    let blocks = |n: usize| {
        (0..n)
            .map(|k| {
                format!(
                    "Content-Type: multipart/related; boundary=\"n{k}\"\r\n\r\n--n{k}\r\n\
                     Content-Type: image/png\r\nContent-ID: <j{k}@x>\r\n\r\nx\r\n--n{k}--\r\n"
                )
            })
            .collect::<Vec<_>>()
            .join("--b5\r\n")
    };
    let loss = |n: usize| {
        let out = read(deep_archive(&blocks(n), "<p>T</p>").as_bytes());
        out.document
            .losses
            .iter()
            .find(|l| l.location == "mhtml" && l.what.contains("boundaries"))
            .map(|l| l.what.clone())
    };
    assert_eq!(loss(cap - 2), None);
    assert_eq!(
        loss(cap - 1).as_deref(),
        Some(
            format!(
                "the multiparts that were not opened declare more than {cap} boundaries; 1 more \
                 was not learned and the part names under it were not looked for, so a cid: \
                 reference to a part under them reads as a missing part and an address \
                 reference as a remote address"
            )
            .as_str()
        )
    );
}

#[test]
fn two_addresses_of_one_unread_part_count_as_one_part() {
    let s = deep_archive(
        "Content-Type: image/png\r\nContent-ID: <p@x>\r\n\
         Content-Location: https://example.org/deep.png\r\n\r\nPNG\r\n",
        "<p>T</p><img src=\"cid:p@x\" alt=\"A\"><img src=\"deep.png\" alt=\"B\">",
    );
    let out = read(s.as_bytes());
    let losses = part_losses(&out);
    assert!(
        losses
            .iter()
            .any(|l| l.starts_with("2 pictures name 1 part nested deeper")),
        "{losses:?}"
    );
}

// Carried from HTML C7 (ruling 517): the archive's problems as losses.

/// The losses at `mhtml` whose text holds `what`.
fn archive_losses<'a>(out: &'a ReadOutcome, what: &str) -> Vec<&'a rezzer_model::Loss> {
    out.document
        .losses
        .iter()
        .filter(|l| l.location == "mhtml" && l.what.contains(what))
        .collect()
}

#[test]
fn a_header_charset_that_cannot_be_decoded_is_one_damaged_loss() {
    let out = read(&archive(
        &[],
        &[
            part(&["Content-Type: text/html"], "<p>T</p>"),
            part(
                &["Content-Type: image/png; name=\"=?x-made-up?Q?a.png?=\""],
                "x",
            ),
        ],
    ));
    let found = archive_losses(&out, "names a charset which cannot be decoded");
    assert_eq!(found.len(), 1, "{:?}", loss_texts(&out));
    assert!(found[0].what.ends_with(": 2"), "{}", found[0].what);
    assert!(
        found[0].what.starts_with("1 header block has a field"),
        "{}",
        found[0].what
    );
    assert_eq!(found[0].why, rezzer_model::LossReason::Damaged);
    // Two such header blocks: the plural.
    let made_up = || {
        part(
            &["Content-Type: image/png; name=\"=?x-made-up?Q?a.png?=\""],
            "x",
        )
    };
    let out = read(&archive(
        &[],
        &[
            part(&["Content-Type: text/html"], "<p>T</p>"),
            made_up(),
            made_up(),
        ],
    ));
    let found = archive_losses(&out, "names a charset which cannot be decoded");
    assert_eq!(found.len(), 1, "{:?}", loss_texts(&out));
    assert!(
        found[0].what.starts_with("2 header blocks have a field"),
        "{}",
        found[0].what
    );
}

/// An archive of one HTML part and a nested multipart with `inner_note` before its first
/// part and `inner_tail` after its close delimiter (each left out when empty).
fn with_inner_multipart(inner_note: &str, inner_tail: &str) -> Vec<u8> {
    let mut body = String::new();
    if !inner_note.is_empty() {
        body.push_str(&format!("{inner_note}\r\n\r\n"));
    }
    body.push_str("--inner\r\nContent-Type: text/plain\r\n\r\nx\r\n--inner--\r\n");
    if !inner_tail.is_empty() {
        body.push_str(&format!("{inner_tail}\r\n"));
    }
    archive(
        &[],
        &[
            part(&["Content-Type: text/html"], "<p>T</p>"),
            part(
                &["Content-Type: multipart/alternative; boundary=\"inner\""],
                &body,
            ),
        ],
    )
}

#[test]
fn text_after_the_close_delimiter_is_one_damaged_loss() {
    let mut bytes = archive(&[], &[part(&["Content-Type: text/html"], "<p>T</p>")]);
    bytes.extend_from_slice(b"Text after the end that may be damaged structure.\r\n");
    let out = read(&bytes);
    let found = archive_losses(&out, "text outside");
    assert_eq!(found.len(), 1, "{:?}", loss_texts(&out));
    assert!(found[0].what.ends_with(": 0"), "{}", found[0].what);
    assert!(
        found[0]
            .what
            .starts_with("1 multipart holds text outside its parts"),
        "{}",
        found[0].what
    );
    assert_eq!(found[0].why, rezzer_model::LossReason::Damaged);
    // The archive's own multipart and a nested one: the plural.
    let mut bytes = with_inner_multipart("", "Text after the inner end.");
    bytes.extend_from_slice(b"Text after the end that may be damaged structure.\r\n");
    let out = read(&bytes);
    let found = archive_losses(&out, "text outside");
    assert_eq!(found.len(), 1, "{:?}", loss_texts(&out));
    assert!(
        found[0]
            .what
            .starts_with("2 multiparts hold text outside their parts"),
        "{}",
        found[0].what
    );
    assert!(
        found[0]
            .what
            .contains("; they are in no part and were not read"),
        "{}",
        found[0].what
    );
}

/// The note saving tools write before the first part, for readers without MIME, is no
/// content of the page: it gives no loss line.
#[test]
fn the_standard_preamble_line_gives_no_loss() {
    let plain = archive(&[], &[part(&["Content-Type: text/html"], "<p>T</p>")]);
    let text = String::from_utf8(plain).expect("ascii");
    let first = format!("\r\n\r\n--{BOUNDARY}");
    let with_note = text.replacen(
        &first,
        &format!("\r\n\r\nThis is a multi-part message in MIME format.\r\n\r\n--{BOUNDARY}"),
        1,
    );
    assert_ne!(with_note, text, "the note is in the archive");
    let out = read(with_note.as_bytes());
    assert_eq!(body_texts(&out.document), vec!["T".to_string()]);
    assert!(
        out.document.losses.iter().all(|l| l.location != "mhtml"),
        "{:?}",
        loss_texts(&out)
    );
}

/// Word's Web Archive note is a fixed note too: no loss line.
#[test]
fn the_word_web_archive_note_gives_no_loss() {
    let out = read(&with_preamble(
        "This document is a Single File Web Page, also known as a Web Archive file.  If you \
         are seeing this message, your browser or editor doesn't support Web Archive files.  \
         Please download a browser that supports Web Archive.",
    ));
    assert!(
        out.document.losses.iter().all(|l| l.location != "mhtml"),
        "{:?}",
        loss_texts(&out)
    );
}

/// Any other text before the first part is named: it is in no part and not read.
#[test]
fn another_preamble_text_is_one_info_loss() {
    let out = read(&with_preamble(
        "Saved from https://example.org/page.html by a tool that writes its own words here.",
    ));
    assert_eq!(body_texts(&out.document), vec!["T".to_string()]);
    let found = archive_losses(&out, "a note before");
    assert_eq!(found.len(), 1, "{:?}", loss_texts(&out));
    assert!(found[0].what.ends_with(": 0"), "{}", found[0].what);
    assert!(
        found[0]
            .what
            .starts_with("1 multipart has a note before its first part"),
        "{}",
        found[0].what
    );
    assert_eq!(found[0].why, rezzer_model::LossReason::Unsupported);
    assert_eq!(found[0].severity, rezzer_model::Severity::Info);
    // The archive's own multipart and a nested one: the plural.
    let text =
        String::from_utf8(with_inner_multipart("An inner note of a tool.", "")).expect("ascii");
    let first = format!("\r\n\r\n--{BOUNDARY}");
    let both = text.replacen(
        &first,
        &format!("\r\n\r\nSaved by a tool that writes its own words.\r\n\r\n--{BOUNDARY}"),
        1,
    );
    let out = read(both.as_bytes());
    let found = archive_losses(&out, "a note before");
    assert_eq!(found.len(), 1, "{:?}", loss_texts(&out));
    assert!(
        found[0]
            .what
            .starts_with("2 multiparts have a note before their first part"),
        "{}",
        found[0].what
    );
    assert!(
        found[0].what.contains("; they were not read"),
        "{}",
        found[0].what
    );
}

/// An archive of one HTML part with `note` before its first delimiter.
fn with_preamble(note: &str) -> Vec<u8> {
    let plain = archive(&[], &[part(&["Content-Type: text/html"], "<p>T</p>")]);
    let text = String::from_utf8(plain).expect("ascii");
    let first = format!("\r\n\r\n--{BOUNDARY}");
    let with = text.replacen(&first, &format!("\r\n\r\n{note}\r\n\r\n--{BOUNDARY}"), 1);
    assert_ne!(with, text, "the note is in the archive");
    with.into_bytes()
}

#[test]
fn an_unopened_multipart_and_its_root_part_count_as_one_part() {
    // The multipart that was not opened (the fourth level) has its own address; it stands
    // for its first part, the multipart of the fifth level, whose names are inside it too. A
    // page that names it and that first part names one part; it and a picture of the fifth
    // level, two.
    let deep = |page: &str| {
        deep_archive(
            "Content-Type: image/png\r\nContent-ID: <a@x>\r\n\r\nPNG\r\n",
            page,
        )
        .replacen(
            "boundary=\"b4\"\r\n",
            "boundary=\"b4\"\r\nContent-Location: https://example.org/box\r\n",
            1,
        )
        .replacen(
            "boundary=\"b5\"\r\n",
            "boundary=\"b5\"\r\nContent-ID: <inner@x>\r\n",
            1,
        )
    };
    let said = |page: &str| {
        let losses = part_losses(&read(deep(page).as_bytes()));
        losses
            .iter()
            .find(|l| l.contains("nested deeper"))
            .unwrap_or_else(|| panic!("{losses:?}"))
            .clone()
    };
    let root = said("<p>T</p><img src=\"box\" alt=\"A\"><img src=\"cid:inner@x\" alt=\"B\">");
    assert!(
        root.starts_with("2 pictures name 1 part nested deeper"),
        "{root}"
    );
    let other = said("<p>T</p><img src=\"box\" alt=\"A\"><img src=\"cid:a@x\" alt=\"B\">");
    assert!(
        other.starts_with("2 pictures name 2 parts nested deeper"),
        "{other}"
    );
}

#[test]
fn pictures_in_one_unopened_multipart_name_and_count_each_part() {
    // Four pictures name four parts of one multipart nested too deep: by Content-ID and by
    // address, the second part by both. Each part counts once and each is named.
    let s = deep_archive(
        "Content-Type: image/png\r\nContent-ID: <c1@x>\r\n\r\nPNG\r\n--b5\r\n\
         Content-Type: image/png\r\nContent-ID: <c2@x>\r\n\
         Content-Location: https://example.org/w.png\r\n\r\nPNG\r\n--b5\r\n\
         Content-Type: image/png\r\nContent-ID: <n3@x>\r\n\r\nPNG\r\n--b5\r\n\
         Content-Type: image/png\r\nContent-Location: https://example.org/f.png\r\n\r\nPNG\r\n",
        "<p>T</p><img src=\"cid:c1@x\" alt=\"A\"><img src=\"w.png\" alt=\"B\">\
         <img src=\"cid:c2@x\" alt=\"C\"><img src=\"cid:n3@x\" alt=\"D\">\
         <img src=\"f.png\" alt=\"E\">",
    );
    let out = read(s.as_bytes());
    let losses = part_losses(&out);
    let loss = losses
        .iter()
        .find(|l| l.contains("nested deeper"))
        .unwrap_or_else(|| panic!("{losses:?}"));
    assert_eq!(
        loss,
        "5 pictures name 4 parts nested deeper than 4 levels in the archive (multiparts that \
         deep are not opened); they were not extracted, their alt text is kept: cid:c1@x, \
         https://example.org/w.png, cid:n3@x, https://example.org/f.png"
    );
}

#[test]
fn one_picture_of_one_part_is_said_in_the_singular() {
    let s = deep_archive(
        "Content-Type: image/png\r\nContent-ID: <p@x>\r\n\r\nPNG\r\n",
        "<p>T</p><img src=\"cid:p@x\" alt=\"A\">",
    );
    let losses = part_losses(&read(s.as_bytes()));
    assert!(
        losses.iter().any(|l| l
            == "1 picture names 1 part nested deeper than 4 levels in the archive \
                (multiparts that deep are not opened); it was not extracted, its alt text is \
                kept: cid:p@x"),
        "{losses:?}"
    );
}

#[test]
fn a_unicode_host_finds_the_part_saved_under_its_punycode_host() {
    // The page writes the host as people read it; the saving tool stored the part under the
    // ASCII form a browser serialises. Absolute and relative references both find it.
    let root = "<p>T</p><img src=3D\"https://b=C3=BCcher.example/a.png\" alt=3D\"Abs\">\
<img src=3D\"b.png\" alt=3D\"Rel\">";
    let picture = |location: &str, w: u32| {
        part(
            &[
                "Content-Type: image/png",
                "Content-Transfer-Encoding: base64",
                &format!("Content-Location: {location}"),
            ],
            &base64(&png(w, 30)),
        )
    };
    let out = read(&archive(
        &[],
        &[
            part(
                &[
                    "Content-Type: text/html; charset=utf-8",
                    "Content-Transfer-Encoding: quoted-printable",
                    "Content-Location: https://m\u{fc}nchen.example/p/",
                ],
                root,
            ),
            picture("https://xn--bcher-kva.example/a.png", 41),
            picture("https://xn--mnchen-3ya.example/p/b.png", 42),
        ],
    ));
    assert_eq!(out.document.assets.len(), 2, "{:?}", loss_texts(&out));
    let mhtml = page(&out).mhtml.clone().expect("the archive facts");
    assert_eq!(mhtml.unused_parts, 0);
}

#[test]
fn the_caller_names_what_holds_the_parts() {
    // A mail is no archive: the losses about its parts and a frame's listed entry use the
    // noun the caller gives.
    let s = deep_archive(
        "Content-Type: image/png\r\nContent-ID: <p@x>\r\n\r\nPNG\r\n--b5\r\n\
         Content-Type: text/css\r\nContent-ID: <s@x>\r\n\r\np{}\r\n--b5\r\n\
         Content-Type: text/html\r\nContent-ID: <f@x>\r\n\r\n<p>F</p>\r\n",
        "",
    );
    let msg = message(s.as_bytes(), &mimeparts::Caps::default());
    let page = b"<p>T</p><img src=\"cid:p@x\" alt=\"A\"><link rel=\"stylesheet\" href=\"cid:s@x\">\
<iframe src=\"https://example.org/frame.html\"></iframe>";
    let resolver = MimeResolver { message: &msg };
    // A frame part of another message, listed and never read.
    let framed = archive(
        &[],
        &[
            part(&["Content-Type: text/html"], "<p>T</p>"),
            part(
                &[
                    "Content-Type: text/html",
                    "Content-Location: https://example.org/frame.html",
                ],
                "<p>F</p>",
            ),
        ],
    );
    let framed = message(&framed, &mimeparts::Caps::default());
    let frame_parts = MimeResolver { message: &framed };
    let caps = htmlparts::Caps::default();
    let budget = Budget::new(Limits::default());
    for noun in ["mail", "archive"] {
        let input = BodyInput {
            bytes: page,
            name: "",
            transport_charset: None,
            declared_mime: Some("text/html"),
            base: Some("https://example.org/"),
            resolver: Some(&resolver),
            container: noun,
            anchor_prefix: "",
            asset_prefix: "",
            loss_prefix: "",
            chrome: Chrome::Off,
            extract_assets: false,
            caps: &caps,
        };
        let body = read_body(&input, &mut BodyState::default(), &budget);
        let said: Vec<&str> = body
            .losses
            .iter()
            .map(|l| l.what.as_str())
            .filter(|w| w.contains("nested deeper"))
            .collect();
        assert_eq!(said.len(), 2, "{:?}", body.losses);
        for w in &said {
            assert!(w.contains(&format!("levels in the {noun} (")), "{w}");
        }
        let other = if noun == "mail" { "archive" } else { "mail" };
        assert!(!said.iter().any(|w| w.contains(other)), "{said:?}");
        let input = BodyInput {
            resolver: Some(&frame_parts),
            ..input
        };
        let body = read_body(&input, &mut BodyState::default(), &budget);
        let frame = body
            .embedded
            .iter()
            .find(|e| e.kind == "iframe")
            .expect("the frame is listed");
        let detail = frame.detail.as_deref().unwrap_or("");
        assert!(
            detail.contains(&format!("{noun} part, not read")),
            "{frame:?}"
        );
    }
}
