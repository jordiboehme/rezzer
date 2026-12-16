// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The HTML reader end to end: the document it builds, the pipeline around it, its work bound.

use std::sync::Arc;

use rezzer_limits::{Budget, Limits};
use rezzer_model::{
    Block, Bytes, Completeness, Confidence, Detection, Document, FormatId, LossReason, ReadOptions,
    ReadOutcome, Reader, Registry, Severity, Source, plain_text,
};
use rezzer_pipeline::{Config, NO_READER_TEXT, OutputKind, Pipeline, Request};
use rezzer_read_html::HtmlReader;

fn source(name: &str, mime: Option<&str>, bytes: &[u8]) -> Source {
    Source {
        path: None,
        name: name.into(),
        mime: mime.map(str::to_string),
        bytes: Bytes::Owned(Arc::new(bytes.to_vec())),
        sha256: "00".repeat(32),
        size: bytes.len() as u64,
        format: FormatId::Html,
        detection: Detection {
            confidence: Confidence::Likely,
            evidence: "html".into(),
        },
        modified: None,
        created: None,
        downloaded_from: None,
        file_tags: Vec::new(),
    }
}

fn read_limits(name: &str, bytes: &[u8], limits: Limits) -> ReadOutcome {
    HtmlReader.read(
        &source(name, None, bytes),
        &ReadOptions::default(),
        &Budget::new(limits),
    )
}

fn read(bytes: &[u8]) -> ReadOutcome {
    read_limits("page.html", bytes, Limits::default())
}

fn pipeline() -> Pipeline {
    let mut registry = Registry::new();
    registry.register(Box::new(HtmlReader));
    let config = Config {
        cache: false,
        ..Config::default()
    };
    Pipeline::new(config, registry)
}

/// The text of every heading and paragraph in output order, sections included.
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

#[test]
fn identity() {
    assert_eq!(HtmlReader.id(), "html");
    assert_eq!(HtmlReader.formats(), &[FormatId::Html, FormatId::Mhtml]);
}

#[test]
fn reads_a_small_page_end_to_end() {
    let page = b"<!DOCTYPE html>\n<html lang=\"de\"><head><meta charset=\"utf-8\">\
<title>  Field\n   notes </title></head><body>\
<nav><a href=\"/\">Home</a></nav>\
<main><h1>Notes</h1><p>Hello <b>world</b>.</p></main></body></html>";
    let out = read(page);
    assert_eq!(
        out.completeness,
        Completeness::Complete,
        "{:?}",
        out.document.losses
    );
    let doc = &out.document;
    assert_eq!(doc.properties.title.as_deref(), Some("Field notes"));
    assert_eq!(doc.properties.title_from, None);
    assert_eq!(doc.properties.language.as_deref(), Some("de"));
    assert_eq!(doc.source.encoding.as_deref(), Some("UTF-8"));
    let reader = doc.source.reader.as_ref().expect("the reader is named");
    assert_eq!(reader.id, "html");
    let page = doc.facets.page.as_ref().expect("the page facet");
    assert_eq!(page.parser, "html");
    assert_eq!(page.encoding_from, "meta");
    let texts = body_texts(doc);
    assert_eq!(texts[..2], ["Notes", "Hello world."], "{texts:?}");
    // The navigation follows the main content.
    assert!(texts.iter().any(|t| t == "Home"), "{texts:?}");
    assert!(
        doc.losses.iter().all(|l| l.severity != Severity::Error),
        "{:?}",
        doc.losses
    );
}

