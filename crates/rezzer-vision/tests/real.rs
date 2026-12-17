// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The whole pipeline with the real engine (`load_engine`) on public files: a scanned page, a
//! chart, a diagram and a table with a text layer, and the peak memory of one read.
//!
//! Built only with the `model-tests` feature, which no CI job and no workspace run turns on.
//! `scripts/vision-model-tests.sh` runs these tests, one at a time (`.config/nextest.toml`), with
//! `PAGEVISION_MODEL_DIR` set to a folder with the four model files. The folder is never written
//! to: each test links the files into a temporary folder and writes the install marker there.
#![cfg(feature = "model-tests")]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use pagevision::model::{ALL_FILES, ModelFiles};
use pagevision::prepare::decode_on_white;
use pagevision::{Fingerprint, PageError, PageResult, Region, Regions, StopHook};
use rezzer_limits::{Budget, Limits};
use rezzer_model::{
    Block, Bytes, Completeness, Confidence, Detection, Document, FormatId, ReadOptions, Reader,
    Registry, Source, VisionSelection, plain_text,
};
use rezzer_pipeline::{Config, Pipeline, Request};
use rezzer_vision::{
    VisionClock, VisionConfig, VisionEngine, VisionError, VisionService, load_engine, model_need,
    write_marker,
};

/// The size of every PNG the engine was asked to read, in calls order. A loader is a plain
/// `fn`, so the log is a static; nextest runs each test in a process of its own.
static CALLS: Mutex<Vec<(u32, u32)>> = Mutex::new(Vec::new());

/// The real engine, logging the size of each picture it reads.
struct Logged {
    inner: Box<dyn VisionEngine>,
}

impl VisionEngine for Logged {
    fn model_id(&self) -> &str {
        self.inner.model_id()
    }

    fn fingerprint(&self) -> Fingerprint {
        self.inner.fingerprint()
    }

    fn regions(&mut self, png: &[u8]) -> Result<Regions, PageError> {
        self.inner.regions(png)
    }

    fn read(
        &mut self,
        png: &[u8],
        regions: &[Region],
        stop: &StopHook,
    ) -> Result<PageResult, PageError> {
        CALLS.lock().unwrap().push(png_size(png));
        self.inner.read(png, regions, stop)
    }
}

fn logged_loader(
    files: &ModelFiles,
    cfg: &VisionConfig,
) -> Result<Box<dyn VisionEngine>, VisionError> {
    Ok(Box::new(Logged {
        inner: load_engine(files, cfg)?,
    }))
}

/// Width and height from the IHDR chunk of a PNG.
fn png_size(png: &[u8]) -> (u32, u32) {
    assert!(
        png.starts_with(b"\x89PNG\r\n\x1a\n") && png.len() >= 24,
        "not a PNG"
    );
    let be = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
    (be(16), be(20))
}

/// A temporary model folder: links to the four files in `PAGEVISION_MODEL_DIR` and an install
/// marker for them, so the service takes the model as verified without hashing 3.6 GB and
/// without a write to the real folder.
fn model_folder() -> tempfile::TempDir {
    let src = std::env::var_os("PAGEVISION_MODEL_DIR")
        .map(PathBuf::from)
        .expect("set PAGEVISION_MODEL_DIR to the folder with the four model files");
    let dir = tempfile::tempdir().unwrap();
    for f in ALL_FILES {
        let from = src.join(f.local);
        assert!(from.is_file(), "{} is missing", from.display());
        link(&from, &dir.path().join(f.local));
    }
    write_marker(dir.path()).unwrap();
    dir
}

#[cfg(unix)]
fn link(from: &Path, to: &Path) {
    std::os::unix::fs::symlink(from, to).unwrap();
}

#[cfg(windows)]
fn link(from: &Path, to: &Path) {
    std::os::windows::fs::symlink_file(from, to).unwrap();
}

/// A pipeline with the PDF reader, no result cache and the real engine. The vision cache is off
/// too (it lives in the cache folder), so every target calls the model.
fn pipeline(models: &Path) -> Pipeline {
    let mut registry = Registry::new();
    registry.register(Box::new(rezzer_read_pdf::PdfReader));
    let config = Config {
        cache: false,
        cache_dir: None,
        ..Config::default()
    };
    let cfg = VisionConfig {
        model_dir: Some(models.to_path_buf()),
        ..VisionConfig::default()
    };
    let service = VisionService::new(Some(logged_loader), cfg, VisionClock::real());
    Pipeline::new(config, registry).with_vision(Arc::new(service))
}

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus")
        .join(name)
}

