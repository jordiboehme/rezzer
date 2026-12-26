// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Pages that need vision, rendered to PNG on request, and the fallback parser for files
//! the object layer cannot read.

use crate::common;
use std::io::Write;
use std::path::PathBuf;

use crate::common::{Builder, code128_bars, markdown, modules, needing};
use rezzer_limits::{Budget, Limits};
use rezzer_model::{
    Anchor, Asset, Block, Completeness, LossReason, ReadOptions, ReadOutcome, SectionKind,
    Severity, plain_text,
};
use sha2::{Digest, Sha256};

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

fn corpus(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../tests/corpus/pdf");
    std::fs::read(path.join(name)).expect("corpus file")
}

fn read_opts(bytes: &[u8], extract: bool, limits: Limits) -> ReadOutcome {
    let opts = ReadOptions {
        extract_assets: extract,
        ..ReadOptions::default()
    };
    common::read_in(bytes, &opts, &Budget::new(limits))
}

fn read(bytes: &[u8]) -> ReadOutcome {
    read_opts(bytes, false, Limits::default())
}

fn page(out: &ReadOutcome, n: u32) -> &[Block] {
    let want = Anchor(format!("p{n}"));
    out.document
        .body
        .iter()
        .find_map(|b| match b {
            Block::Section {
                kind: SectionKind::Page,
                anchor: Some(a),
                blocks,
                ..
            } if *a == want => Some(blocks.as_slice()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no section p{n} in {:#?}", out.document.body))
}

/// One line per paragraph or heading, and `[media <asset>]` for a picture.
fn lines(blocks: &[Block]) -> Vec<String> {
    let mut out = Vec::new();
    for b in blocks {
        match b {
            Block::Heading { inlines, .. } | Block::Paragraph { inlines, .. } => {
                out.push(plain_text(inlines))
            }
            Block::Media { asset, .. } => out.push(format!("[media {asset}]")),
            _ => {}
        }
    }
    out
}

fn asset<'a>(out: &'a ReadOutcome, id: &str) -> &'a Asset {
    out.document
        .assets
        .iter()
        .find(|a| a.id == id)
        .unwrap_or_else(|| panic!("no asset {id} in {:#?}", out.document.assets))
}

fn deflate(data: &[u8]) -> Vec<u8> {
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    z.write_all(data).expect("deflate");
    z.finish().expect("deflate")
}

/// A one-page file (`w` by `h` points) whose content is `content`, with Helvetica as `/F1`
/// and a gray image of `iw` by `ih` pixels as `/Im1` (its data, deflated, is `pixels`).
fn image_page(w: u32, h: u32, content: &str, iw: u32, ih: u32, pixels: &[u8]) -> Vec<u8> {
    image_page_bits(w, h, content, iw, ih, 8, pixels)
}

/// [`image_page`] with `bits` per pixel.
fn image_page_bits(
    w: u32,
    h: u32,
    content: &str,
    iw: u32,
    ih: u32,
    bits: u32,
    pixels: &[u8],
) -> Vec<u8> {
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let image = b.stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width {iw} /Height {ih} /ColorSpace /DeviceGray \
             /BitsPerComponent {bits} /Filter /FlateDecode"
        ),
        &deflate(pixels),
    );
    let c = b.stream("", content.as_bytes());
    let kid = b.add(format!(
        "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 {w} {h}] \
         /Resources << /Font << /F1 {font} 0 R >> /XObject << /Im1 {image} 0 R >> >> \
         /Contents {c} 0 R >>"
    ));
    b.set(
        tree,
        format!("<< /Type /Pages /Kids [{kid} 0 R] /Count 1 >>"),
    );
    b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
    b.finish(catalog)
}

/// An A4 page with a paragraph above a picture over half the page and one below it.
fn figure_page() -> Vec<u8> {
    let content = "BT /F1 12 Tf 72 780 Td (Above the picture.) Tj ET\n\
                   q 451 0 0 421 72 300 cm /Im1 Do Q\n\
                   BT /F1 12 Tf 72 200 Td (Below the picture.) Tj ET\n";
    image_page(595, 842, content, 40, 40, &[128u8; 1600])
}

/// The width and height a PNG states in its header.
fn png_size(png: &[u8]) -> (u32, u32) {
    let w = u32::from_be_bytes(png[16..20].try_into().unwrap());
    let h = u32::from_be_bytes(png[20..24].try_into().unwrap());
    (w, h)
}

#[test]
fn scanned_page_needs_vision() {
    let out = read(&corpus("scan-truman-letter-nara.pdf"));
    let a = asset(&out, "page-1");
    assert!(a.needs_vision);
    assert_eq!(a.mime, "image/png");
    assert!(
        a.alt
            .as_deref()
            .is_some_and(|t| t.contains("no text layer")),
        "{a:?}"
    );
    assert!(lines(page(&out, 1)).contains(&"[media page-1]".to_string()));
    // Nothing is rendered unless asked.
    assert!(out.blobs.is_empty());
}

#[test]
fn picture_page_has_media_block() {
    let out = read(&figure_page());
    assert_eq!(
        lines(page(&out, 1)),
        [
            "Page 1",
            "Above the picture.",
            "[media page-1]",
            "Below the picture."
        ]
    );
    let a = asset(&out, "page-1");
    assert_eq!(a.alt.as_deref(), Some("1 picture"));
    assert!(a.needs_vision);
    // The arXiv report has figures: some of its pages need a look. It is fetched, not kept.
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/corpus/pdf/arxiv-2408.09869-docling-report.pdf");
    if !path.exists() {
        eprintln!("skipped: {} is not fetched", path.display());
        return;
    }
    let arxiv = read(&std::fs::read(path).expect("corpus file"));
    assert!(
        arxiv
            .document
            .assets
            .iter()
            .any(|a| a.needs_vision && a.alt.as_deref().is_some_and(|t| t.contains("picture"))),
        "{:#?}",
        arxiv.document.assets
    );
}

#[test]
fn render_written_only_with_extract_assets() {
    let file = figure_page();
    let plain = read_opts(&file, false, Limits::default());
    assert!(plain.blobs.is_empty());
    assert!(asset(&plain, "page-1").sha256.is_empty());
    let out = read_opts(&file, true, Limits::default());
    let blob = out
        .blobs
        .iter()
        .find(|b| b.asset == "page-1")
        .expect("a rendered page");
    assert!(blob.bytes.starts_with(PNG_SIGNATURE));
    let (w, h) = png_size(&blob.bytes);
    // 144 dpi: twice the page size in points.
    assert_eq!((w, h), (1190, 1684));
    assert!(u64::from(w) * u64::from(h) <= 16_000_000);
    let sha: String = Sha256::digest(&blob.bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(asset(&out, "page-1").sha256, sha);
    assert_eq!(
        out.completeness,
        Completeness::Complete,
        "{:?}",
        out.document.losses
    );
}

#[test]
fn render_cap_gives_limit_loss() {
    // A picture of 20,000 by 20,000 pixels: 400,000,000 pixels, past the render cap. Its
    // data stays encoded, so the guard lets the page through.
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let image = b.stream(
        "/Type /XObject /Subtype /Image /Width 20000 /Height 20000 /ColorSpace /DeviceGray \
         /BitsPerComponent 8 /Filter /DCTDecode",
        b"not a jpeg",
    );
    let c = b.stream("", b"q 595 0 0 842 0 0 cm /Im1 Do Q\n");
    let kid = b.add(format!(
        "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] \
         /Resources << /XObject << /Im1 {image} 0 R >> >> /Contents {c} 0 R >>"
    ));
    b.set(
        tree,
        format!("<< /Type /Pages /Kids [{kid} 0 R] /Count 1 >>"),
    );
    b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
    let out = read_opts(&b.finish(catalog), true, Limits::default());
    assert!(asset(&out, "page-1").needs_vision);
    assert!(out.blobs.is_empty());
    let loss = out
        .document
        .losses
        .iter()
        .find(|l| l.why == LossReason::Limit && l.what.contains("not rendered"))
        .unwrap_or_else(|| panic!("{:#?}", out.document.losses));
    assert_eq!(loss.location, "p1");
    assert!(loss.what.contains("its pictures"), "{loss:?}");
    assert_eq!(out.completeness, Completeness::Partial);
}

#[test]
fn render_room_gives_limit_loss() {
    // Noise does not pack: twelve pages of it take more than the eighth of the memory limit
    // that extracted pictures may take, though each page renders within its render room.
    let mut state = 12345u32;
    let noise: Vec<u8> = (0..1000 * 1000)
        .map(|_| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (state >> 16) as u8
        })
        .collect();
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let image = b.stream(
        "/Type /XObject /Subtype /Image /Width 1000 /Height 1000 /ColorSpace /DeviceGray \
         /BitsPerComponent 8 /Filter /FlateDecode",
        &deflate(&noise),
    );
    let c = b.stream("", b"q 595 0 0 842 0 0 cm /Im1 Do Q\n");
    let mut kids = String::new();
    for _ in 0..12 {
        let kid = b.add(format!(
            "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] \
             /Resources << /XObject << /Im1 {image} 0 R >> >> /Contents {c} 0 R >>"
        ));
        kids.push_str(&format!("{kid} 0 R "));
    }
    b.set(tree, format!("<< /Type /Pages /Kids [{kids}] /Count 12 >>"));
    b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
    let limits = Limits {
        max_memory_bytes: 128 << 20,
        ..Limits::default()
    };
    let out = read_opts(&b.finish(catalog), true, limits);
    assert!(
        !out.blobs.is_empty() && out.blobs.len() < 12,
        "{}",
        out.blobs.len()
    );
    let loss = out
        .document
        .losses
        .iter()
        .find(|l| l.why == LossReason::Limit && l.what.contains("not rendered"))
        .unwrap_or_else(|| panic!("{:#?}", out.document.losses));
    assert!(loss.what.contains("bytes left"), "{loss:?}");
}

/// The text of every page section.
fn all_text(out: &ReadOutcome) -> String {
    out.document
        .body
        .iter()
        .filter_map(|b| match b {
            Block::Section { blocks, .. } => Some(lines(blocks).join("\n")),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn bad_xref_falls_back_with_loss() {
    // The object layer rebuilds the table from a scan, so the fallback parser is not needed.
    let out = read(&corpus("qpdf-malformed-bad-xref-entry.pdf"));
    assert!(all_text(&out).contains("Potato"));
    let losses = &out.document.losses;
    assert!(
        losses
            .iter()
            .any(|l| l.what.contains("rebuilt from a file scan")),
        "{losses:#?}"
    );
    assert!(
        !losses.iter().any(|l| l.what.contains("fallback parser")),
        "{losses:#?}"
    );
}

#[test]
fn prefixed_file_falls_back_with_loss() {
    // ISO 32000 puts the header in the first 1024 bytes; this one comes later.
    let mut file = vec![b' '; 2000];
    file.extend(corpus("qpdf-malformed-bad-xref-entry.pdf"));
    let out = read(&file);
    assert!(all_text(&out).contains("Potato"), "{:#?}", out.document);
    let loss = out
        .document
        .losses
        .iter()
        .find(|l| l.what.contains("fallback parser"))
        .unwrap_or_else(|| panic!("{:#?}", out.document.losses));
    assert_eq!(
        loss.what,
        "the object layer could not be read (not a PDF file); text read with the fallback \
         parser, annotations, forms, scripts and signatures not read"
    );
    assert_eq!(loss.why, LossReason::Uncertain);
    assert_eq!(loss.severity, Severity::Warning);
    assert_eq!(loss.location, "document");
    assert_eq!(out.completeness, Completeness::Partial);
}

#[test]
fn page_with_fonts_but_no_text_uses_fallback() {
    // The content stream's dictionary holds a bare keyword: the object layer drops the
    // object, the fallback parser reads it. The bytes keep their length, so the table holds.
    let file = corpus("qpdf-malformed-damaged-stream.pdf");
    let text = unsafe { String::from_utf8_unchecked(file) };
    let twin = text
        .replacen("<< /Length 44 >>", "<</Length 44 x>>", 1)
        .into_bytes();
    let out = read(&twin);
    assert!(all_text(&out).contains("Potato"), "{:#?}", out.document);
    let loss = out
        .document
        .losses
        .iter()
        .find(|l| l.what.contains("fallback parser"))
        .unwrap_or_else(|| panic!("{:#?}", out.document.losses));
    assert_eq!(loss.what, "page 1: text read with the fallback parser");
    assert_eq!(loss.location, "p1");
    assert_eq!(loss.why, LossReason::Uncertain);
    assert_eq!(loss.severity, Severity::Warning);
}

#[test]
fn damaged_stream_is_partial() {
    let out = read(&corpus("qpdf-malformed-damaged-stream.pdf"));
    assert!(all_text(&out).contains("Potato"));
    assert_eq!(out.completeness, Completeness::Partial);
    let loss = out
        .document
        .losses
        .iter()
        .find(|l| l.why == LossReason::Damaged)
        .unwrap_or_else(|| panic!("{:#?}", out.document.losses));
    assert_eq!(loss.location, "p1");
    assert!(loss.what.contains("stream 5 0 is damaged"), "{loss:?}");
}

#[test]
fn a_broken_content_stream_names_its_page() {
    // A FlateDecode content stream that does not unpack in full (a copy from
    // before the start of the data, after some text).
    let mut d = common::Deflate::zlib();
    d.fixed_block(true);
    for c in b"BT /F1 12 Tf 72 700 Td (Read.) Tj ET\n" {
        d.symbol(u32::from(*c));
    }
    d.far_copy();
    d.symbol(256);
    let packed = d.finish();
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let c = b.stream("/Filter /FlateDecode", &packed);
    let kid = b.add(format!(
        "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] \
         /Resources << /Font << /F1 {font} 0 R >> >> /Contents {c} 0 R >>"
    ));
    b.set(
        tree,
        format!("<< /Type /Pages /Kids [{kid} 0 R] /Count 1 >>"),
    );
    b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
    let out = read(&b.finish(catalog));
    assert_eq!(out.completeness, Completeness::Partial);
    assert!(
        out.document
            .losses
            .iter()
            .any(|l| l.location == "p1" && l.why == LossReason::Damaged),
        "{:#?}",
        out.document.losses
    );
}

/// Three A4 pages of text, each with a small picture (a logo of 120 by 100 points, 2.4 % of
/// the page) at `spots[i]`.
fn logo_pages(spots: [(u32, u32); 3]) -> Vec<u8> {
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let image = b.stream(
        "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceGray \
         /BitsPerComponent 8 /Filter /FlateDecode",
        &deflate(&[30u8; 16]),
    );
    let mut kids = String::new();
    for (x, y) in spots {
        let c = b.stream(
            "",
            format!(
                "BT /F1 12 Tf 72 700 Td (Some text.) Tj ET\nq 120 0 0 100 {x} {y} cm /Im1 Do Q\n"
            )
            .as_bytes(),
        );
        let kid = b.add(format!(
            "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] \
             /Resources << /Font << /F1 {font} 0 R >> /XObject << /Im1 {image} 0 R >> >> \
             /Contents {c} 0 R >>"
        ));
        kids.push_str(&format!("{kid} 0 R "));
    }
    b.set(tree, format!("<< /Type /Pages /Kids [{kids}] /Count 3 >>"));
    b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
    b.finish(catalog)
}

/// Every picture block of `out`, in reading order: its asset and its alt text.
fn media_of(out: &ReadOutcome) -> Vec<(String, String)> {
    fn walk(blocks: &[Block], found: &mut Vec<(String, String)>) {
        for b in blocks {
            match b {
                Block::Section { blocks, .. } => walk(blocks, found),
                Block::Media { asset, alt, .. } => {
                    found.push((asset.clone(), alt.clone().unwrap_or_default()))
                }
                _ => {}
            }
        }
    }
    let mut found = Vec::new();
    walk(&out.document.body, &mut found);
    found
}

/// Asserts that `out` lists one picture of page furniture once: the asset `page-1-pic-1`,
/// which needs no vision, at one place, both with `alt`.
fn listed_once(out: &ReadOutcome, alt: &str) {
    let ids: Vec<&str> = out.document.assets.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, ["page-1-pic-1"], "{:#?}", out.document.assets);
    let a = asset(out, "page-1-pic-1");
    assert!(!a.needs_vision, "{a:#?}");
    assert_eq!(a.alt.as_deref(), Some(alt));
    assert_eq!(
        media_of(out),
        [("page-1-pic-1".to_string(), alt.to_string())]
    );
}

#[test]
fn a_small_picture_on_every_page_is_furniture() {
    // Listed once, at its first place, with its pages.
    let out = read(&logo_pages([(10, 10); 3]));
    listed_once(
        &out,
        "logo or small picture, box 10, 10 to 130, 110, on pages 1 to 3",
    );
    // The same pictures at other places are content.
    let out = read(&logo_pages([(10, 10), (200, 300), (400, 100)]));
    assert_eq!(out.document.assets.len(), 3, "{:#?}", out.document.assets);
}

#[test]
fn a_fallback_page_that_needs_vision_says_it_is_not_rendered() {
    let mut file = vec![b' '; 2000];
    file.extend(figure_page());
    let out = read_opts(&file, true, Limits::default());
    assert!(asset(&out, "page-1").needs_vision);
    assert!(out.blobs.is_empty());
    assert!(
        out.document.losses.iter().any(|l| l.location == "p1"
            && l.what == "page 1 is not rendered: the file is read with the fallback parser"),
        "{:#?}",
        out.document.losses
    );
}

#[test]
fn small_square_picture_is_listed() {
    // A gray square picture of 85 by 85 points (1.4 % of the page, under the share that makes
    // a page need vision) between two paragraphs, as a QR code on a ticket.
    let content = "BT /F1 12 Tf 72 780 Td (Above the code.) Tj ET\n\
                   q 85 0 0 85 400 600 cm /Im1 Do Q\n\
                   BT /F1 12 Tf 72 500 Td (Below the code.) Tj ET\n";
    // 21 by 21 pixels of 1 bit: 3 bytes a row.
    let out = read(&image_page_bits(
        595,
        842,
        content,
        21,
        21,
        1,
        &[0x5au8; 63],
    ));
    let a = asset(&out, "page-1-pic-1");
    assert!(a.needs_vision);
    assert_eq!(
        a.alt.as_deref(),
        Some("small picture, box 400, 600 to 485, 685, barcode or QR code found, not decoded")
    );
    assert_eq!(
        lines(page(&out, 1)),
        [
            "Page 1",
            "Above the code.",
            "[media page-1-pic-1]",
            "Below the code."
        ]
    );
    // A small picture that is not near square is listed, but not named a code.
    let content = "BT /F1 12 Tf 72 780 Td (Text.) Tj ET\nq 85 0 0 40 400 600 cm /Im1 Do Q\n";
    let out = read(&image_page(595, 842, content, 21, 10, &[0u8; 210]));
    let alt = asset(&out, "page-1-pic-1").alt.clone().unwrap_or_default();
    assert_eq!(alt, "small picture, box 400, 600 to 485, 640");
    // One picture drawn eleven times: one asset, eleven places; its alt text names the first
    // ten with their box, then how many more.
    let mut content = String::from("BT /F1 12 Tf 72 780 Td (Text.) Tj ET\n");
    for k in 0..11 {
        content += &format!("q 30 0 0 30 {} 600 cm /Im1 Do Q\n", 40 + 45 * k);
    }
    let out = read(&image_page(595, 842, &content, 21, 21, &[0u8; 441]));
    assert_eq!(out.document.assets.len(), 1, "{:#?}", out.document.assets);
    let alt = asset(&out, "page-1-pic-1").alt.clone().unwrap_or_default();
    assert!(
        alt.starts_with("small picture, 11 places on page 1: box 40, 600 to 70, 630 on page 1;"),
        "{alt}"
    );
    assert_eq!(alt.matches("box ").count(), 10, "{alt}");
    assert!(alt.ends_with("; 1 more place"), "{alt}");
    let shown = lines(page(&out, 1));
    assert_eq!(
        shown
            .iter()
            .filter(|l| *l == "[media page-1-pic-1]")
            .count(),
        11,
        "{shown:?}"
    );
    // Not named a code: a gray photo of 8 by 8 pixels drawn square, a stencil icon of 8 by 8
    // pixels, and a picture of 21 by 21 gray pixels of 8 bits.
    let content = "BT /F1 12 Tf 72 780 Td (Text.) Tj ET\nq 60 0 0 60 72 600 cm /Im1 Do Q\n";
    for out in [
        read(&image_page(595, 842, content, 8, 8, &[90u8; 64])),
        read(&image_page_bits(595, 842, content, 8, 8, 1, &[0x5au8; 8])),
        read(&image_page(595, 842, content, 21, 21, &[0u8; 441])),
    ] {
        let alt = asset(&out, "page-1-pic-1").alt.clone().unwrap_or_default();
        assert_eq!(alt, "small picture, box 72, 600 to 132, 660");
    }
    // A picture under 1 square centimeter is not listed.
    let content = "BT /F1 12 Tf 72 780 Td (Text.) Tj ET\nq 20 0 0 20 400 600 cm /Im1 Do Q\n";
    let out = read(&image_page(595, 842, content, 21, 21, &[0u8; 441]));
    assert!(out.document.assets.is_empty(), "{:#?}", out.document.assets);
}

#[test]
fn a_small_logo_on_every_page_is_listed_once() {
    // 30 pages with the same small picture at the same place: furniture, listed once with its
    // pages. A page that draws it once more at another place lists that place too.
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let image = b.stream(
        "/Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceRGB \
         /BitsPerComponent 8 /Filter /FlateDecode",
        &deflate(&[200u8; 36]),
    );
    let mut kids = String::new();
    for n in 1..=30 {
        let mut c = format!("BT /F1 11 Tf 72 700 Td (Body text of page {n}.) Tj ET\n");
        c += "q 32 0 0 32 480 780 cm /Im1 Do Q\n";
        if n == 7 {
            c += "q 40 0 0 40 200 300 cm /Im1 Do Q\n";
        }
        let cs = b.stream("", c.as_bytes());
        let kid = b.add(format!(
            "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] \
             /Resources << /Font << /F1 {font} 0 R >> /XObject << /Im1 {image} 0 R >> >> \
             /Contents {cs} 0 R >>"
        ));
        kids.push_str(&format!("{kid} 0 R "));
    }
    b.set(tree, format!("<< /Type /Pages /Kids [{kids}] /Count 30 >>"));
    b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
    let out = read(&b.finish(catalog));
    let ids: Vec<&str> = out.document.assets.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(
        ids,
        ["page-1-pic-1", "page-7-pic-1"],
        "{:#?}",
        out.document.assets
    );
    assert_eq!(
        asset(&out, "page-1-pic-1").alt.as_deref(),
        Some("logo or small picture, box 480, 780 to 512, 812, on pages 1 to 30")
    );
    assert!(needing(&out).is_empty(), "{:#?}", out.document.assets);
    let alt = asset(&out, "page-7-pic-1").alt.clone().unwrap_or_default();
    // It is the picture drawn on every page: a logo, also at its other place.
    assert_eq!(alt, "logo or small picture, box 200, 300 to 240, 340");
}

#[test]
fn a_repeated_logo_whose_size_changes_a_little_is_furniture() {
    // 30 pages with one logo at one place, 60, 60.4 or 60.8 points wide: one picture.
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let image = b.stream(
        "/Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceRGB \
         /BitsPerComponent 8 /Filter /FlateDecode",
        &deflate(&[200u8; 36]),
    );
    let mut kids = String::new();
    for n in 1..=30 {
        let w = 60.0 + 0.4 * (n % 3) as f32;
        let c = format!(
            "BT /F1 11 Tf 72 700 Td (Body {n}.) Tj ET\nq {w} 0 0 45 480 780 cm /Im1 Do Q\n"
        );
        let cs = b.stream("", c.as_bytes());
        let kid = b.add(format!(
            "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] \
             /Resources << /Font << /F1 {font} 0 R >> /XObject << /Im1 {image} 0 R >> >> \
             /Contents {cs} 0 R >>"
        ));
        kids.push_str(&format!("{kid} 0 R "));
    }
    b.set(tree, format!("<< /Type /Pages /Kids [{kids}] /Count 30 >>"));
    b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
    let out = read(&b.finish(catalog));
    listed_once(
        &out,
        "logo or small picture, box 480, 780 to 540, 825, on pages 1 to 30",
    );
}

/// A picture drawn on a page: x, y, width, height and its index in the pictures.
type Draw = (f32, f32, f32, f32, usize);

/// Pages of A4, each with a line of text and the pictures `draws` names, by their index in
/// `pictures` (each given as dictionary and data).
fn picture_pages(draws: &[Vec<Draw>], pictures: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let mut xo = String::new();
    for (k, (dict, data)) in pictures.iter().enumerate() {
        let n = b.stream(dict, data);
        xo.push_str(&format!("/P{k} {n} 0 R "));
    }
    let mut kids = String::new();
    for (n, page) in draws.iter().enumerate() {
        let mut c = format!("BT /F1 11 Tf 72 700 Td (Page {n}.) Tj ET\n");
        for (x, y, w, h, k) in page {
            c += &format!("q {w} 0 0 {h} {x} {y} cm /P{k} Do Q\n");
        }
        let cs = b.stream("", c.as_bytes());
        let kid = b.add(format!(
            "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] \
             /Resources << /Font << /F1 {font} 0 R >> /XObject << {xo}>> >> /Contents {cs} 0 R >>"
        ));
        kids.push_str(&format!("{kid} 0 R "));
    }
    b.set(
        tree,
        format!("<< /Type /Pages /Kids [{kids}] /Count {} >>", draws.len()),
    );
    b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
    b.finish(catalog)
}

#[test]
fn different_pictures_at_one_place_are_not_furniture() {
    // Four tickets, each with its own code (a 24 by 24 stencil) at the same place: four
    // assets.
    let mask = "/Type /XObject /Subtype /Image /Width 24 /Height 24 /ImageMask true \
                /BitsPerComponent 1";
    let codes: Vec<(&str, Vec<u8>)> = (0..4u32)
        .map(|k| (mask, (0..72u32).map(|i| (i * 7 + k * 13) as u8).collect()))
        .collect();
    let draws: Vec<_> = (0..4)
        .map(|k| vec![(400.0, 600.0, 85.0, 85.0, k)])
        .collect();
    let out = read(&picture_pages(&draws, &codes));
    assert_eq!(out.document.assets.len(), 4, "{:#?}", out.document.assets);
    // Two logos taking turns 1.5 points apart on four pages: each is on two pages only, so
    // not furniture, and each is one asset for its two pages.
    let rgb = "/Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceRGB \
               /BitsPerComponent 8";
    let logos = [(rgb, vec![200u8; 36]), (rgb, vec![50u8; 36])];
    let draws: Vec<_> = (0..4)
        .map(|n| {
            if n % 2 == 0 {
                vec![(480.0, 780.0, 60.0, 45.0, 0)]
            } else {
                vec![(481.5, 780.0, 60.0, 45.0, 1)]
            }
        })
        .collect();
    let out = read(&picture_pages(&draws, &logos));
    let ids: Vec<&str> = out.document.assets.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, ["page-1-pic-1", "page-2-pic-1"]);
    // The same two logos taking turns at exactly one place: not furniture either.
    let draws: Vec<_> = (0..4)
        .map(|n| vec![(480.0, 780.0, 60.0, 45.0, n % 2)])
        .collect();
    let out = read(&picture_pages(&draws, &logos));
    let ids: Vec<&str> = out.document.assets.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, ["page-1-pic-1", "page-2-pic-1"]);
    // The same logo on four pages stays furniture.
    let draws: Vec<_> = (0..4)
        .map(|_| vec![(480.0, 780.0, 60.0, 45.0, 0)])
        .collect();
    let out = read(&picture_pages(&draws, &logos));
    listed_once(
        &out,
        "logo or small picture, box 480, 780 to 540, 825, on pages 1 to 4",
    );
    // One stencil object on four pages stays furniture too. It looks like a code but gives
    // none: listed once as such, as page furniture it needs no vision.
    let draws: Vec<_> = (0..4)
        .map(|_| vec![(400.0, 600.0, 85.0, 85.0, 0)])
        .collect();
    let out = read(&picture_pages(&draws, &codes[..1]));
    let alt = "logo or small picture, box 400, 600 to 485, 685, barcode or QR code found, \
               not decoded, on pages 1 to 4";
    let ids: Vec<&str> = out.document.assets.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, ["page-1-pic-1"], "{:#?}", out.document.assets);
    assert!(needing(&out).is_empty(), "{:#?}", out.document.assets);
    assert_eq!(asset(&out, "page-1-pic-1").alt.as_deref(), Some(alt));
    assert_eq!(
        media_of(&out),
        [("page-1-pic-1".to_string(), alt.to_string())]
    );
}

/// Pages of A4, each with a line of text and one picture drawn `draws` times at 400, 600 (85
/// points square); `make` adds the picture object for a page (and anything it refers to) and
/// gives its number.
fn copied_pages(pages: usize, draws: usize, make: &dyn Fn(&mut Builder, usize) -> u32) -> Vec<u8> {
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let mut kids = String::new();
    for n in 0..pages {
        let image = make(&mut b, n);
        let mut c = format!("BT /F1 11 Tf 72 700 Td (Page {n}.) Tj ET\n");
        for _ in 0..draws {
            c += "q 85 0 0 85 400 600 cm /Im Do Q\n";
        }
        let cs = b.stream("", c.as_bytes());
        let kid = b.add(format!(
            "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] \
             /Resources << /Font << /F1 {font} 0 R >> /XObject << /Im {image} 0 R >> >> \
             /Contents {cs} 0 R >>"
        ));
        kids.push_str(&format!("{kid} 0 R "));
    }
    b.set(
        tree,
        format!("<< /Type /Pages /Kids [{kids}] /Count {pages} >>"),
    );
    b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
    b.finish(catalog)
}

/// The alt text of the picture of [`copied_pages`] as page furniture of four pages.
const COPIED_LOGO: &str = "logo or small picture, box 400, 600 to 485, 685, on pages 1 to 4";