#[test]
fn the_title_falls_back_to_the_first_heading_of_the_main_content() {
    let moved = read(
        b"<html><body><nav><h1>Menu</h1><a href=\"/\">Home</a></nav>\
<main><p>Intro</p><h1> Real\n title </h1></main></body></html>",
    );
    let p = &moved.document.properties;
    assert_eq!(p.title.as_deref(), Some("Real title"));
    assert_eq!(p.title_from.as_deref(), Some("first heading"));

    // No main region: nothing moves, the navigation is wrapped where it stands and is still
    // no main content.
    let in_place = read(
        b"<html><body><nav><h1>Menu</h1><a href=\"/\">Home</a></nav>\
<h1>Real</h1><p>Text</p></body></html>",
    );
    let p = &in_place.document.properties;
    assert_eq!(p.title.as_deref(), Some("Real"));
    assert_eq!(p.title_from.as_deref(), Some("first heading"));

    // An empty title element states no title; a level 2 heading is no title either.
    let none = read(b"<html><head><title> </title></head><body><h2>Sub</h2></body></html>");
    assert_eq!(none.document.properties.title, None);
    assert_eq!(none.document.properties.title_from, None);
}

#[test]
fn a_title_over_the_text_limit_is_left_out_with_a_loss() {
    let limits = Limits {
        max_text_bytes: 64,
        ..Limits::default()
    };
    let long = format!(
        "<html><head><title>{}</title></head><body><h1>Short</h1></body></html>",
        "t".repeat(65)
    );
    let out = read_limits("page.html", long.as_bytes(), limits.clone());
    assert_eq!(out.document.properties.title.as_deref(), Some("Short"));
    assert_eq!(
        out.document.properties.title_from.as_deref(),
        Some("first heading")
    );
    let loss = out
        .document
        .losses
        .iter()
        .find(|l| l.location == "head")
        .expect("a loss for the title");
    assert_eq!(loss.why, LossReason::Limit);
    assert_eq!(loss.severity, Severity::Info);
    assert!(loss.what.contains("65 bytes"), "{}", loss.what);

    // At the limit the title is kept.
    let fits = format!(
        "<html><head><title>{}</title></head><body></body></html>",
        "t".repeat(64)
    );
    let out = read_limits("page.html", fits.as_bytes(), limits);
    assert_eq!(out.document.properties.title, Some("t".repeat(64)));
    assert!(out.document.losses.iter().all(|l| l.location != "head"));
}

#[test]
fn the_language_follows_the_parser() {
    let xhtml = "<html xmlns=\"http://www.w3.org/1999/xhtml\" xml:lang=\"fr\" lang=\"de\">\
<head><title>T</title></head><body><p>x</p></body></html>";
    // Parsed as XML: `xml:lang` on the root wins.
    let xml = read(format!("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n{xhtml}").as_bytes());
    assert_eq!(xml.document.facets.page.as_ref().unwrap().parser, "xml");
    assert_eq!(xml.document.properties.language.as_deref(), Some("fr"));
    // Parsed as HTML: `xml:lang` means nothing there, `lang` counts.
    let html = read(xhtml.as_bytes());
    assert_eq!(html.document.facets.page.as_ref().unwrap().parser, "html");
    assert_eq!(html.document.properties.language.as_deref(), Some("de"));
    // Neither: the first tag of the first `Content-Language`.
    let meta = read(
        b"<html><head><meta http-equiv=\"content-language\" content=\" nl , en\">\
<meta http-equiv=\"Content-Language\" content=\"it\"></head><body><p>x</p></body></html>",
    );
    assert_eq!(meta.document.properties.language.as_deref(), Some("nl"));
    // An empty `lang` gives no language; the meta then counts.
    let empty = read(
        b"<html lang=\" \"><head><meta http-equiv=\"Content-Language\" content=\"sv\"></head>\
<body><p>x</p></body></html>",
    );
    assert_eq!(empty.document.properties.language.as_deref(), Some("sv"));
    let none = read(b"<p>x</p>");
    assert_eq!(none.document.properties.language, None);
}

