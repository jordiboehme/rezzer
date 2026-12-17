// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Vision and a mail's PDF attachment: an inline read reaches the attachment's parts under the
//! attachment's ID prefix and reads them as a conversion with an output folder does, where the
//! attachment is a document of its own. The engine is the scripted fake; the PDF reader is a
//! stand-in that gives one scanned page.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use pagevision::model::{ALL_FILES, ModelFiles};
use pagevision::{BBox, Content};
use rezzer_limits::Budget;
use rezzer_mail::{convert_file, read_inline};
use rezzer_model::{
    Anchor, Asset, Block, Completeness, Document, FormatId, Png, ReadOptions, ReadOutcome, Reader,
    Registry, SectionKind, Source, TargetKind, VisionSelection, VisionTarget, source_info,
};
use rezzer_pipeline::{Config, Pipeline, Request};
use rezzer_vision::{
    FakeAnswer, FakeEngine, VisionClock, VisionConfig, VisionEngine, VisionError, VisionService,
    write_marker,
};

/// What the fake model reads on the scanned page.
const READING: &str = "Library plans for the town";

/// A white page picture.
fn png() -> Png {
    let img = image::RgbImage::from_pixel(200, 280, image::Rgb([255, 255, 255]));
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    Png(out.into())
}

/// Reads any PDF as one scanned page: the page picture `page-1` at `p1:m1` and, when the read
/// asks for vision, its target.
struct ScanPdf;

impl Reader for ScanPdf {
    fn id(&self) -> &'static str {
        "scan-pdf"
    }
    fn version(&self) -> &'static str {
        "1.0.0"
    }
    fn formats(&self) -> &'static [FormatId] {
        &[FormatId::Pdf]
    }
    fn read(&self, src: &Source, opts: &ReadOptions, _budget: &Budget) -> ReadOutcome {
        let mut doc = Document::new(source_info(src));
        doc.assets.push(Asset {
            id: "page-1".to_string(),
            path: None,
            sha256: "0".repeat(64),
            mime: "image/png".to_string(),
            caption: None,
            alt: None,
            needs_vision: true,
            codes: Vec::new(),
            code_unread: false,
            shows: None,
            vision_note: None,
        });
        doc.body.push(Block::Section {
            kind: SectionKind::Page,
            title: None,
            anchor: Some(Anchor("p1".to_string())),
            blocks: vec![Block::Media {
                asset: "page-1".to_string(),
                alt: None,
                anchor: Some(Anchor("p1:m1".to_string())),
            }],
        });
        let targets = match opts.vision {
            Some(_) => vec![VisionTarget {
                id: "page-1".to_string(),
                part: "page-1".to_string(),
                page: 1,
                kind: TargetKind::ScanPage,
                render: png(),
                bbox_px: None,
                needs_vision: true,
                skip: None,
                after: Some(Anchor("p1:m1".to_string())),
                scope: None,
            }],
            None => Vec::new(),
        };
        ReadOutcome {
            blobs: Vec::new(),
            targets,
            document: doc,
            completeness: Completeness::Complete,
        }
    }
}

fn loader(_: &ModelFiles, _: &VisionConfig) -> Result<Box<dyn VisionEngine>, VisionError> {
    let block = |content| pagevision::Block {
        bbox: BBox {
            x0: 0,
            y0: 0,
            x1: 1000,
            y1: 1000,
        },
        certainty: 0.9,
        content,
        markdown: "x".to_string(),
    };
    let answer = || {
        FakeAnswer::Blocks(vec![block(Content::Paragraph {
            text: READING.to_string(),
        })])
    };
    Ok(Box::new(FakeEngine::new(vec![answer(), answer()])))
}