#[test]
fn a_logo_copied_per_page_with_its_own_objects_is_furniture() {
    // Single-page files merged into one: each page has its own copy of the logo, and each
    // copy its own soft mask object with the same bytes. One picture: furniture.
    let rgb = "/Type /XObject /Subtype /Image /Width 4 /Height 3 /BitsPerComponent 8";
    let mask = "/Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceGray \
                /BitsPerComponent 8";
    let out = read(&copied_pages(4, 1, &|b, _| {
        let m = b.stream(mask, &[255u8; 12]);
        b.stream(
            &format!("{rgb} /ColorSpace /DeviceRGB /SMask {m} 0 R"),
            &[200u8; 36],
        )
    }));
    listed_once(&out, COPIED_LOGO);
    // The same with its own ICC profile object per copy.
    let out = read(&copied_pages(4, 1, &|b, _| {
        let icc = b.stream("/N 3 /Alternate /DeviceRGB", &[9u8; 128]);
        b.stream(
            &format!("{rgb} /ColorSpace [/ICCBased {icc} 0 R]"),
            &[200u8; 36],
        )
    }));
    listed_once(&out, COPIED_LOGO);
    // The same with its own palette object per copy.
    let out = read(&copied_pages(4, 1, &|b, _| {
        let table = b.stream("", &[10, 20, 30, 40, 50, 60]);
        b.stream(
            &format!("{rgb} /ColorSpace [/Indexed /DeviceRGB 1 {table} 0 R]"),
            &[1u8; 12],
        )
    }));
    listed_once(&out, COPIED_LOGO);
}

#[test]
fn pictures_that_differ_in_mask_or_palette_are_not_furniture() {
    // The same pixels at one place on four pages, each with another soft mask: four pictures.
    let rgb = "/Type /XObject /Subtype /Image /Width 4 /Height 3 /BitsPerComponent 8";
    let mask = "/Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceGray \
                /BitsPerComponent 8";
    let out = read(&copied_pages(4, 1, &|b, n| {
        let m = b.stream(mask, &[(n * 60) as u8; 12]);
        b.stream(
            &format!("{rgb} /ColorSpace /DeviceRGB /SMask {m} 0 R"),
            &[200u8; 36],
        )
    }));
    assert_eq!(out.document.assets.len(), 4, "{:#?}", out.document.assets);
    // The same indices with another palette on each page: four pictures.
    let out = read(&copied_pages(4, 1, &|b, n| {
        let table = b.stream("", &[10, 20, 30, 40, 50, (60 + n) as u8]);
        b.stream(
            &format!("{rgb} /ColorSpace [/Indexed /DeviceRGB 1 {table} 0 R]"),
            &[1u8; 12],
        )
    }));
    assert_eq!(out.document.assets.len(), 4, "{:#?}", out.document.assets);
}

#[test]
fn pictures_that_differ_only_after_64_kib_are_not_furniture() {
    // Four 300 by 300 gray pictures, unpacked, the same in their first 70,000 bytes, one per
    // page at one place: four pictures.
    let gray = "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceGray \
                /BitsPerComponent 8";
    let out = read(&copied_pages(4, 1, &|b, n| {
        let mut v = vec![128u8; 90_000];
        for (i, p) in v.iter_mut().enumerate().skip(70_000) {
            *p = (i * (n + 1)) as u8;
        }
        b.stream(gray, &v)
    }));
    assert_eq!(out.document.assets.len(), 4, "{:#?}", out.document.assets);
}

#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "work steps are counted in debug builds only"
)]
fn a_big_picture_drawn_many_times_is_known_once() {
    // One page draws a 1 MB unpacked picture 100,000 times, another a 4 by 3 one as often.
    // Knowing the picture is done once per object, so the big one takes not much longer.
    let big = copied_pages(1, 100_000, &|b, _| {
        b.stream(
            "/Type /XObject /Subtype /Image /Width 1000 /Height 1000 /ColorSpace /DeviceGray \
             /BitsPerComponent 8",
            &vec![7u8; 1_000_000],
        )
    });
    let small = copied_pages(1, 100_000, &|b, _| {
        b.stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceGray \
             /BitsPerComponent 8",
            &[7u8; 12],
        )
    });
    // Counted in steps of work: a step per use of a picture and per KiB of data read to know
    // it, so reading the big picture at every use would take 100,000 times 1,000 steps.
    let (out, small_steps) = common::counted(|| read(&small));
    assert_eq!(
        out.completeness,
        Completeness::Complete,
        "{:#?}",
        out.document.losses
    );
    let (out, big_steps) = common::counted(|| read(&big));
    assert_eq!(
        out.completeness,
        Completeness::Complete,
        "{:#?}",
        out.document.losses
    );
    common::assert_steps_within(
        "a 1 MB picture drawn 100,000 times",
        big_steps,
        small_steps,
        2,
        10_000,
    );
}

/// One page that draws `n` picture objects of 4 by 3 pixels, each with its own data, at one
/// place; with `mask` they all share one soft mask of 1000 by 1000 pixels (1 MB unpacked).
fn many_pictures_page(n: usize, mask: bool) -> Vec<u8> {
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let extra = if mask {
        let m = b.stream(
            "/Type /XObject /Subtype /Image /Width 1000 /Height 1000 /ColorSpace /DeviceGray \
             /BitsPerComponent 8",
            &vec![255u8; 1_000_000],
        );
        format!(" /SMask {m} 0 R")
    } else {
        String::new()
    };
    let mut xo = String::new();
    let mut c = String::from("BT /F1 11 Tf 72 700 Td (Page.) Tj ET\n");
    for k in 0..n {
        let data: Vec<u8> = (0..36).map(|i| (k * 7 + i * 13 + k / 256) as u8).collect();
        let im = b.stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceRGB \
                 /BitsPerComponent 8{extra}"
            ),
            &data,
        );
        xo.push_str(&format!("/I{k} {im} 0 R "));
        c += &format!("q 85 0 0 85 400 600 cm /I{k} Do Q\n");
    }
    let cs = b.stream("", c.as_bytes());
    let kid = b.add(format!(
        "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] \
         /Resources << /Font << /F1 {font} 0 R >> /XObject << {xo}>> >> /Contents {cs} 0 R >>"
    ));
    b.set(
        tree,
        format!("<< /Type /Pages /Kids [{kid} 0 R] /Count 1 >>"),
    );
    b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
    b.finish(catalog)
}

#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "work steps are counted in debug builds only"
)]
fn a_soft_mask_many_pictures_share_is_read_once() {
    // 50,000 pictures share one soft mask of 1 MB: knowing them takes about the work of
    // knowing 50,000 pictures without a mask. Reading the mask once per picture would take
    // 50,000 times 1,000 steps more (a step per KiB of data read; see `common::counted`).
    let plain = many_pictures_page(50_000, false);
    let masked = many_pictures_page(50_000, true);
    let counted = |bytes: &[u8]| {
        let (out, steps) = common::counted(|| read(bytes));
        assert_eq!(
            out.completeness,
            Completeness::Complete,
            "{:#?}",
            out.document.losses
        );
        steps
    };
    let (plain_steps, masked_steps) = (counted(&plain), counted(&masked));
    common::assert_steps_within(
        "50,000 pictures sharing a soft mask",
        masked_steps,
        plain_steps,
        2,
        10_000,
    );
}

/// A bound of the segmentation that leaves a page's 100,000 pictures in
/// one region with its line of text does not hide them in that region: they are a figure
/// region of their own, which says the bound left them unparted, and the text keeps its own
/// region. The read stays complete.
#[test]
fn pictures_a_bound_leaves_with_text_are_a_figure_region() {
    let bytes = copied_pages(1, 100_000, &|b, _| {
        b.stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceGray \
             /BitsPerComponent 8",
            &[7u8; 12],
        )
    });
    let out = read(&bytes);
    assert_eq!(
        out.completeness,
        Completeness::Complete,
        "{:#?}",
        out.document.losses
    );
    let regions = &out.document.regions;
    let figures: Vec<&rezzer_model::RegionNote> = regions
        .iter()
        .filter(|r| r.kind == rezzer_model::RegionKind::Figure)
        .collect();
    assert_eq!(figures.len(), 1, "{regions:#?}");
    assert!(
        figures[0].evidence.iter().any(|e| matches!(
            e,
            rezzer_model::Evidence::Rule { id, .. } if id == "pdf.limit.pictures_unparted"
        )),
        "{regions:#?}"
    );
    assert!(
        regions
            .iter()
            .any(|r| r.kind == rezzer_model::RegionKind::Paragraph),
        "{regions:#?}"
    );
    // An Info loss names them; the read stays complete.
    let said: Vec<&rezzer_model::Loss> = out
        .document
        .losses
        .iter()
        .filter(|l| l.what.contains("pictures or codes in one region with text"))
        .collect();
    assert_eq!(said.len(), 1, "{:#?}", out.document.losses);
    assert_eq!(
        said[0].what,
        "on page 1, a bound of the segmentation, or the time limit, left 100000 pictures or \
         codes in one region with text: their region type was not looked for"
    );
    assert_eq!(said[0].why, LossReason::Uncertain);
    assert_eq!(said[0].severity, Severity::Info);
}

#[test]
fn an_inline_picture_with_a_named_color_space_is_its_own() {
    // An inline logo whose color space is a page resource (/CS0): its colors are not known
    // where the picture is drawn, so it is never furniture and is listed on each page.
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let mut kids = String::new();
    for n in 0..4 {
        let mut c = format!("BT /F1 11 Tf 72 700 Td (Page {n}.) Tj ET\n").into_bytes();
        c.extend_from_slice(b"q 85 0 0 85 400 600 cm BI /W 4 /H 3 /CS /CS0 /BPC 8 ID ");
        c.extend_from_slice(&[200u8; 36]);
        c.extend_from_slice(b"\nEI Q\n");
        let cs = b.stream("", &c);
        let kid = b.add(format!(
            "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] \
             /Resources << /Font << /F1 {font} 0 R >> /ColorSpace << /CS0 /DeviceRGB >> >> \
             /Contents {cs} 0 R >>"
        ));
        kids.push_str(&format!("{kid} 0 R "));
    }
    b.set(tree, format!("<< /Type /Pages /Kids [{kids}] /Count 4 >>"));
    b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
    let out = read(&b.finish(catalog));
    assert_eq!(out.document.assets.len(), 4, "{:#?}", out.document.assets);
}

#[test]
fn small_square_picture_on_a_turned_page_stays_in_place() {
    // The ticket shape drawn upward on a page turned for display: the picture marker stands
    // between the paragraphs in the turned frame, as on an upright page.
    let content = "q 0 1 -1 0 595 0 cm\n\
                   BT /F1 12 Tf 72 500 Td (Above the code.) Tj ET\n\
                   q 85 0 0 85 400 300 cm /Im1 Do Q\n\
                   BT /F1 12 Tf 72 200 Td (Below the code.) Tj ET\nQ\n";
    let out = read(&image_page_bits(
        595,
        842,
        content,
        21,
        21,
        1,
        &[0x5au8; 63],
    ));
    assert_eq!(
        lines(page(&out, 1)),
        [
            "Page 1",
            "Above the code.",
            "[media page-1-pic-1]",
            "Below the code."
        ]
    );
}

/// The bytes written for asset `id`.
fn blob<'a>(out: &'a ReadOutcome, id: &str) -> &'a [u8] {
    &out.blobs
        .iter()
        .find(|b| b.asset == id)
        .unwrap_or_else(|| panic!("no blob {id}"))
        .bytes
}

/// A gray picture of 4 by 4 pixels with values from `base` on, as dictionary and data.
fn gray(base: u8) -> (&'static str, Vec<u8>) {
    (
        "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceGray \
         /BitsPerComponent 8",
        (0..16u8).map(|i| base.wrapping_add(i * 9)).collect(),
    )
}

#[test]
fn logo_on_a_two_page_invoice_needs_no_vision() {
    // An invoice of two pages: the same logo top left on both, text below it.
    let draws = vec![
        vec![(40.0, 760.0, 60.0, 40.0, 0)],
        vec![(40.0, 760.0, 60.0, 40.0, 0)],
    ];
    let out = read_opts(&picture_pages(&draws, &[gray(10)]), true, Limits::default());
    assert!(needing(&out).is_empty(), "{:#?}", out.document.assets);
    // One file for the logo, linked from both pages.
    let ids: Vec<&str> = out.document.assets.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, ["page-1-pic-1"]);
    for n in 1..=2 {
        let l = lines(page(&out, n));
        assert_eq!(
            l.iter().filter(|l| *l == "[media page-1-pic-1]").count(),
            1,
            "{l:?}"
        );
    }
    // The crop is the box at 144 dpi plus 8 pixels on each side: 60 by 40 points.
    assert_eq!(png_size(blob(&out, "page-1-pic-1")), (136, 96));
    assert_eq!(out.blobs.len(), 1);
    let md = markdown(&out);
    assert_eq!(
        md.matches("logo or small picture, box 40, 760 to 100, 800")
            .count(),
        2,
        "{md}"
    );
    assert!(!md.contains("Needs vision"), "{md}");
    assert!(!md.contains("Pictures that need vision"), "{md}");
}

#[test]
fn single_logo_in_corner_needs_no_vision() {
    // Bottom right, in the corner but above the bottom band.
    let out = read(&picture_pages(
        &[vec![(500.0, 130.0, 60.0, 35.0, 0)]],
        &[gray(10)],
    ));
    assert!(needing(&out).is_empty(), "{:#?}", out.document.assets);
    let alt = asset(&out, "page-1-pic-1").alt.clone().unwrap_or_default();
    assert_eq!(alt, "logo or small picture, box 500, 130 to 560, 165");
}

#[test]
fn a_logo_beside_many_tiny_pictures_stays_a_logo() {
    // 300 tiny pictures (4 by 4 points, too small to be listed) mid-page, about 1 % of it,
    // and the corner logo: more pictures than the figures are looked for on, yet the logo is
    // still one.
    let mut draws: Vec<Draw> = (0..300)
        .map(|i| {
            (
                100.0 + (i % 30) as f32 * 8.0,
                300.0 + (i / 30) as f32 * 8.0,
                4.0,
                4.0,
                0,
            )
        })
        .collect();
    draws.push((500.0, 130.0, 60.0, 35.0, 1));
    let out = read(&picture_pages(&[draws], &[gray(10), gray(100)]));
    assert!(needing(&out).is_empty(), "{:#?}", out.document.assets);
    let alts: Vec<&str> = out
        .document
        .assets
        .iter()
        .filter_map(|a| a.alt.as_deref())
        .collect();
    assert_eq!(alts, ["logo or small picture, box 500, 130 to 560, 165"]);
}

/// The status lines of page `n` that count its pictures too small to be listed.
fn very_small(out: &ReadOutcome, n: u32) -> Vec<String> {
    page(out, n)
        .iter()
        .filter_map(|b| match b {
            Block::Paragraph { inlines, .. } => {
                let text = rezzer_model::plain_text(inlines);
                text.contains("very small").then_some(text)
            }
            _ => None,
        })
        .collect()
}

#[test]
fn very_small_pictures_are_counted_on_their_page() {
    // Three pictures of 10 by 10 points (under 1 cm2) and one of 60 by 40 mid-page: the
    // large one is listed, the others are counted in one line.
    let mut draws: Vec<Draw> = (0..3)
        .map(|i| (100.0 + i as f32 * 20.0, 300.0, 10.0, 10.0, 0))
        .collect();
    draws.push((250.0, 400.0, 60.0, 40.0, 1));
    let out = read(&picture_pages(
        &[draws, vec![(100.0, 300.0, 10.0, 10.0, 0)]],
        &[gray(10), gray(100)],
    ));
    assert_eq!(
        very_small(&out, 1),
        ["3 very small pictures (under 1 cm2) are not listed"]
    );
    assert_eq!(
        very_small(&out, 2),
        ["1 very small picture (under 1 cm2) is not listed"]
    );
    assert!(markdown(&out).contains("3 very small pictures (under 1 cm2) are not listed"));
    // A page rendered whole for vision shows them: no line.
    let mut draws: Vec<Draw> = (0..3)
        .map(|i| (100.0 + i as f32 * 20.0, 300.0, 10.0, 10.0, 0))
        .collect();
    draws.push((150.0, 400.0, 300.0, 200.0, 1));
    let out = read(&picture_pages(&[draws], &[gray(10), gray(100)]));
    assert_eq!(needing(&out), ["page-1"]);
    assert!(very_small(&out, 1).is_empty());
}

#[test]
fn small_code_keeps_needs_vision_with_crop() {
    // A 1-bit square code in the bottom right corner.
    let content = "BT /F1 12 Tf 72 780 Td (Ticket.) Tj ET\nq 85 0 0 85 480 20 cm /Im1 Do Q\n";
    let file = image_page_bits(595, 842, content, 21, 21, 1, &[0x5au8; 63]);
    let out = read_opts(&file, true, Limits::default());
    assert_eq!(needing(&out), ["page-1-pic-1"]);
    let alt = asset(&out, "page-1-pic-1").alt.clone().unwrap_or_default();
    assert_eq!(
        alt,
        "small picture, box 480, 20 to 565, 105, barcode or QR code found, not decoded"
    );
    // The crop, not the page.
    assert_eq!(png_size(blob(&out, "page-1-pic-1")), (186, 186));
    assert_eq!(out.blobs.len(), 1);
    let md = markdown(&out);
    assert!(md.contains("### Pictures that need vision"), "{md}");
    assert!(md.contains("| page-1-pic-1 |"), "{md}");
    assert!(md.contains("Needs vision"), "{md}");
}

#[test]
fn small_picture_mid_page_keeps_needs_vision_with_crop() {
    let file = picture_pages(&[vec![(250.0, 400.0, 60.0, 40.0, 0)]], &[gray(10)]);
    let out = read_opts(&file, true, Limits::default());
    assert_eq!(needing(&out), ["page-1-pic-1"]);
    assert_eq!(
        asset(&out, "page-1-pic-1").alt.as_deref(),
        Some("small picture, box 250, 400 to 310, 440")
    );
    assert_eq!(png_size(blob(&out, "page-1-pic-1")), (136, 96));
    assert_eq!(out.blobs.len(), 1);
}

#[test]
fn scan_page_still_renders_whole_page() {
    let out = read_opts(
        &corpus("scan-truman-letter-nara.pdf"),
        true,
        Limits::default(),
    );
    let ids: Vec<&str> = out.blobs.iter().map(|b| b.asset.as_str()).collect();
    assert_eq!(ids, ["page-1"]);
    // A page with a large picture and a small logo: the whole page, the logo not cut twice.
    let content = "BT /F1 12 Tf 72 700 Td (Text.) Tj ET\n\
                   q 300 0 0 300 150 200 cm /Im1 Do Q\nq 60 0 0 40 40 760 cm /Im1 Do Q\n";
    let out = read_opts(
        &image_page(595, 842, content, 4, 4, &[90u8; 16]),
        true,
        Limits::default(),
    );
    let ids: Vec<&str> = out.document.assets.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, ["page-1"]);
    assert_eq!(png_size(blob(&out, "page-1")), (1190, 1684));
}

#[test]
fn turned_page_logo_band_in_turned_frame() {
    // Text that reads upward, and a picture at x 20 to 80, y 400 to 460: in no band or corner
    // of the upright page, but in the top band of the turned frame.
    let content = "q 0 1 -1 0 595 0 cm\n\
                   BT /F1 12 Tf 72 500 Td (First line of the turned page.) Tj ET\n\
                   BT /F1 12 Tf 72 480 Td (Second line of the turned page.) Tj ET\n\
                   BT /F1 12 Tf 72 200 Td (Third line of the turned page.) Tj ET\nQ\n\
                   q 60 0 0 60 20 400 cm /Im1 Do Q\n";
    let out = read(&image_page(595, 842, content, 4, 4, &[90u8; 16]));
    assert!(needing(&out).is_empty(), "{:#?}", out.document.assets);
    assert_eq!(
        asset(&out, "page-1-pic-1").alt.as_deref(),
        Some("logo or small picture, box 400, 515 to 460, 575")
    );
}

#[test]
fn same_picture_on_every_page_is_a_logo() {
    // The same picture mid-page on both pages of a document: a logo.
    let draws = vec![
        vec![(250.0, 400.0, 60.0, 40.0, 0)],
        vec![(250.0, 400.0, 60.0, 40.0, 0)],
    ];
    let out = read(&picture_pages(&draws, &[gray(10)]));
    assert!(needing(&out).is_empty(), "{:#?}", out.document.assets);
    // On one of two pages only: it needs vision.
    let draws = vec![
        vec![(250.0, 400.0, 60.0, 40.0, 0)],
        vec![(250.0, 400.0, 60.0, 40.0, 1)],
    ];
    let out = read(&picture_pages(&draws, &[gray(10), gray(100)]));
    assert_eq!(needing(&out), ["page-1-pic-1", "page-2-pic-1"]);
}

#[test]
fn same_picture_on_both_pages_is_not_counted() {
    // One picture of 120 by 90 points (2.2 % of the page) in the middle of both pages of a
    // file of two: a picture of the template, listed as a logo on both pages.
    let draws = vec![
        vec![(237.0, 376.0, 120.0, 90.0, 0)],
        vec![(237.0, 376.0, 120.0, 90.0, 0)],
    ];
    let out = read(&picture_pages(&draws, &[gray(10)]));
    assert!(needing(&out).is_empty(), "{:#?}", out.document.assets);
    let md = markdown(&out);
    assert_eq!(
        md.matches("logo or small picture, box 237, 376 to 357, 466")
            .count(),
        2,
        "{md}"
    );
}

#[test]
fn large_picture_in_the_top_band_needs_vision() {
    // 300 by 140 points (8.4 % of the page) wholly in the top band: content, not a logo.
    let out = read(&picture_pages(
        &[vec![(150.0, 700.0, 300.0, 140.0, 0)]],
        &[gray(10)],
    ));
    assert_eq!(needing(&out), ["page-1"], "{:#?}", out.document.assets);
}

#[test]
fn equal_pictures_share_one_asset() {
    // One picture at three places on two pages of three: one file, three links.
    let draws = vec![
        vec![(250.0, 400.0, 60.0, 40.0, 0), (100.0, 300.0, 60.0, 40.0, 0)],
        vec![(300.0, 300.0, 60.0, 40.0, 0)],
        vec![],
    ];
    let out = read_opts(&picture_pages(&draws, &[gray(10)]), true, Limits::default());
    assert_eq!(needing(&out), ["page-1-pic-1"]);
    assert_eq!(out.document.assets.len(), 1);
    assert_eq!(out.blobs.len(), 1);
    let links: usize = (1..=3)
        .map(|n| {
            lines(page(&out, n))
                .iter()
                .filter(|l| *l == "[media page-1-pic-1]")
                .count()
        })
        .sum();
    assert_eq!(links, 3);
    // Each place says its own box.
    let md = markdown(&out);
    for b in [
        "box 250, 400 to 310, 440",
        "box 100, 300 to 160, 340",
        "box 300, 300 to 360, 340",
    ] {
        assert!(md.contains(&format!("small picture, {b})")), "{b}: {md}");
    }
}

#[test]
fn different_codes_at_one_place_stay_separate() {
    // Four tickets, each with its own code at the same place: four files.
    let mask = "/Type /XObject /Subtype /Image /Width 24 /Height 24 /ImageMask true \
                /BitsPerComponent 1";
    let codes: Vec<(&str, Vec<u8>)> = (0..4u32)
        .map(|k| (mask, (0..72u32).map(|i| (i * 7 + k * 13) as u8).collect()))
        .collect();
    let draws: Vec<_> = (0..4)
        .map(|k| vec![(400.0, 600.0, 85.0, 85.0, k)])
        .collect();
    let out = read_opts(&picture_pages(&draws, &codes), true, Limits::default());
    assert_eq!(
        needing(&out),
        [
            "page-1-pic-1",
            "page-2-pic-1",
            "page-3-pic-1",
            "page-4-pic-1"
        ]
    );
    assert_eq!(out.blobs.len(), 4);
}

#[test]
fn vision_table_lists_shared_asset_once_with_pages() {
    // One picture on pages 1, 2 and 4 of four, each time at another place (at one place on
    // three pages it would be page furniture).
    let at = |y: f32| vec![(250.0, y, 60.0, 40.0, 0)];
    let draws = vec![at(400.0), at(300.0), vec![], at(200.0)];
    let out = read(&picture_pages(&draws, &[gray(10)]));
    assert_eq!(needing(&out), ["page-1-pic-1"]);
    let md = markdown(&out);
    let rows: Vec<&str> = md
        .lines()
        .filter(|l| l.starts_with("| page-1-pic-1 |"))
        .collect();
    assert_eq!(rows.len(), 1, "{md}");
    assert!(rows[0].contains("pages 1, 2, 4"), "{}", rows[0]);
}

/// Two gray pictures of 300 by 300 pixels, uncompressed (90,000 bytes each, longer than
/// what a partial hash reads), that differ only in rows 230 to 279: black in the second.
fn two_large_rasters() -> Vec<(&'static str, Vec<u8>)> {
    let dict = "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceGray \
                /BitsPerComponent 8";
    let first = vec![200u8; 90_000];
    let mut second = first.clone();
    second[230 * 300..280 * 300].fill(0);
    vec![(dict, first), (dict, second)]
}

#[test]
fn large_pictures_that_differ_in_the_middle_are_two_assets() {
    // On one page, at two places.
    let draws = vec![vec![
        (250.0, 400.0, 60.0, 40.0, 0),
        (250.0, 300.0, 60.0, 40.0, 1),
    ]];
    let out = read_opts(
        &picture_pages(&draws, &two_large_rasters()),
        true,
        Limits::default(),
    );
    assert_eq!(needing(&out), ["page-1-pic-1", "page-1-pic-2"]);
    assert_eq!(out.blobs.len(), 2);
    // On two pages at one place, as two tickets: not one picture on every page, not a logo.
    let draws = vec![
        vec![(250.0, 400.0, 60.0, 40.0, 0)],
        vec![(250.0, 400.0, 60.0, 40.0, 1)],
    ];
    let out = read(&picture_pages(&draws, &two_large_rasters()));
    assert_eq!(needing(&out), ["page-1-pic-1", "page-2-pic-1"]);
}

/// One A4 page with a line of text and a black picture drawn at `x`, `y`, 60 by 40 points;
/// `page` adds keys to the page dictionary (a crop box, a rotation).
fn black_picture_page(x: f32, y: f32, page: &str) -> Vec<u8> {
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let image = b.stream(
        "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceGray \
         /BitsPerComponent 8",
        &[0u8; 16],
    );
    let c = b.stream(
        "",
        format!("BT /F1 11 Tf 150 650 Td (Text.) Tj ET\nq 60 0 0 40 {x} {y} cm /Im1 Do Q\n")
            .as_bytes(),
    );
    let kid = b.add(format!(
        "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] {page} \
         /Resources << /Font << /F1 {font} 0 R >> /XObject << /Im1 {image} 0 R >> >> \
         /Contents {c} 0 R >>"
    ));
    b.set(
        tree,
        format!("<< /Type /Pages /Kids [{kid} 0 R] /Count 1 >>"),
    );
    b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
    b.finish(catalog)
}

/// The crop `png` is `w` by `h` pixels; its dark pixels are exactly the rectangle inside the
/// margin of 8 pixels, and the margin is white.
fn assert_cut_at_the_box(png: &[u8], w: u16, h: u16) {
    let pixmap = hayro::vello_cpu::Pixmap::from_png(std::io::Cursor::new(png)).expect("a PNG file");
    assert_eq!((pixmap.width(), pixmap.height()), (w, h));
    for y in 0..h {
        for x in 0..w {
            let p = pixmap.sample(x, y);
            let inside = (8..w - 8).contains(&x) && (8..h - 8).contains(&y);
            if inside {
                assert!(p.r < 64 && p.g < 64 && p.b < 64, "{x}, {y}: {p:?}");
            } else {
                assert!(p.r > 250 && p.g > 250 && p.b > 250, "{x}, {y}: {p:?}");
            }
        }
    }
}

#[test]
fn a_crop_is_cut_at_the_box_with_a_crop_box() {
    // The visible page starts at 100, 100: the picture at 300, 400 stands at 200, 300 on it.
    let file = black_picture_page(300.0, 400.0, "/CropBox [100 100 495 742]");
    let out = read_opts(&file, true, Limits::default());
    assert_eq!(
        asset(&out, "page-1-pic-1").alt.as_deref(),
        Some("small picture, box 200, 300 to 260, 340")
    );
    assert_cut_at_the_box(blob(&out, "page-1-pic-1"), 136, 96);
}

#[test]
fn a_crop_is_cut_at_the_box_on_a_rotated_page() {
    // The page is shown turned a quarter: the crop is 40 by 60 points, upright as shown.
    let file = black_picture_page(250.0, 400.0, "/Rotate 90");
    let out = read_opts(&file, true, Limits::default());
    assert_cut_at_the_box(blob(&out, "page-1-pic-1"), 96, 136);
}

#[test]
fn two_pictures_at_one_block_are_numbered_from_the_top() {
    // Both below the one line of text; the lower one is drawn first.
    let draws = vec![vec![
        (250.0, 300.0, 60.0, 40.0, 0),
        (250.0, 400.0, 60.0, 40.0, 1),
    ]];
    let out = read(&picture_pages(&draws, &[gray(10), gray(100)]));
    assert_eq!(
        lines(page(&out, 1)),
        [
            "Page 1",
            "Page 0.",
            "[media page-1-pic-1]",
            "[media page-1-pic-2]"
        ]
    );
    assert_eq!(
        asset(&out, "page-1-pic-1").alt.as_deref(),
        Some("small picture, box 250, 400 to 310, 440")
    );
}

#[test]
fn side_strips_and_the_band_edge_are_not_logo_places() {
    // At the left edge but in the middle of the height; and in the middle of the width, between
    // the bottom band (18 %) and the corner height (20 %).
    for (x, y, w, h) in [(10.0, 400.0, 30.0, 40.0), (250.0, 130.0, 60.0, 30.0)] {
        let out = read(&picture_pages(&[vec![(x, y, w, h, 0)]], &[gray(10)]));
        assert_eq!(needing(&out), ["page-1-pic-1"], "{x}, {y}");
    }
}

#[test]
fn a_note_on_a_turned_page_stays_at_the_page_beside_a_picture() {
    // A turned page puts its annotations at the page. The picture's point must not give the
    // note the picture's block.
    let content = "q 0 1 -1 0 595 0 cm\n\
                   BT /F1 12 Tf 72 500 Td (First line of the turned page.) Tj ET\n\
                   BT /F1 12 Tf 72 480 Td (Second line of the turned page.) Tj ET\n\
                   BT /F1 12 Tf 72 200 Td (Third line of the turned page.) Tj ET\nQ\n\
                   q 60 0 0 40 250 400 cm BI /W 1 /H 1 /CS /G /BPC 8 /F /AHx ID 80> EI Q\n";
    let note = "<< /Type /Annot /Subtype /Text /Rect [500 290 520 310] /Contents (Look.) >>";
    let file = common::pdf(
        &[common::Page {
            annots: vec![note.into()],
            ..common::Page::text(content)
        }],
        "",
    );
    let out = read(&file);
    assert_eq!(needing(&out), ["page-1-pic-1"]);
    let notes = &out.document.facets.annotations;
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(notes[0].anchor, Some(Anchor("p1".into())));
}