fn request(vision: Option<VisionSelection>) -> Request {
    Request {
        generated_at: Some("2026-12-04T12:00:00Z".to_string()),
        vision,
        ..Request::default()
    }
}

/// Reads `file` with `vision` and returns the document; the read must not fail.
fn read(file: &Path, vision: Option<VisionSelection>) -> Document {
    let models = model_folder();
    let out = pipeline(models.path()).run_path(file, &request(vision));
    assert_ne!(out.completeness, Completeness::Failed, "{:?}", out.message);
    out.document.unwrap()
}

/// Every block of `body`, nested ones included, in document order.
fn walk(body: &[Block]) -> Vec<&Block> {
    let mut out = Vec::new();
    let mut stack: Vec<&Block> = body.iter().rev().collect();
    while let Some(b) = stack.pop() {
        out.push(b);
        let inner: &[Block] = match b {
            Block::Section { blocks, .. }
            | Block::Quote { blocks, .. }
            | Block::Callout { blocks, .. }
            | Block::ModelRead { blocks, .. } => blocks,
            _ => &[],
        };
        stack.extend(inner.iter().rev());
    }
    out
}

/// The lists of blocks of `body` (the body and every list nested in it).
fn lists(body: &[Block]) -> Vec<&[Block]> {
    let mut out = vec![body];
    for b in walk(body) {
        if let Block::Section { blocks, .. } | Block::Quote { blocks, .. } = b {
            out.push(blocks);
        }
    }
    out
}

/// The model readings that stand right after the block `is` picks, at any depth.
fn readings_after(body: &[Block], is: impl Fn(&Block) -> bool) -> Vec<&Block> {
    let mut out = Vec::new();
    for list in lists(body) {
        if let Some(i) = list.iter().position(&is) {
            out.extend(
                list[i + 1..]
                    .iter()
                    .take_while(|b| matches!(b, Block::ModelRead { .. })),
            );
        }
    }
    out
}

fn is_media(asset: &str) -> impl Fn(&Block) -> bool + '_ {
    move |b| matches!(b, Block::Media { asset: a, .. } if a == asset)
}