/// A pipeline with the mail reader, the stand-in PDF reader and an installed fake model.
fn pipeline(models: &Path) -> Pipeline {
    for f in ALL_FILES {
        std::fs::write(models.join(f.local), f.local).unwrap();
    }
    write_marker(models).unwrap();
    let mut registry = Registry::new();
    registry.register(Box::new(rezzer_read_text::TextReader));
    registry.register(Box::new(rezzer_read_mail::MailReader));
    registry.register(Box::new(ScanPdf));
    let config = Config {
        cache: false,
        ..Config::default()
    };
    let cfg = VisionConfig {
        model_dir: Some(models.to_path_buf()),
        ..VisionConfig::default()
    };
    let service =
        VisionService::new(Some(loader), cfg, VisionClock::manual().0).with_memory_probe(|| None);
    Pipeline::new(config, registry).with_vision(Arc::new(service))
}

fn request(vision: VisionSelection) -> Request {
    Request {
        generated_at: Some("2026-12-07T10:00:00Z".to_string()),
        vision: Some(vision),
        ..Request::default()
    }
}

/// Base64 of `bytes`, in lines of 76 characters with CRLF ends.
fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ABC[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    let mut lines = String::new();
    for line in out.as_bytes().chunks(76) {
        lines.push_str(std::str::from_utf8(line).unwrap());
        lines.push_str("\r\n");
    }
    lines
}

const PDF: &[u8] =
    b"%PDF-1.4\n1 0 obj << /Type /Catalog >> endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n";

/// A PDF attachment part `name` in the boundary `b`; the name is in the bytes as a comment,
/// so two parts are two files (the mail lists the same bytes once).
fn pdf_part(name: &str) -> String {
    let mut pdf = PDF.to_vec();
    pdf.extend_from_slice(format!("% {name}\n").as_bytes());
    format!(
        "--b\r\n\
         Content-Type: application/pdf; name=\"{name}\"\r\n\
         Content-Disposition: attachment; filename=\"{name}\"\r\n\
         Content-Transfer-Encoding: base64\r\n\
         \r\n\
         {}",
        base64(&pdf)
    )
}

/// A mail `id` with a text body and the parts `parts` in the boundary `b`.
fn mail_of(id: &str, parts: &str) -> String {
    format!(
        "From: Anne <anne@example.org>\r\n\
         To: Bert <bert@example.org>\r\n\
         Subject: The scans\r\n\
         Date: Mon, 07 Dec 2026 09:30:00 +0100\r\n\
         Message-ID: <{id}>\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"b\"\r\n\
         \r\n\
         --b\r\n\
         Content-Type: text/plain\r\n\
         \r\n\
         The scans are attached.\r\n\
         {parts}\
         --b--\r\n"
    )
}

/// The texts of the blocks under the section titled `title`, at any depth.
fn section_text(blocks: &[Block], title: &str) -> Option<String> {
    for b in blocks {
        if let Block::Section {
            title: Some(t),
            blocks,
            ..
        } = b
            && t == title
        {
            return Some(format!("{blocks:?}"));
        }
        if let Block::Section { blocks, .. } = b
            && let Some(found) = section_text(blocks, title)
        {
            return Some(found);
        }
    }
    None
}

/// A mail with a text body and `scan.pdf` attached.
fn mail_with_scan(dir: &Path) -> PathBuf {
    let pdf = PDF;
    let text = format!(
        "From: Anne <anne@example.org>\r\n\
         To: Bert <bert@example.org>\r\n\
         Subject: The scan\r\n\
         Date: Mon, 07 Dec 2026 09:30:00 +0100\r\n\
         Message-ID: <scan@example.org>\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"b\"\r\n\
         \r\n\
         --b\r\n\
         Content-Type: text/plain\r\n\
         \r\n\
         The scan is attached.\r\n\
         --b\r\n\
         Content-Type: application/pdf; name=\"scan.pdf\"\r\n\
         Content-Disposition: attachment; filename=\"scan.pdf\"\r\n\
         Content-Transfer-Encoding: base64\r\n\
         \r\n\
         {}\
         --b--\r\n",
        base64(pdf)
    );
    let path = dir.join("scan.eml");
    std::fs::write(&path, text).unwrap();
    path
}