#[test]
fn small_pictures_not_listed_are_one_loss() {
    // 300 pages with 8 pictures each at a small memory limit: the kept bytes run out (and come
    // back in part as pages are laid out). One loss says how many pictures and on which pages; every picture listed before stays, with
    // its block.
    let limits = Limits {
        max_memory_bytes: 32 << 20,
        ..Limits::default()
    };
    let out = read_opts(&common::small_picture_pages(300, 8), false, limits);
    let cut: Vec<_> = out
        .document
        .losses
        .iter()
        .filter(|l| l.what.contains("not listed"))
        .collect();
    assert_eq!(cut.len(), 1, "{:#?}", out.document.losses);
    assert_eq!(cut[0].why, LossReason::Limit);
    let what = &cut[0].what;
    let count: usize = what
        .split(' ')
        .next()
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("{what}"));
    assert!(what.contains(" small pictures on pages "), "{what}");
    assert!(
        what.contains(" not listed: kept text limit reached"),
        "{what}"
    );
    let media: usize = (1..=300)
        .map(|n| {
            lines(page(&out, n))
                .iter()
                .filter(|l| l.starts_with("[media "))
                .count()
        })
        .sum();
    assert!(media > 0, "{what}");
    assert_eq!(media + count, 2_400, "{what}");
    assert_eq!(out.document.assets.len(), media);
    assert_eq!(out.completeness, Completeness::Partial);
}

#[test]
fn code_words_come_from_any_place_of_a_picture() {
    // A 1-bit picture of 21 by 21 pixels, drawn stretched on page 1 and square on page 2: the
    // square place looks like a code, so the asset says so.
    let dict = "/Type /XObject /Subtype /Image /Width 21 /Height 21 /ColorSpace /DeviceGray \
                /BitsPerComponent 1";
    let code = vec![(dict, vec![0x5au8; 63])];
    let draws = vec![
        vec![(250.0, 400.0, 85.0, 40.0, 0)],
        vec![(250.0, 300.0, 85.0, 85.0, 0)],
        vec![],
    ];
    let out = read(&picture_pages(&draws, &code));
    let alt = asset(&out, "page-1-pic-1").alt.clone().unwrap_or_default();
    assert!(
        alt.contains("barcode or QR code found, not decoded"),
        "{alt}"
    );
}

/// A tagged A4 page with one Figure (alt "A chart of sales.") on marked content 0. With
/// `on_chart` the marked content is the chart's draw, else a line of text. With `logo` a
/// second picture stands top left, outside the Figure.
fn tagged_figure_page(on_chart: bool, logo: bool) -> Vec<u8> {
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let root = b.reserve();
    let figure = b.reserve();
    let page = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let picture = |b: &mut Builder, v: u8| {
        b.stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceGray \
             /BitsPerComponent 8",
            &[v; 16],
        )
    };
    let l = picture(&mut b, 30);
    let ch = picture(&mut b, 120);
    let chart = "q 60 0 0 40 250 400 cm /C Do Q\n";
    let mut c = String::new();
    if on_chart {
        c.push_str("BT /F1 12 Tf 72 700 Td (Sales.) Tj ET\n");
        c.push_str(&format!("/Figure <</MCID 0>> BDC {chart}EMC\n"));
    } else {
        c.push_str("/P <</MCID 0>> BDC BT /F1 12 Tf 72 700 Td (Sales.) Tj ET EMC\n");
        c.push_str(chart);
    }
    if logo {
        c.push_str("q 60 0 0 40 40 760 cm /L Do Q\n");
    }
    let cs = b.stream("", c.as_bytes());
    let parents = b.add(format!("<< /Nums [0 [{figure} 0 R]] >>"));
    b.set(
        figure,
        format!(
            "<< /Type /StructElem /S /Figure /P {root} 0 R /Pg {page} 0 R /K 0 \
             /Alt (A chart of sales.) >>"
        ),
    );
    b.set(
        root,
        format!("<< /Type /StructTreeRoot /K [{figure} 0 R] /ParentTree {parents} 0 R >>"),
    );
    b.set(
        page,
        format!(
            "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] /StructParents 0 \
             /Resources << /Font << /F1 {font} 0 R >> /XObject << /L {l} 0 R /C {ch} 0 R >> >> \
             /Contents {cs} 0 R >>"
        ),
    );
    b.set(
        tree,
        format!("<< /Type /Pages /Kids [{page} 0 R] /Count 1 >>"),
    );
    b.set(
        catalog,
        format!(
            "<< /Type /Catalog /Pages {tree} 0 R /MarkInfo << /Marked true >> \
             /StructTreeRoot {root} 0 R >>"
        ),
    );
    b.finish(catalog)
}

/// The caption of the asset whose place box is `b`.
fn caption_at(out: &ReadOutcome, b: &str) -> Option<String> {
    out.document
        .assets
        .iter()
        .find(|a| a.alt.as_deref().is_some_and(|t| t.contains(b)))
        .unwrap_or_else(|| panic!("no asset at {b}: {:#?}", out.document.assets))
        .caption
        .clone()
}

#[test]
fn a_figure_caption_goes_to_its_own_picture() {
    let chart = "box 250, 400 to 310, 440";
    let logo = "box 40, 760 to 100, 800";
    // The Figure marks the chart's draw: the chart has the caption, the logo does not.
    let out = read(&tagged_figure_page(true, true));
    assert_eq!(
        caption_at(&out, chart).as_deref(),
        Some("A chart of sales.")
    );
    assert_eq!(caption_at(&out, logo), None);
    // The Figure marks no picture, and the page has two: neither gets it.
    let out = read(&tagged_figure_page(false, true));
    assert_eq!(caption_at(&out, chart), None);
    assert_eq!(caption_at(&out, logo), None);
    // The page has only one new small picture: it gets the page's Figure caption.
    let out = read(&tagged_figure_page(false, false));
    assert_eq!(
        caption_at(&out, chart).as_deref(),
        Some("A chart of sales.")
    );
}

#[test]
fn a_figure_matched_to_no_picture_stays_as_page_text() {
    // Two new small pictures and a Figure whose marked content is a line of text: the alt text
    // is written once as page text at the first picture, and given to no picture.
    let out = read(&tagged_figure_page(false, true));
    let shown = lines(page(&out, 1));
    let text = "Figure (not matched to a picture): A chart of sales.";
    assert_eq!(shown.iter().filter(|l| *l == text).count(), 1, "{shown:?}");
    let at = shown.iter().position(|l| l == text).unwrap();
    assert_eq!(shown[at + 1], "[media page-1-pic-1]", "{shown:?}");
    assert!(
        out.document.assets.iter().all(|a| a.caption.is_none()),
        "{:#?}",
        out.document.assets
    );
}

/// Tagged A4 pages: each with its content (which may use the pictures `/L`, a dark logo, and
/// `/C`, a gray chart) and its Figures, each an alt text on marked content id `k` (the k-th
/// Figure of the page, counted from 0).
fn tagged_pages(pages: &[(&str, &[&str])]) -> Vec<u8> {
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let root = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let picture = |b: &mut Builder, v: u8| {
        b.stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceGray \
             /BitsPerComponent 8",
            &[v; 16],
        )
    };
    let l = picture(&mut b, 30);
    let ch = picture(&mut b, 120);
    let mut kids = Vec::new();
    let mut elems = Vec::new();
    let mut nums = String::new();
    for (i, (content, figures)) in pages.iter().enumerate() {
        let page = b.reserve();
        let cs = b.stream("", content.as_bytes());
        b.set(
            page,
            format!(
                "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] /StructParents {i} \
                 /Resources << /Font << /F1 {font} 0 R >> /XObject << /L {l} 0 R /C {ch} 0 R >> \
                 >> /Contents {cs} 0 R >>"
            ),
        );
        let mut here = Vec::new();
        for (k, alt) in figures.iter().enumerate() {
            let e = b.add(format!(
                "<< /Type /StructElem /S /Figure /P {root} 0 R /Pg {page} 0 R /K {k} /Alt ({alt}) >>"
            ));
            here.push(format!("{e} 0 R"));
            elems.push(format!("{e} 0 R"));
        }
        nums.push_str(&format!("{i} [{}] ", here.join(" ")));
        kids.push(format!("{page} 0 R"));
    }
    let parents = b.add(format!("<< /Nums [{nums}] >>"));
    b.set(
        root,
        format!(
            "<< /Type /StructTreeRoot /K [{}] /ParentTree {parents} 0 R >>",
            elems.join(" ")
        ),
    );
    b.set(
        tree,
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            kids.len()
        ),
    );
    b.set(
        catalog,
        format!(
            "<< /Type /Catalog /Pages {tree} 0 R /MarkInfo << /Marked true >> \
             /StructTreeRoot {root} 0 R >>"
        ),
    );
    b.finish(catalog)
}

/// The "Figure (not matched to a picture)" paragraphs of a page, and what follows each.
fn unmatched(out: &ReadOutcome, n: u32) -> Vec<(String, Option<String>)> {
    let shown = lines(page(out, n));
    shown
        .iter()
        .enumerate()
        .filter_map(|(i, l)| {
            l.strip_prefix("Figure (not matched to a picture): ")
                .map(|alt| (alt.to_string(), shown.get(i + 1).cloned()))
        })
        .collect()
}

#[test]
fn a_figure_on_vector_art_stays_when_another_figure_has_the_picture() {
    // Figure 0 marks a drawn chart (paths, no picture), Figure 1 the logo's draw.
    let content = "BT /F1 12 Tf 72 700 Td (Revenue.) Tj ET\n\
                   /Figure <</MCID 0>> BDC 200 300 100 80 re f EMC\n\
                   /Figure <</MCID 1>> BDC q 60 0 0 40 40 760 cm /L Do Q EMC\n";
    let out = read(&tagged_pages(&[(
        content,
        &["Revenue chart 2020", "Company logo"],
    )]));
    assert_eq!(
        asset(&out, "page-1-pic-1").caption.as_deref(),
        Some("Company logo")
    );
    assert_eq!(
        unmatched(&out, 1),
        [(
            "Revenue chart 2020".to_string(),
            Some("[media page-1-pic-1]".to_string())
        )]
    );
}

#[test]
fn a_figure_on_a_picture_seen_before_stays_at_its_place() {
    // The chart is new on page 1; on page 2 a Figure marks its draw, but the asset has no
    // caption to share: the alt text stays as page text at that place.
    let page1 = "BT /F1 12 Tf 72 700 Td (One.) Tj ET\nq 60 0 0 40 250 400 cm /C Do Q\n";
    let page2 = "BT /F1 12 Tf 72 700 Td (Two.) Tj ET\n\
                 /Figure <</MCID 0>> BDC q 60 0 0 40 250 300 cm /C Do Q EMC\n";
    let out = read(&tagged_pages(&[
        (page1, &[]),
        (page2, &["The chart again"]),
    ]));
    assert_eq!(asset(&out, "page-1-pic-1").caption, None);
    assert_eq!(
        unmatched(&out, 2),
        [(
            "The chart again".to_string(),
            Some("[media page-1-pic-1]".to_string())
        )]
    );
}

#[test]
fn a_second_unmatched_figure_stays_as_page_text() {
    // Two Figures mark text, the page has one new picture: the first alt text is its caption,
    // the second stays as page text at the picture.
    let content = "/P <</MCID 0>> BDC BT /F1 12 Tf 72 700 Td (First.) Tj ET EMC\n\
                   /P <</MCID 1>> BDC BT /F1 12 Tf 72 600 Td (Second.) Tj ET EMC\n\
                   q 60 0 0 40 250 400 cm /C Do Q\n";
    let out = read(&tagged_pages(&[(
        content,
        &["First figure", "Second figure"],
    )]));
    assert_eq!(
        asset(&out, "page-1-pic-1").caption.as_deref(),
        Some("First figure")
    );
    assert_eq!(
        unmatched(&out, 1),
        [(
            "Second figure".to_string(),
            Some("[media page-1-pic-1]".to_string())
        )]
    );
}

#[test]
fn a_figure_on_a_page_without_pictures_stays_at_the_page_end() {
    let content = "BT /F1 12 Tf 72 700 Td (Only text.) Tj ET\n\
                   /Figure <</MCID 0>> BDC 200 300 100 80 re f EMC\n";
    let out = read(&tagged_pages(&[(content, &["A drawn diagram"])]));
    assert!(out.document.assets.is_empty());
    assert_eq!(unmatched(&out, 1), [("A drawn diagram".to_string(), None)]);
}

// ---------------------------------------------------------------------------------------
// Barcodes and QR codes

use barcodes::Symbology;
use barcodes::encode::{self as code, Options};

const TICKET_URL: &str = "https://example.org/t/dNuKThV1";

/// A gray picture of a code, `px` pixels a module and a quiet zone of `quiet` modules, as
/// dictionary and deflated data.
fn code_picture(m: &code::Modules, px: u32, quiet: u32) -> (String, Vec<u8>) {
    let (gray, w, h) = m.gray(px, quiet, 30);
    (
        format!(
            "/Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Filter /FlateDecode"
        ),
        deflate(&gray),
    )
}

/// One A4 page with `content`, Helvetica as `/F1` and the pictures `pictures` as `/P0`, `/P1`.
fn code_page(content: &str, pictures: &[(String, Vec<u8>)]) -> Vec<u8> {
    code_pages(&[content], pictures)
}

/// A4 pages, each with its content, sharing the pictures `pictures` as `/P0`, `/P1`.
fn code_pages(contents: &[&str], pictures: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let mut xo = String::new();
    for (k, (dict, data)) in pictures.iter().enumerate() {
        let n = b.stream(dict, data);
        xo.push_str(&format!("/P{k} {n} 0 R "));
    }
    let mut kids = String::new();
    for content in contents {
        let cs = b.stream("", content.as_bytes());
        let kid = b.add(format!(
            "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] \
             /Resources << /Font << /F1 {font} 0 R >> /XObject << {xo}>> >> /Contents {cs} 0 R >>"
        ));
        kids.push_str(&format!("{kid} 0 R "));
    }
    b.set(
        tree,
        format!(
            "<< /Type /Pages /Kids [{kids}] /Count {} >>",
            contents.len()
        ),
    );
    b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
    b.finish(catalog)
}

/// A code drawn as filled squares, one `re` for each dark module of `module` points, its
/// lower left corner at (`x`, `y`).
fn vector_code(m: &code::Modules, x: f32, y: f32, module: f32) -> String {
    let mut out = String::from("q 0 g\n");
    for row in 0..m.height {
        for col in 0..m.width {
            if m.dark[(row * m.width + col) as usize] {
                // Row 0 is the top row.
                let mx = x + col as f32 * module;
                let my = y + (m.height - 1 - row) as f32 * module;
                out += &format!("{mx:.3} {my:.3} {module:.3} {module:.3} re\n");
            }
        }
    }
    out + "f Q\n"
}

/// The payloads read from asset `id`, as symbology and text.
fn codes_of(out: &ReadOutcome, id: &str) -> Vec<(String, String)> {
    asset(out, id)
        .codes
        .iter()
        .map(|c| {
            (
                c.symbology.clone(),
                c.text.clone().or(c.base64.clone()).unwrap_or_default(),
            )
        })
        .collect()
}

const INVOICE: &str = "BT /F1 16 Tf 72 780 Td (Invoice 2026-114) Tj ET\n\
                       BT /F1 11 Tf 72 740 Td (Two chairs, 240.00 EUR) Tj ET\n\
                       BT /F1 11 Tf 72 720 Td (Pay within 14 days.) Tj ET\n";

#[test]
fn qr_in_invoice_corner_is_decoded_not_logo() {
    let m = modules(Symbology::QrCode, TICKET_URL);
    // A QR code picture in the bottom right corner, where a logo would be.
    let content = format!("{INVOICE}q 90 0 0 90 480 40 cm /P0 Do Q\n");
    let out = read_opts(
        &code_page(&content, &[code_picture(&m, 4, 4)]),
        true,
        Limits::default(),
    );
    assert_eq!(
        codes_of(&out, "page-1-pic-1"),
        [("QR Code".to_string(), TICKET_URL.to_string())]
    );
    let a = asset(&out, "page-1-pic-1");
    assert!(!a.needs_vision, "{a:#?}");
    assert_eq!(a.alt.as_deref(), Some("QR Code, box 480, 40 to 570, 130"));
    let md = markdown(&out);
    assert!(md.contains("QR Code, box 480, 40 to 570, 130"), "{md}");
    assert!(
        md.contains(&format!("QR Code: [{TICKET_URL}]({TICKET_URL})")),
        "{md}"
    );
    assert!(!md.contains("logo or small picture"), "{md}");
    // No picture of the file needs vision; the lines of the invoice kept as laid out have
    // pictures of their own.
    assert!(needing(&out).is_empty(), "{md}");
}

#[test]
fn grey_qr_logo_place_becomes_code() {
    // An 8-bit gray QR code of one pixel a module, no quiet zone, in the bottom right corner:
    // an older read took it for a logo.
    let m = modules(Symbology::QrCode, "EPC QR test 4711");
    let (dict, data) = code_picture(&m, 1, 0);
    let side = m.width as f32 * 2.0;
    let content = format!("{INVOICE}q {side} 0 0 {side} 500 40 cm /P0 Do Q\n");
    let out = read(&code_page(&content, &[(dict, data)]));
    assert_eq!(
        codes_of(&out, "page-1-pic-1"),
        [("QR Code".to_string(), "EPC QR test 4711".to_string())]
    );
    let a = asset(&out, "page-1-pic-1");
    assert!(!a.needs_vision);
    assert!(
        a.alt
            .as_deref()
            .is_some_and(|t| t.starts_with("QR Code, box ")),
        "{a:#?}"
    );
    let md = markdown(&out);
    assert!(!md.contains("logo or small picture"), "{md}");
}

#[test]
fn vector_drawn_qr_is_decoded() {
    let m = modules(Symbology::QrCode, TICKET_URL);
    let content = format!("{INVOICE}{}", vector_code(&m, 380.0, 500.0, 2.5));
    let out = read_opts(&code_page(&content, &[]), true, Limits::default());
    assert_eq!(
        codes_of(&out, "page-1-code-1"),
        [("QR Code".to_string(), TICKET_URL.to_string())]
    );
    assert!(!asset(&out, "page-1-code-1").needs_vision);
    let shown = lines(page(&out, 1));
    assert!(
        shown.contains(&"[media page-1-code-1]".to_string()),
        "{shown:?}"
    );
    // Its crop is written.
    assert!(blob(&out, "page-1-code-1").starts_with(PNG_SIGNATURE));
}

#[test]
fn aztec_vector_ticket_pixel_aligned() {
    // A rail ticket's Aztec code drawn as paths at 1.2 points a module: 2.4 pixels at the
    // page's 144 dpi, which rxing cannot read; whole pixels a module can be.
    let m = modules(Symbology::Aztec, "TICKET 0042 FRA-MUC 2026-10-21 2nd class");
    let content = format!(
        "BT /F1 12 Tf 72 780 Td (Rail ticket) Tj ET\n{}",
        vector_code(&m, 330.3, 610.7, 1.2)
    );
    let out = read(&code_page(&content, &[]));
    assert_eq!(
        codes_of(&out, "page-1-code-1"),
        [(
            "Aztec".to_string(),
            "TICKET 0042 FRA-MUC 2026-10-21 2nd class".to_string()
        )]
    );
}

#[test]
fn undecodable_code_keeps_needs_vision() {
    // A 1-bit square picture that looks like a code but holds none.
    let content = "BT /F1 12 Tf 72 780 Td (Ticket.) Tj ET\nq 85 0 0 85 480 20 cm /Im1 Do Q\n";
    let file = image_page_bits(595, 842, content, 21, 21, 1, &[0x5au8; 63]);
    let out = read_opts(&file, true, Limits::default());
    assert_eq!(needing(&out), ["page-1-pic-1"]);
    let a = asset(&out, "page-1-pic-1");
    assert!(a.codes.is_empty());
    assert!(a.code_unread);
    assert_eq!(
        a.alt.as_deref(),
        Some("small picture, box 480, 20 to 565, 105, barcode or QR code found, not decoded")
    );
    let md = markdown(&out);
    assert!(md.contains("Needs vision"), "{md}");
    assert!(!md.contains("likely a barcode"), "{md}");
}

#[test]
fn shared_code_decoded_once_at_every_place() {
    // The same code picture on three pages, at three places (at one place it would be page
    // furniture): one asset, decoded, named a code at every place.
    let m = modules(Symbology::DataMatrix, "PARCEL 00340434161094042016");
    let at = |y: u32| format!("{INVOICE}q 60 0 0 60 260 {y} cm /P0 Do Q\n");
    let (a, b, c) = (at(400), at(300), at(200));
    let out = read(&code_pages(&[&a, &b, &c], &[code_picture(&m, 4, 2)]));
    let ids: Vec<&str> = out.document.assets.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, ["page-1-pic-1"]);
    assert_eq!(
        codes_of(&out, "page-1-pic-1"),
        [(
            "Data Matrix".to_string(),
            "PARCEL 00340434161094042016".to_string()
        )]
    );
    for (n, y) in [(1, 400), (2, 300), (3, 200)] {
        let alts: Vec<String> = page(&out, n)
            .iter()
            .filter_map(|b| match b {
                Block::Media { alt, .. } => alt.clone(),
                _ => None,
            })
            .collect();
        // The codes stand at the first place; later places point there.
        let more = if n == 1 {
            String::new()
        } else {
            ", its codes are listed at its first place on page 1".to_string()
        };
        assert_eq!(
            alts,
            [format!(
                "Data Matrix, box 260, {y} to 320, {}{more}",
                y + 60
            )],
            "page {n}"
        );
    }
}

#[test]
fn decode_without_output_dir() {
    let m = modules(Symbology::QrCode, TICKET_URL);
    let content = format!("{INVOICE}q 90 0 0 90 250 400 cm /P0 Do Q\n");
    let out = read(&code_page(&content, &[code_picture(&m, 4, 4)]));
    assert!(out.blobs.is_empty());
    assert_eq!(
        codes_of(&out, "page-1-pic-1"),
        [("QR Code".to_string(), TICKET_URL.to_string())]
    );
    assert!(needing(&out).is_empty());
    let md = markdown(&out);
    assert!(md.contains(&format!("QR Code: [{TICKET_URL}]")), "{md}");
}

#[test]
fn url_payload_is_link_and_escaped() {
    let tricky = "# not a heading *x* [y](z) <b>";
    let js = "javascript:alert(1)";
    let url = "https://example.org/a_b?c=*d*";
    let pictures: Vec<(String, Vec<u8>)> = [url, tricky, js]
        .iter()
        .map(|t| code_picture(&modules(Symbology::QrCode, t), 4, 4))
        .collect();
    let content = format!(
        "{INVOICE}q 50 0 0 50 72 400 cm /P0 Do Q\nq 50 0 0 50 252 400 cm /P1 Do Q\n\
         q 50 0 0 50 432 400 cm /P2 Do Q\n"
    );
    let out = read(&code_page(&content, &pictures));
    let md = markdown(&out);
    assert!(
        md.contains(r"QR Code: [https://example.org/a_b?c=\*d\*](https://example.org/a_b?c=*d*)"),
        "{md}"
    );
    assert!(
        md.contains(r"QR Code: # not a heading \*x\* \[y\](z) &lt;b>"),
        "{md}"
    );
    // Only http and https become links.
    assert!(md.contains("QR Code: javascript:alert(1)"), "{md}");
    assert!(!md.contains("](javascript:"), "{md}");
    // The JSON keeps the payload as it is.
    assert_eq!(codes_of(&out, "page-1-pic-2")[0].1, tricky);
}

#[test]
fn binary_payload_is_base64() {
    let raw: Vec<u8> = (0u8..=255).rev().step_by(5).collect();
    let m = code::bytes(Symbology::QrCode, &raw, &Options::default()).expect("encode");
    let content = format!("{INVOICE}q 90 0 0 90 250 400 cm /P0 Do Q\n");
    let out = read(&code_page(&content, &[code_picture(&m, 4, 4)]));
    let c = &asset(&out, "page-1-pic-1").codes[0];
    assert_eq!(c.text, None);
    assert_eq!(c.bytes, raw.len() as u64);
    use base64::Engine;
    let back = base64::engine::general_purpose::STANDARD
        .decode(c.base64.as_deref().unwrap_or_default())
        .expect("base64");
    assert_eq!(back, raw);
    let md = markdown(&out);
    assert!(
        md.contains(&format!("QR Code: {} bytes, base64 `", raw.len())),
        "{md}"
    );
}

#[test]
fn code_on_a_scan_page_is_listed_with_the_page() {
    // A scanned page (one picture over all of it, no text) with a code in it: the page still
    // needs vision, and the code is read from it with its box on the page.
    let m = modules(Symbology::QrCode, TICKET_URL);
    let (qr, qw, qh) = m.gray(4, 4, 0);
    let (w, h) = (595u32, 842u32);
    let mut scan = vec![235u8; (w * h) as usize];
    for y in 0..qh {
        for x in 0..qw {
            scan[((y + 600) * w + x + 300) as usize] = qr[(y * qw + x) as usize];
        }
    }
    let content = "q 595 0 0 842 0 0 cm /Im1 Do Q\n";
    let out = read(&image_page(595, 842, content, w, h, &scan));
    assert_eq!(needing(&out), ["page-1"]);
    let a = asset(&out, "page-1");
    assert_eq!(
        codes_of(&out, "page-1"),
        [("QR Code".to_string(), TICKET_URL.to_string())]
    );
    // The code lies at x 300 to 432, y 842 - 732 = 110 to 242 points, about.
    let b = a.codes[0].bounds.expect("box");
    assert!(
        (b[0] - 300.0).abs() < 25.0 && (b[3] - 242.0).abs() < 25.0,
        "{b:?}"
    );
}

/// One page of `w` by `h` points with `extra` (for example `/Rotate 90`) in its dictionary,
/// Helvetica as `/F1` and a gray picture of 4 by 4 pixels as `/P0`.
fn pictured_page(content: &str, w: f32, h: f32, extra: &str) -> Vec<u8> {
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let (dict, data) = gray(200);
    let picture = b.stream(dict, &data);
    let cs = b.stream("", content.as_bytes());
    let kid = b.add(format!(
        "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 {w} {h}] {extra} \
         /Resources << /Font << /F1 {font} 0 R >> /XObject << /P0 {picture} 0 R >> >> \
         /Contents {cs} 0 R >>"
    ));
    b.set(
        tree,
        format!("<< /Type /Pages /Kids [{kid} 0 R] /Count 1 >>"),
    );
    b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
    b.finish(catalog)
}

/// The box of the bars of [`code128_bars`] for `text` at (`x`, `y`): from the left edge of the
/// first dark module to the right edge of the last one.
fn bars_box(text: &str, x: f32, y: f32, module: f32, height: f32) -> [f32; 4] {
    let m = modules(Symbology::Code128, text);
    let dark: Vec<u32> = (0..m.width).filter(|&c| m.dark[c as usize]).collect();
    let (first, last) = (dark[0], dark[dark.len() - 1]);
    [
        x + first as f32 * module,
        y,
        x + (last + 1) as f32 * module,
        y + height,
    ]
}

/// Asserts that the page asset of `out`, whose codes are all read, says of no part of it
/// that it looks like a code and was not decoded.
fn assert_no_doubt(out: &ReadOutcome, case: &str) {
    let a = asset(out, "page-1");
    assert!(!a.code_unread, "{case}: {:?}", a.alt);
    let alt = a.alt.as_deref().unwrap_or_default();
    assert!(
        !alt.contains("lighter line") && !alt.contains("printed part"),
        "{case}: {alt}"
    );
}

/// Asserts that the one code of `out` is the Code 128 `0000000001` boxed within 0.5 points of
/// `bars`, at `place`, and that the Markdown says so in words without the numbers.
fn assert_code_at(out: &ReadOutcome, bars: [f32; 4], place: &str, case: &str) {
    assert_eq!(needing(out), ["page-1"], "{case}");
    let a = asset(out, "page-1");
    assert_eq!(
        codes_of(out, "page-1"),
        [("Code 128".to_string(), "0000000001".to_string())],
        "{case}"
    );
    let b = a.codes[0].bounds.expect("box");
    assert!(
        b.iter()
            .zip(bars)
            .all(|(got, want)| (got - want).abs() <= 0.5),
        "{case}: {b:?}, the bars are {bars:?}"
    );
    assert_eq!(a.codes[0].place.as_deref(), Some(place), "{case}");
    assert_no_doubt(out, case);
    let md = markdown(out);
    assert!(
        md.contains(&format!("Code 128, {place}: 0000000001")),
        "{case}: {md}"
    );
    assert!(!md.contains("Code 128, box"), "{case}: {md}");
}

#[test]
fn barcode_box_is_the_bars() {
    // A page that needs vision for a picture of 300 by 200 points, with a Code 128 drawn as
    // bars beside it: the code's box is its bars, not the line the decoder read, and the
    // Markdown says where it is in words.
    let bars = code128_bars("0000000001", 100.0, 500.0, 0.8, 20.0);
    let content = format!(
        "BT /F1 11 Tf 72 780 Td (Lieferschein 0000) Tj ET\n\
         q 300 0 0 200 150 300 cm /P0 Do Q\n{bars}"
    );
    let out = read(&pictured_page(&content, 595.0, 842.0, ""));
    let want = bars_box("0000000001", 100.0, 500.0, 0.8, 20.0);
    assert_code_at(&out, want, "middle left of the page", "A4");
}

/// A page of the paper `paper` (portrait width and height) at `scale`, turned by `turn`
/// degrees (0, 90 or 270) for display, that needs vision for a picture; laid out in the frame
/// it is shown in: three lines of text, the picture and a Code 128 whose middle is at
/// (`fx`, `fy`) of the shown width and height. Returns the file and the box of the bars in
/// the shown frame.
fn turned_code_page(
    paper: (f32, f32),
    scale: f32,
    turn: u32,
    (fx, fy): (f32, f32),
) -> (Vec<u8>, [f32; 4]) {
    let (pw, ph) = (paper.0 * scale, paper.1 * scale);
    let (w, h) = if turn == 0 { (pw, ph) } else { (ph, pw) };
    let (module, height) = (0.8 * scale, 20.0 * scale);
    let m = modules(Symbology::Code128, "0000000001");
    let x = fx * w - m.width as f32 * module / 2.0;
    let y = fy * h - height / 2.0;
    let size = 11.0 * scale;
    let mut shown = String::new();
    for (k, line) in ["Lieferschein 0000", "Muster GmbH", "Musterweg 1"]
        .iter()
        .enumerate()
    {
        shown += &format!(
            "BT /F1 {size} Tf {:.2} {:.2} Td ({line}) Tj ET\n",
            0.1 * w,
            (0.70 - 0.04 * k as f32) * h
        );
    }
    shown += &format!(
        "q {:.2} 0 0 {:.2} {:.2} {:.2} cm /P0 Do Q\n",
        0.6 * w,
        0.2 * h,
        0.2 * w,
        0.22 * h
    );
    shown += &code128_bars("0000000001", x, y, module, height);
    let (content, extra) = match turn {
        0 => (shown, String::new()),
        90 => (
            format!("q 0 1 -1 0 {pw} 0 cm\n{shown}Q\n"),
            "/Rotate 90".into(),
        ),
        _ => (
            format!("q 0 -1 1 0 0 {ph} cm\n{shown}Q\n"),
            "/Rotate 270".into(),
        ),
    };
    let file = pictured_page(&content, pw, ph, &extra);
    (file, bars_box("0000000001", x, y, module, height))
}