/// The text of a block and the blocks in it, for messages and checks.
fn text(b: &Block) -> String {
    walk(std::slice::from_ref(b))
        .into_iter()
        .map(|b| match b {
            Block::Paragraph { inlines, .. } | Block::Heading { inlines, .. } => {
                plain_text(inlines)
            }
            Block::Code { text, .. } => text.clone(),
            Block::Table { rows, .. } => rows
                .iter()
                .flatten()
                .map(|c| plain_text(&c.inlines))
                .collect::<Vec<_>>()
                .join(" | "),
            _ => String::new(),
        })
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Nothing is left unread: every loss is an `uncertain` one, or one about a part the model read.
fn assert_only_uncertain(doc: &Document) {
    let not_read: Vec<_> = doc.losses.iter().filter(|l| l.is_not_read()).collect();
    assert!(not_read.is_empty(), "{not_read:#?}");
}

#[test]
fn a_scan_page_becomes_marked_blocks() {
    let doc = read(
        &corpus("pdf/scan-truman-letter-nara.pdf"),
        Some(VisionSelection::Needs),
    );
    let v = doc.vision.as_ref().expect("a vision run");
    assert_eq!(v.read, ["page-1"], "{:?}", v.failed);
    assert!(v.failed.is_empty(), "{:?}", v.failed);
    // The model's blocks are blocks of page 1, each with its mark.
    let marked: Vec<&Block> = walk(&doc.body)
        .into_iter()
        .filter(|b| match b {
            Block::Paragraph {
                anchor: Some(a), ..
            } => v.marks.iter().any(|m| m.anchor == *a),
            _ => false,
        })
        .collect();
    assert!(!marked.is_empty(), "no marked paragraph: {:#?}", doc.body);
    assert!(
        marked
            .iter()
            .any(|b| text(b).split_whitespace().count() >= 5),
        "{marked:#?}"
    );
    for m in &v.marks {
        assert!(m.anchor.0.starts_with("p1:"), "{}", m.anchor.0);
    }
    assert!(!doc.assets.iter().any(|a| a.needs_vision));
    assert_only_uncertain(&doc);
}

/// The chart file: a USGS fact sheet of 4 pages with a text layer. The chart of figure 5 on
/// page 4, drawn over a photo, is its only picture that needs vision.
const CHART: &str = "pdf/usgs-fs-128-99-long-pond-chart.pdf";
/// The page of the chart.
const CHART_PAGE: &str = "page-4";

/// The pixel size of the render of each vision target of `asset` that `selection` reaches, as
/// the PDF reader gives it with the default limits (those of [`pipeline`]).
fn render_sizes(file: &Path, asset: &str, selection: VisionSelection) -> Vec<(u32, u32)> {
    let bytes = std::fs::read(file).expect("corpus file");
    let src = Source {
        path: None,
        name: "file.pdf".to_string(),
        mime: None,
        size: bytes.len() as u64,
        bytes: Bytes::Owned(Arc::new(bytes)),
        sha256: "00".repeat(32),
        format: FormatId::Pdf,
        detection: Detection {
            confidence: Confidence::Certain,
            evidence: "%PDF-".to_string(),
        },
        modified: None,
        created: None,
        downloaded_from: None,
        file_tags: Vec::new(),
    };
    let opts = ReadOptions {
        vision: Some(selection),
        ..ReadOptions::default()
    };
    let out = rezzer_read_pdf::PdfReader.read(&src, &opts, &Budget::new(Limits::default()));
    out.targets
        .iter()
        .filter(|t| t.id == asset)
        .map(|t| png_size(&t.render.0))
        .collect()
}

#[test]
fn a_chart_is_read_as_a_crop() {
    let doc = read(&corpus(CHART), Some(VisionSelection::Needs));
    let v = doc.vision.as_ref().expect("a vision run");
    assert!(v.failed.is_empty(), "{:?}", v.failed);
    assert_eq!(v.read, [CHART_PAGE]);
    let after = readings_after(&doc.body, is_media(CHART_PAGE));
    assert_eq!(after.len(), 1, "{after:#?}");
    let reading = text(after[0]);
    assert!(!reading.trim().is_empty(), "{after:#?}");
    // Every call read a crop, never the whole page render.
    let calls = CALLS.lock().unwrap().clone();
    assert!(!calls.is_empty());
    let renders = render_sizes(&corpus(CHART), CHART_PAGE, VisionSelection::Needs);
    assert!(!renders.is_empty(), "no target of {CHART_PAGE}");
    let page = renders[0];
    assert!(renders.iter().all(|r| *r == page), "{renders:?}");
    for (w, h) in &calls {
        assert!(
            u64::from(*w) * u64::from(*h) < u64::from(page.0) * u64::from(page.1),
            "a call read {w} x {h}, the page render is {} x {}",
            page.0,
            page.1
        );
    }
    eprintln!("calls: {calls:?}\n{reading}");
}

/// One A4 page with a line of text at the top and `png` (flattened on white) below it, as a
/// deflated RGB image scaled to `width` points.
fn page_with_picture(png: &[u8], line: &str, width: f32) -> Vec<u8> {
    use std::io::Write;
    let (rgb, w, h) = decode_on_white(png).unwrap();
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(&rgb).unwrap();
    let packed = z.finish().unwrap();
    let height = width * h as f32 / w as f32;
    let (x, y) = ((595.0 - width) / 2.0, 760.0 - 20.0 - height);
    let content = format!(
        "BT /F1 14 Tf 72 770 Td ({line}) Tj ET\nq {width:.2} 0 0 {height:.2} {x:.2} {y:.2} cm /P0 Do Q\n"
    );
    let mut objects: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 4 0 R >> /XObject << /P0 5 0 R >> >> /Contents 6 0 R >>".to_vec(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_vec(),
    ];
    let mut image = format!(
        "<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB \
         /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>\nstream\n",
        packed.len()
    )
    .into_bytes();
    image.extend(&packed);
    image.extend(b"\nendstream");
    objects.push(image);
    let mut stream = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
    stream.extend(content.as_bytes());
    stream.extend(b"\nendstream");
    objects.push(stream);

    let mut out = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend(body);
        out.extend(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
    for o in offsets {
        out.extend(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

#[test]
fn a_diagram_comes_back_as_mermaid() {
    let png = std::fs::read(corpus("vision/diag1.png")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("diagram.pdf");
    std::fs::write(
        &file,
        page_with_picture(
            &png,
            "The diagram below shows the parts of the system.",
            400.0,
        ),
    )
    .unwrap();
    let doc = read(&file, Some(VisionSelection::Needs));
    let v = doc.vision.as_ref().expect("a vision run");
    assert!(v.failed.is_empty(), "{:?}", v.failed);
    let readings: Vec<&Block> = walk(&doc.body)
        .into_iter()
        .filter(|b| matches!(b, Block::ModelRead { .. }))
        .collect();
    assert_eq!(readings.len(), 1, "{:#?}", doc.body);
    let mermaid = walk(std::slice::from_ref(readings[0]))
        .into_iter()
        .any(|b| matches!(b, Block::Code { lang: Some(l), .. } if l == "mermaid"));
    assert!(mermaid, "{:#?}", readings[0]);
    // The line of the text layer stays as Rezzer read it.
    assert!(
        walk(&doc.body).into_iter().any(
            |b| matches!(b, Block::Paragraph { .. }) && text(b).contains("parts of the system")
        ),
        "{:#?}",
        doc.body
    );
}

/// Table 1 on page 1 of the chart file (land use, 8 rows of 3 cells, no merged cells) is read
/// from the text layer. The FBI NICS file has no table block to stand beside: its table has more
/// than 15 columns, so Rezzer keeps it as paragraphs and offers no table target.
#[test]
fn a_text_layer_table_gets_a_model_table_beside_it() {
    let file = corpus(CHART);
    let tables = |doc: &Document| -> Vec<Block> {
        // The tables Rezzer read itself: those outside a model reading.
        let mut out = Vec::new();
        for list in lists(&doc.body) {
            out.extend(
                list.iter()
                    .filter(|b| matches!(b, Block::Table { .. }))
                    .cloned(),
            );
        }
        out
    };
    let plain = read(&file, None);
    let doc = read(
        &file,
        Some(VisionSelection::Ids(vec!["page-1".to_string()])),
    );
    let before = tables(&plain);
    assert!(!before.is_empty(), "no text-layer table");
    assert_eq!(tables(&doc), before, "a text-layer table changed");
    let v = doc.vision.as_ref().expect("a vision run");
    // Other targets of the page may fail; the table under test must not.
    assert!(
        !v.failed.iter().any(|f| f.id == "page-1/table-1"),
        "{:?}",
        v.failed
    );
    // A model reading with a table right after a text-layer table.
    let beside = readings_after(&doc.body, |b| matches!(b, Block::Table { .. }));
    assert!(
        beside.iter().any(|r| walk(std::slice::from_ref(*r))
            .into_iter()
            .any(|b| matches!(b, Block::Table { .. }))),
        "{beside:#?}"
    );
}

/// The peak resident memory of this process so far, in bytes.
#[cfg(unix)]
fn peak_rss() -> u64 {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
    // SAFETY: getrusage writes one rusage struct to the pointer, which is valid for it.
    let rc = unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) };
    assert_eq!(rc, 0);
    // SAFETY: getrusage succeeded, so the struct is written.
    let max = unsafe { usage.assume_init() }.ru_maxrss as u64;
    // macOS gives bytes, Linux kibibytes.
    if cfg!(target_os = "macos") {
        max
    } else {
        max * 1024
    }
}

/// One read of the scanned page (the model loads, reads one page and its regions) stays below
/// what the memory check asks for before a load: the four files plus `WORK_ROOM_BYTES`.
#[test]
#[cfg(unix)]
fn peak_memory_fits_the_check() {
    let doc = read(
        &corpus("pdf/scan-truman-letter-nara.pdf"),
        Some(VisionSelection::Needs),
    );
    assert_eq!(doc.vision.as_ref().map(|v| v.read.len()), Some(1));
    let peak = peak_rss();
    let need = model_need();
    eprintln!(
        "peak RSS {peak} bytes ({:.2} GB), the check asks for {need} bytes ({:.2} GB)",
        peak as f64 / 1e9,
        need as f64 / 1e9
    );
    assert!(peak < need, "peak {peak} >= need {need}");
}