/// The Markdown of every attachment file a conversion wrote.
fn attachment_markdown(out: &Path) -> String {
    let mut text = String::new();
    for entry in std::fs::read_dir(out.join("attachment")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "md") {
            text.push_str(&std::fs::read_to_string(path).unwrap());
        }
    }
    text
}

/// An inline read with `vision` gives the reading of the attached scan, as a conversion does.
fn inline_reads_the_scan(vision: VisionSelection) {
    let dir = tempfile::tempdir().unwrap();
    let models = tempfile::tempdir().unwrap();
    let path = mail_with_scan(dir.path());

    let inline = read_inline(
        &pipeline(models.path()),
        &path,
        &request(vision.clone()),
        true,
    );
    let doc = inline.document.as_ref().expect("a document");
    let facts = doc.vision.as_ref().expect("a vision run");
    assert_eq!(facts.read, ["att1-page-1"], "{:?}", doc.losses);
    assert!(
        doc.assets
            .iter()
            .any(|a| a.id == "att1-page-1" && !a.needs_vision),
        "{:?}",
        doc.assets
    );
    let markdown = inline.markdown_pages.concat();
    assert!(markdown.contains(READING), "{markdown}");
    assert!(
        !doc.losses
            .iter()
            .any(|l| l.what.contains("no part of the file has")),
        "{:?}",
        doc.losses
    );

    // The same mail converted: the attachment is a document of its own with the same reading.
    let out = tempfile::tempdir().unwrap();
    let converted = request(match vision {
        VisionSelection::Ids(_) => VisionSelection::Ids(vec!["page-1".to_string()]),
        other => other,
    });
    convert_file(&pipeline(models.path()), &path, &converted, out.path()).unwrap();
    let written = attachment_markdown(out.path());
    assert!(written.contains(READING), "{written}");
}

#[test]
fn an_inline_read_with_needs_reads_an_attached_scan() {
    inline_reads_the_scan(VisionSelection::Needs);
}

#[test]
fn an_inline_read_reads_an_attached_scan_by_its_prefixed_id() {
    inline_reads_the_scan(VisionSelection::Ids(vec!["att1-page-1".to_string()]));
}

#[test]
fn two_attached_scans_each_get_their_own_reading() {
    let dir = tempfile::tempdir().unwrap();
    let models = tempfile::tempdir().unwrap();
    let parts = format!("{}{}", pdf_part("a.pdf"), pdf_part("b.pdf"));
    let path = dir.path().join("two.eml");
    std::fs::write(&path, mail_of("two@example.org", &parts)).unwrap();
    let inline = read_inline(
        &pipeline(models.path()),
        &path,
        &request(VisionSelection::Needs),
        true,
    );
    let doc = inline.document.as_ref().expect("a document");
    let facts = doc.vision.as_ref().expect("a vision run");
    assert_eq!(
        facts.read,
        ["att1-page-1", "att2-page-1"],
        "{:?}",
        doc.losses
    );
    // Each reading stands in its own attachment's page, after that attachment's picture.
    for title in ["Attachment: a.pdf", "Attachment: b.pdf"] {
        let text = section_text(&doc.body, title).unwrap_or_else(|| panic!("{title}"));
        assert_eq!(text.matches(READING).count(), 1, "{title}: {text}");
    }
    let marks: Vec<&str> = facts.marks.iter().map(|m| m.anchor.0.as_str()).collect();
    assert_eq!(marks, ["att1-p1:v1", "att2-p1:v1"]);
}