/// The place words take thirds of the page as it is shown: the same words at every scale, on
/// A4 and Letter, and on pages turned a quarter either way.
fn barcode_boxes_at_every_scale_paper_place_and_turn(part: usize, of: usize) {
    let papers = [("A4", (595.0, 842.0)), ("Letter", (612.0, 792.0))];
    let across = [(1.0 / 6.0, "left"), (0.5, "centre"), (5.0 / 6.0, "right")];
    let up = [(1.0 / 6.0, "bottom"), (0.5, "middle"), (5.0 / 6.0, "top")];
    let mut cases = Vec::new();
    for paper in papers {
        for scale in [0.75, 1.0, 1.5] {
            for turn in [0, 90, 270] {
                for x in across {
                    for y in up {
                        cases.push((paper, scale, turn, x, y));
                    }
                }
            }
        }
    }
    let cases = common::part_of(cases, 162, part, of);
    for ((name, paper), scale, turn, (fx, hw), (fy, vw)) in cases {
        let place = match (vw, hw) {
            ("middle", "centre") => "middle of the page".to_string(),
            _ => format!("{vw} {hw} of the page"),
        };
        let (file, bars) = turned_code_page(paper, scale, turn, (fx, fy));
        let case = format!("{name} at {scale}, turned {turn}, {place}");
        assert_code_at(&read(&file), bars, &place, &case);
    }
}

common::in_parts!(
    barcode_box_is_the_bars_at_every_scale_paper_place_and_turn,
    barcode_boxes_at_every_scale_paper_place_and_turn,
    [
        part_00 = 0,
        part_01 = 1,
        part_02 = 2,
        part_03 = 3,
        part_04 = 4,
        part_05 = 5,
        part_06 = 6,
        part_07 = 7,
        part_08 = 8,
        part_09 = 9,
        part_10 = 10,
        part_11 = 11,
        part_12 = 12,
        part_13 = 13,
        part_14 = 14,
        part_15 = 15,
        part_16 = 16,
        part_17 = 17,
    ]
);

#[test]
fn figure_texts_stay_on_a_page_that_needs_vision_as_a_whole() {
    // The chart covers most of the page, so the page needs vision as a whole: the first
    // Figure is its caption, the second is written as page text.
    let content = "BT /F1 12 Tf 72 780 Td (Sales.) Tj ET\n\
                   /Figure << /MCID 0 >> BDC q 450 0 0 600 72 100 cm /C Do Q EMC\n";
    let out = read(&tagged_pages(&[(
        content,
        &["A chart of sales.", "A logo."],
    )]));
    assert_eq!(needing(&out), ["page-1"]);
    assert_eq!(
        asset(&out, "page-1").caption.as_deref(),
        Some("A chart of sales.")
    );
    let found = unmatched(&out, 1);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "A logo.");
}

#[test]
fn a_payload_of_several_lines_is_a_fenced_block() {
    let card = "BEGIN:VCARD\n# Name\n```\nN:Doe;Jane\nEND:VCARD";
    let content = format!("{INVOICE}q 60 0 0 60 250 400 cm /P0 Do Q\n");
    let out = read(&code_page(
        &content,
        &[code_picture(&modules(Symbology::QrCode, card), 3, 4)],
    ));
    assert_eq!(codes_of(&out, "page-1-pic-1")[0].1, card);
    let md = markdown(&out);
    assert!(
        md.contains("QR Code:\n\n````\nBEGIN:VCARD\n# Name\n```\nN:Doe;Jane\nEND:VCARD\n````"),
        "{md}"
    );
}

#[test]
fn a_small_code_on_a_very_large_page_is_read_at_a_fine_scale() {
    // A page of 14,400 by 14,400 points renders at 0.28 pixels a point: a code of 60 points
    // would be 17 pixels. Its crop is rendered again at 144 dpi.
    let m = modules(Symbology::QrCode, TICKET_URL);
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let (dict, data) = code_picture(&m, 4, 4);
    let image = b.stream(&dict, &data);
    let c = b.stream(
        "",
        b"BT /F1 200 Tf 300 14000 Td (A large plan.) Tj ET\nq 60 0 0 60 7000 7000 cm /P0 Do Q\n",
    );
    let kid = b.add(format!(
        "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 14400 14400] \
         /Resources << /Font << /F1 {font} 0 R >> /XObject << /P0 {image} 0 R >> >> \
         /Contents {c} 0 R >>"
    ));
    b.set(
        tree,
        format!("<< /Type /Pages /Kids [{kid} 0 R] /Count 1 >>"),
    );
    b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
    let out = read_opts(&b.finish(catalog), true, Limits::default());
    assert_eq!(
        codes_of(&out, "page-1-pic-1"),
        [("QR Code".to_string(), TICKET_URL.to_string())]
    );
    // The file is the crop at 144 dpi: 60 points and the margin.
    let (w, h) = png_size(blob(&out, "page-1-pic-1"));
    assert!(w >= 120 && h >= 120, "{w} by {h}");
}

#[test]
fn dense_vector_codes_are_found() {
    // Payment codes are often drawn as paths with small modules: a version 4 code at half a
    // point a module and a version 10 one at one point.
    let v4 = modules(Symbology::QrCode, &"epc 4711 ".repeat(6));
    let v10 = modules(
        Symbology::QrCode,
        &"spc 0200 1 ch4431999123000889012 ".repeat(7),
    );
    assert!(
        v4.width >= 33 && v10.width >= 57,
        "{} {}",
        v4.width,
        v10.width
    );
    for (m, module) in [(&v4, 0.5), (&v10, 1.0)] {
        let content = format!("{INVOICE}{}", vector_code(m, 300.0, 300.0, module));
        let out = read(&code_page(&content, &[]));
        let found: Vec<usize> = common::pictures(&out)
            .iter()
            .map(|a| a.codes.len())
            .collect();
        assert_eq!(
            found,
            [1],
            "{} modules at {module}: {:#?}",
            m.width,
            out.document.assets
        );
    }
}

// ---------------------------------------------------------------------------------------
// Codes with damaged modules.

/// `m` with its data modules flipped in a band through the middle (the finders kept): it
/// keeps the look of a code and no longer decodes.
fn spoiled(m: &code::Modules) -> code::Modules {
    let mut out = m.clone();
    let n = m.width as usize;
    // Every module outside the three finder corners flipped in a checker pattern.
    for r in 0..n {
        for c in 0..n {
            let corner = (r < 8 && c < 8) || (r < 8 && c >= n - 8) || (r >= n - 8 && c < 8);
            if !corner && (r + c) % 2 == 0 {
                out.dark[r * n + c] = !out.dark[r * n + c];
            }
        }
    }
    out
}

#[test]
fn a_drawing_that_looks_like_a_code_but_gives_none_is_listed() {
    let m = spoiled(&modules(Symbology::QrCode, TICKET_URL));
    let content = format!("{INVOICE}{}", vector_code(&m, 300.0, 400.0, 2.0));
    let out = read_opts(&code_page(&content, &[]), true, Limits::default());
    let a = asset(&out, "page-1-code-1");
    assert!(a.codes.is_empty());
    assert!(a.needs_vision);
    assert!(a.code_unread);
    assert_eq!(
        a.alt.as_deref(),
        Some(
            "a drawing that looks like a barcode or QR code, box 300, 400 to 350, 450, not decoded"
        )
    );
    assert!(blob(&out, "page-1-code-1").starts_with(PNG_SIGNATURE));
    let md = markdown(&out);
    assert!(md.contains("Needs vision"), "{md}");
}

/// A page with `content` drawn in one path filled with `color` (`0 g` for black).
fn drawing_page(content: &str) -> Vec<u8> {
    code_page(&format!("{INVOICE}{content}"), &[])
}

#[test]
fn drawings_that_are_not_codes_are_not_listed() {
    let cells = |list: Vec<(f32, f32, f32, f32)>, color: &str| {
        let mut c = format!("q {color}\n");
        for (x, y, w, h) in list {
            c += &format!("{x} {y} {w} {h} re\n");
        }
        c + "f Q\n"
    };
    let mut cases: Vec<(&str, String)> = Vec::new();
    // A ruled table: thin lines as filled rectangles.
    let mut rules: Vec<(f32, f32, f32, f32)> = (0..11)
        .map(|k| (50.0 + k as f32 * 25.0, 100.0, 0.5, 150.0))
        .collect();
    rules.extend((0..31).map(|k| (50.0, 100.0 + k as f32 * 5.0, 250.0, 0.5)));
    cases.push(("ruled table", cells(rules, "0 g")));
    // A checkerboard of 12 by 12 cells of 10 points.
    let checker: Vec<(f32, f32, f32, f32)> = (0..144)
        .filter(|k| (k / 12 + k % 12) % 2 == 0)
        .map(|k| {
            (
                50.0 + (k % 12) as f32 * 10.0,
                100.0 + (k / 12) as f32 * 10.0,
                10.0,
                10.0,
            )
        })
        .collect();
    cases.push(("checkerboard", cells(checker.clone(), "0 g")));
    // The same in white.
    cases.push(("white squares", cells(checker, "1 g")));
    // Zebra rows of a table.
    cases.push((
        "zebra rows",
        cells(
            (0..20)
                .map(|k| (50.0, 100.0 + k as f32 * 24.0, 480.0, 12.0))
                .collect(),
            "0.9 g",
        ),
    ));
    // A heatmap of 20 by 20 cells of 8 points, half filled.
    let mut state = 11u32;
    let heat: Vec<(f32, f32, f32, f32)> = (0..400)
        .filter(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state.is_multiple_of(2)
        })
        .map(|k| {
            (
                50.0 + (k % 20) as f32 * 8.0,
                100.0 + (k / 20) as f32 * 8.0,
                8.0,
                8.0,
            )
        })
        .collect();
    cases.push(("heatmap", cells(heat, "0.2 g")));
    // A bar chart and 40 equal bars.
    cases.push((
        "bar chart",
        cells(
            (0..30)
                .map(|k| {
                    (
                        50.0 + k as f32 * 6.0,
                        100.0,
                        4.0,
                        10.0 + (k * 37 % 50) as f32,
                    )
                })
                .collect(),
            "0 g",
        ),
    ));
    cases.push((
        "equal bars",
        cells(
            (0..40)
                .map(|k| (50.0 + k as f32 * 2.0, 100.0, 1.0, 40.0))
                .collect(),
            "0 g",
        ),
    ));
    for (name, content) in cases {
        let out = read(&drawing_page(&content));
        assert!(
            common::pictures(&out).is_empty(),
            "{name}: {:#?}",
            out.document.assets
        );
    }
}

#[test]
fn vertical_code_128_is_read() {
    // A Code 128 picture turned a quarter by its matrix, and the same code drawn as bars lying
    // down.
    let m = modules(Symbology::Code128, "RZ-2026-1021");
    let (dict, data) = code_picture(&m, 3, 10);
    let content = format!("{INVOICE}q 0 200 -60 0 300 300 cm /P0 Do Q\n");
    let out = read(&code_page(&content, &[(dict, data)]));
    let got: Vec<(String, String)> = out
        .document
        .assets
        .iter()
        .flat_map(|a| {
            a.codes
                .iter()
                .map(|c| (c.symbology.clone(), c.text.clone().unwrap_or_default()))
        })
        .collect();
    assert_eq!(
        got,
        [("Code 128".to_string(), "RZ-2026-1021".to_string())],
        "picture"
    );
    let mut bars = String::from("q 0 g\n");
    for col in 0..m.width {
        if m.dark[col as usize] {
            bars += &format!("200 {:.2} 40 0.8 re\n", 300.0 + col as f32 * 0.8);
        }
    }
    bars += "f Q\n";
    let out = read(&drawing_page(&bars));
    assert_eq!(
        codes_of(&out, "page-1-code-1"),
        [("Code 128".to_string(), "RZ-2026-1021".to_string())],
        "paths"
    );
}

#[test]
fn pdf417_drawn_as_paths_is_read() {
    // A boarding pass code drawn at 0.9 points a module, rows 3 modules high.
    const BCBP: &str = "M1DOE/JOHN            EABC123 FRAJFKLH 0400 290Y012A0012 100";
    let m = modules(Symbology::Pdf417, BCBP);
    let module = 0.9f32;
    let mut c = String::from("q 0 g\n");
    for row in 0..m.height {
        // Runs of dark modules in a row, as rectangles.
        let mut col = 0;
        while col < m.width {
            if m.dark[(row * m.width + col) as usize] {
                let start = col;
                while col < m.width && m.dark[(row * m.width + col) as usize] {
                    col += 1;
                }
                let x = 100.0 + start as f32 * module;
                let y = 500.0 + (m.height - 1 - row) as f32 * module;
                c += &format!(
                    "{x:.3} {y:.3} {:.3} {module:.3} re\n",
                    (col - start) as f32 * module
                );
            } else {
                col += 1;
            }
        }
    }
    c += "f Q\n";
    let out = read(&drawing_page(&c));
    assert_eq!(
        codes_of(&out, "page-1-code-1"),
        [("PDF417".to_string(), BCBP.to_string())]
    );
}

#[test]
fn a_code_in_the_page_furniture_is_named_once() {
    // The same Data Matrix at the same place on four pages: page furniture, read once and
    // named once, at its first place, with its pages.
    let m = modules(Symbology::DataMatrix, "DOC-ID 2026-114");
    let content = format!("{INVOICE}q 40 0 0 40 520 20 cm /P0 Do Q\n");
    let out = read(&code_pages(
        &[&content, &content, &content, &content],
        &[code_picture(&m, 4, 2)],
    ));
    let ids: Vec<&str> = out.document.assets.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, ["page-1-pic-1"]);
    assert_eq!(
        codes_of(&out, "page-1-pic-1"),
        [("Data Matrix".to_string(), "DOC-ID 2026-114".to_string())]
    );
    let media: Vec<String> = (1..=4)
        .flat_map(|n| lines(page(&out, n)))
        .filter(|l| l.starts_with("[media"))
        .collect();
    assert_eq!(media, ["[media page-1-pic-1]"]);
    let alt = page(&out, 1)
        .iter()
        .find_map(|b| match b {
            Block::Media { alt, .. } => alt.clone(),
            _ => None,
        })
        .unwrap_or_default();
    assert_eq!(alt, "Data Matrix, box 520, 20 to 560, 60, on pages 1 to 4");
}

#[test]
fn a_small_8_bit_code_finer_than_the_page_render_is_read_again() {
    // A version 10 QR code of one pixel a module drawn at 30 points: 1 pixel a module at the
    // page's 144 dpi, which does not read; at its own resolution three times, it does.
    let m = modules(
        Symbology::QrCode,
        &"spc 0200 1 ch4431999123000889012 ".repeat(7),
    );
    let (dict, data) = code_picture(&m, 1, 0);
    let content = format!("{INVOICE}q 30 0 0 30 300 400 cm /P0 Do Q\n");
    let out = read(&code_page(&content, &[(dict, data)]));
    assert_eq!(
        codes_of(&out, "page-1-pic-1").len(),
        1,
        "{:#?}",
        out.document.assets
    );
}

#[test]
fn many_codes_in_one_picture_stop_at_the_picture_cap() {
    // A page picture with 60 different QR codes: 50 are kept, one loss says so.
    let codes: Vec<(Vec<u8>, u32, u32)> = (0..60)
        .map(|k| modules(Symbology::QrCode, &format!("CODE-{k:02}")).gray(3, 4, 0))
        .collect();
    let (cw, ch) = (codes[0].1, codes[0].2);
    let (w, h) = (cw * 6, ch * 10);
    let mut sheet = vec![255u8; (w * h) as usize];
    for (k, (g, gw, gh)) in codes.iter().enumerate() {
        let (ox, oy) = ((k as u32 % 6) * cw, (k as u32 / 6) * ch);
        for row in 0..*gh {
            let to = ((oy + row) * w + ox) as usize;
            sheet[to..to + *gw as usize]
                .copy_from_slice(&g[(row * gw) as usize..((row + 1) * gw) as usize]);
        }
    }
    let content = "q 595 0 0 842 0 0 cm /Im1 Do Q\n";
    let out = read(&image_page(595, 842, content, w, h, &sheet));
    let a = asset(&out, "page-1");
    assert_eq!(a.codes.len(), 50, "{:#?}", out.document.losses);
    assert!(
        out.document
            .losses
            .iter()
            .any(|l| l.what.contains("hold more than 50 codes each") && l.why == LossReason::Limit),
        "{:#?}",
        out.document.losses
    );
}

#[test]
fn page_furniture_does_not_move_figure_texts() {
    // A logo at one place on three pages is page furniture. The Figure of page 2 marks text,
    // not a picture: its alt text stays at the end of the page, as without the logo.
    let page = |n: u32| {
        format!(
            "q 30 0 0 30 500 790 cm /L Do Q\n\
             BT /F1 12 Tf 72 700 Td (Body of page {n}.) Tj ET\n\
             /P << /MCID 0 >> BDC BT /F1 12 Tf 72 650 Td (A note.) Tj ET EMC\n"
        )
    };
    let (p1, p2, p3) = (page(1), page(2), page(3));
    let out = read(&tagged_pages(&[
        (&p1, &[]),
        (&p2, &["A chart of sales."]),
        (&p3, &[]),
    ]));
    let shown = lines(page_blocks(&out, 2));
    assert_eq!(
        shown.last().map(String::as_str),
        Some("Figure (not matched to a picture): A chart of sales."),
        "{shown:?}"
    );
    listed_once(
        &out,
        "logo or small picture, box 500, 790 to 530, 820, on pages 1 to 3",
    );
}

fn page_blocks(out: &ReadOutcome, n: u32) -> &[Block] {
    page(out, n)
}

#[test]
fn vector_codes_in_any_color_are_read() {
    // Orange, green and light grey modules, and white modules on a black square.
    let m = modules(Symbology::QrCode, TICKET_URL);
    let colored = |color: &str| {
        vector_code(&m, 300.0, 400.0, 2.0).replacen("q 0 g", &format!("q {color}"), 1)
    };
    // An inverted code: its dark modules white on a black square with a black quiet zone.
    let mut white = String::from("q 0 g 290 390 70 70 re f Q\n");
    white += &vector_code(&m, 300.0, 400.0, 2.0).replacen("q 0 g", "q 1 g", 1);
    for (name, content) in [
        ("orange", colored("1 0.6 0 rg")),
        ("green", colored("0.2 0.8 0.3 rg")),
        ("light grey", colored("0.65 g")),
        ("white on black", white),
    ] {
        let out = read(&drawing_page(&content));
        let got: Vec<String> = out
            .document
            .assets
            .iter()
            .flat_map(|a| a.codes.iter().map(|c| c.text.clone().unwrap_or_default()))
            .collect();
        assert_eq!(
            got,
            [TICKET_URL.to_string()],
            "{name}: {:#?}",
            out.document.assets
        );
    }
}

/// A code drawn with modules under half a point is no set of separator marks: its modules
/// are square. Beside it, a boxed amount with a drawn decimal mark is still read, and
/// the code is still found.
#[test]
fn qr_modules_are_not_marks() {
    let m = modules(Symbology::QrCode, &"epc 4711 ".repeat(6));
    // Data line in Courier from x 72 at 9.5 points (5.7 points a character): the mark stands
    // between the fourth and the fifth digit.
    // No amount with a point (as in the invoice text of the other tests): the file's own
    // amounts write the decimal comma.
    let content = format!(
        "BT /F1 16 Tf 72 780 Td (Rechnung 2026-114) Tj ET\n\
         {}BT /F2 9.5 Tf 72 600 Td (123456) Tj ET\n\
         BT /F2 9.5 Tf 72 584 Td (Summe 9.876,54) Tj ET\n\
         BT /F2 9.5 Tf 72 570 Td (Netto 1.234,56) Tj ET\n\
         {:.2} 599.5 0.24 2 re f\n",
        vector_code(&m, 120.0, 590.0, 0.45),
        72.0 + 4.0 * 5.7 - 0.12,
    );
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let helvetica = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let courier = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>");
    let cs = b.stream("", content.as_bytes());
    let kid = b.add(format!(
        "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] \
         /Resources << /Font << /F1 {helvetica} 0 R /F2 {courier} 0 R >> >> /Contents {cs} 0 R >>"
    ));
    b.set(
        tree,
        format!("<< /Type /Pages /Kids [{kid} 0 R] /Count 1 >>"),
    );
    b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
    let out = read(&b.finish(catalog));
    let found: Vec<usize> = out.document.assets.iter().map(|a| a.codes.len()).collect();
    assert_eq!(found, [1], "{:#?}", out.document.assets);
    let text = common::all_text(&out);
    assert!(text.contains("1234,56"), "{text}");
    // Neither the Markdown nor the JSON holds a placeholder of Rezzer (U+FDD0 to U+FDEF).
    let md = rezzer_render::render(
        &out.document,
        out.completeness,
        &rezzer_render::RenderOptions::default(),
    );
    let json = serde_json::to_string(&out.document).expect("json");
    let placeholder = |c: char| ('\u{FDD0}'..='\u{FDEF}').contains(&c);
    assert!(
        !md.contains(placeholder) && !json.contains(placeholder),
        "{md}"
    );
}

// ---------------------------------------------------------------------------------------
// Codes

#[test]
fn drawn_codes_of_every_module_and_height_are_listed_once_at_their_bars() {
    // A Code 128 drawn as bars on an A4 page that needs vision, its module and its height
    // varied on their own and at three places: each is found as a drawn code, listed once,
    // boxed by its bars, and said where it is.
    let places = [
        (0.15, 0.85, "top left of the page"),
        (0.5, 0.5, "middle of the page"),
        (0.85, 0.15, "bottom right of the page"),
    ];
    for module in [0.5, 0.8, 1.2] {
        for height in [3.0, 5.0, 8.0, 20.0, 40.0, 80.0, 150.0] {
            for (fx, fy, place) in places {
                let m = modules(Symbology::Code128, "0000000001");
                let x = fx * 595.0 - m.width as f32 * module / 2.0;
                let y = fy * 842.0 - height / 2.0;
                let bars = code128_bars("0000000001", x, y, module, height);
                let content = format!(
                    "BT /F1 11 Tf 72 790 Td (Lieferschein 0000) Tj ET\n\
                     q 200 0 0 150 300 450 cm /P0 Do Q\n{bars}"
                );
                let out = read(&pictured_page(&content, 595.0, 842.0, ""));
                let want = bars_box("0000000001", x, y, module, height);
                let case = format!("module {module}, height {height}, {place}");
                assert_code_at(&out, want, place, &case);
            }
        }
    }
}

#[test]
fn a_code_in_a_scanned_page_is_listed_once_at_its_bars() {
    // A scanned page (one picture over all of it, no text) with a Code 128 in its pixels: the
    // code has no region of its own, so the page read gives its box. It is listed once (the
    // decoder may read it along two lines), and its box is its bars, not the line read.
    let m = modules(Symbology::Code128, "0000000001");
    for res in [1u32, 2] {
        let (w, h) = (595 * res, 842 * res);
        for px in [2u32, 3] {
            for bar in [20u32, 40, 80, 120, 200] {
                let mut scan = vec![235u8; (w * h) as usize];
                let (x0, top) = (300 * res, 200 * res);
                for y in top..top + bar {
                    for c in 0..m.width {
                        if m.dark[c as usize] {
                            let at = (y * w + x0 + c * px) as usize;
                            scan[at..at + px as usize].fill(0);
                        }
                    }
                }
                let content = "q 595 0 0 842 0 0 cm /Im1 Do Q\n";
                let out = read(&image_page(595, 842, content, w, h, &scan));
                let case = format!("{res} pixels a point, {px} pixels a module, bars {bar} high");
                assert_eq!(
                    codes_of(&out, "page-1"),
                    [("Code 128".to_string(), "0000000001".to_string())],
                    "{case}"
                );
                // y grows down in the picture and up on the page.
                let dark: Vec<u32> = (0..m.width).filter(|&c| m.dark[c as usize]).collect();
                let pt = |v: u32| v as f32 / res as f32;
                let want = [
                    pt(x0 + dark[0] * px),
                    pt(h - top - bar),
                    pt(x0 + (dark[dark.len() - 1] + 1) * px),
                    pt(h - top),
                ];
                let b = asset(&out, "page-1").codes[0].bounds.expect("box");
                assert!(
                    b.iter()
                        .zip(want)
                        .all(|(got, want)| (got - want).abs() <= 1.5),
                    "{case}: {b:?}, the bars are {want:?}"
                );
                assert_no_doubt(&out, &case);
            }
        }
    }
}

#[test]
fn two_equal_codes_too_close_to_tell_apart_are_said_not_decoded() {
    // Two equal codes side by side, closer than their quiet zone, on a page that needs vision:
    // neither decodes, and the page says that a drawing there looks like a code and was not
    // decoded. Farther apart, both are read, each at its own bars.
    let m = modules(Symbology::Code128, "0000000001");
    let width = m.width as f32 * 0.8;
    for gap in [1.0, 2.0, 3.0] {
        let bars = code128_bars("0000000001", 330.0, 700.0, 0.8, 20.0)
            + &code128_bars("0000000001", 330.0 + width + gap, 700.0, 0.8, 20.0);
        let content = format!(
            "BT /F1 11 Tf 72 790 Td (Lieferschein 0000) Tj ET\n\
             q 200 0 0 150 40 450 cm /P0 Do Q\n{bars}"
        );
        let out = read(&pictured_page(&content, 595.0, 842.0, ""));
        let a = asset(&out, "page-1");
        assert!(a.codes.is_empty(), "{gap} apart: {:?}", a.codes);
        assert!(a.code_unread, "{gap} apart");
        let words = "a drawing that looks like a barcode or QR code, top right of the page, \
                     not decoded";
        assert!(
            a.alt.as_deref().is_some_and(|t| t.contains(words)),
            "{gap} apart: {:?}",
            a.alt
        );
        assert!(markdown(&out).contains(words), "{gap} apart");
    }
    let x2 = 330.0 + width + 6.0;
    let bars = code128_bars("0000000001", 330.0, 700.0, 0.8, 20.0)
        + &code128_bars("0000000001", x2, 700.0, 0.8, 20.0);
    let content = format!("q 200 0 0 150 40 450 cm /P0 Do Q\n{bars}");
    let out = read(&pictured_page(&content, 595.0, 842.0, ""));
    let a = asset(&out, "page-1");
    let mut boxes: Vec<[f32; 4]> = a.codes.iter().filter_map(|c| c.bounds).collect();
    boxes.sort_by(|p, q| p[0].total_cmp(&q[0]));
    let want = [
        bars_box("0000000001", 330.0, 700.0, 0.8, 20.0),
        bars_box("0000000001", x2, 700.0, 0.8, 20.0),
    ];
    assert_eq!(boxes.len(), 2, "{:?}", a.codes);
    for (b, w) in boxes.iter().zip(want) {
        assert!(
            b.iter().zip(w).all(|(got, want)| (got - want).abs() <= 0.5),
            "{b:?}, the bars are {w:?}"
        );
    }
    assert!(!a.code_unread);
}

/// A scanned A4 page of `res` pixels a point (one gray picture over all of it, no text) with
/// the copies `which` (0 and 1) of a Code 128 `0000000001`, the second `gap` modules after the
/// first, side by side (or one over the other),
/// `px` pixels a module and bars `bar` pixels high, the ink grown by `gain` pixels and the
/// picture blurred `blur` times by a 3 by 3 box. The file and the box of each copy's bars on
/// the page in points (before the gain and the blur).
#[allow(clippy::too_many_arguments)]
fn soft_scan(
    res: u32,
    px: u32,
    bar: u32,
    gain: u32,
    blur: u32,
    which: &[u32],
    gap: u32,
    beside: bool,
) -> (Vec<u8>, Vec<[f32; 4]>) {
    let m = modules(Symbology::Code128, "0000000001");
    let (w, h) = (595 * res, 842 * res);
    let mut scan = vec![235u8; (w * h) as usize];
    let dark: Vec<u32> = (0..m.width).filter(|&c| m.dark[c as usize]).collect();
    let mut boxes = Vec::new();
    for &k in which {
        let (x0, top) = if beside {
            (40 * res + k * (m.width + gap) * px, 200 * res)
        } else {
            (40 * res, 200 * res + k * (bar + gap * px))
        };
        for y in top..top + bar {
            for c in &dark {
                let a = (x0 + c * px).saturating_sub(gain);
                let z = x0 + c * px + px + gain;
                scan[(y * w + a) as usize..(y * w + z) as usize].fill(0);
            }
        }
        let pt = |v: u32| v as f32 / res as f32;
        boxes.push([
            pt(x0 + dark[0] * px),
            pt(h - top - bar),
            pt(x0 + (dark[dark.len() - 1] + 1) * px),
            pt(h - top),
        ]);
    }
    for _ in 0..blur {
        let src = scan.clone();
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let mut s = 0u32;
                for dy in 0..3 {
                    for dx in 0..3 {
                        s += u32::from(src[((y + dy - 1) * w + x + dx - 1) as usize]);
                    }
                }
                scan[(y * w + x) as usize] = (s / 9) as u8;
            }
        }
    }
    let content = "q 595 0 0 842 0 0 cm /Im1 Do Q\n";
    (image_page(595, 842, content, w, h, &scan), boxes)
}