#[test]
fn transport_charset_beats_meta_through_the_pipeline() {
    // "Nihongo no memo" in Shift_JIS, on a page whose meta claims windows-1252.
    let mut page =
        b"<html><head><meta charset=\"windows-1252\"><title>m</title></head><body><p>".to_vec();
    page.extend_from_slice(b"\x93\xfa\x96{\x8c\xea\x82\xcc\x83\x81\x83\x82");
    page.extend_from_slice(b"</p></body></html>");
    let out = pipeline().run_bytes(
        "page.html",
        page,
        Some("text/html;charset=shift_jis"),
        &Request::default(),
    );
    let doc = out.document.expect("a document");
    assert_eq!(doc.source.format, FormatId::Html);
    assert_eq!(doc.source.encoding.as_deref(), Some("Shift_JIS"));
    let page = doc.facets.page.as_ref().expect("the page facet");
    assert_eq!(page.encoding_from, "transport");
    assert!(
        body_texts(&doc).iter().any(|t| t == "日本語のメモ"),
        "{:?}",
        body_texts(&doc)
    );
    assert!(out.markdown_pages.concat().contains("日本語のメモ"));
}

/// A page with a little of everything the reader maps.
const RICH: &str = "<!DOCTYPE html><html lang=\"en\"><head><title>Rich page</title>\
<meta name=\"description\" content=\"d\"><style>.x{display:none}</style></head><body>\
<header><a href=\"/\">Site</a></header><nav><ul><li><a href=\"/a\">A</a></li>\
<li><a href=\"/b\">B</a></li></ul></nav><main><h1 id=\"top\">Rich</h1>\
<p>Text with <a href=\"#s2\">a link</a>, <em>stress</em> and <code>code</code>.</p>\
<h2 id=\"s2\">Second</h2><table><tr><th>K</th><th>V</th></tr><tr><td>a</td><td>1</td></tr>\
</table><ol><li>one</li><li>two</li></ol><blockquote cite=\"https://example.org/q\">quoted\
</blockquote><p class=\"x\">hidden</p>\
<img alt=\"dot\" src=\"data:image/gif;base64,R0lGODlhAQABAAAAACw=\">\
<script>var secret = 1;</script></main><footer>Footer text</footer></body></html>";