#[test]
fn a_scan_in_a_forwarded_mail_is_read_by_its_chained_id() {
    let dir = tempfile::tempdir().unwrap();
    let models = tempfile::tempdir().unwrap();
    let inner = mail_of("inner@example.org", &pdf_part("scan.pdf"));
    let outer = format!(
        "From: Bert <bert@example.org>\r\n\
         To: Anne <anne@example.org>\r\n\
         Subject: Fwd: the scans\r\n\
         Date: Tue, 08 Dec 2026 09:30:00 +0100\r\n\
         Message-ID: <outer@example.org>\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"f\"\r\n\
         \r\n\
         --f\r\n\
         Content-Type: text/plain\r\n\
         \r\n\
         See the forwarded mail.\r\n\
         --f\r\n\
         Content-Type: message/rfc822\r\n\
         \r\n\
         {inner}\r\n\
         --f--\r\n"
    );
    let path = dir.path().join("fwd.eml");
    std::fs::write(&path, outer).unwrap();
    let ids = VisionSelection::Ids(vec!["att1-att2-page-1".to_string()]);
    let inline = read_inline(&pipeline(models.path()), &path, &request(ids), true);
    let doc = inline.document.as_ref().expect("a document");
    let facts = doc.vision.as_ref().expect("a vision run");
    assert_eq!(facts.read, ["att1-att2-page-1"], "{:?}", doc.losses);
    assert!(inline.markdown_pages.concat().contains(READING));
    // An ID under no part of the mail is said to name nothing; the attachment is not read.
    let ids = VisionSelection::Ids(vec!["att9-page-1".to_string()]);
    let inline = read_inline(&pipeline(models.path()), &path, &request(ids), true);
    let doc = inline.document.as_ref().expect("a document");
    assert!(doc.vision.as_ref().unwrap().read.is_empty());
    assert!(
        doc.losses
            .iter()
            .any(|l| l.what == "no part of the file has the vision ID att9-page-1"),
        "{:?}",
        doc.losses
    );
}

/// Every anchor of a document's body, in order: blocks, table cells and anchor marks.
fn anchors(blocks: &[Block], out: &mut Vec<String>) {
    for b in blocks {
        let json = serde_json::to_value(b).unwrap();
        collect(&json, out);
    }
}

fn collect(v: &serde_json::Value, out: &mut Vec<String>) {
    match v {
        serde_json::Value::Object(map) => {
            for (k, v) in map {
                match (k.as_str(), v) {
                    ("anchor", serde_json::Value::String(a)) => out.push(a.clone()),
                    _ => collect(v, out),
                }
            }
        }
        serde_json::Value::Array(items) => items.iter().for_each(|v| collect(v, out)),
        _ => {}
    }
}

#[test]
fn attachment_anchors_are_tagged_with_and_without_vision() {
    let dir = tempfile::tempdir().unwrap();
    let models = tempfile::tempdir().unwrap();
    let parts = format!("{}{}", pdf_part("a.pdf"), pdf_part("b.pdf"));
    let path = dir.path().join("two.eml");
    std::fs::write(&path, mail_of("anchors@example.org", &parts)).unwrap();
    let plain = Request {
        generated_at: Some("2026-12-07T10:00:00Z".to_string()),
        ..Request::default()
    };
    let without = read_inline(&pipeline(models.path()), &path, &plain, true);
    let mut seen = Vec::new();
    anchors(&without.document.as_ref().unwrap().body, &mut seen);
    assert!(seen.contains(&"att1-p1".to_string()), "{seen:?}");
    assert!(seen.contains(&"att2-p1:m1".to_string()), "{seen:?}");
    let mut unique = seen.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(
        unique.len(),
        seen.len(),
        "two parts share an anchor: {seen:?}"
    );

    // With vision the file's own anchors are the same; the readings add their own.
    let with = read_inline(
        &pipeline(models.path()),
        &path,
        &request(VisionSelection::Needs),
        true,
    );
    let mut read = Vec::new();
    anchors(&with.document.as_ref().unwrap().body, &mut read);
    let own: Vec<&String> = read.iter().filter(|a| !a.contains(":v")).collect();
    assert_eq!(own, seen.iter().collect::<Vec<_>>());
}