#[test]
fn blurred_and_inked_codes_in_a_scan_are_listed_once_each_at_their_bars() {
    // A scan blurs a code and spreads its ink: a code read is listed once, boxed by its bars;
    // and where each alone is read, two equal codes apart (past their quiet zone, side by side
    // or one over the other) are both listed, each at its own bars.
    let near = |b: [f32; 4], want: [f32; 4], tol: f32| {
        b.iter()
            .zip(want)
            .all(|(got, want)| (got - want).abs() <= tol)
    };
    let mut read_some = 0;
    let code_modules = modules(Symbology::Code128, "0000000001").width;
    // At one pixel a point the page read reads none of these: the cases are at two.
    for res in [2u32] {
        for px in [2u32, 4, 6] {
            for gain in [0u32, 1] {
                for blur in [1u32, 2] {
                    for bar in [40u32] {
                        let case = format!(
                            "{res} pixels a point, {px} a module, gain {gain}, blur {blur}, \
                             bars {bar}"
                        );
                        let tol = (gain + blur + 2) as f32 / res as f32;
                        let (file, boxes) = soft_scan(res, px, bar, gain, blur, &[0], 0, true);
                        let out = read(&file);
                        let codes = &asset(&out, "page-1").codes;
                        assert!(codes.len() <= 1, "{case}: {codes:?}");
                        let Some(c) = codes.first() else { continue };
                        read_some += 1;
                        let b = c.bounds.expect("box");
                        assert!(near(b, boxes[0], tol), "{case}: {b:?} for {:?}", boxes[0]);
                        assert_no_doubt(&out, &case);
                        for (gap, beside) in [(8, true), (12, true), (3, false)] {
                            // Both on the page.
                            let width = 40 * res + (2 * code_modules + gap) * px;
                            if beside && width + 20 * res > 595 * res {
                                continue;
                            }
                            // The second where it stands alone is read too.
                            let (alone, _) = soft_scan(res, px, bar, gain, blur, &[1], gap, beside);
                            if asset(&read(&alone), "page-1").codes.len() != 1 {
                                continue;
                            }
                            let (file, boxes) =
                                soft_scan(res, px, bar, gain, blur, &[0, 1], gap, beside);
                            let out = read(&file);
                            let mut found: Vec<[f32; 4]> = asset(&out, "page-1")
                                .codes
                                .iter()
                                .filter_map(|c| c.bounds)
                                .collect();
                            found.sort_by(|p, q| p[0].total_cmp(&q[0]).then(p[1].total_cmp(&q[1])));
                            let mut want = boxes.clone();
                            want.sort_by(|p, q| p[0].total_cmp(&q[0]).then(p[1].total_cmp(&q[1])));
                            let case = format!("{case}, {gap} modules apart, beside {beside}");
                            assert_eq!(found.len(), 2, "{case}: {found:?}");
                            for (b, w) in found.iter().zip(&want) {
                                assert!(near(*b, *w, tol), "{case}: {b:?} for {w:?}");
                            }
                            assert_no_doubt(&out, &case);
                        }
                    }
                }
            }
        }
    }
    // Most of these are too faint for the page read; those read are the cases that count.
    assert!(read_some >= 4, "{read_some}");
}

/// `n` different Code 128 drawn as bars of `module` points, 20 points high, two by two from
/// the bottom left, and the box of each one's bars.
fn many_drawn_codes(n: usize, module: f32) -> (String, Vec<[f32; 4]>) {
    let mut bars = String::new();
    let mut boxes = Vec::new();
    for k in 0..n {
        let (x, y) = (60.0 + (k % 2) as f32 * 260.0, 60.0 + (k / 2) as f32 * 60.0);
        let text = format!("{:010}", k + 1);
        bars += &code128_bars(&text, x, y, module, 20.0);
        boxes.push(bars_box(&text, x, y, module, 20.0));
    }
    (bars, boxes)
}

#[test]
fn drawn_codes_past_the_page_cap_are_said() {
    // A page reads at most 8 drawings that look like codes. Past them none is dropped
    // without a word: on a page that needs no vision the drawings left out are a loss with
    // their count; on a page that needs vision each one the page's own read gave no code is
    // named in the page's alt text as not scanned, with a loss that says why.
    for n in [9usize, 12] {
        let (bars, _) = many_drawn_codes(n, 0.8);
        let content = format!("BT /F1 11 Tf 72 790 Td (Lieferschein 0000) Tj ET\n{bars}");
        let out = read(&pictured_page(&content, 595.0, 842.0, ""));
        let codes: usize = out.document.assets.iter().map(|a| a.codes.len()).sum();
        assert_eq!(codes, 8, "{n} codes");
        let past = n - 8;
        let loss = out
            .document
            .losses
            .iter()
            .find(|l| {
                l.what
                    .contains("like a barcode or QR code than a page reads")
            })
            .unwrap_or_else(|| panic!("{n} codes: {:#?}", out.document.losses));
        assert!(
            loss.what.contains(&format!("{past} more drawing")) && loss.what.contains("at most 8"),
            "{n} codes: {}",
            loss.what
        );
        assert_eq!(loss.why, LossReason::Limit, "{n} codes");
        // Too fine for the page's render: only the finer look reads them.
        let (bars, _) = many_drawn_codes(n, 0.3);
        let content = format!(
            "BT /F1 11 Tf 72 790 Td (Lieferschein 0000) Tj ET\n\
             q 200 0 0 150 300 600 cm /P0 Do Q\n{bars}"
        );
        let out = read(&pictured_page(&content, 595.0, 842.0, ""));
        assert_eq!(needing(&out), ["page-1"], "{n} codes");
        let a = asset(&out, "page-1");
        assert_eq!(a.codes.len(), 8, "{n} codes: {:?}", a.codes);
        assert!(a.code_unread, "{n} codes");
        let alt = a.alt.clone().unwrap_or_default();
        let said = alt
            .matches("a drawing that looks like a barcode or QR code")
            .count();
        assert_eq!(said, past, "{n} codes: {alt}");
        assert_eq!(alt.matches("not scanned").count(), past, "{n} codes: {alt}");
        let loss = out
            .document
            .losses
            .iter()
            .find(|l| l.what.contains("at most 8"))
            .unwrap_or_else(|| panic!("{n} codes: {:#?}", out.document.losses));
        assert_eq!(loss.why, LossReason::Limit, "{n} codes");
    }
}

#[test]
fn drawn_codes_past_the_page_cap_that_the_page_read_reads_are_not_said() {
    // Past the 8 parts a page renders again, a drawing whose code the page's own read gave is
    // read: it is neither named nor counted, and no loss says it was not looked at.
    for n in [9usize, 18, 19, 20, 24] {
        let mut bars = String::new();
        for k in 0..n {
            let (x, y) = (40.0 + (k % 3) as f32 * 180.0, 60.0 + (k / 3) as f32 * 45.0);
            bars += &code128_bars(&format!("{:010}", k + 1), x, y, 1.0, 30.0);
        }
        let content = format!(
            "BT /F1 11 Tf 72 790 Td (Lieferschein 0000) Tj ET\n\
             q 200 0 0 150 300 600 cm /P0 Do Q\n{bars}"
        );
        let out = read(&pictured_page(&content, 595.0, 842.0, ""));
        let case = format!("{n} codes");
        assert_eq!(asset(&out, "page-1").codes.len(), n, "{case}");
        assert_no_doubt(&out, &case);
        assert!(
            !out.document
                .losses
                .iter()
                .any(|l| l.what.contains("finer scale")),
            "{case}: {:#?}",
            out.document.losses
        );
    }
}

#[test]
fn drawings_past_the_page_cap_that_give_no_code_are_said_once() {
    // Twin codes 2 modules apart give no code. Past the 8 parts a page renders again, each
    // such drawing is said once: named, or past the named ones counted, never again as a
    // printed part of the render.
    let width = modules(Symbology::Code128, "0000000001").width as f32;
    for n in [12usize, 19, 20, 22] {
        let mut bars = String::new();
        for k in 0..n {
            let (x, y) = (40.0 + (k % 2) as f32 * 260.0, 60.0 + (k / 2) as f32 * 45.0);
            bars += &code128_bars("0000000001", x, y, 1.0, 30.0);
            bars += &code128_bars("0000000001", x + width + 2.0, y, 1.0, 30.0);
        }
        let content = format!(
            "BT /F1 11 Tf 72 790 Td (Lieferschein 0000) Tj ET\n\
             q 200 0 0 150 300 600 cm /P0 Do Q\n{bars}"
        );
        let out = read(&pictured_page(&content, 595.0, 842.0, ""));
        let a = asset(&out, "page-1");
        let alt = a.alt.clone().unwrap_or_default();
        let case = format!("{n} drawings: {alt}");
        assert!(a.codes.is_empty(), "{case}");
        assert!(a.code_unread, "{case}");
        assert!(!alt.contains("printed part"), "{case}");
        let named = alt
            .matches("a drawing that looks like a barcode or QR code")
            .count();
        let counted: usize = alt
            .split(", ")
            .find_map(|w| {
                w.strip_suffix(" more parts that look like a barcode or QR code")
                    .or_else(|| w.strip_suffix(" more part that looks like a barcode or QR code"))
            })
            .map_or(0, |k| k.parse().expect("count"));
        assert_eq!(named + counted, n, "{case}");
        if n == 19 {
            assert!(alt.contains("1 more part that looks like"), "{case}");
        }
    }
}

/// A crisp scanned A4 page of `res` pixels a point (one gray picture over all of it, no text)
/// with a Code 128 `0000000001` of `px` pixels a module and bars `bar` pixels high at each of
/// `lefts` (the left edge of its first module, in points from the left edge of the page), cut
/// at the edge of the page.
fn crisp_scan(res: u32, px: u32, bar: u32, lefts: &[f32]) -> Vec<u8> {
    blurred_scan(res, px, bar, lefts, 0)
}

/// [`crisp_scan`] blurred `blur` times by a 3 by 3 box.
fn blurred_scan(res: u32, px: u32, bar: u32, lefts: &[f32], blur: u32) -> Vec<u8> {
    let m = modules(Symbology::Code128, "0000000001");
    let (w, h) = (595 * res, 842 * res);
    let mut scan = vec![235u8; (w * h) as usize];
    let top = 200 * res;
    for &left in lefts {
        let x0 = (left * res as f32).round() as u32;
        for y in top..top + bar {
            for c in (0..m.width).filter(|&c| m.dark[c as usize]) {
                let (a, z) = ((x0 + c * px).min(w), (x0 + c * px + px).min(w));
                scan[(y * w + a) as usize..(y * w + z) as usize].fill(0);
            }
        }
    }
    for _ in 0..blur {
        let src = scan.clone();
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let mut s = 0u32;
                for dy in 0..3 {
                    for dx in 0..3 {
                        s += u32::from(src[((y + dy - 1) * w + x + dx - 1) as usize]);
                    }
                }
                scan[(y * w + x) as usize] = (s / 9) as u8;
            }
        }
    }
    image_page(595, 842, "q 595 0 0 842 0 0 cm /Im1 Do Q\n", w, h, &scan)
}

#[test]
fn twin_codes_by_the_edge_of_a_scan_are_said() {
    // Two equal codes 7 or 8 modules apart (past their quiet zone) at 1 pixel a point, the
    // second cut by the edge of the page by a few modules: together wider than any code, they
    // are no silent gap. Both are listed, or the page says a part of it looks like a code and
    // was not decoded. At 4 pixels a module only the first fits whole; the second keeps too
    // few bars to be a code, but the first is listed or said.
    let m = modules(Symbology::Code128, "0000000001");
    for bar in [30u32, 60] {
        for blur in [0u32, 1] {
            let width = (m.width * 3) as f32;
            for (gap, cut) in [(7u32, 2.0f32), (7, 4.0), (7, 6.0), (8, 3.0)] {
                let second = 595.0 - width + cut * 3.0;
                let first = second - width - (gap * 3) as f32;
                let out = read(&blurred_scan(1, 3, bar, &[first, second], blur));
                let n = asset(&out, "page-1").codes.len();
                let case = format!("px 3, bars {bar}, blur {blur}, {gap} apart, cut {cut}");
                assert!(n <= 2, "{case}: {n}");
                assert!(
                    n == 2 || says_code_unread(&out),
                    "{case}: {n} read, {:?}",
                    asset(&out, "page-1").alt
                );
            }
            let width = (m.width * 4) as f32;
            let out = read(&blurred_scan(1, 4, bar, &[40.0, 40.0 + width + 28.0], blur));
            let n = asset(&out, "page-1").codes.len();
            let case = format!("px 4, bars {bar}, blur {blur}");
            assert!(n <= 1, "{case}: {n}");
            assert!(
                n == 1 || says_code_unread(&out),
                "{case}: {n} read, {:?}",
                asset(&out, "page-1").alt
            );
        }
    }
}

/// Whether the page asset of `out` says that a part of it looks like a code and was not (or
/// only in part) decoded.
fn says_code_unread(out: &ReadOutcome) -> bool {
    let a = asset(out, "page-1");
    a.code_unread
        && a.alt
            .as_deref()
            .is_some_and(|t| t.contains("looks like a barcode or QR code") && t.contains("decoded"))
        && markdown(out).contains("looks like a barcode or QR code")
}

#[test]
fn codes_in_a_scan_the_decoder_misses_are_said() {
    // Bars in a scan that the decoder reads no code from are no silent gap: two equal codes
    // side by side a few modules apart (closer than the quiet zone the decoder wants) are both
    // listed or the page says a part of it looks like a code and was not decoded; so is a code
    // cut by the edge of the page. A code read whole leaves nothing to say.
    let m = modules(Symbology::Code128, "0000000001");
    for res in [1u32, 2] {
        for px in [2u32, 3, 4] {
            let width = (m.width * px) as f32 / res as f32;
            // Bars of a code printed in a picture are 3 modules long at least: a screen of
            // dots cut by the edge of a picture stands in bars of 2.
            for bar in [4 * px, 10 * px, 60] {
                let case = format!("{res} pixels a point, {px} a module, bars {bar}");
                let alone = read(&crisp_scan(res, px, bar, &[40.0]));
                if asset(&alone, "page-1").codes.len() != 1 {
                    continue;
                }
                assert_no_doubt(&alone, &case);
                for gap in [5u32, 6, 7, 8] {
                    let second = 40.0 + width + (gap * px) as f32 / res as f32;
                    if second + width > 585.0 {
                        continue;
                    }
                    let out = read(&crisp_scan(res, px, bar, &[40.0, second]));
                    let n = asset(&out, "page-1").codes.len();
                    let case = format!("{case}, {gap} modules apart");
                    assert!(n <= 2, "{case}: {n}");
                    if n == 2 {
                        assert_no_doubt(&out, &case);
                    } else {
                        assert!(
                            says_code_unread(&out),
                            "{case}: {n} read, {:?}",
                            asset(&out, "page-1").alt
                        );
                    }
                }
                // Cut by the edge of the page, to a few of its bars too: listed or said.
                for cut in [3.0, 10.0, 15.0, 30.0, 45.0, 60.0] {
                    let left = 595.0 - width + cut * px as f32 / res as f32;
                    let out = read(&crisp_scan(res, px, bar, &[left]));
                    let case = format!("{case}, cut {cut} modules");
                    let n = asset(&out, "page-1").codes.len();
                    assert!(n == 1 || says_code_unread(&out), "{case}: {n} read");
                }
            }
        }
    }
}

/// A page of `w` by `h` points with `content`, Helvetica as `/F1` and the 4 by 4 gray
/// pictures `/P0` (light shades) and `/P1` (dark shades).
fn shaded_page(content: &str, w: f32, h: f32) -> Vec<u8> {
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let dict = "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceGray \
                /BitsPerComponent 8";
    let shades = |base: u8| (0..16u8).map(|i| base + i * 9).collect::<Vec<u8>>();
    let light = b.stream(dict, &shades(100));
    let dark = b.stream(dict, &shades(30));
    let cs = b.stream("", content.as_bytes());
    let kid = b.add(format!(
        "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 {w} {h}] \
         /Resources << /Font << /F1 {font} 0 R >> /XObject << /P0 {light} 0 R /P1 {dark} 0 R >> \
         >> /Contents {cs} 0 R >>"
    ));
    b.set(
        tree,
        format!("<< /Type /Pages /Kids [{kid} 0 R] /Count 1 >>"),
    );
    b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
    b.finish(catalog)
}

#[test]
fn print_on_a_page_that_needs_vision_is_no_code() {
    // A page that needs vision is looked at for codes in its render too: its text at any size,
    // a ruled table, the ticks of a ruler, hatching and the soft edges of a small picture drawn
    // large are no code and are not said as one, on a page of any size.
    let mut content = String::from("q 200 0 0 150 300 600 cm /P0 Do Q\n");
    for (x, y) in [(200.0, 236.0), (40.0, 420.0), (330.0, 450.0)] {
        content += &format!("q 200 0 0 70 {x} {y} cm /P1 Do Q\n");
    }
    let mut y = 780.0;
    for size in [5.0, 6.0, 8.0, 10.0, 12.0, 16.0, 24.0] {
        for line in [
            "Illlll IIII 1111 |||| mmmm nnnn Lieferschein 0000",
            "Muster GmbH, Musterweg 1, 00000 Musterstadt, Kundennummer 0000000001",
        ] {
            content += &format!("BT /F1 {size} Tf 40 {y} Td ({line}) Tj ET\n");
            y -= size * 1.3;
        }
    }
    content += "q 0 g\n";
    for k in 0..11 {
        content += &format!("{} 100 0.5 150 re\n", 50.0 + k as f32 * 25.0);
    }
    for k in 0..31 {
        content += &format!("50 {} 250 0.5 re\n", 100.0 + k as f32 * 5.0);
    }
    for k in 0..100 {
        let w = if k % 5 == 0 { 1.0 } else { 0.5 };
        content += &format!("{} 300 {w} 3 re\n", 330.0 + k as f32 * 2.0);
    }
    for k in 0..40 {
        content += &format!("{} 360 1 40 re\n", 330.0 + k as f32 * 2.0);
    }
    content += "f Q\n";
    for k in [0.7f32, 0.75, 1.0, 1.5] {
        let page = format!("q {k} 0 0 {k} 0 0 cm\n{content}Q\n");
        let out = read(&shaded_page(&page, 595.0 * k, 842.0 * k));
        assert_eq!(needing(&out), ["page-1"], "scale {k}");
        let a = asset(&out, "page-1");
        assert!(a.codes.is_empty(), "scale {k}: {:?}", a.codes);
        assert!(!a.code_unread, "scale {k}: {:?}", a.alt);
        assert!(
            !markdown(&out).contains("looks like a barcode"),
            "scale {k}"
        );
    }
}

/// A scanned A4 page of 2 pixels a point (one gray picture over all of it, no text) with a
/// Code 128 `0000000001` of `px` pixels a module and bars `bar` pixels high at 40, 200
/// points, and, with `rows`, a second one under it that many pixel rows lower (paper between
/// them); the ink grown by `gain` pixels and the picture blurred `blur` times by a 3 by 3 box.
fn stacked_scan(px: u32, bar: u32, gain: u32, blur: u32, rows: Option<u32>) -> Vec<u8> {
    let m = modules(Symbology::Code128, "0000000001");
    let (w, h) = (1190u32, 1684u32);
    let mut scan = vec![235u8; (w * h) as usize];
    let (x0, top) = (80u32, 400u32);
    let mut tops = vec![top];
    tops.extend(rows.map(|r| top + bar + r));
    for t in tops {
        for y in t..t + bar {
            for c in (0..m.width).filter(|&c| m.dark[c as usize]) {
                let a = (x0 + c * px).saturating_sub(gain);
                let z = x0 + c * px + px + gain;
                scan[(y * w + a) as usize..(y * w + z) as usize].fill(0);
            }
        }
    }
    for _ in 0..blur {
        let src = scan.clone();
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let mut s = 0u32;
                for dy in 0..3 {
                    for dx in 0..3 {
                        s += u32::from(src[((y + dy - 1) * w + x + dx - 1) as usize]);
                    }
                }
                scan[(y * w + x) as usize] = (s / 9) as u8;
            }
        }
    }
    image_page(595, 842, "q 595 0 0 842 0 0 cm /Im1 Do Q\n", w, h, &scan)
}

#[test]
fn equal_codes_one_over_the_other_in_a_blurred_scan_are_both_said() {
    // Two equal codes one over the other with one or two rows of paper between them blur into
    // one: both are listed, or the page says that a part of it looks like a code and was not
    // decoded, or the code read says that a lighter line runs across its bars, so there may be
    // a second code. One code is never listed twice, and a code alone says
    // nothing of the kind.
    let mut read_some = 0;
    for px in [2u32, 4, 6] {
        for gain in [0u32, 1] {
            for blur in [1u32, 2] {
                for bar in [40u32, 80] {
                    let case = format!("{px} a module, gain {gain}, blur {blur}, bars {bar}");
                    let alone = read(&stacked_scan(px, bar, gain, blur, None));
                    let a = asset(&alone, "page-1");
                    if a.codes.len() != 1 {
                        continue;
                    }
                    read_some += 1;
                    assert!(!a.code_unread, "{case}: {:?}", a.alt);
                    for rows in [1u32, 2] {
                        let out = read(&stacked_scan(px, bar, gain, blur, Some(rows)));
                        let a = asset(&out, "page-1");
                        let case = format!("{case}, {rows} rows apart");
                        assert!(a.codes.len() <= 2, "{case}: {:?}", a.codes);
                        if a.codes.len() < 2 {
                            let crossed = a.alt.as_deref().is_some_and(|t| {
                                t.contains("a lighter line runs across the bars of the Code 128")
                            });
                            assert!(
                                says_code_unread(&out) || a.code_unread && crossed,
                                "{case}: {} read, {:?}",
                                a.codes.len(),
                                a.alt
                            );
                        }
                    }
                }
            }
        }
    }
    assert!(read_some >= 4, "{read_some}");
}

/// A scanned A4 page of `res` pixels a point: a picture of soft shades (waves across the
/// page) printed as a halftone screen of round dots on a lattice of `pitch` pixels, turned
/// 45 degrees (`turned`) or not, blurred `blur` times. No code.
fn halftone_scan(res: u32, pitch: f32, turned: bool, blur: u32) -> Vec<u8> {
    let (w, h) = (595 * res, 842 * res);
    let mut scan = vec![235u8; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
            let tone =
                (0.5 + 0.25 * (fx * 9.0).sin() * (fy * 7.0).cos() + 0.2 * ((fx + fy) * 13.0).sin())
                    .clamp(0.0, 1.0);
            let (u, t) = if turned {
                ((x + y) as f32 / pitch, (x as f32 - y as f32) / pitch)
            } else {
                (x as f32 / pitch, y as f32 / pitch)
            };
            let (du, dt) = (u.rem_euclid(1.0) - 0.5, t.rem_euclid(1.0) - 0.5);
            if (du * du + dt * dt).sqrt() < (1.0 - tone) * 0.6 {
                scan[(y * w + x) as usize] = 20;
            }
        }
    }
    for _ in 0..blur {
        let src = scan.clone();
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let mut t = 0u32;
                for dy in 0..3 {
                    for dx in 0..3 {
                        t += u32::from(src[((y + dy - 1) * w + x + dx - 1) as usize]);
                    }
                }
                scan[(y * w + x) as usize] = (t / 9) as u8;
            }
        }
    }
    image_page(595, 842, "q 595 0 0 842 0 0 cm /Im1 Do Q\n", w, h, &scan)
}

#[test]
fn halftone_scans_are_no_code() {
    // A picture printed as a screen of dots, turned 45 degrees or not, makes rows of short
    // dark parts of whole pixels: no code, and nothing said of one. (Without paper past the
    // ends of a printed code's bars, the 45 degree screens at 1 pixel a point give printed
    // parts that look like codes.)
    for res in [1u32, 2] {
        for (pitch, turned) in [(4.2f32, true), (3.3, true), (5.0, true), (3.0, false)] {
            for blur in [0u32, 1] {
                let out = read(&halftone_scan(res, pitch, turned, blur));
                let case =
                    format!("{res} pixels a point, pitch {pitch}, turned {turned}, blur {blur}");
                assert_eq!(needing(&out), ["page-1"], "{case}");
                let alt = asset(&out, "page-1").alt.clone().unwrap_or_default();
                assert!(!alt.contains("looks like a barcode"), "{case}: {alt}");
                assert!(!alt.contains("lighter line"), "{case}: {alt}");
            }
        }
    }
}

/// A one-page file of `w` by `h` points with `content`, the six standard faces as `/F1` to
/// `/F6` (Helvetica, Helvetica-Bold, Times-Roman, Times-Bold, Courier, Courier-Bold) and a
/// 4 by 4 gray picture as `/P0`.
fn faces_page(content: &str, w: f32, h: f32) -> Vec<u8> {
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let fonts: Vec<String> = [
        "Helvetica",
        "Helvetica-Bold",
        "Times-Roman",
        "Times-Bold",
        "Courier",
        "Courier-Bold",
    ]
    .iter()
    .enumerate()
    .map(|(i, n)| {
        let id = b.add(format!("<< /Type /Font /Subtype /Type1 /BaseFont /{n} >>"));
        format!("/F{} {id} 0 R", i + 1)
    })
    .collect();
    let dict = "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceGray \
                /BitsPerComponent 8";
    let shades: Vec<u8> = (0..16u8).map(|i| 100 + i * 9).collect();
    let p0 = b.stream(dict, &shades);
    let cs = b.stream("", content.as_bytes());
    let kid = b.add(format!(
        "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 {w} {h}] \
         /Resources << /Font << {} >> /XObject << /P0 {p0} 0 R >> >> /Contents {cs} 0 R >>",
        fonts.join(" ")
    ));
    b.set(
        tree,
        format!("<< /Type /Pages /Kids [{kid} 0 R] /Count 1 >>"),
    );
    b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
    b.finish(catalog)
}

/// A scanned A4 page of 1 pixel a point: soft shades in waves printed as a screen of lines
/// standing up, `pitch` pixels apart. No code.
fn line_screen_scan(pitch: f32) -> Vec<u8> {
    let (w, h) = (595u32, 842u32);
    let mut scan = vec![235u8; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
            let tone =
                0.5 + 0.25 * (fx * 9.0).sin() * (fy * 7.0).cos() + 0.2 * ((fx + fy) * 13.0).sin();
            if (x as f32 / pitch).fract() < 1.0 - tone.clamp(0.0, 1.0) {
                scan[(y * w + x) as usize] = 20;
            }
        }
    }
    image_page(595, 842, "q 595 0 0 842 0 0 cm /Im1 Do Q\n", w, h, &scan)
}

/// A scanned A4 page of 1 pixel a point: soft shades in waves printed as round dots `pitch`
/// pixels apart on a lattice turned `angle` degrees. No code.
fn turned_dot_scan(pitch: f32, angle: f32) -> Vec<u8> {
    let (w, h) = (595u32, 842u32);
    let (s, c) = angle.to_radians().sin_cos();
    let mut scan = vec![240u8; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
            let tone = (0.5
                + 0.3 * (fx * 11.0).sin() * (fy * 5.0).cos()
                + 0.15 * ((fx - fy) * 17.0).sin())
            .clamp(0.0, 1.0);
            let (x, y) = (x as f32, y as f32);
            let (u, t) = ((x * c + y * s) / pitch, (-x * s + y * c) / pitch);
            let (du, dt) = (u.rem_euclid(1.0) - 0.5, t.rem_euclid(1.0) - 0.5);
            if (du * du + dt * dt).sqrt() < (1.0 - tone) * 0.6 {
                scan[(y as u32 * w + x as u32) as usize] = 20;
            }
        }
    }
    image_page(595, 842, "q 595 0 0 842 0 0 cm /Im1 Do Q\n", w, h, &scan)
}

/// A scanned A4 page of `res` pixels a point with the linear code `s` of `text`, `px` pixels a
/// module, its bars 60 pixels long, its first module 40 points from the left (bars standing)
/// or from the top (`lying`, bars lying down), 200 points from the top (or the left).
fn linear_scan(s: Symbology, text: &str, res: u32, px: u32, lying: bool) -> Vec<u8> {
    let m = modules(s, text);
    let (w, h) = (595 * res, 842 * res);
    let mut scan = vec![235u8; (w * h) as usize];
    for c in (0..m.width).filter(|&c| m.dark[c as usize]) {
        for along in 40 * res + c * px..40 * res + c * px + px {
            for across in 200 * res..200 * res + 60 {
                let (x, y) = if lying {
                    (across, along)
                } else {
                    (along, across)
                };
                scan[(y * w + x) as usize] = 0;
            }
        }
    }
    image_page(595, 842, "q 595 0 0 842 0 0 cm /Im1 Do Q\n", w, h, &scan)
}

#[test]
fn screens_and_letters_the_decoder_misreads_list_no_code() {
    // The decoder reads codes where there are none: an EAN-13 from a screen of lines and from
    // letters, a UPC-A and QR codes of nothing from screens of dots, an EAN-13 and a Code 39
    // from dots on a turned lattice. A code is listed only where bars that fit it stand (or,
    // for a matrix code, where it holds something): none of these, in letters of every
    // standard face, and nothing is said of a code.
    let letters = |face: u32| {
        let mut c = String::from("q 2 0 0 2 0 0 cm\nq 160 0 0 100 420 720 cm /P0 Do Q\n");
        let mut y = 700.0;
        'sizes: for size in [
            5.0f32, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 12.0, 14.0, 18.0, 24.0, 36.0,
        ] {
            for line in [
                "Illinois Hill Mill Lillehammer Illl lll III 1111 1111",
                "Rechnung Nr. 0000000001 vom 01.01.2000, Kundennummer 0000000001",
                "|||| || | ||| |||| | || ||| | |||| || | ||| || | ||||",
                "Il1|lI1|Il1|lI1| IIIIIIIIIIIIIIIIIIIIIIIIIIII llllllllllllllllllllllll",
                "MUSTER GMBH  HILLHEIM  ILLINGEN  IIIIII  HHHHHH  NNNNNN  UUUUUU",
                "mmmmmm nnnnnn uuuuuu hhhhhh iiiiii jjjjjj ffff tttt rrrr",
            ] {
                if y < size + 10.0 {
                    break 'sizes;
                }
                c += &format!("BT /F{face} {size} Tf 20 {y} Td ({line}) Tj ET\n");
                y -= size * 1.25;
            }
        }
        c += "Q\n";
        faces_page(&c, 1190.0, 1684.0)
    };
    let mut pages = vec![
        (
            "a screen of lines 3.3 pixels apart".to_string(),
            line_screen_scan(3.3),
        ),
        (
            "dots 3.5 pixels apart, blurred".into(),
            halftone_scan(2, 3.5, false, 1),
        ),
        (
            "dots 3.6 pixels apart, blurred".into(),
            halftone_scan(2, 3.6, false, 1),
        ),
        (
            "dots 3.8 pixels apart, blurred".into(),
            halftone_scan(2, 3.8, false, 1),
        ),
        (
            "dots 3.6 pixels apart at 52 degrees".into(),
            turned_dot_scan(3.6, 52.0),
        ),
        (
            "dots 2.7 pixels apart at 83 degrees".into(),
            turned_dot_scan(2.7, 83.0),
        ),
    ];
    for face in 1..=6 {
        pages.push((format!("letters in face {face}"), letters(face)));
    }
    for (case, file) in pages {
        let out = read(&file);
        let codes: Vec<_> = out.document.assets.iter().flat_map(|a| &a.codes).collect();
        assert!(codes.is_empty(), "{case}: {codes:?}");
        // A read not listed may be said ("a part read as EAN-13 ..., not listed"): no value.
        let md = markdown(&out);
        for words in ["lighter line", "dark line", "like a barcode", "not decoded"] {
            assert!(!md.contains(words), "{case}: {md}");
        }
    }
}