#[test]
fn read_twice_is_byte_equal() {
    let req = Request {
        output: OutputKind::Json,
        ..Request::default()
    };
    let run = || {
        let out = pipeline().run_bytes("page.html", RICH.as_bytes().to_vec(), None, &req);
        let strip = |s: &str| {
            s.lines()
                .filter(|l| !l.starts_with("generated:") && !l.contains("\"generated"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        (
            strip(out.json.as_deref().expect("the model JSON")),
            strip(&out.markdown_pages.concat()),
        )
    };
    let (json_a, md_a) = run();
    let (json_b, md_b) = run();
    assert!(md_a.contains("Rich"), "{md_a}");
    assert!(json_a.contains("\"html\""), "{json_a}");
    assert_eq!(json_a, json_b);
    assert_eq!(md_a, md_b);
}

#[test]
fn chunk_size_does_not_change_the_model() {
    // Several KiB with multi-byte characters and tags across every 1 KiB boundary.
    let mut page = String::from("<html><head><title>Grüße</title></head><body><main>");
    for i in 0..120 {
        page.push_str(&format!(
            "<h2>Teil {i} - ü</h2><p>Straße {i}: <a href=\"#t{i}\">Verweis</a> \
             <b>fett</b> 日本語 <i>kursiv</i></p><ul><li>eins</li><li>zwei {i}</li></ul>"
        ));
    }
    page.push_str("</main></body></html>");
    assert!(page.len() > 16 * 1024);
    let src = source("page.html", None, page.as_bytes());
    let caps = htmlparts::Caps::default();
    let small = htmlparts::Caps {
        chunk_bytes: 1024,
        ..htmlparts::Caps::default()
    };
    let budget = || Budget::new(Limits::default());
    let a = rezzer_read_html::read_with_caps(&src, &ReadOptions::default(), &budget(), &caps);
    let b = rezzer_read_html::read_with_caps(&src, &ReadOptions::default(), &budget(), &small);
    assert_eq!(
        a.completeness,
        Completeness::Complete,
        "{:?}",
        a.document.losses
    );
    assert!(body_texts(&a.document).iter().any(|t| t == "Teil 119 - ü"));
    assert_eq!(
        serde_json::to_string(&a.document).unwrap(),
        serde_json::to_string(&b.document).unwrap()
    );
    assert_eq!(a.completeness, b.completeness);
}

/// The work steps of the three HTML crates on this thread so far.
fn steps() -> u64 {
    htmlparts::work_steps().expect("tests run with debug assertions")
        + rezzer_html::work_steps().expect("tests run with debug assertions")
        + rezzer_read_html::work_steps().expect("tests run with debug assertions")
}

#[test]
fn counted_work_is_linear_on_a_large_page() {
    // With a level 1 heading at the start of the main content and without one: the title
    // fallback scans the blocks for the first heading, and without one it scans them all,
    // so it must do so once and not once per block.
    for h1 in ["<h1>Big</h1>", ""] {
        let page = |n: usize| {
            let mut p = format!(
                "<html><head><title>Big</title></head><body><nav><a href=\"/\">Home</a></nav>\
                 <main>{h1}"
            );
            for i in 0..n {
                p.push_str(&format!(
                    "<section id=\"s{i}\"><h2>Part {i}</h2><p>Text {i} with <a href=\"#s{i}\">a \
                     link</a> and <em>stress</em>.</p><table><tr><th>K</th><th>V</th></tr>\
                     <tr><td>k{i}</td><td>{i}</td></tr></table><ul><li>one</li><li>two</li></ul>\
                     </section>"
                ));
            }
            p.push_str("</main></body></html>");
            p
        };
        let work = |n: usize| {
            let bytes = page(n);
            let before = steps();
            let out = read(bytes.as_bytes());
            let spent = steps() - before;
            assert_eq!(
                out.completeness,
                Completeness::Complete,
                "{:?}",
                out.document.losses
            );
            assert!(
                body_texts(&out.document)
                    .iter()
                    .any(|t| *t == format!("Part {}", n - 1)),
                "the last part is read"
            );
            spent
        };
        let one = work(300);
        let four = work(1200);
        assert!(one > 0, "the read counts its work");
        let ratio = four as f64 / one as f64;
        eprintln!("{h1:?}: 1x {one} steps, 4x {four} steps: ratio {ratio:.2}");
        assert!(
            ratio < 4.5,
            "{h1:?}: 1x {one} steps, 4x {four} steps: ratio {ratio}"
        );
    }
}

#[test]
fn mhtml_is_read() {
    let mhtml = b"From: <Saved by Blink>\n\
Snapshot-Content-Location: https://example.org/notes/\n\
Subject: Field notes\n\
MIME-Version: 1.0\n\
Content-Type: multipart/related;\n\
\ttype=\"text/html\";\n\
\tboundary=\"----MultipartBoundary--Xq3Lk9----\"\n\
\n\
------MultipartBoundary--Xq3Lk9----\n\
Content-Type: text/html\n\
\n\
<html><body><h1>Field notes</h1></body></html>\n\
------MultipartBoundary--Xq3Lk9------\n";
    let out = pipeline().run_bytes("page.mhtml", mhtml.to_vec(), None, &Request::default());
    assert_eq!(
        out.completeness,
        Completeness::Complete,
        "{:?}",
        out.message
    );
    let doc = out.document.expect("a document");
    assert_eq!(doc.source.format, FormatId::Mhtml);
    assert_eq!(body_texts(&doc), ["Field notes"]);
    assert!(!body_texts(&doc).iter().any(|t| t == NO_READER_TEXT));
    let page = doc.facets.page.as_ref().expect("the page facet");
    assert_eq!(page.mhtml.as_ref().map(|m| m.parts), Some(1));
    assert_eq!(
        page.source_url.as_ref().map(|s| s.url.as_str()),
        Some("https://example.org/notes/")
    );
}

#[test]
fn a_title_outside_head_is_no_title() {
    let out =
        read(b"<html><head></head><body><div><title>Raw</title></div><h1>Real</h1></body></html>");
    assert_eq!(out.document.properties.title.as_deref(), Some("Real"));
    assert_eq!(
        out.document.properties.title_from.as_deref(),
        Some("first heading")
    );
}

/// The `description` line of the frontmatter of a read.
fn description(html: &str) -> String {
    let out = pipeline().run_bytes(
        "page.html",
        html.as_bytes().to_vec(),
        None,
        &Request::default(),
    );
    let md = out.markdown_pages.concat();
    md.lines()
        .find_map(|l| l.strip_prefix("description: "))
        .expect("a description")
        .to_string()
}

#[test]
fn the_description_counts_the_main_content_not_the_moved_chrome() {
    // The chrome is the only part of the overview, and it has more paragraphs than the main
    // content: the size counts the main content's two paragraphs.
    let chrome: String = (0..9).map(|i| format!("<p>Menu {i}</p>")).collect();
    let page = format!(
        "<!DOCTYPE html><html><head><title>T</title></head><body><nav>{chrome}</nav>\
         <main><h1>Topic</h1><p>One</p><p>Two</p></main></body></html>"
    );
    let d = description(&page);
    assert!(d.starts_with("\"HTML, 2 paragraphs, "), "{d}");
    // Without a main region the chrome is wrapped where it stands and nothing moves: the one
    // part's size is used as before.
    let page = format!(
        "<!DOCTYPE html><html><head><title>T</title></head><body><nav>{chrome}</nav></body></html>"
    );
    let d = description(&page);
    assert!(d.starts_with("\"HTML, 9 paragraphs, "), "{d}");
}

#[test]
fn the_description_says_when_no_main_content_is_left() {
    // A main region that shows only a table: no paragraph of its own, so the chrome's are
    // not counted in its place.
    let page = "<!DOCTYPE html><html><head><title>T</title></head><body>\
        <nav><p>Menu 1</p><p>Menu 2</p></nav><main><table><tr><th>K</th></tr>\
        <tr><td>1</td></tr></table></main></body></html>";
    let d = description(page);
    assert!(
        d.starts_with("\"HTML, no paragraphs in the main content, "),
        "{d}"
    );
}

#[test]
fn an_mhtml_file_with_binary_parts_reads_as_mhtml_through_the_pipeline() {
    // The second part holds raw bytes (`binary`): the file fails the text check, but its
    // MIME header names a saved page.
    let noise: Vec<u8> = (0..16 * 1024u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect();
    let mut bytes = b"From: <Saved by Blink>\r\n\
Snapshot-Content-Location: https://example.org/notes/\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/related; type=\"text/html\"; boundary=\"----B--1\"\r\n\
\r\n\
------B--1\r\n\
Content-Type: text/html\r\n\
Content-Location: https://example.org/notes/\r\n\
\r\n\
<html><body><p>The tide was low at noon.</p></body></html>\r\n\
------B--1\r\n\
Content-Type: application/octet-stream\r\n\
Content-Transfer-Encoding: binary\r\n\
Content-Location: https://example.org/notes/data.bin\r\n\
\r\n"
        .to_vec();
    bytes.extend_from_slice(&noise);
    bytes.extend_from_slice(b"\r\n------B--1--\r\n");
    let out = pipeline().run_bytes("notes.mhtml", bytes, None, &Request::default());
    let doc = out.document.expect("a document");
    assert_eq!(doc.source.format, FormatId::Mhtml);
    assert_eq!(
        out.completeness,
        rezzer_model::Completeness::Complete,
        "{:?}",
        doc.losses
    );
    assert!(
        body_texts(&doc)
            .iter()
            .any(|t| t == "The tide was low at noon.")
    );
    let mhtml = doc.facets.page.as_ref().unwrap().mhtml.as_ref().unwrap();
    assert_eq!((mhtml.parts, mhtml.unused_parts), (2, 1));
}