#[test]
fn linear_codes_of_every_kind_in_a_scan_are_listed() {
    // Codes printed in a scan, standing, lying or turned a little, crisp: each kind of linear code the decoder
    // reads is listed with its value wherever the decoder reads it, its bars checked against
    // the value read.
    let mut listed = 0;
    for (s, text) in [
        (Symbology::Ean13, "4006381333931"),
        (Symbology::Ean13, "5901234123457"),
        (Symbology::Ean13, "9780201379624"),
        (Symbology::UpcA, "036000291452"),
        (Symbology::Code39, "ABC-1234"),
        (Symbology::Code39, "Z9. $/+%"),
        (Symbology::Code39, "KLMNOPQRST"),
        (Symbology::Itf, "12345678"),
        (Symbology::Itf, "0987654321"),
        (Symbology::Code128, "Muster-0001"),
    ] {
        for (res, px) in [(1u32, 2u32), (1, 3), (2, 2)] {
            {
                for lying in [false, true] {
                    let out = read(&linear_scan(s, text, res, px, lying));
                    let case = format!(
                        "{} {text}, {res} pixels a point, {px} a module, lying {lying}",
                        s.name()
                    );
                    let codes = codes_of(&out, "page-1");
                    assert_eq!(codes, [(s.name().to_string(), text.to_string())], "{case}");
                    assert_no_doubt(&out, &case);
                    listed += 1;
                }
            }
        }
    }
    assert_eq!(listed, 60);
    // At the edge of the page, its last bar cut by half a module or one: the page's edge is
    // its paper, and its end bar is as wide as it is meant to be, or less.
    let m = modules(Symbology::Code128, "0000000001");
    for (res, px) in [(1u32, 2u32), (1, 3), (2, 2), (2, 4)] {
        let width = (m.width * px) as f32 / res as f32;
        for cut in [0.5f32, 1.0] {
            let left = 595.0 - width + cut * px as f32 / res as f32;
            let out = read(&crisp_scan(res, px, 60, &[left]));
            assert_eq!(
                codes_of(&out, "page-1"),
                [("Code 128".to_string(), "0000000001".to_string())],
                "{res} pixels a point, {px} a module, cut {cut} modules"
            );
        }
    }
    // Bars only 4 modules long.
    for (res, px) in [(1u32, 3u32), (1, 4)] {
        let out = read(&crisp_scan(res, px, 4 * px, &[40.0]));
        assert_eq!(
            codes_of(&out, "page-1"),
            [("Code 128".to_string(), "0000000001".to_string())],
            "{res} pixels a point, {px} a module, bars 4 modules long"
        );
    }
    // Turned a little: the decoder reads along a slanted line, and the bars are checked
    // along it.
    for (s, text) in [
        (Symbology::Ean13, "4006381333931"),
        (Symbology::Code128, "0000000001"),
        (Symbology::Code39, "ABC-12"),
        (Symbology::Itf, "12345678"),
    ] {
        for (res, px) in [(1u32, 2.0f32), (2, 2.0), (2, 3.0)] {
            let out = read(&slanted_scan(s, text, res, px, 8.0));
            let case = format!(
                "{} {text}, {res} pixels a point, {px} a module, 8 degrees",
                s.name()
            );
            assert_eq!(
                codes_of(&out, "page-1"),
                [(s.name().to_string(), text.to_string())],
                "{case}"
            );
        }
    }
}

/// A scanned A4 page of `res` pixels a point with the linear code `s` of `text`, `px` pixels a
/// module and its bars 60 pixels long, turned `deg` degrees about (300, 400) points from the
/// top left.
fn slanted_scan(s: Symbology, text: &str, res: u32, px: f32, deg: f32) -> Vec<u8> {
    let m = modules(s, text);
    let (w, h) = (595 * res, 842 * res);
    let mut scan = vec![235u8; (w * h) as usize];
    let (sn, cs) = deg.to_radians().sin_cos();
    let (cx, cy) = (300.0 * res as f32, 400.0 * res as f32);
    let len = m.width as f32 * px;
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let u = dx * cs + dy * sn + len / 2.0;
            let v = -dx * sn + dy * cs;
            if (0.0..len).contains(&u) && v.abs() < 30.0 && m.dark[(u / px) as usize] {
                scan[(y * w + x) as usize] = 0;
            }
        }
    }
    image_page(595, 842, "q 595 0 0 842 0 0 cm /Im1 Do Q\n", w, h, &scan)
}

/// A crisp scanned A4 page of `res` pixels a point with a Code 128 `0000000001` of `px` pixels
/// a module and bars 80 pixels long, its first module 40 points from the left (or, `lying`,
/// from the top) and its bars from 200 points; with `rule`, a dark line that many pixels wide
/// across the middle of its bars, past both its ends. The box of its bars on the page.
fn ruled_scan(res: u32, px: u32, rule: u32, lying: bool) -> (Vec<u8>, [f32; 4]) {
    let m = modules(Symbology::Code128, "0000000001");
    let (w, h) = (595 * res, 842 * res);
    let mut scan = vec![235u8; (w * h) as usize];
    let (x0, top, bar) = (40 * res, 200 * res, 80u32);
    let mut paint = |along: std::ops::Range<u32>, across: std::ops::Range<u32>| {
        for a in along {
            for t in across.clone() {
                let (x, y) = if lying { (t, a) } else { (a, t) };
                scan[(y * w + x) as usize] = 0;
            }
        }
    };
    let dark: Vec<u32> = (0..m.width).filter(|&c| m.dark[c as usize]).collect();
    for &c in &dark {
        paint(x0 + c * px..x0 + c * px + px, top..top + bar);
    }
    paint(
        x0 - 10..x0 + m.width * px + 10,
        top + bar / 2..top + bar / 2 + rule,
    );
    let pt = |v: u32| v as f32 / res as f32;
    let (a0, a1) = (
        pt(x0 + dark[0] * px),
        pt(x0 + (dark[dark.len() - 1] + 1) * px),
    );
    let (t0, t1) = (pt(top), pt(top + bar));
    // y grows down in the picture and up on the page.
    let bars = if lying {
        [t0, 842.0 - a1, t1, 842.0 - a0]
    } else {
        [a0, 842.0 - t1, a1, 842.0 - t0]
    };
    let content = "q 595 0 0 842 0 0 cm /Im1 Do Q\n";
    (image_page(595, 842, content, w, h, &scan), bars)
}

#[test]
fn a_code_crossed_by_a_dark_line_is_listed_once() {
    // A dark line across the bars of a code (a rule, a stroke) cuts them in two and each part
    // reads as the code: it is listed once, boxed by all its bars, and the page says that a
    // dark line runs across them, as two equal codes one over the other with a dark line
    // between them look the same.
    for res in [1u32, 2] {
        for px in [2u32, 3] {
            for rule in [1u32, 2, 4] {
                for lying in [false, true] {
                    let case = format!(
                        "{res} pixels a point, {px} a module, a line {rule} pixels, lying {lying}"
                    );
                    let (file, bars) = ruled_scan(res, px, rule, lying);
                    let out = read(&file);
                    let a = asset(&out, "page-1");
                    assert_eq!(
                        codes_of(&out, "page-1"),
                        [("Code 128".to_string(), "0000000001".to_string())],
                        "{case}"
                    );
                    let b = a.codes[0].bounds.expect("box");
                    assert!(
                        b.iter()
                            .zip(bars)
                            .all(|(got, want)| (got - want).abs() <= 1.5),
                        "{case}: {b:?}, the bars are {bars:?}"
                    );
                    assert!(a.code_unread, "{case}");
                    let words = "a dark line runs across the bars of the Code 128";
                    assert!(
                        a.alt.as_deref().is_some_and(|t| t.contains(words)),
                        "{case}: {:?}",
                        a.alt
                    );
                    assert!(markdown(&out).contains(words), "{case}");
                }
            }
        }
    }
    // Two equal codes one over the other with paper between them are two.
    for res in [1u32, 2] {
        let (file, boxes) = soft_scan(res, 3, 60, 0, 0, &[0, 1], 3, false);
        let out = read(&file);
        let a = asset(&out, "page-1");
        assert_eq!(a.codes.len(), 2, "{res} pixels a point: {:?}", a.codes);
        assert_eq!(boxes.len(), 2);
        assert_no_doubt(&out, &format!("{res} pixels a point, paper between"));
        assert!(!a.alt.as_deref().unwrap_or_default().contains("dark line"));
    }
}

#[test]
fn codes_with_few_or_short_bars_the_decoder_misses_are_said() {
    // A printed code the decoder does not read is said when its bars show a code: bars only 4
    // to 7 modules long, crisp or blurred, and a code cut by the edge of the page down to a
    // few of its bars (8 at least), its other end on paper.
    let m = modules(Symbology::Code128, "0000000001");
    for res in [1u32, 2] {
        for px in [2u32, 3, 4] {
            for blur in [0u32, 1] {
                let case = format!("{res} pixels a point, {px} a module, blur {blur}");
                for bar in [4u32, 6, 7] {
                    let out = read(&blurred_scan(res, px, bar * px, &[40.0], blur));
                    let n = asset(&out, "page-1").codes.len();
                    let case = format!("{case}, bars {bar} modules");
                    assert!(n <= 1, "{case}: {n}");
                    assert!(n == 1 || says_code_unread(&out), "{case}: 0 read, unsaid");
                }
                for keep in [30u32, 45, 60] {
                    let left = 595.0 - (keep * px) as f32 / res as f32;
                    let out = read(&blurred_scan(res, px, 60, &[left], blur));
                    let case = format!("{case}, cut to {keep} of {} modules", m.width);
                    assert!(asset(&out, "page-1").codes.is_empty(), "{case}");
                    assert!(says_code_unread(&out), "{case}: unsaid");
                }
            }
        }
    }
}

/// A crisp scanned A4 page of `res` pixels a point with QR codes of `payload`, `px` pixels a
/// module, their top 300 points from the top, at each of `lefts` (pixels from the left edge
/// of the page; a code past the right edge is cut there).
fn qr_scan(payload: &str, res: u32, px: u32, lefts: &[u32]) -> Vec<u8> {
    let m = modules(Symbology::QrCode, payload);
    let (w, h) = (595 * res, 842 * res);
    let mut scan = vec![235u8; (w * h) as usize];
    for &l in lefts {
        for yy in 0..m.height {
            for xx in (0..m.width).filter(|&xx| m.dark[(yy * m.width + xx) as usize]) {
                for y in 300 * res + yy * px..300 * res + yy * px + px {
                    for x in l + xx * px..(l + xx * px + px).min(w) {
                        scan[(y * w + x) as usize] = 0;
                    }
                }
            }
        }
    }
    image_page(595, 842, "q 595 0 0 842 0 0 cm /Im1 Do Q\n", w, h, &scan)
}

#[test]
fn qr_codes_in_a_scan_the_decoder_misses_are_said() {
    // Two equal QR codes touching or one module apart, and a QR code cut in half by the edge
    // of the page: the decoder reads fewer than are there, and the page says that a part of
    // it looks like a code and was not (or only in part) decoded, on the evidence of their
    // finder patterns. A QR code read alone, or every QR code read, leaves nothing to say.
    let payload = "https://example.org/t/0000000001";
    let m = modules(Symbology::QrCode, payload);
    for res in [1u32, 2] {
        for px in [3u32, 4] {
            let case = format!("{res} pixels a point, {px} a module");
            let side = m.width * px;
            let alone = read(&qr_scan(payload, res, px, &[60 * res]));
            assert_eq!(asset(&alone, "page-1").codes.len(), 1, "{case}");
            assert_no_doubt(&alone, &case);
            for (what, lefts, want) in [
                ("touching", vec![60 * res, 60 * res + side], 2),
                ("one module apart", vec![60 * res, 60 * res + side + px], 2),
                ("cut in half by the edge", vec![595 * res - side / 2], 1),
            ] {
                let out = read(&qr_scan(payload, res, px, &lefts));
                let n = asset(&out, "page-1").codes.len();
                let case = format!("{case}, {what}");
                assert!(n <= want, "{case}: {n}");
                if n == want && what != "cut in half by the edge" {
                    assert_no_doubt(&out, &case);
                } else {
                    assert!(says_code_unread(&out), "{case}: {n} read, unsaid");
                }
            }
        }
    }
}

/// A scanned A4 page of `res` pixels a point with the linear code `s` of `text`, `px` pixels a
/// module, bars `bar` modules long, turned `deg` degrees about (300, 400) points from the top
/// left, printed: each pixel the share of it the ink covers (`samples` by `samples`, the first
/// at a fixed offset from the code's middle; 1 samples each pixel at its centre), the bars
/// wider by `gain` modules (the ink's spread), blurred `blur` times by a 3 by 3 box.
fn printed_scan(
    s: Symbology,
    text: &str,
    (res, px, bar): (u32, f32, f32),
    deg: f32,
    (gain, blur, samples): (f32, u32, u32),
) -> Vec<u8> {
    let m = modules(s, text);
    let (w, h) = (595 * res, 842 * res);
    let mut scan = vec![235u8; (w * h) as usize];
    let (sn, cs) = deg.to_radians().sin_cos();
    let off = if samples > 1 {
        (0.37, 0.26)
    } else {
        (0.0, 0.0)
    };
    let (cx, cy) = (300.0 * res as f32 + off.0, 400.0 * res as f32 + off.1);
    let len = m.width as f32 * px;
    let (half, e) = (bar * px / 2.0, gain * px / 2.0);
    let on = |u: f32| (0.0..len).contains(&u) && m.dark[(u / px) as usize];
    let r = (len / 2.0).hypot(half) + 6.0;
    let (x0, x1) = (
        (cx - r).max(1.0) as u32,
        (cx + r).min(w as f32 - 2.0) as u32,
    );
    let (y0, y1) = (
        (cy - r).max(1.0) as u32,
        (cy + r).min(h as f32 - 2.0) as u32,
    );
    for y in y0..y1 {
        for x in x0..x1 {
            let mut c = 0u32;
            for sy in 0..samples {
                for sx in 0..samples {
                    let fx = x as f32 + (sx as f32 + 0.5) / samples as f32 - cx;
                    let fy = y as f32 + (sy as f32 + 0.5) / samples as f32 - cy;
                    let u = fx * cs + fy * sn + len / 2.0;
                    let v = -fx * sn + fy * cs;
                    let dark = v.abs() < half && (on(u) || (e > 0.0 && (on(u - e) || on(u + e))));
                    c += u32::from(dark);
                }
            }
            let share = c as f32 / (samples * samples) as f32;
            scan[(y * w + x) as usize] = (235.0 - share * 215.0) as u8;
        }
    }
    for _ in 0..blur {
        let src = scan.clone();
        for y in y0..y1 {
            for x in x0..x1 {
                let mut t = 0u32;
                for dy in 0..3 {
                    for dx in 0..3 {
                        t += u32::from(src[((y + dy - 1) * w + x + dx - 1) as usize]);
                    }
                }
                scan[(y * w + x) as usize] = (t / 9) as u8;
            }
        }
    }
    image_page(595, 842, "q 595 0 0 842 0 0 cm /Im1 Do Q\n", w, h, &scan)
}

#[test]
fn false_codes_beside_a_code_drawn_as_paths_are_not_listed() {
    // A code drawn as paths on a scanned page is no evidence for what the decoder reads
    // elsewhere on it: a false EAN-13 from a screen of lines and a false UPC-A from blurred dots
    // stay unlisted next to a drawn QR code or Code 128, and the drawn code is read.
    let qr = modules(Symbology::QrCode, "https://example.org/t/0000000001");
    let drawn = [
        ("QR Code", vector_code(&qr, 380.0, 500.0, 2.5)),
        (
            "Code 128",
            code128_bars("0000000001", 60.0, 80.0, 1.0, 30.0),
        ),
    ];
    let lines = {
        let (w, h) = (595u32, 842u32);
        let mut scan = vec![235u8; (w * h) as usize];
        for y in 0..h {
            for x in 0..w {
                let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
                let tone = 0.5
                    + 0.25 * (fx * 9.0).sin() * (fy * 7.0).cos()
                    + 0.2 * ((fx + fy) * 13.0).sin();
                if (x as f32 / 3.3).fract() < 1.0 - tone.clamp(0.0, 1.0) {
                    scan[(y * w + x) as usize] = 20;
                }
            }
        }
        (1u32, scan)
    };
    let dots = {
        let (w, h) = (1190u32, 1684u32);
        let mut g = vec![235u8; (w * h) as usize];
        for y in 0..h {
            for x in 0..w {
                let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
                let tone = (0.5
                    + 0.25 * (fx * 9.0).sin() * (fy * 7.0).cos()
                    + 0.2 * ((fx + fy) * 13.0).sin())
                .clamp(0.0, 1.0);
                let (du, dt) = (
                    (x as f32 / 3.5).rem_euclid(1.0) - 0.5,
                    (y as f32 / 3.5).rem_euclid(1.0) - 0.5,
                );
                if (du * du + dt * dt).sqrt() < (1.0 - tone) * 0.6 {
                    g[(y * w + x) as usize] = 20;
                }
            }
        }
        let src = g.clone();
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let mut t = 0u32;
                for dy in 0..3 {
                    for dx in 0..3 {
                        t += u32::from(src[((y + dy - 1) * w + x + dx - 1) as usize]);
                    }
                }
                g[(y * w + x) as usize] = (t / 9) as u8;
            }
        }
        (2u32, g)
    };
    for (screen, (res, pixels)) in [("lines 3.3", &lines), ("dots 3.5", &dots)] {
        for (kind, extra) in &drawn {
            let content = format!("q 595 0 0 842 0 0 cm /Im1 Do Q\n{extra}");
            let out = read(&image_page(
                595,
                842,
                &content,
                595 * res,
                842 * res,
                pixels,
            ));
            let codes = codes_of(&out, "page-1");
            let case = format!("{screen} and a drawn {kind}");
            assert!(codes.iter().all(|(k, _)| k == kind), "{case}: {codes:?}");
        }
    }
}

/// A picture of the linear code `s` of `text`, `px` pixels a module, bars `bar` modules long,
/// turned `deg` degrees in it, on paper of 12 modules, blurred `blur` times: its dictionary
/// and deflated data, and its size in pixels.
fn slanted_picture(
    s: Symbology,
    text: &str,
    (px, bar): (f32, f32),
    deg: f32,
    blur: u32,
) -> ((String, Vec<u8>), (u32, u32)) {
    let m = modules(s, text);
    let len = m.width as f32 * px;
    let half = bar * px / 2.0;
    let (sn, cs) = deg.to_radians().sin_cos();
    let w = (len * cs.abs() + 2.0 * half * sn.abs() + 24.0 * px) as u32;
    let h = (len * sn.abs() + 2.0 * half * cs.abs() + 24.0 * px) as u32;
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    let mut g = vec![240u8; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let u = dx * cs + dy * sn + len / 2.0;
            let v = -dx * sn + dy * cs;
            if (0.0..len).contains(&u) && v.abs() < half && m.dark[(u / px) as usize] {
                g[(y * w + x) as usize] = 10;
            }
        }
    }
    for _ in 0..blur {
        let src = g.clone();
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let mut t = 0u32;
                for dy in 0..3 {
                    for dx in 0..3 {
                        t += u32::from(src[((y + dy - 1) * w + x + dx - 1) as usize]);
                    }
                }
                g[(y * w + x) as usize] = (t / 9) as u8;
            }
        }
    }
    (
        (
            format!(
                "/Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceGray \
                 /BitsPerComponent 8 /Filter /FlateDecode"
            ),
            deflate(&g),
        ),
        (w, h),
    )
}

/// A QR code of version 1 whose payload is empty (byte mode, length 0), as its modules: row by
/// row from the top, 1 dark.
const EMPTY_QR: [&str; 21] = [
    "111111100100101111111",
    "100000101001001000001",
    "101110100100001011101",
    "101110101001001011101",
    "101110100011101011101",
    "100000101110101000001",
    "111111101010101111111",
    "000000000011100000000",
    "111110111100110101010",
    "011000011010100100100",
    "000100101011010011111",
    "100010000110000110101",
    "111001111001010011111",
    "000000001111111001000",
    "111111101110101100000",
    "100000100111111001000",
    "101110101110100100100",
    "101110101100100100100",
    "101110101101010011100",
    "100000101100000110100",
    "111111101011010011110",
];

#[test]
fn reads_the_bar_check_turns_down_are_said_not_listed() {
    // A read the decoder gives and Rezzer cannot confirm (its bars do not fit the value, or a
    // matrix code holds nothing) is not listed, and it is never dropped without a word: the
    // page or the picture says that a part was read as that kind of code and is not listed.
    let unconfirmed = |alt: &str, kind: &str| {
        alt.contains(&format!("a part read as {kind}")) && alt.contains("not listed")
    };
    // Scans: a Code 39 turned 15 degrees, a UPC-A with spread ink, blurred, turned 1 degree.
    for (case, file, kind, text) in [
        (
            "Code 39 at 15 degrees",
            slanted_scan(Symbology::Code39, "ABC-12", 1, 2.0, 15.0),
            "Code 39",
            "ABC-12",
        ),
        (
            "UPC-A with spread ink",
            printed_scan(
                Symbology::UpcA,
                "036000291452",
                (2, 2.0, 30.0),
                1.0,
                (0.15, 1, 4),
            ),
            "UPC-A",
            "036000291452",
        ),
    ] {
        let out = read(&file);
        let a = asset(&out, "page-1");
        let codes = codes_of(&out, "page-1");
        let alt = a.alt.clone().unwrap_or_default();
        assert!(
            codes.iter().all(|(k, t)| k == kind && t == text),
            "{case}: {codes:?}"
        );
        assert!(
            !codes.is_empty() || (a.code_unread && unconfirmed(&alt, kind)),
            "{case}: nothing listed, {alt}"
        );
        if codes.is_empty() {
            assert!(
                markdown(&out).contains(&format!("a part read as {kind}")),
                "{case}"
            );
        }
    }
    // A small picture of a soft Code 39 and of an empty QR code.
    let (picture, (w, h)) = slanted_picture(Symbology::Code39, "ABC-12", (2.0, 30.0), 0.0, 1);
    let soft = format!(
        "{INVOICE}q {} 0 0 {} 300 300 cm /P0 Do Q\n",
        w as f32 / 2.0,
        h as f32 / 2.0
    );
    let qr = code::Modules {
        width: 21,
        height: 21,
        dark: EMPTY_QR
            .iter()
            .flat_map(|r| r.chars().map(|c| c == '1'))
            .collect(),
    };
    let empty = code_picture(&qr, 4, 4);
    for (case, content, picture, kind) in [
        ("a soft Code 39", soft, picture, "Code 39"),
        (
            "an empty QR code",
            format!("{INVOICE}q 60 0 0 60 400 600 cm /P0 Do Q\n"),
            empty,
            "QR Code",
        ),
    ] {
        let out = read(&code_page(&content, &[picture]));
        let a = out
            .document
            .assets
            .iter()
            .find(|a| a.id.starts_with("page-1-pic"))
            .unwrap_or_else(|| panic!("{case}: no picture"));
        let alt = a.alt.clone().unwrap_or_default();
        assert!(
            !a.codes.is_empty() || (a.code_unread && unconfirmed(&alt, kind)),
            "{case}: {alt}"
        );
        assert!(a.codes.iter().all(|c| c.symbology == kind), "{case}");
    }
}

#[test]
fn a_code_read_on_several_lines_is_listed_once() {
    // A code turned a little is read on several lines across its bars, with boxes one after
    // the other along them: it is one code, listed once, boxed by all its bars, with nothing
    // said of a second one.
    for (s, text) in [
        (Symbology::Ean13, "4006381333931"),
        (Symbology::Code39, "ABC-12"),
        (Symbology::Code128, "0000000001"),
    ] {
        let out = read(&printed_scan(s, text, (1, 2.0, 60.0), 1.0, (0.0, 0, 1)));
        let case = format!("{} at 1 degree", s.name());
        assert_eq!(
            codes_of(&out, "page-1"),
            [(s.name().to_string(), text.to_string())],
            "{case}"
        );
        let b = asset(&out, "page-1").codes[0].bounds.expect("box");
        assert!(b[3] - b[1] > 100.0, "{case}: {b:?}");
        assert_no_doubt(&out, &case);
    }
}

#[test]
fn codes_read_along_a_slanted_line_are_checked_along_it() {
    // Turned 8 to 15 degrees, the decoder reads a code along a slanted line and gives that
    // line as its box: the bars are checked along it, and the code is listed.
    for (s, text, res, px, deg) in [
        (Symbology::Code128, "0000000001", 2u32, 3.0f32, 12.0f32),
        (Symbology::Code128, "0000000001", 2, 4.0, 8.0),
        (Symbology::Code39, "ABC-12", 1, 3.0, 10.0),
        (Symbology::Code39, "ABC-12", 2, 2.0, 15.0),
        (Symbology::Code39, "ABC-12", 2, 3.0, 10.0),
    ] {
        let out = read(&slanted_scan(s, text, res, px, deg));
        assert_eq!(
            codes_of(&out, "page-1"),
            [(s.name().to_string(), text.to_string())],
            "{} at {deg} degrees, {res} pixels a point, {px} a module",
            s.name()
        );
    }
}

/// A picture in the left column between two paragraphs goes between them, where the
/// region engine reads its figure, even when the run nearest to its top stands in the right
/// column (the place found by that run would put it after the right column's text).
#[test]
fn pictures_are_placed_by_the_engine() {
    let mut content = String::new();
    let mut line = |x: u32, y: u32, text: &str| {
        content += &format!("BT /F1 10 Tf {x} {y} Td ({text}) Tj ET\n");
    };
    // The left column: a paragraph, the picture (from 520 to 600), a paragraph.
    line(72, 700, "Muster GmbH writes the first left");
    line(72, 688, "paragraph over three lines of plain");
    line(72, 676, "text above the picture.");
    line(72, 480, "The second left paragraph stands");
    line(72, 468, "under the picture in the same");
    line(72, 456, "column as the first one.");
    // The right column: one paragraph from the top down past the picture's top.
    let right = [
        "Erika Mustermann writes the right",
        "column as one long paragraph that",
        "goes on from the top of the page",
        "down past the top of the picture",
        "on the left, line after line, so",
        "that one of its lines stands at",
        "the height of the picture's top",
        "and is the nearest run to it, as",
        "on a page set in two columns.",
    ];
    for (k, t) in right.iter().enumerate() {
        line(320, 700 - 12 * k as u32, t);
    }
    content += "q 85 0 0 80 72 520 cm /Im1 Do Q\n";
    let out = read(&image_page(595, 842, &content, 21, 21, &[0u8; 441]));
    let shown = lines(page(&out, 1));
    let at = |t: &str| {
        shown
            .iter()
            .position(|l| l.starts_with(t))
            .unwrap_or_else(|| panic!("no {t} in {shown:?}"))
    };
    let media = at("[media page-1-pic-1]");
    assert!(
        at("Muster GmbH") < media && media < at("The second left"),
        "{shown:?}"
    );
    assert!(at("The second left") < at("Erika"), "{shown:?}");
}

/// A page of lines (x, baseline, text) at 10 points and one picture drawn at `pic` (x, y,
/// width, height), as content.
fn lines_and_picture(lines: &[(u32, u32, &str)], pic: (u32, u32, u32, u32)) -> String {
    let mut content = String::new();
    for (x, y, text) in lines {
        content += &format!("BT /F1 10 Tf {x} {y} Td ({text}) Tj ET\n");
    }
    let (x, y, w, h) = pic;
    content += &format!("q {w} 0 0 {h} {x} {y} cm /Im1 Do Q\n");
    content
}

/// The paragraphs and media blocks of page 1, each as its first 16 characters.
fn shown_order(content: &str) -> Vec<String> {
    let out = read(&image_page(595, 842, content, 21, 21, &[0u8; 441]));
    lines(page(&out, 1))
        .into_iter()
        .filter(|l| l != "Page 1")
        .map(|l| l.chars().take(16).collect())
        .collect()
}

/// Nine lines of one paragraph, each its own text.
const LONG_PARAGRAPH: [&str; 9] = [
    "Erika Mustermann writes the right",
    "column as one long paragraph that",
    "goes on from the top of the page",
    "down past the top of the picture",
    "on the left, line after line, so",
    "that one of its lines stands at",
    "the height of the picture's top",
    "and is the nearest run to it, as",
    "on a page set in two columns.",
];

/// [`LONG_PARAGRAPH`] at `x` from the baseline `top` down, 12 points a line.
fn long_paragraph(x: u32, top: u32) -> Vec<(u32, u32, &'static str)> {
    LONG_PARAGRAPH
        .iter()
        .enumerate()
        .map(|(k, t)| (x, top - 12 * k as u32, *t))
        .collect()
}

/// The reading order of a page is set in one place. A page in two
/// columns as the untagged text pass reads it (left column, then right): the text keeps that
/// order, and a picture in the left column between two paragraphs stands between them,
/// although the run nearest to its top is in the right column (that run's place, which the
/// reader took before this task, puts it after the right column). The whole page in order.
#[test]
fn order_set_in_one_place() {
    let mut text = vec![
        (72, 700, "Muster GmbH writes the first left"),
        (72, 688, "paragraph over three lines of plain"),
        (72, 676, "text above the picture."),
        (72, 480, "The second left paragraph stands"),
        (72, 468, "under the picture in the same"),
        (72, 456, "column as the first one."),
    ];
    text.extend(long_paragraph(320, 700));
    let got = shown_order(&lines_and_picture(&text, (72, 520, 85, 80)));
    assert_eq!(
        got,
        [
            "Muster GmbH writ",
            "[media page-1-pi",
            "The second left ",
            "Erika Mustermann",
        ],
        "{got:?}"
    );
}

/// A picture in the right column whose
/// nearest run stands over it in its own column stays in the right column, between its
/// paragraphs, though the left column has a paragraph that starts below the picture's middle
/// (by height alone the picture would go before that paragraph, into the left column).
#[test]
fn a_right_column_picture_stays_in_its_column() {
    let mut text = vec![
        (72, 700, "Muster GmbH writes the first left"),
        (72, 688, "paragraph over three lines of plain"),
        (72, 676, "text on the left."),
        (72, 540, "The second left paragraph starts"),
        (72, 528, "beside the picture on the right"),
        (72, 516, "and ends on its third line."),
    ];
    text.extend(long_paragraph(320, 700));
    text.extend([
        (320, 440, "The second right paragraph stands"),
        (320, 428, "under the picture in its column."),
    ]);
    let got = shown_order(&lines_and_picture(&text, (330, 520, 85, 70)));
    assert_eq!(
        got,
        [
            "Muster GmbH writ",
            "The second left ",
            "Erika Mustermann",
            "[media page-1-pi",
            "The second right",
        ],
        "{got:?}"
    );
}

/// A picture at the top of the right column (the left column's text over
/// it, nothing of its column) stands before the right column's text; the run nearest to its
/// top is a left-column line at its height, which places it in the left column.
#[test]
fn a_picture_at_the_top_of_the_right_column_stays_there() {
    let mut text = vec![
        (72, 700, "Muster GmbH writes the first left"),
        (72, 688, "paragraph over three lines of plain"),
        (72, 676, "text on the left."),
        (72, 560, "The second left paragraph stands"),
        (72, 548, "under the first one in the same"),
        (72, 536, "column on the left."),
    ];
    text.extend(long_paragraph(320, 590));
    let got = shown_order(&lines_and_picture(&text, (330, 610, 85, 80)));
    assert_eq!(
        got,
        [
            "Muster GmbH writ",
            "The second left ",
            "[media page-1-pi",
            "Erika Mustermann",
        ],
        "{got:?}"
    );
}

/// A picture at the foot of the right column (its column's text over it,
/// nothing of its column under it) stands after the right column's text, though a left
/// paragraph starts below its middle; the run nearest to its top is a left-column line.
#[test]
fn a_picture_at_the_foot_of_the_right_column_stays_there() {
    let mut text = vec![
        (72, 700, "Muster GmbH writes the first left"),
        (72, 688, "paragraph over three lines of plain"),
        (72, 676, "text on the left."),
        (72, 560, "The second left paragraph stands"),
        (72, 548, "under the first one in the same"),
        (72, 536, "column on the left."),
        (72, 440, "The third left paragraph starts"),
        (72, 428, "below the middle of the picture"),
        (72, 416, "on the right."),
    ];
    text.extend(long_paragraph(320, 700));
    let got = shown_order(&lines_and_picture(&text, (330, 470, 85, 80)));
    assert_eq!(
        got,
        [
            "Muster GmbH writ",
            "The second left ",
            "The third left p",
            "Erika Mustermann",
            "[media page-1-pi",
        ],
        "{got:?}"
    );
}

/// A short picture (an icon) at the top of the right column, the run
/// nearest to its top the first line under it in its own column: it stands before that line's
/// paragraph, in its column.
#[test]
fn a_short_picture_over_its_column_stands_before_it() {
    let mut text = vec![
        (72, 700, "Muster GmbH writes the first left"),
        (72, 688, "paragraph over three lines of plain"),
        (72, 676, "text on the left."),
        (72, 560, "The second left paragraph stands"),
        (72, 548, "under the first one in the same"),
        (72, 536, "column on the left."),
    ];
    text.extend(long_paragraph(320, 640));
    let got = shown_order(&lines_and_picture(&text, (330, 655, 85, 30)));
    assert_eq!(
        got,
        [
            "Muster GmbH writ",
            "The second left ",
            "[media page-1-pi",
            "Erika Mustermann",
        ],
        "{got:?}"
    );
}

/// The lines of a two-column page head: a title, an address and a table of pairs on the left
/// under a logo's place, a short paragraph under them; an address of five lines, a table of
/// five pairs and two paragraphs on the right.
fn page_head_lines() -> Vec<(u32, u32, &'static str)> {
    vec![
        (18, 790, "Muster GmbH Kopfzeile"),
        (18, 700, "Muster GmbH Musterweg 1"),
        (18, 688, "12345 Musterstadt"),
        (18, 676, "Zeile drei links"),
        (18, 640, "Feld A   Wert A"),
        (18, 628, "Feld B   Wert B"),
        (18, 616, "Feld C   Wert C"),
        (18, 560, "A short paragraph on the left."),
        (18, 548, "It ends here."),
        (300, 770, "Erika Mustermann"),
        (300, 758, "Beispielweg 2"),
        (300, 746, "Zeile drei rechts"),
        (300, 734, "54321 Beispielstadt"),
        (300, 722, "Zeile fuenf rechts"),
        (300, 690, "Feld D   Wert D"),
        (300, 678, "Feld E   Wert E"),
        (300, 666, "Feld F   Wert F"),
        (300, 654, "Feld G   Wert G"),
        (300, 642, "Feld H   Wert H"),
        (300, 600, "The first right paragraph says what"),
        (300, 588, "the page is for, in two lines."),
        (300, 540, "The second right paragraph thanks"),
        (300, 528, "the reader for reading it."),
    ]
}

/// A logo at the top left of a page head, under the title and over the
/// left address, stands at the head, before the left address and the right address: not
/// after the whole left column. On this page the segmenter makes one region of all its text
/// (title, both addresses, the pairs and the paragraphs, across the gutter). That region's
/// content in the logo's width stands over and under the logo, so it holds the logo, and the
/// logo stands before it: first on the page, before the title. The shape of the trace (a
/// region joined across the gutter that holds the logo by its box only) is pinned in the
/// engine test `a_region_across_the_gutter_holds_no_picture_by_its_box`.
#[test]
fn a_page_head_logo_stays_at_the_head() {
    let got = shown_order(&lines_and_picture(&page_head_lines(), (18, 720, 104, 54)));
    let at = |t: &str| {
        got.iter()
            .position(|l| l.starts_with(t))
            .unwrap_or_else(|| panic!("no {t} in {got:?}"))
    };
    let logo = at("[media page-1-pi");
    assert!(logo < at("Muster GmbH Must"), "{got:?}");
    assert!(logo < at("Erika Mustermann"), "{got:?}");
}

/// A picture set flush with the top of the right column (its top a few
/// points above the top of the left column's first line, which starts at its ascender) stands
/// before the right column's text, with an 18 point title over the columns and without one,
/// whether its top is a little under or a little over the left text's top.
#[test]
fn a_picture_flush_with_the_top_of_the_right_column_stays_there() {
    let text = vec![
        (72, 700, "Muster GmbH writes the first left"),
        (72, 688, "paragraph over three lines of plain"),
        (72, 676, "text on the left."),
        (72, 560, "The second left paragraph stands"),
        (72, 548, "under the first one in the same"),
        (72, 536, "column on the left."),
    ];
    let mut text = text;
    text.extend(long_paragraph(320, 590));
    let title = "BT /F1 18 Tf 72 750 Td (A title across both columns of the page) Tj ET\n";
    for with_title in [true, false] {
        for top in [695, 705, 712] {
            let page = lines_and_picture(&text, (330, top - 80, 85, 80));
            let page = if with_title {
                title.to_string() + &page
            } else {
                page
            };
            let got = shown_order(&page);
            let mut want = vec![
                "Muster GmbH writ",
                "The second left ",
                "[media page-1-pi",
                "Erika Mustermann",
            ];
            if with_title {
                want.insert(0, "A title across b");
            }
            assert_eq!(got, want, "title {with_title}, picture top {top}: {got:?}");
        }
    }
}

/// Under a title across both columns, a picture at the top of the right
/// column stands before the right column's text, not in the left column at its height.
#[test]
fn a_picture_under_a_title_at_the_top_of_the_right_column_stays_there() {
    let mut text = vec![
        (72, 700, "Muster GmbH writes the first left"),
        (72, 688, "paragraph over three lines of plain"),
        (72, 676, "text on the left."),
        (72, 560, "The second left paragraph stands"),
        (72, 548, "under the first one in the same"),
        (72, 536, "column on the left."),
    ];
    text.extend(long_paragraph(320, 590));
    let title = "BT /F1 18 Tf 72 750 Td (A title across both columns of the page) Tj ET\n";
    let got = shown_order(&(title.to_string() + &lines_and_picture(&text, (330, 610, 85, 80))));
    assert_eq!(
        got,
        [
            "A title across b",
            "Muster GmbH writ",
            "The second left ",
            "[media page-1-pi",
            "Erika Mustermann",
        ],
        "{got:?}"
    );
}

/// A page of `rows` lines of two short texts side by side at `top`: no rule, no colon and no
/// value shape, so no region type has clear evidence and the block is kept as laid out. A
/// short slanted stroke between its columns is drawn in it (a mark of a sketch the text does
/// not say), so it still needs a look: a region read whole gets no picture (see
/// `a_laid_out_text_region_needs_no_vision`).
fn unsure_rows(top: f32, rows: &[[&str; 2]]) -> String {
    let mut c = String::new();
    for (n, row) in rows.iter().enumerate() {
        let y = top - 10.0 * n as f32;
        c += &common::show("F1", 8.0, 40.0, y, row[0]);
        c += &common::show("F1", 8.0, 300.0, y, row[1]);
    }
    c + &stroke_between(top)
}

/// A short slanted stroke between the columns of [`unsure_rows`] at `top`: a drawing in the
/// region that is no rule, no box and no text.
fn stroke_between(top: f32) -> String {
    format!("150 {} m 200 {} l S\n", top - 6.0, top + 2.0)
}

const UNSURE: [[&str; 2]; 2] = [["Linde Nord", "Ahorn West"], ["Birke Ost", "Erle Mitte"]];

#[test]
fn a_region_kept_as_laid_out_gets_a_picture_of_its_area() {
    let file = common::pdf(&[common::Page::text(unsure_rows(600.0, &UNSURE))], "");
    // Without files the picture is listed with its page and box, and no page is rendered.
    let plain = read_opts(&file, false, Limits::default());
    let listed = asset(&plain, "page-1-region-1");
    assert!(listed.needs_vision, "{listed:?}");
    // The picture names the block it shows.
    assert_eq!(listed.shows, Some(Anchor("p1:b1".into())), "{listed:?}");
    assert!(listed.sha256.is_empty() && plain.blobs.is_empty());
    let alt = listed.alt.clone().expect("its words");
    // Its words name the block and the box: they tie the picture to its block in the list
    // of pictures, also without a file.
    assert!(
        alt.starts_with("text kept as laid out at p1:b1, box 40, "),
        "{alt}"
    );
    // The media block stands right after the block, with the page's next media anchor.
    let blocks = page(&plain, 1);
    let at = blocks
        .iter()
        .position(|b| matches!(b, Block::Spatial { .. }))
        .expect("a block kept as laid out");
    assert!(
        matches!(
            &blocks[at + 1],
            Block::Media { asset, alt: Some(a), anchor: Some(Anchor(m)), .. }
                if asset == "page-1-region-1" && *a == alt && m == "p1:m1"
        ),
        "{:#?}",
        &blocks[at..]
    );
    let md = markdown(&plain);
    assert!(
        md.contains(&format!(
            "Linde Nord   Ahorn West\\\nBirke Ost   Erle Mitte\n\n\
             Picture page-1-region-1 (image/png, {alt}) is not extracted. \
             :status[Needs vision]{{yellow}}\n"
        )),
        "{md}"
    );
    assert_eq!(plain.completeness, Completeness::Complete);
    // With files the area of the block is cut out of the page's render at 144 dpi, with the
    // margin of a small picture.
    let out = read_opts(&file, true, Limits::default());
    let blob = out
        .blobs
        .iter()
        .find(|b| b.asset == "page-1-region-1")
        .expect("the picture of the region");
    assert!(blob.bytes.starts_with(PNG_SIGNATURE));
    let (w, h) = png_size(&blob.bytes);
    // Two lines of 8 points 10 apart, from x 40 to the end of the right text.
    assert!((560..=700).contains(&w), "{w} by {h}");
    assert!((40..=80).contains(&h), "{w} by {h}");
    assert!(!asset(&out, "page-1-region-1").sha256.is_empty());
    assert_eq!(
        out.completeness,
        Completeness::Complete,
        "{:?}",
        out.document.losses
    );
    // Only the region is a picture: the page as a whole needs no vision.
    assert!(needing(&out).is_empty(), "{:?}", out.document.assets);
    assert_eq!(common::region_pictures(&out), ["page-1-region-1"]);
}

#[test]
fn lines_kept_as_laid_out_in_the_same_columns_are_one_aligned_block_with_one_picture() {
    // A line of small labels over the line of their values, where the first
    // value reaches under two labels, is cut into two regions of one line each. Which value
    // stands under which label is meaning: the run is written as one block aligned in
    // columns and gets one picture of the box around both lines, after its last block,
    // as a slanted stroke is drawn between the lines (a region read whole gets none).
    let content = "120 631 m 180 639 l S\n".to_string()
        + &common::show("F1", 7.5, 40.0, 640.0, "Bank")
        + &common::show("F1", 7.5, 68.0, 640.0, "Account")
        + &common::show("F1", 7.5, 205.0, 640.0, "Paid")
        + &common::show("F1", 9.0, 42.7, 629.2, "Oakfield Bank")
        + &common::show("F1", 9.0, 207.7, 629.2, "30.10.2026")
        + &common::show(
            "F1",
            9.0,
            40.0,
            559.2,
            "The firm ships the ordered goods as agreed with the buyer of the goods.",
        );
    let file = common::pdf(&[common::Page::text(content)], "");
    let plain = read_opts(&file, false, Limits::default());
    let blocks = page(&plain, 1);
    let at = blocks
        .iter()
        .position(|b| matches!(b, Block::Spatial { .. }))
        .expect("a block kept as laid out");
    let alt = match &blocks[at..] {
        [
            Block::Spatial { lines: a, .. },
            Block::Spatial { lines: b, .. },
            Block::Media {
                asset,
                alt: Some(alt),
                anchor: Some(Anchor(m)),
                ..
            },
            ..,
        ] if a.len() == 1 && b.len() == 1 && asset == "page-1-region-1" && m == "p1:m1" => alt,
        other => panic!("{other:#?}"),
    };
    assert_eq!(common::region_pictures(&plain), ["page-1-region-1"]);
    assert!(
        alt.starts_with("text kept as laid out at p1:b1 to p1:b2, box 40, "),
        "{alt}"
    );
    // The picture names the first block of the run.
    let listed = asset(&plain, "page-1-region-1");
    assert_eq!(listed.shows, Some(Anchor("p1:b1".into())), "{listed:?}");
    let md = markdown(&plain);
    let fence = md
        .split("```text\n")
        .nth(1)
        .and_then(|rest| rest.split("\n```").next())
        .unwrap_or_else(|| panic!("{md}"));
    let lines: Vec<&str> = fence.lines().collect();
    assert_eq!(lines.len(), 2, "{md}");
    assert!(
        lines[0].starts_with("Bank")
            && lines[0].contains(" Account ")
            && lines[0].ends_with(" Paid"),
        "{md}"
    );
    assert!(
        lines[1].trim_start().starts_with("Oakfield Bank  ") && lines[1].ends_with(" 30.10.2026"),
        "{md}"
    );
    // Both lines stand on one grid: the date starts in the column of its label, or one
    // column beside it (it stands 2.7 points right of the label on the page), and the
    // values start less than a column right of the labels.
    let at = |line: &str, word: &str| line.find(word).unwrap_or_else(|| panic!("{md}"));
    assert!(
        at(lines[1], "30.10.2026").abs_diff(at(lines[0], "Paid")) <= 1,
        "{md}"
    );
    assert!(at(lines[1], "Oakfield") <= 1, "{md}");
    assert!(
        md.contains(&format!(
            "\n```\n\nPicture page-1-region-1 (image/png, {alt}) is not extracted."
        )),
        "{md}"
    );
    // Both blocks say that they are written as text in its columns.
    for at in ["p1:b1", "p1:b2"] {
        assert!(
            plain.document.losses.iter().any(|l| l.location == at
                && l.what
                    .contains("is kept as laid out, as text in its columns")),
            "{at}: {:#?}",
            plain.document.losses
        );
    }
    // With files the picture holds both lines: 20 points high at 144 dpi with the margin.
    let out = read_opts(&file, true, Limits::default());
    let blob = out
        .blobs
        .iter()
        .find(|b| b.asset == "page-1-region-1")
        .expect("the picture of the run");
    let (w, h) = png_size(&blob.bytes);
    assert!((48..=80).contains(&h) && w > 400, "{w} by {h}");
    assert_eq!(out.completeness, Completeness::Complete);
}

/// The lines of the `text` fences of `md`, one list per fence.
fn fences(md: &str) -> Vec<Vec<&str>> {
    md.split("```text\n")
        .skip(1)
        .filter_map(|rest| rest.split("\n```").next())
        .map(|f| f.lines().collect())
        .collect()
}

#[test]
fn a_line_kept_as_laid_out_that_starts_further_right_is_not_moved_under_the_first_column() {
    // A line of four small labels and under it a line of two values that
    // starts under the third label. Each is a region of its own, and each region counts its
    // columns from its own left edge: written as one aligned block, the first value stood
    // at the left edge, under the first label. Lines with different left edges on the page
    // are no run: each reads alone, line by line.
    let content = common::show("F1", 7.5, 40.0, 640.0, "Bank")
        + &common::show("F1", 7.5, 68.0, 640.0, "Account")
        + &common::show("F1", 7.5, 205.0, 640.0, "Paid")
        + &common::show("F1", 7.5, 300.0, 640.0, "Due")
        + &common::show("F1", 9.0, 207.7, 629.2, "30.10.2026")
        + &common::show("F1", 9.0, 302.7, 629.2, "12.11.2026")
        + &common::show(
            "F1",
            9.0,
            40.0,
            559.2,
            "The firm ships the ordered goods as agreed with the buyer of the goods.",
        );
    let file = common::pdf(&[common::Page::text(content)], "");
    let plain = read_opts(&file, false, Limits::default());
    let blocks = page(&plain, 1);
    let spatial: Vec<&Block> = blocks
        .iter()
        .filter(|b| matches!(b, Block::Spatial { .. }))
        .collect();
    assert_eq!(spatial.len(), 2, "{blocks:#?}");
    let md = markdown(&plain);
    assert!(fences(&md).is_empty(), "{md}");
    assert!(md.contains("30.10.2026   12.11.2026"), "{md}");
    // One line alone reads as it stands: no picture.
    assert!(common::region_pictures(&plain).is_empty());
    // The place of each block on the page grid is in the model: the values start 42 columns
    // right of the labels, and neither joins the other.
    let grids: Vec<rezzer_model::SpatialGrid> = spatial
        .iter()
        .filter_map(|b| match b {
            Block::Spatial { grid, .. } => *grid,
            _ => None,
        })
        .collect();
    assert!(
        matches!(grids.as_slice(), [a, b] if a.col == 0 && b.col > 30 && !a.joins && !b.joins),
        "{grids:?}"
    );
    for at in ["p1:b1", "p1:b2"] {
        assert!(
            plain
                .document
                .losses
                .iter()
                .any(|l| l.location == at && l.what.contains("is kept as laid out, line by line")),
            "{at}: {:#?}",
            plain.document.losses
        );
    }
}

#[test]
fn lines_kept_as_laid_out_far_under_one_another_are_no_aligned_block() {
    // The labels and values of the run above, the values
    // seven lines further down. Lines that far apart are no rows of one small table: each
    // reads alone, and no picture spans the white space between them. One line pitch lower
    // than two pitches they are a run again.
    let shape = |down: f32| {
        let content = common::show("F1", 7.5, 40.0, 640.0, "Bank")
            + &common::show("F1", 7.5, 68.0, 640.0, "Account")
            + &common::show("F1", 7.5, 205.0, 640.0, "Paid")
            + &common::show("F1", 7.5, 300.0, 640.0, "Due")
            + &common::show("F1", 9.0, 42.7, 640.0 - down, "Oakfield Bank")
            + &common::show("F1", 9.0, 207.7, 640.0 - down, "30.10.2026")
            + &common::show("F1", 9.0, 302.7, 640.0 - down, "12.11.2026")
            + &common::show(
                "F1",
                9.0,
                40.0,
                459.2,
                "The firm ships the ordered goods as agreed with the buyer of the goods.",
            );
        let file = common::pdf(&[common::Page::text(content)], "");
        read_opts(&file, false, Limits::default())
    };
    let far = shape(75.6);
    let blocks = page(&far, 1);
    let spatial = blocks
        .iter()
        .filter(|b| matches!(b, Block::Spatial { .. }))
        .count();
    assert_eq!(spatial, 2, "{blocks:#?}");
    let md = markdown(&far);
    assert!(fences(&md).is_empty(), "{md}");
    assert!(common::region_pictures(&far).is_empty());
    // Two lines of the values' size lower (21.6 points at 1.2 sizes a line): still a run.
    let near = shape(21.6);
    let md = markdown(&near);
    assert_eq!(fences(&md).len(), 1, "{md}");
    // Three lines lower: no run.
    let md = markdown(&shape(32.4));
    assert!(fences(&md).is_empty(), "{md}");
}

#[test]
fn time_that_runs_out_on_pages_of_region_pictures_only_keeps_the_read_complete() {
    // Three pages that are rendered only for the picture of a region kept as
    // laid out. The time is counted in readings of the clock, so the test does not depend on
    // the machine: the limit ends one reading earlier each turn, among them the readings
    // before a render and before a crop. A region that gets no file keeps its lines and
    // stays listed: one Info loss says how many got none, in words of their own, and the
    // read stays complete.
    use rezzer_limits::{CancelToken, Clock};
    use std::time::Duration;
    let list: Vec<common::Page> = (0..3)
        .map(|_| common::Page::text(unsure_rows(600.0, &UNSURE)))
        .collect();
    let file = common::pdf(&list, "");
    let opts = ReadOptions {
        extract_assets: true,
        ..ReadOptions::default()
    };
    let step = Duration::from_millis(1);
    let read = |max_time: Duration| {
        let clock = Clock::steps(step);
        let limits = Limits {
            max_time,
            ..Limits::default()
        };
        let budget = Budget::with_clock(limits, CancelToken::default(), clock.clone());
        (common::read_in(&file, &opts, &budget), clock.reads())
    };
    let (whole, reads) = read(Duration::from_secs(3600));
    assert_eq!(whole.blobs.len(), 3, "{:#?}", whole.document.losses);
    let mut cut = Vec::new();
    for early in 1..=16u32 {
        let (out, _) = read(step * (u32::try_from(reads).expect("few readings") - early));
        if common::region_pictures(&out).len() < 3 {
            // The time ran out before the pages were laid out: not the case of this test.
            break;
        }
        let without = 3 - out.blobs.len();
        if without == 0 {
            continue;
        }
        cut.push(without);
        let losses = &out.document.losses;
        assert_eq!(out.completeness, Completeness::Complete, "{losses:#?}");
        assert!(
            losses.iter().all(|l| l.severity == Severity::Info),
            "{losses:#?}"
        );
        let said: Vec<&rezzer_model::Loss> = losses
            .iter()
            .filter(|l| l.what.contains("no picture file"))
            .collect();
        let want = if without == 1 {
            "1 region kept as laid out gets no picture file, on page 3: time limit".to_string()
        } else {
            format!(
                "{without} regions kept as laid out get no picture file, from page {} on: \
                 time limit",
                4 - without
            )
        };
        assert!(
            matches!(said.as_slice(), [l] if l.what.starts_with(&want) && l.why == LossReason::Limit),
            "{want}: {losses:#?}"
        );
        assert!(
            !losses.iter().any(|l| l.what.contains("small picture")),
            "{losses:#?}"
        );
        // The regions without a picture file keep their lines.
        let body = common::all_text(&out);
        for word in UNSURE.iter().flatten() {
            assert_eq!(body.matches(word).count(), 3, "{word} in {body}");
        }
    }
    // The limit ran out at a page and at a later one.
    assert!(cut.len() >= 2 && cut.iter().any(|&n| n > 1), "{cut:?}");
}

#[test]
fn the_region_pictures_of_a_file_of_many_unsure_regions_stay_in_the_time_budget() {
    // 60 pages, each with a region kept as laid out. A file renders pages for at
    // most 50 such pictures, so the read ends well inside the default time limit: 50 files,
    // one Info loss for the 10 regions past the cap, the read complete and every line kept.
    let list: Vec<common::Page> = (0..60)
        .map(|_| common::Page::text(unsure_rows(600.0, &UNSURE)))
        .collect();
    let file = common::pdf(&list, "");
    let opts = ReadOptions {
        extract_assets: true,
        ..ReadOptions::default()
    };
    let budget = Budget::new(Limits::default());
    let wall = std::time::Instant::now();
    let out = common::read_in(&file, &opts, &budget);
    let took = wall.elapsed();
    eprintln!("60 pages of region pictures: {took:?}");
    let losses = &out.document.losses;
    assert!(took < budget.limits().max_time / 4, "{took:?}");
    assert!(budget.check_time().is_ok());
    assert_eq!(common::region_pictures(&out).len(), 50);
    assert_eq!(out.blobs.len(), 50, "{losses:#?}");
    assert_eq!(out.completeness, Completeness::Complete, "{losses:#?}");
    let past: Vec<&rezzer_model::Loss> = losses
        .iter()
        .filter(|l| l.what.contains("get no picture"))
        .collect();
    assert!(
        matches!(
            past.as_slice(),
            [l] if l.severity == Severity::Info
                && l.what.starts_with("10 more regions kept as laid out get no picture, from page 51 on")
        ),
        "{losses:#?}"
    );
    let body = common::all_text(&out);
    for word in UNSURE.iter().flatten() {
        assert_eq!(body.matches(word).count(), 60, "{word}");
    }
}

#[test]
fn the_pictures_of_the_file_are_written_before_the_pictures_of_regions() {
    // A region kept as laid out on page 1, a small picture of the file on
    // page 2. The region's lines are read, so its picture must not take time or room from a
    // picture that holds what the text does not: the file's own pictures are cut first.
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let mark = b.stream(
        "/Type /XObject /Subtype /Image /Width 24 /Height 24 /ImageMask true \
         /BitsPerComponent 1",
        &(0..72u32).map(|i| (i * 7) as u8).collect::<Vec<u8>>(),
    );
    let mut kids = String::new();
    for content in [
        unsure_rows(600.0, &UNSURE),
        "BT /F1 11 Tf 72 700 Td (The mark of the hall.) Tj ET\n\
         q 85 0 0 85 400 500 cm /P0 Do Q\n"
            .to_string(),
    ] {
        let cs = b.stream("", content.as_bytes());
        let kid = b.add(format!(
            "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] /Resources << /Font << \
             /F1 {font} 0 R >> /XObject << /P0 {mark} 0 R >> >> /Contents {cs} 0 R >>"
        ));
        kids.push_str(&format!("{kid} 0 R "));
    }
    b.set(tree, format!("<< /Type /Pages /Kids [{kids}] /Count 2 >>"));
    b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
    let out = read_opts(&b.finish(catalog), true, Limits::default());
    let blobs: Vec<&str> = out.blobs.iter().map(|b| b.asset.as_str()).collect();
    assert_eq!(
        blobs,
        ["page-2-pic-1", "page-1-region-1"],
        "{:#?}",
        out.document.losses
    );
    assert_eq!(out.completeness, Completeness::Complete);
}

#[test]
fn a_line_kept_as_laid_out_that_reads_as_it_stands_gets_no_picture() {
    // One line alone: the Markdown writes all its layout says, so a picture would show
    // nothing more and a note would name nothing. The line is still kept as laid out.
    let content = "BT /F1 16 Tf 72 780 Td (Linde Nord 2026-114) Tj ET\n\
                   BT /F1 11 Tf 72 740 Td (Two chairs for the hall of Birke Ost.) Tj ET\n";
    let out = read_opts(
        &common::pdf(&[common::Page::text(content)], ""),
        true,
        Limits::default(),
    );
    let kept: Vec<&Block> = page(&out, 1)
        .iter()
        .filter(|b| matches!(b, Block::Spatial { .. }))
        .collect();
    assert!(
        matches!(kept.as_slice(), [Block::Spatial { lines, .. }] if lines.len() == 1),
        "{:#?}",
        page(&out, 1)
    );
    assert!(out.document.assets.is_empty(), "{:#?}", out.document.assets);
    assert!(out.blobs.is_empty());
    assert!(
        !out.document
            .losses
            .iter()
            .any(|l| l.what.contains("is kept as laid out")),
        "{:#?}",
        out.document.losses
    );
}

#[test]
fn regions_kept_as_laid_out_get_pictures_up_to_the_cap_of_the_file() {
    // One region on each page. At the cap every region has its picture and nothing is said;
    // one page more and the last region keeps its lines and its loss, and one loss says it
    // got no picture.
    for (pages, past) in [(50usize, 0usize), (51, 1), (53, 3)] {
        let list: Vec<common::Page> = (0..pages)
            .map(|_| common::Page::text(unsure_rows(600.0, &UNSURE)))
            .collect();
        let out = read_opts(&common::pdf(&list, ""), false, Limits::default());
        let regions = out
            .document
            .assets
            .iter()
            .filter(|a| a.id.contains("-region-"))
            .count();
        assert_eq!(regions, pages - past, "{pages} pages");
        // The cap cuts nothing of the read: no loss says that something is not read.
        assert!(
            !out.document
                .losses
                .iter()
                .any(rezzer_model::Loss::is_not_read),
            "{pages} pages: {:#?}",
            out.document.losses
        );
        let said: Vec<&str> = out
            .document
            .losses
            .iter()
            .map(|l| l.what.as_str())
            .filter(|w| w.contains("no picture"))
            .collect();
        let want: Vec<String> = match past {
            0 => Vec::new(),
            1 => vec![
                "1 more region kept as laid out gets no picture, from page 51 on: a file gets \
                 at most 50 such pictures"
                    .to_string(),
            ],
            n => vec![format!(
                "{n} more regions kept as laid out get no picture, from page 51 on: a file \
                 gets at most 50 such pictures"
            )],
        };
        assert_eq!(said, want, "{pages} pages");
        // The loss of each region stays, with or without a picture.
        let kept = out
            .document
            .losses
            .iter()
            .filter(|l| l.what.contains("is kept as laid out, line by line"))
            .count();
        assert_eq!(kept, pages, "{pages} pages");
        assert_eq!(out.completeness, Completeness::Complete, "{pages} pages");
    }
}

#[test]
fn a_page_listed_whole_is_the_picture_of_its_regions() {
    // A page with a large picture needs vision as a whole: its render shows the region too,
    // so the region gets no picture of its own.
    let content = format!(
        "{}q 451 0 0 421 72 100 cm /Im1 Do Q\n",
        unsure_rows(700.0, &UNSURE)
    );
    let out = read_opts(
        &image_page(595, 842, &content, 40, 40, &[128u8; 1600]),
        true,
        Limits::default(),
    );
    assert!(
        page(&out, 1)
            .iter()
            .any(|b| matches!(b, Block::Spatial { .. })),
        "{:#?}",
        page(&out, 1)
    );
    assert_eq!(needing(&out), ["page-1"]);
    assert!(common::region_pictures(&out).is_empty());
}

/// The rows of [`UNSURE`] at `top` as [`unsure_rows`] sets them, with nothing drawn: a region
/// kept as laid out whose text is all read.
fn plain_rows(top: f32) -> String {
    let mut c = String::new();
    for (n, row) in UNSURE.iter().enumerate() {
        let y = top - 10.0 * n as f32;
        c += &common::show("F1", 8.0, 40.0, y, row[0]);
        c += &common::show("F1", 8.0, 300.0, y, row[1]);
    }
    c
}

/// Whether page 1 of `out` holds a block kept as laid out with `word`.
fn laid_out_with(out: &ReadOutcome, word: &str) -> bool {
    page(out, 1).iter().any(|b| match b {
        Block::Spatial { lines, .. } => lines
            .iter()
            .flat_map(|l| &l.pieces)
            .any(|p| p.text.contains(word)),
        _ => false,
    })
}

/// A region kept as laid out whose text is all read (every glyph mapped, no picture, nothing
/// drawn in it) has nothing more for a look: its lines say all it holds. It is kept as laid
/// out and its note says so, but it gets no picture and is in no list of pictures that need
/// vision. A frame or a shade around the whole region carries nothing of its own either, nor
/// does a rule along its side; a line drawn across it does (see `a_region_with_a_picture_still_needs_vision`).
#[test]
fn a_laid_out_text_region_needs_no_vision() {
    let frame = "35 580 320 35 re S\n";
    let shade = "q 0.9 g 35 580 320 35 re f Q\n";
    // A rule just under the rows runs along the region: it parts it from what is below.
    let ruled = "35 586 m 355 586 l S\n";
    for (name, drawn) in [
        ("bare", ""),
        ("framed", frame),
        ("shaded", shade),
        ("ruled", ruled),
    ] {
        let file = common::pdf(
            &[common::Page::text(format!("{drawn}{}", plain_rows(600.0)))],
            "",
        );
        let out = read_opts(&file, false, Limits::default());
        assert!(
            laid_out_with(&out, "Linde Nord"),
            "{name}: {:#?}",
            page(&out, 1)
        );
        let notes: Vec<&str> = out
            .document
            .losses
            .iter()
            .map(|l| l.what.as_str())
            .filter(|w| w.contains("kept as laid out"))
            .collect();
        assert_eq!(notes.len(), 1, "{name}: {notes:?}");
        assert!(common::region_pictures(&out).is_empty(), "{name}");
        assert!(
            out.document.assets.iter().all(|a| !a.needs_vision),
            "{name}: {:#?}",
            out.document.assets
        );
        let md = markdown(&out);
        assert!(!md.contains("Needs vision"), "{name}: {md}");
        assert!(!md.contains("region-"), "{name}: {md}");
        assert_eq!(out.completeness, Completeness::Complete, "{name}");
    }
}

/// A region kept as laid out that holds something its text does not say keeps its picture
/// and needs vision: a picture drawn in it, a line drawn across it (the frame of
/// `a_laid_out_text_region_needs_no_vision` cut to one side), a slanted stroke, or glyphs
/// without a Unicode mapping.
#[test]
fn a_region_with_a_picture_still_needs_vision() {
    // A small picture between the columns.
    let pictured = format!("{}q 8 0 0 8 150 590 cm /Im1 Do Q\n", plain_rows(600.0));
    let out = read(&image_page(595, 842, &pictured, 21, 21, &[90u8; 441]));
    assert_eq!(
        common::region_pictures(&out),
        ["page-1-region-1"],
        "picture"
    );
    // A line across the region, and a slanted stroke in it.
    for (name, drawn) in [
        ("line", "35 596 m 355 596 l S\n"),
        ("stroke", "150 594 m 200 602 l S\n"),
    ] {
        let file = common::pdf(
            &[common::Page::text(format!("{}{drawn}", plain_rows(600.0)))],
            "",
        );
        let out = read(&file);
        assert!(
            laid_out_with(&out, "Linde Nord"),
            "{name}: {:#?}",
            page(&out, 1)
        );
        assert_eq!(common::region_pictures(&out), ["page-1-region-1"], "{name}");
        assert!(markdown(&out).contains("Needs vision"), "{name}");
    }
}

/// A page of `content` with one annotation of `subtype` in `rect` that draws `ap` as its
/// normal appearance, with `extra` entries and the flags `flags`.
fn annotated_page(content: &str, subtype: &str, rect: [f32; 4], ap: &str, flags: u32) -> Vec<u8> {
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let [x0, y0, x1, y1] = rect;
    let look = b.stream(
        &format!("/Type /XObject /Subtype /Form /BBox [{x0} {y0} {x1} {y1}]"),
        ap.as_bytes(),
    );
    let annot = b.add(format!(
        "<< /Type /Annot /Subtype /{subtype} /Rect [{x0} {y0} {x1} {y1}] \
         /AP << /N {look} 0 R >> /F {flags} >>"
    ));
    let cs = b.stream("", content.as_bytes());
    let kid = b.add(format!(
        "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] \
         /Resources << /Font << /F1 {font} 0 R >> >> /Contents {cs} 0 R /Annots [{annot} 0 R] >>"
    ));
    b.set(
        tree,
        format!("<< /Type /Pages /Kids [{kid} 0 R] /Count 1 >>"),
    );
    b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
    b.finish(catalog)
}

/// A signature or a stamp over a region kept as laid out may carry what its text does not:
/// the region keeps its picture. An annotation that draws its own appearance over the rows
/// (an ink signature, a stamp) counts; the same annotation hidden, or one away from the rows,
/// does not. A path with curves counts even when it also has straight pieces, which are rules:
/// a stamp drawn as one path with its frame around the rows and its letters as curves inside,
/// filled or stroked, and a signature with a flat flourish under the rows; so does a path of
/// straight pieces with slanted ones among them (zigzag or polygon letters in a frame, a
/// polyline signature).
#[test]
fn a_signature_or_stamp_over_a_laid_out_region_keeps_its_picture() {
    let rows = plain_rows(600.0);
    let ink = "0 0 1 RG 1 w 150 590 m 170 608 190 586 220 604 c S";
    let stamp = "1 0 0 RG 2 w 142 587 86 21 re S 150 592 m 160 606 l 170 592 l S";
    let over = [140.0, 585.0, 230.0, 610.0];
    let away = [140.0, 300.0, 230.0, 325.0];
    // Flag 4 is Print, 2 is Hidden.
    for (name, subtype, rect, ap, flags, kept) in [
        ("ink over", "Ink", over, ink, 4, true),
        ("stamp over", "Stamp", over, stamp, 4, true),
        ("ink hidden", "Ink", over, ink, 6, false),
        ("ink away", "Ink", away, ink, 4, false),
    ] {
        let out = read(&annotated_page(&rows, subtype, rect, ap, flags));
        assert!(
            laid_out_with(&out, "Linde Nord"),
            "{name}: {:#?}",
            page(&out, 1)
        );
        let want: &[&str] = if kept { &["page-1-region-1"] } else { &[] };
        assert_eq!(common::region_pictures(&out), want, "{name}");
    }
    let stamp_filled = "0.8 0 0 rg 30 575 m 360 575 l 360 615 l 30 615 l h \
        32 577 m 358 577 l 358 613 l 32 613 l h \
        150 590 m 160 610 170 580 180 600 c 190 610 200 585 210 595 c h f*\n";
    let stamp_stroked = "0.8 0 0 RG 30 575 m 360 575 l 360 615 l 30 615 l h \
        150 590 m 160 610 170 580 180 600 c 190 610 200 585 210 595 c S\n";
    let signature = "150 584 m 220 584 l 230 600 200 610 190 596 c 180 584 170 606 160 598 c S\n";
    // The same shapes of straight pieces only, slanted ones among them: a stroked frame with
    // letters of zigzag strokes, a filled frame with a letter of a slanted polygon, a
    // signature of a polyline with a flat flourish.
    let zigzag_stamp = "0.8 0 0 RG 30 575 m 360 575 l 360 615 l 30 615 l h \
        150 590 m 160 606 l 170 590 l 180 606 l S\n";
    let polygon_stamp = "0.8 0 0 rg 30 575 m 360 575 l 360 615 l 30 615 l h \
        32 577 m 358 577 l 358 613 l 32 613 l h 150 590 m 165 606 l 180 590 l h f*\n";
    let polyline_signature = "150 584 m 220 584 l 200 606 l 185 592 l 170 604 l S\n";
    // The same frame and flourish without the curves carry nothing of their own.
    let frame_only = "0.8 0 0 RG 30 575 m 360 575 l 360 615 l 30 615 l h S\n";
    let flourish_only = "150 584 m 220 584 l S\n";
    for (name, drawn, kept) in [
        ("stamp filled", stamp_filled, true),
        ("stamp stroked", stamp_stroked, true),
        ("signature", signature, true),
        ("stamp of zigzag strokes", zigzag_stamp, true),
        ("stamp with a polygon letter", polygon_stamp, true),
        ("signature of a polyline", polyline_signature, true),
        ("frame only", frame_only, false),
        ("flourish only", flourish_only, false),
    ] {
        let file = common::pdf(&[common::Page::text(format!("{drawn}{rows}"))], "");
        let out = read(&file);
        assert!(
            laid_out_with(&out, "Linde Nord"),
            "{name}: {:#?}",
            page(&out, 1)
        );
        let want: &[&str] = if kept { &["page-1-region-1"] } else { &[] };
        assert_eq!(common::region_pictures(&out), want, "{name}");
    }
}

/// Glyphs without a Unicode mapping in a region kept as laid out are not read: a look may read
/// them, so the region keeps its picture. The same rows all mapped get none.
#[test]
fn a_laid_out_region_with_unmapped_glyphs_still_needs_vision() {
    let page_with = |content: &str| {
        let mut b = Builder::default();
        let catalog = b.reserve();
        let tree = b.reserve();
        let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
        let desc = b.add(
            "<< /Type /FontDescriptor /FontName /NoSuchFont /Flags 4 \
             /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 800 /Descent -200 \
             /CapHeight 700 /StemV 80 >>",
        );
        let cid = b.add(format!(
            "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /NoSuchFont \
             /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> \
             /FontDescriptor {desc} 0 R /DW 500 >>"
        ));
        let unmapped = b.add(format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /NoSuchFont /Encoding /Identity-H \
             /DescendantFonts [{cid} 0 R] >>"
        ));
        let c = b.stream("", content.as_bytes());
        let kid = b.add(format!(
            "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] \
             /Resources << /Font << /F1 {font} 0 R /F2 {unmapped} 0 R >> >> \
             /Contents {c} 0 R >>"
        ));
        b.set(
            tree,
            format!("<< /Type /Pages /Kids [{kid} 0 R] /Count 1 >>"),
        );
        b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
        b.finish(catalog)
    };
    // The second piece of the last row in the unmapped font.
    let mut c = common::show("F1", 8.0, 40.0, 600.0, UNSURE[0][0]);
    c += &common::show("F1", 8.0, 300.0, 600.0, UNSURE[0][1]);
    c += &common::show("F1", 8.0, 40.0, 590.0, UNSURE[1][0]);
    let out = read(&page_with(&format!(
        "{c}BT /F2 8 Tf 300 590 Td <000100020003> Tj ET\n"
    )));
    assert!(common::all_text(&out).contains('\u{FFFD}'));
    assert!(laid_out_with(&out, "Linde Nord"), "{:#?}", page(&out, 1));
    assert_eq!(common::region_pictures(&out), ["page-1-region-1"]);
    let all = read(&page_with(&plain_rows(600.0)));
    assert!(laid_out_with(&all, "Linde Nord"));
    assert!(common::region_pictures(&all).is_empty());
}

/// A chart drawn with straight lines (an axis line, stroked bars) over two lines of labels
/// under its bars, that no region type reads, is a drawing its text does not say: the labels
/// are kept as laid out and keep their picture, as the bars stand within one line pitch of
/// them. The same bars far above the labels (three pitches and more) are no part of them: the
/// labels alone are read whole and get none.
#[test]
fn a_chart_of_lines_and_labels_still_needs_vision() {
    let chart = |gap: f32| {
        let base = 568.0 + gap;
        let mut c = format!("60 {base} m 300 {base} l S\n");
        let names = ["Quill", "Ink", "Bran", "Tally"];
        let kinds = ["north", "south", "east", "west"];
        for (k, h) in [60, 90, 40, 75].into_iter().enumerate() {
            let x = 80.0 + 55.0 * k as f32;
            c += &format!("{x} {base} 30 {h} re S\n");
            c += &common::show("F1", 8.0, x + 2.0, 558.0, names[k]);
            c += &common::show("F1", 8.0, x + 2.0, 548.0, kinds[k]);
        }
        read(&common::pdf(&[common::Page::text(c)], ""))
    };
    for gap in [0.0, 4.0] {
        let out = chart(gap);
        assert!(laid_out_with(&out, "Quill"), "{gap}: {:#?}", page(&out, 1));
        assert_eq!(common::region_pictures(&out), ["page-1-region-1"], "{gap}");
    }
    for gap in [30.0, 60.0] {
        let out = chart(gap);
        assert!(laid_out_with(&out, "Quill"), "{gap}: {:#?}", page(&out, 1));
        assert!(common::region_pictures(&out).is_empty(), "{gap}");
    }
}

// Vision targets: the parts of a file a vision model can read, reported beside the document
// when a read asks for them.

use rezzer_model::{TargetKind, VisionSelection, VisionTarget};

/// Reads `bytes` without files, asking for the vision targets `sel` reaches.
fn read_vision(bytes: &[u8], sel: Option<VisionSelection>, limits: Limits) -> ReadOutcome {
    let opts = ReadOptions {
        vision: sel,
        ..ReadOptions::default()
    };
    common::read_in(bytes, &opts, &Budget::new(limits))
}

/// The targets of `out` as `(kind, id, part)`.
fn target_parts(out: &ReadOutcome) -> Vec<(TargetKind, String, String)> {
    out.targets
        .iter()
        .map(|t| (t.kind, t.id.clone(), t.part.clone()))
        .collect()
}

fn target<'a>(out: &'a ReadOutcome, part: &str) -> &'a VisionTarget {
    out.targets
        .iter()
        .find(|t| t.part == part)
        .unwrap_or_else(|| panic!("no target {part} in {:#?}", out.targets))
}

/// An A4 page that is one gray picture and no text: a scan.
fn scan_page() -> Vec<u8> {
    image_page(
        595,
        842,
        "q 595 0 0 842 0 0 cm /Im1 Do Q\n",
        40,
        40,
        &[128u8; 1600],
    )
}

/// An A4 page with a ruled table of three columns and three rows between two paragraphs, and
/// no picture: it needs no vision.
fn ruled_table_page() -> Vec<u8> {
    let rows = [
        ["Fruit", "Count", "Price"],
        ["Apples", "3", "1.20"],
        ["Pears", "12", "0.80"],
    ];
    let (left, top) = (72.0f32, 700.0f32);
    let mut c = common::show("F1", 10.0, 72.0, 760.0, "A paragraph before the table.");
    c += "0.5 w ";
    let height = 30.0 * rows.len() as f32;
    for k in 0..=rows.len() {
        let y = top - 30.0 * k as f32;
        c += &format!("{left} {y} m {} {y} l S ", left + 360.0);
    }
    for k in 0..=3 {
        let x = left + 120.0 * k as f32;
        c += &format!("{x} {top} m {x} {} l S ", top - height);
    }
    for (r, row) in rows.iter().enumerate() {
        for (k, text) in row.iter().enumerate() {
            let x = left + 6.0 + 120.0 * k as f32;
            let y = top - 30.0 * r as f32 - 20.0;
            c += &common::show("F1", 10.0, x, y, text);
        }
    }
    c += &common::show("F1", 10.0, 72.0, 520.0, "A paragraph after the table.");
    common::pdf(&[common::Page::text(c)], "")
}

#[test]
fn without_vision_no_targets() {
    let out = read_vision(&scan_page(), None, Limits::default());
    assert!(asset(&out, "page-1").needs_vision);
    assert!(out.targets.is_empty(), "{:#?}", out.targets);
}

#[test]
fn a_scanned_page_is_one_scan_target() {
    let out = read_vision(
        &scan_page(),
        Some(VisionSelection::Needs),
        Limits::default(),
    );
    assert_eq!(
        target_parts(&out),
        [(TargetKind::ScanPage, "page-1".into(), "page-1".into())]
    );
    let t = &out.targets[0];
    assert_eq!(t.page, 1);
    assert_eq!(t.bbox_px, None);
    assert!(t.needs_vision);
    assert_eq!(t.skip, None);
    assert_eq!(t.after, Some(Anchor("p1:m1".into())));
    assert!(t.render.0.starts_with(PNG_SIGNATURE));
    // At 144 dpi.
    assert_eq!(png_size(&t.render.0), (1190, 1684));
    // The render is no blob: without files nothing is written.
    assert!(out.blobs.is_empty());
    assert!(asset(&out, "page-1").sha256.is_empty());
}

#[test]
fn a_text_page_with_a_large_picture_gives_a_crop_target() {
    let out = read_vision(
        &figure_page(),
        Some(VisionSelection::Needs),
        Limits::default(),
    );
    assert_eq!(
        target_parts(&out),
        [(
            TargetKind::Picture,
            "page-1".into(),
            "page-1/picture-1".into()
        )]
    );
    let t = target(&out, "page-1/picture-1");
    assert!(t.needs_vision);
    assert_eq!(t.after, Some(Anchor("p1:m1".into())));
    // The picture's box, 72, 300 to 523, 721 in points, at 144 dpi from the top left corner
    // of the page render.
    let b = t.bbox_px.expect("a box");
    let want = [144u32, (842 - 721) * 2, 523 * 2, (842 - 300) * 2];
    for (got, want) in b.iter().zip(want) {
        assert!(got.abs_diff(want) <= 2, "{b:?} against {want:?}");
    }
    assert_eq!(png_size(&t.render.0), (1190, 1684));
}

#[test]
fn a_page_id_on_a_text_page_reaches_its_tables() {
    let file = ruled_table_page();
    // The page needs no vision: asking for what needs it reaches nothing.
    let needs = read_vision(&file, Some(VisionSelection::Needs), Limits::default());
    assert!(needs.targets.is_empty(), "{:#?}", needs.targets);
    let out = read_vision(
        &file,
        Some(VisionSelection::Ids(vec!["page-1".into()])),
        Limits::default(),
    );
    assert_eq!(
        target_parts(&out),
        [(TargetKind::Table, "page-1".into(), "page-1/table-1".into())]
    );
    let t = target(&out, "page-1/table-1");
    assert!(!t.needs_vision);
    assert_eq!(t.skip, None);
    let table = page(&out, 1)
        .iter()
        .find_map(|b| match b {
            Block::Table { anchor, .. } => anchor.clone(),
            _ => None,
        })
        .expect("a table");
    assert_eq!(t.after, Some(table));
    // The page is rendered although it needs no vision, and the box lies around the grid:
    // 72, 610 to 432, 700 in points.
    assert!(t.render.0.starts_with(PNG_SIGNATURE));
    let b = t.bbox_px.expect("a box");
    assert!(b[0] <= 146 && b[2] >= 862, "{b:?}");
    assert!(
        b[1] <= (842 - 700) * 2 + 2 && b[3] + 2 >= (842 - 610) * 2,
        "{b:?}"
    );
    // Another page's ID reaches nothing here.
    let other = read_vision(
        &file,
        Some(VisionSelection::Ids(vec!["page-2".into()])),
        Limits::default(),
    );
    assert!(other.targets.is_empty(), "{:#?}", other.targets);
}

/// The part ID that `vision_failed` prints for a table reaches its page: the page is rendered
/// and the table is offered, so the ID can be asked for again.
#[test]
fn a_part_id_reaches_its_page() {
    let file = ruled_table_page();
    let out = read_vision(
        &file,
        Some(VisionSelection::Ids(vec!["page-1/table-1".into()])),
        Limits::default(),
    );
    assert_eq!(
        target_parts(&out),
        [(TargetKind::Table, "page-1".into(), "page-1/table-1".into())]
    );
    // A part of another page reaches nothing here, and neither does a look-alike ID.
    for id in ["page-2/table-1", "page-1x/table-1", "page-12/table-1"] {
        let other = read_vision(
            &file,
            Some(VisionSelection::Ids(vec![id.into()])),
            Limits::default(),
        );
        assert!(other.targets.is_empty(), "{id}: {:#?}", other.targets);
    }
}

#[test]
fn a_logo_gets_a_note_and_a_skip() {
    // A small picture in the bottom right corner, on one page only: a logo, no page
    // furniture.
    let file = picture_pages(&[vec![(500.0, 130.0, 60.0, 35.0, 0)]], &[gray(10)]);
    let out = read_vision(&file, Some(VisionSelection::All), Limits::default());
    let a = asset(&out, "page-1-pic-1");
    assert!(!a.needs_vision, "{a:#?}");
    assert_eq!(a.vision_note.as_deref(), Some("logo"));
    let t = target(&out, "page-1-pic-1");
    assert_eq!(t.kind, TargetKind::Picture);
    assert_eq!(t.id, "page-1-pic-1");
    assert!(!t.needs_vision);
    assert_eq!(t.skip.as_deref(), Some("logo"));
    // Its own crop: the box at 144 dpi plus 8 pixels on each side.
    assert_eq!(t.bbox_px, None);
    assert_eq!(png_size(&t.render.0), (136, 86));
    // A logo on every page is page furniture: repeated.
    let out = read_vision(
        &logo_pages([(10, 10); 3]),
        Some(VisionSelection::All),
        Limits::default(),
    );
    assert_eq!(
        asset(&out, "page-1-pic-1").vision_note.as_deref(),
        Some("repeated on 3 pages")
    );
    // A picture that needs vision has no note.
    let out = read(&figure_page());
    assert_eq!(asset(&out, "page-1").vision_note, None);
}

#[test]
fn a_read_code_gets_a_note() {
    let m = modules(Symbology::QrCode, TICKET_URL);
    let content = format!("{INVOICE}q 90 0 0 90 480 40 cm /P0 Do Q\n");
    let file = code_page(&content, &[code_picture(&m, 4, 4)]);
    let out = read_vision(&file, Some(VisionSelection::All), Limits::default());
    let a = asset(&out, "page-1-pic-1");
    assert!(!a.needs_vision, "{a:#?}");
    assert_eq!(a.vision_note.as_deref(), Some("code read"));
    let t = target(&out, "page-1-pic-1");
    assert!(!t.needs_vision);
    assert_eq!(t.skip.as_deref(), Some("code read"));
}

#[test]
fn a_region_kept_as_laid_out_is_a_region_target() {
    let file = common::pdf(&[common::Page::text(unsure_rows(600.0, &UNSURE))], "");
    let out = read_vision(&file, Some(VisionSelection::Needs), Limits::default());
    assert_eq!(
        target_parts(&out),
        [(
            TargetKind::Region,
            "page-1-region-1".into(),
            "page-1-region-1".into()
        )]
    );
    let t = &out.targets[0];
    assert!(t.needs_vision);
    // Its result goes after the region's media block, on the page render at the region's
    // box: the lines from 40 points from the left, 600 points from the bottom.
    assert_eq!(t.after, Some(Anchor("p1:m1".into())));
    assert_eq!(png_size(&t.render.0), (1190, 1684));
    let b = t.bbox_px.expect("a box");
    assert!(b[0].abs_diff(80) <= 2 && b[0] < b[2], "{b:?}");
    assert!(b[1] < b[3] && b[3] <= (842 - 580) * 2, "{b:?}");
    assert!(out.blobs.is_empty());
}

#[test]
fn target_renders_count_against_the_blob_room() {
    // Noise does not pack: twelve scanned pages of it take more than the eighth of the memory
    // limit that kept renders may take.
    let mut state = 12345u32;
    let noise: Vec<u8> = (0..1000 * 1000)
        .map(|_| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (state >> 16) as u8
        })
        .collect();
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let image = b.stream(
        "/Type /XObject /Subtype /Image /Width 1000 /Height 1000 /ColorSpace /DeviceGray \
         /BitsPerComponent 8 /Filter /FlateDecode",
        &deflate(&noise),
    );
    let c = b.stream("", b"q 595 0 0 842 0 0 cm /Im1 Do Q\n");
    let mut kids = String::new();
    for _ in 0..12 {
        let kid = b.add(format!(
            "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] \
             /Resources << /XObject << /Im1 {image} 0 R >> >> /Contents {c} 0 R >>"
        ));
        kids.push_str(&format!("{kid} 0 R "));
    }
    b.set(tree, format!("<< /Type /Pages /Kids [{kids}] /Count 12 >>"));
    b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
    let limits = Limits {
        max_memory_bytes: 128 << 20,
        ..Limits::default()
    };
    let out = read_vision(&b.finish(catalog), Some(VisionSelection::Needs), limits);
    assert!(out.blobs.is_empty());
    let n = out.targets.len();
    assert!(n > 0 && n < 12, "{n}");
    // The pages kept come first, with no gap.
    let pages: Vec<u32> = out.targets.iter().map(|t| t.page).collect();
    assert_eq!(pages, (1..=n as u32).collect::<Vec<_>>());
    let held: usize = out.targets.iter().map(|t| t.render.0.len()).sum();
    assert!(held as u64 <= (128u64 << 20) / 8, "{held}");
    let loss = out
        .document
        .losses
        .iter()
        .find(|l| l.why == LossReason::Limit && l.what.contains("vision"))
        .unwrap_or_else(|| panic!("{:#?}", out.document.losses));
    assert_eq!(loss.location, format!("p{}", n + 1));
    assert!(loss.what.contains("bytes left"), "{loss:?}");
}

#[test]
fn asking_for_targets_leaves_the_document_as_it_is() {
    // Pages rendered only for targets are not read for codes, and nothing is written.
    let m = modules(Symbology::QrCode, TICKET_URL);
    let content = format!("{INVOICE}q 90 0 0 90 480 40 cm /P0 Do Q\n");
    let files = [
        figure_page(),
        scan_page(),
        ruled_table_page(),
        logo_pages([(10, 10); 3]),
        code_page(&content, &[code_picture(&m, 4, 4)]),
        common::pdf(&[common::Page::text(unsure_rows(600.0, &UNSURE))], ""),
    ];
    for file in files {
        let plain = read_vision(&file, None, Limits::default());
        for sel in [
            VisionSelection::Needs,
            VisionSelection::All,
            VisionSelection::Ids(vec!["page-1".into()]),
        ] {
            let out = read_vision(&file, Some(sel.clone()), Limits::default());
            assert_eq!(out.document, plain.document, "{sel:?}");
            assert_eq!(out.completeness, plain.completeness, "{sel:?}");
            assert!(out.blobs.is_empty());
        }
    }
}

#[test]
fn pictures_that_touch_are_one_target_and_apart_two() {
    // Two pictures of 200 by 150 points: side by side they are one figure, apart two.
    let pictures = [gray(10), gray(90)];
    let touching = vec![vec![
        (100.0, 400.0, 200.0, 150.0, 0),
        (300.0, 400.0, 200.0, 150.0, 1),
    ]];
    let out = read_vision(
        &picture_pages(&touching, &pictures),
        Some(VisionSelection::Needs),
        Limits::default(),
    );
    assert_eq!(
        target_parts(&out),
        [(
            TargetKind::Picture,
            "page-1".into(),
            "page-1/picture-1".into()
        )]
    );
    // One box around both: 100, 400 to 500, 550 in points.
    let b = out.targets[0].bbox_px.expect("a box");
    let want = [200u32, (842 - 550) * 2, 1000, (842 - 400) * 2];
    for (got, want) in b.iter().zip(want) {
        assert!(got.abs_diff(want) <= 2, "{b:?} against {want:?}");
    }
    // 100 points apart, far past the gap of a figure (1 % of the page).
    let apart = vec![vec![
        (100.0, 400.0, 200.0, 150.0, 0),
        (100.0, 100.0, 200.0, 150.0, 1),
    ]];
    let out = read_vision(
        &picture_pages(&apart, &pictures),
        Some(VisionSelection::Needs),
        Limits::default(),
    );
    let parts: Vec<String> = out.targets.iter().map(|t| t.part.clone()).collect();
    assert_eq!(parts, ["page-1/picture-1", "page-1/picture-2"]);
    assert!(
        out.targets
            .iter()
            .all(|t| t.needs_vision && t.skip.is_none())
    );
}

#[test]
fn a_page_of_glyphs_without_a_mapping_is_a_scan_target() {
    // Rezzer cannot read the text of a page whose glyphs have no Unicode mapping: a model
    // reads it whole.
    let out = read_vision(
        &corpus("pdfjs-simpletype3font.pdf"),
        Some(VisionSelection::Needs),
        Limits::default(),
    );
    let a = asset(&out, "page-1");
    assert!(
        a.alt
            .as_deref()
            .is_some_and(|t| t.contains("glyphs without a Unicode mapping")),
        "{a:?}"
    );
    assert_eq!(
        target_parts(&out),
        [(TargetKind::ScanPage, "page-1".into(), "page-1".into())]
    );
}

#[test]
fn a_lone_picture_under_the_size_floor_is_a_small_icon() {
    // A large picture makes the page need vision; a second picture far from it is a small
    // icon below 1 cm2 (803.6 square points) and needs vision from it on: 28 by 28 points
    // (784) is under, 29 by 29 (841) over.
    let pictures = [gray(10), gray(90)];
    let targets_with = |side: f32| {
        let draws = vec![vec![
            (100.0, 400.0, 200.0, 150.0, 0),
            (400.0, 300.0, side, side, 1),
        ]];
        read_vision(
            &picture_pages(&draws, &pictures),
            Some(VisionSelection::All),
            Limits::default(),
        )
        .targets
    };
    let under = targets_with(28.0);
    let parts: Vec<&str> = under.iter().map(|t| t.part.as_str()).collect();
    assert_eq!(parts, ["page-1/picture-1", "page-1/picture-2"]);
    assert!(under[0].needs_vision && under[0].skip.is_none());
    assert!(!under[1].needs_vision, "{:?}", under[1]);
    assert_eq!(under[1].skip.as_deref(), Some("small icon"));
    let over = targets_with(29.0);
    assert_eq!(over.len(), 2, "{over:#?}");
    assert!(
        over[1].needs_vision && over[1].skip.is_none(),
        "{:?}",
        over[1]
    );
}
