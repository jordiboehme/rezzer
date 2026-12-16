// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Hostile input through the whole pipeline (text, Markdown, CSV, spreadsheet, PDF and HTML
//! readers, no cache): the run ends cleanly, inside its limits, and says what it could not do.
//! The files are made in memory or in a temp dir, or come from
//! `tests/corpus/office/malformed/`; nothing is executed.
#![cfg(all(
    feature = "fmt-text",
    feature = "fmt-markdown",
    feature = "fmt-csv",
    feature = "fmt-xlsx",
    feature = "fmt-ods",
    feature = "fmt-pdf",
    feature = "fmt-html"
))]

use std::alloc::{GlobalAlloc, Layout};
use std::cell::Cell;
use std::time::{Duration, Instant};

use rezzer_model::{Completeness, LossReason, Registry};
use rezzer_pipeline::{Clock, Config, OutputKind, Pipeline, Request, RunResult};

/// Counts the heap of the thread that allocates, so tests that run side by side do not
/// disturb a measurement. The pipeline runs on the calling thread. The memory itself comes
/// from the allocator of the Rezzer binary, so the RSS these tests measure is the RSS it ships
/// with.
struct Counting;

/// Where [`Counting`] takes its memory from.
const INNER: rezzer_limits::Allocator = rezzer_limits::Allocator;

thread_local! {
    static CURRENT: Cell<isize> = const { Cell::new(0) };
    static PEAK: Cell<isize> = const { Cell::new(0) };
}

fn grow(n: usize) {
    let now = CURRENT.with(|c| {
        c.set(c.get() + n as isize);
        c.get()
    });
    PEAK.with(|p| p.set(p.get().max(now)));
}

fn shrink(n: usize) {
    CURRENT.with(|c| c.set(c.get() - n as isize));
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        grow(l.size());
        unsafe { INNER.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        shrink(l.size());
        unsafe { INNER.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        shrink(l.size());
        grow(new);
        unsafe { INNER.realloc(p, l, new) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Runs `f` and returns its result with the peak heap it added on this thread, in bytes.
/// The measure covers the calling thread only: memory that a reader allocates on another
/// thread is not seen. Every reader runs on the calling thread today; only the barcode
/// decoder of the PDF reader has threads of its own (see the hostile PDFs below).
fn peak_heap<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let base = CURRENT.with(Cell::get);
    PEAK.with(|p| p.set(base));
    let out = f();
    let peak = PEAK.with(Cell::get);
    (out, usize::try_from(peak - base).unwrap_or(0))
}

/// A stop for a test whose time limit runs on a step clock: the test asserts its clock
/// readings, and the wall time only catches a hang.
const SAFETY: Duration = Duration::from_secs(60);

/// Whether a run read its step clock no more than half again as often as measured and at least
/// half as often: the count is exact when one thread reads the clock, readings on other threads
/// may move it a little.
fn assert_reads(clock: &Clock, measured: u64) {
    assert_readings(clock.reads(), measured);
}

/// [`assert_reads`] for readings already taken.
fn assert_readings(reads: u64, measured: u64) {
    // At least half the measured readings too: none would mean the read took no time
    // checks on this clock at all, not that it got cheaper.
    assert!(
        (measured / 2..=measured + measured / 2).contains(&reads),
        "{reads} clock readings, measured {measured}"
    );
}

/// A clock that never moves: a read on it cannot reach its time limit, also on a busy
/// machine, and its readings count the time checks of the read, which is a count of the
/// work, the same on every machine. The readings the tests assert were measured once in a
/// debug build with `--no-capture`, each run printing them.
fn still_clock() -> Clock {
    Clock::steps(Duration::ZERO)
}

fn pipeline_with(max_time: Option<Duration>) -> Pipeline {
    let mut registry = Registry::new();
    registry.register(Box::new(rezzer_read_text::TextReader));
    registry.register(Box::new(rezzer_read_markdown::MarkdownReader));
    registry.register(Box::new(rezzer_read_csv::CsvReader));
    registry.register(Box::new(rezzer_read_sheet::SheetReader));
    registry.register(Box::new(rezzer_read_pdf::PdfReader));
    let mut config = Config {
        cache: false,
        ..Config::default()
    };
    if let Some(t) = max_time {
        config.limits.max_time = t;
    }
    Pipeline::new(config, registry)
}

/// The readers of [`pipeline_with`] under `max_time`, measured by `clock`.
fn pipeline_with_clock(max_time: Duration, clock: Clock) -> Pipeline {
    pipeline_with(Some(max_time)).with_clock(clock)
}

fn request() -> Request {
    Request {
        output: OutputKind::Json,
        generated_at: Some("2026-01-01T00:00:00Z".to_string()),
        ..Request::default()
    }
}

/// What the CLI and the server give by default: Markdown pages, no JSON copy of the model.
fn markdown_request() -> Request {
    Request {
        output: OutputKind::Markdown,
        ..request()
    }
}

fn has_loss(result: &RunResult, why: LossReason) -> bool {
    result
        .document
        .as_ref()
        .is_some_and(|d| d.losses.iter().any(|l| l.why == why))
}

/// A cheap deterministic byte stream (xorshift), so the "random" input is the same each run.
fn noise(len: usize) -> Vec<u8> {
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

#[test]
fn deep_markdown_nesting_is_partial() {
    let mut bytes = ">".repeat(100_000).into_bytes();
    bytes.extend_from_slice(b" deep\n");
    let p = pipeline_with(None);
    let result = p.run_bytes("deep.md", bytes, None, &request());
    assert_eq!(result.completeness, Completeness::Partial, "{result:?}");
    assert!(has_loss(&result, LossReason::Limit));
}

#[test]
fn huge_csv_row_respects_time_limit() {
    // A few short rows, then one row with a field of 50 MiB. The analysis asks the time limit
    // every 64 KiB, inside the long row too, so the limit cuts it. READS: measured once with
    // this step, printed below (2026-10-27, macOS, debug); the whole read takes 3,204.
    const STEP: Duration = Duration::from_micros(800);
    const READS: u64 = 1_251;
    let limit = Duration::from_secs(1);
    let clock = Clock::steps(STEP);
    let p = pipeline_with_clock(limit, clock.clone());
    let mut bytes = b"a,b,c\n1,2,3\n4,5,6\n7,8,9\n10,11,".to_vec();
    bytes.extend(std::iter::repeat_n(b'x', 50 * 1024 * 1024));
    bytes.push(b'\n');
    let start = Instant::now();
    let result = p.run_bytes("huge.csv", bytes, None, &request());
    let took = start.elapsed();
    eprintln!(
        "huge_csv_row: {:?}, {} clock readings in {took:?}: {:?} {:?}",
        result.completeness,
        clock.reads(),
        result.document.as_ref().map(|d| d.source.format),
        losses(&result)
    );
    assert!(took < SAFETY, "took {took:?}");
    assert_reads(&clock, READS);
    assert_eq!(result.completeness, Completeness::Partial, "{result:?}");
    assert!(
        losses(&result)
            .iter()
            .any(|l| l.starts_with("Limit") && l.contains("time limit reached during the analysis")),
        "{:?}",
        losses(&result)
    );
}

#[test]
fn huge_text_line_respects_time_limit() {
    // One line of 100 MiB without a break, read by the text reader. It looks for the end of
    // the line with a time check every 64 KiB, so the limit cuts the line. READS: measured
    // once with this step, printed below (2026-10-27, macOS, debug); the whole read takes
    // 1,601.
    const STEP: Duration = Duration::from_micros(800);
    const READS: u64 = 1_251;
    let limit = Duration::from_secs(1);
    let clock = Clock::steps(STEP);
    let p = pipeline_with_clock(limit, clock.clone());
    let mut bytes = vec![b'x'; 100 * 1024 * 1024];
    bytes.push(b'\n');
    let start = Instant::now();
    let result = p.run_bytes("huge.txt", bytes, None, &request());
    let took = start.elapsed();
    eprintln!(
        "huge_text_line: {:?}, {} clock readings in {took:?}: {:?} {:?}",
        result.completeness,
        clock.reads(),
        result.document.as_ref().map(|d| d.source.format),
        losses(&result)
    );
    assert!(took < SAFETY, "took {took:?}");
    assert_reads(&clock, READS);
    assert_eq!(result.completeness, Completeness::Partial, "{result:?}");
    assert_eq!(
        losses(&result),
        ["Limit paragraph 1 rest of the text not read"]
    );
}

#[test]
fn many_csv_rows_stop_at_the_time_limit() {
    use std::io::Write;
    // Short limit and a file that needs far more than that to analyze, so the test also
    // fails on a fast machine when the analysis ignores the limit. The file is written in
    // a stream to a temp dir and read with run_path (memory-mapped).
    // READS: measured once with this step, printed below (2026-10-27, macOS, debug). The
    // whole analysis takes 12,587 readings, so the limit (2,002 readings) cuts it short.
    const STEP: Duration = Duration::from_micros(25);
    const READS: u64 = 2_002;
    let limit = Duration::from_millis(50);
    let clock = Clock::steps(STEP);
    let p = pipeline_with_clock(limit, clock.clone());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rows.csv");
    {
        let mut out = std::io::BufWriter::new(std::fs::File::create(&path).unwrap());
        let mut written = 0usize;
        let mut i = 0u32;
        while written < 100 * 1024 * 1024 {
            let line = format!("{i},v{i}\n");
            out.write_all(line.as_bytes()).unwrap();
            written += line.len();
            i += 1;
        }
        out.flush().unwrap();
    }
    let start = Instant::now();
    let result = p.run_path(&path, &request());
    let took = start.elapsed();
    eprintln!("many_csv_rows: {} clock readings", clock.reads());
    assert!(took < SAFETY, "took {took:?}");
    assert_reads(&clock, READS);
    assert_eq!(result.completeness, Completeness::Partial, "{result:?}");
    assert!(has_loss(&result, LossReason::Limit));
}

#[test]
fn file_over_size_limit_fails_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("big.txt");
    let file = std::fs::File::create(&path).unwrap();
    file.set_len(3 * 1024 * 1024 * 1024).unwrap();
    drop(file);
    let p = pipeline_with(None);
    let result = p.run_path(&path, &request());
    assert_eq!(result.completeness, Completeness::Failed);
    assert!(result.document.is_none());
    let message = result.message.expect("a message");
    assert!(
        message.contains("size") || message.contains("large"),
        "{message}"
    );
}

#[test]
fn binary_garbage_is_unknown_not_failed() {
    let p = pipeline_with(None);
    let result = p.run_bytes("blob.bin", noise(1024 * 1024), None, &request());
    assert_eq!(result.completeness, Completeness::Partial, "{result:?}");
    assert!(has_loss(&result, LossReason::Unsupported));
}

#[test]
fn invalid_utf8_in_markdown_decodes() {
    let p = pipeline_with(None);
    let bytes = b"# Title\n\nbad \xff\xfe\xc3\x28 bytes\n\n- item\n".to_vec();
    let result = p.run_bytes("bad.md", bytes, None, &request());
    assert_ne!(result.completeness, Completeness::Failed, "{result:?}");
    let md = result.markdown_pages.join("");
    assert!(md.contains("Title") && md.contains("item"), "{md}");
}

#[test]
fn nul_and_empty_inputs_do_not_panic() {
    let p = pipeline_with(None);
    for (name, bytes) in [
        ("empty.md", Vec::new()),
        ("nul.txt", vec![0u8; 4096]),
        ("nul.csv", b"a,b\n\0\0,\0\n".to_vec()),
        ("lone.md", b"\xef\xbb\xbf".to_vec()),
    ] {
        let result = p.run_bytes(name, bytes, None, &request());
        assert!(
            result.document.is_some() || result.message.is_some(),
            "{name}"
        );
        if name == "empty.md" || name == "lone.md" {
            assert_ne!(
                result.completeness,
                Completeness::Failed,
                "{name}: {result:?}"
            );
        }
    }
}

/// Writes `unit` repeated `times` times to `name` in a temp dir, in a stream.
fn streamed(dir: &std::path::Path, name: &str, unit: &[u8], times: usize) -> std::path::PathBuf {
    use std::io::Write;
    let path = dir.join(name);
    let mut out = std::io::BufWriter::new(std::fs::File::create(&path).unwrap());
    for _ in 0..times {
        out.write_all(unit).unwrap();
    }
    out.flush().unwrap();
    path
}

fn element_limit_loss(result: &RunResult) -> bool {
    result.document.as_ref().is_some_and(|d| {
        d.losses
            .iter()
            .any(|l| l.why == LossReason::Limit && l.what.starts_with("element limit reached"))
    })
}

#[test]
fn many_markdown_inlines_stop_at_the_element_limit() {
    // 1.2 million emphasized words are 2.4 million inlines, over the default of 2 million.
    let dir = tempfile::tempdir().unwrap();
    let path = streamed(dir.path(), "inlines.md", b"*a* ", 1_200_000);
    let result = pipeline_with(None).run_path(&path, &request());
    assert_eq!(
        result.completeness,
        Completeness::Partial,
        "{:?}",
        result.message
    );
    assert!(element_limit_loss(&result));
}

#[test]
fn many_text_paragraphs_stop_at_the_element_limit() {
    // 1.1 million paragraphs are 2.2 million elements.
    let dir = tempfile::tempdir().unwrap();
    let path = streamed(dir.path(), "paras.txt", b"a\n\n", 1_100_000);
    let result = pipeline_with(None).run_path(&path, &request());
    assert_eq!(
        result.completeness,
        Completeness::Partial,
        "{:?}",
        result.message
    );
    assert!(element_limit_loss(&result));
}

#[test]
fn huge_single_paragraph_is_bounded() {
    // 100 MB without a line break is one paragraph. The file is read from disk (memory
    // mapped), so the heap shows only the copies the pipeline makes.
    const SIZE: usize = 100 * 1000 * 1000;
    let dir = tempfile::tempdir().unwrap();
    let path = streamed(dir.path(), "one.txt", &[b'x'; 1000], SIZE / 1000);

    let (result, peak) = peak_heap(|| pipeline_with(None).run_path(&path, &markdown_request()));
    eprintln!("huge_single_paragraph: peak heap {peak} bytes for {SIZE} bytes of text");
    assert_ne!(result.completeness, Completeness::Failed, "{result:?}");
    assert!(peak < 4 * SIZE, "peak heap {peak} bytes");

    // With a text limit below the input the paragraph is cut and the loss says so.
    let mut config = Config {
        cache: false,
        ..Config::default()
    };
    config.limits.max_text_bytes = (SIZE / 2) as u64;
    let p = Pipeline::new(config, {
        let mut registry = Registry::new();
        registry.register(Box::new(rezzer_read_text::TextReader));
        registry
    });
    let (result, peak) = peak_heap(|| p.run_path(&path, &markdown_request()));
    eprintln!("huge_single_paragraph (limit): peak heap {peak} bytes");
    assert_eq!(result.completeness, Completeness::Partial, "{result:?}");
    assert!(has_loss(&result, LossReason::Limit));
    assert!(peak < 4 * SIZE, "peak heap {peak} bytes");
}

// Hostile spreadsheets. The workbooks are built in memory; the two malformed files are public
// test files of calamine (see tests/corpus/MANIFEST.md).

const MAIN_NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PKG_NS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

/// A zip of these entries, deflated.
fn zip_of(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    use std::io::Write;
    use zip::write::{SimpleFileOptions, ZipWriter};
    let mut w = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, bytes) in entries {
        w.start_file(name.as_str(), opts).unwrap();
        w.write_all(bytes).unwrap();
    }
    w.finish().unwrap().into_inner()
}

/// An XLSX with one worksheet part per entry of `sheets` (name, whole sheet XML).
fn xlsx(sheets: &[(&str, String)]) -> Vec<u8> {
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut overrides = String::new();
    let mut list = String::new();
    let mut rels = String::new();
    for (i, (name, xml)) in sheets.iter().enumerate() {
        let n = i + 1;
        overrides.push_str(&format!(
            "<Override PartName=\"/xl/worksheets/sheet{n}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>"
        ));
        list.push_str(&format!(
            "<sheet name=\"{name}\" sheetId=\"{n}\" r:id=\"rId{n}\"/>"
        ));
        rels.push_str(&format!(
            "<Relationship Id=\"rId{n}\" Type=\"{REL_NS}/worksheet\" Target=\"worksheets/sheet{n}.xml\"/>"
        ));
        entries.push((
            format!("xl/worksheets/sheet{n}.xml"),
            xml.clone().into_bytes(),
        ));
    }
    let mut files = vec![
        (
            "[Content_Types].xml".to_string(),
            format!(
                "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>{overrides}</Types>"
            ),
        ),
        (
            "_rels/.rels".to_string(),
            format!(
                "<Relationships xmlns=\"{PKG_NS}\"><Relationship Id=\"rId1\" Type=\"{REL_NS}/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>"
            ),
        ),
        (
            "xl/workbook.xml".to_string(),
            format!(
                "<workbook xmlns=\"{MAIN_NS}\" xmlns:r=\"{REL_NS}\"><sheets>{list}</sheets></workbook>"
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels".to_string(),
            format!("<Relationships xmlns=\"{PKG_NS}\">{rels}</Relationships>"),
        ),
    ]
    .into_iter()
    .map(|(n, s)| (n, s.into_bytes()))
    .collect::<Vec<_>>();
    files.extend(entries);
    zip_of(&files)
}

/// A worksheet with these rows (and anything before or after `sheetData`).
fn worksheet(before: &str, rows: &str, after: &str) -> String {
    format!(
        "<worksheet xmlns=\"{MAIN_NS}\" xmlns:r=\"{REL_NS}\">{before}<sheetData>{rows}</sheetData>{after}</worksheet>"
    )
}

fn small_worksheet() -> String {
    worksheet(
        "",
        "<row r=\"1\"><c r=\"A1\"><v>7</v></c><c r=\"B1\"><f>A1*2</f><v>14</v></c></row>",
        "",
    )
}

const ODS_MIME: &str = "application/vnd.oasis.opendocument.spreadsheet";

/// An ODS with this content.xml.
fn ods(content: &str) -> Vec<u8> {
    let manifest = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><manifest:manifest xmlns:manifest=\"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0\"><manifest:file-entry manifest:full-path=\"/\" manifest:media-type=\"{ODS_MIME}\"/><manifest:file-entry manifest:full-path=\"content.xml\" manifest:media-type=\"text/xml\"/></manifest:manifest>"
    );
    zip_of(&[
        ("mimetype".to_string(), ODS_MIME.as_bytes().to_vec()),
        ("META-INF/manifest.xml".to_string(), manifest.into_bytes()),
        ("content.xml".to_string(), content.as_bytes().to_vec()),
    ])
}

/// content.xml with the usual namespaces, `prolog` before the root and `body` inside
/// `office:spreadsheet`.
fn ods_content(prolog: &str, body: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>{prolog}<office:document-content xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" xmlns:table=\"urn:oasis:names:tc:opendocument:xmlns:table:1.0\" xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\" office:version=\"1.2\"><office:body><office:spreadsheet>{body}</office:spreadsheet></office:body></office:document-content>"
    )
}

fn sheet_pipeline() -> Pipeline {
    pipeline_with(None)
}

/// Runs `bytes` as `name` on `p` with a [`still_clock`] and returns the result, its peak
/// heap, the readings of the clock and the wall time.
fn measured(p: Pipeline, name: &str, bytes: Vec<u8>) -> (RunResult, usize, u64, Duration) {
    let clock = still_clock();
    let p = p.with_clock(clock.clone());
    let start = Instant::now();
    let (result, peak) = peak_heap(|| p.run_bytes(name, bytes, None, &markdown_request()));
    (result, peak, clock.reads(), start.elapsed())
}

const MB: usize = 1024 * 1024;

fn losses(result: &RunResult) -> Vec<String> {
    result.document.as_ref().map_or_else(Vec::new, |d| {
        d.losses
            .iter()
            .map(|l| format!("{:?} {} {}", l.why, l.location, l.what))
            .collect()
    })
}

/// The heap measure sees the reader's work: a real workbook costs megabytes on this thread.
#[test]
fn heap_measure_sees_the_sheet_reader() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus/office/ex012.PVT_z_factor.xlsm");
    let (result, peak) = peak_heap(|| sheet_pipeline().run_path(&path, &markdown_request()));
    eprintln!("pvt workbook: peak heap {} MB", peak / MB);
    assert_eq!(
        result.completeness,
        Completeness::Complete,
        "{:?}",
        losses(&result)
    );
    assert!(peak > MB, "peak heap {peak} bytes");
}

/// Rows of numbers: varied enough to stay under the 100:1 ratio, big when unpacked.
fn number_rows(rows: u32) -> String {
    let mut out = String::new();
    for r in 1..=rows {
        out.push_str(&format!(
            "<row r=\"{r}\"><c r=\"A{r}\"><v>{}</v></c><c r=\"B{r}\"><v>{}</v></c></row>",
            r.wrapping_mul(2_654_435_761) % 1_000_003,
            r.wrapping_mul(40_503) % 65_521
        ));
    }
    out
}

/// Four sheets, three of them big (20,000 rows of numbers each), and their unpacked size.
fn big_book() -> (Vec<u8>, u64) {
    let big = worksheet("", &number_rows(20_000), "");
    let sheets = [
        ("Small", small_worksheet()),
        ("Big1", big.clone()),
        ("Big2", big.clone()),
        ("Big3", big),
    ];
    let unpacked: usize = sheets.iter().map(|(_, xml)| xml.len()).sum();
    (xlsx(&sheets), unpacked as u64)
}

fn sheet_pipeline_with_unpacked(limit: u64) -> Pipeline {
    let mut config = Config {
        cache: false,
        ..Config::default()
    };
    config.limits.max_unpacked_bytes = limit;
    let mut registry = Registry::new();
    registry.register(Box::new(rezzer_read_sheet::SheetReader));
    Pipeline::new(config, registry)
}

#[test]
fn xlsx_unpacked_limit_counts_each_part_once() {
    // The limit is the real unpacked size of the package plus a little room for its small
    // parts. The readers read some parts more than once; that must not count again.
    let (book, unpacked) = big_book();
    let p = sheet_pipeline_with_unpacked(unpacked + 64 * 1024);
    let (result, peak, _, took) = measured(p, "big.xlsx", book);
    eprintln!(
        "xlsx_unpacked_limit_counts_each_part_once: peak heap {} MB in {took:?}: {:?}",
        peak / MB,
        losses(&result)
    );
    assert_eq!(
        result.completeness,
        Completeness::Complete,
        "{:?}",
        losses(&result)
    );
    let md = result.markdown_pages.join("");
    assert!(md.contains("## Small") && md.contains("## Big3"), "{md}");
    assert!(peak < 512 * MB, "peak heap {peak} bytes");
}

#[test]
fn xlsx_over_unpacked_limit_is_refused() {
    // Every entry fits the ratio, but together the sheets unpack to more than the limit.
    // The package check measures every entry first, so nothing is read and the loss says
    // why.
    let (book, unpacked) = big_book();
    let p = sheet_pipeline_with_unpacked(unpacked - 1);
    let (result, peak, _, took) = measured(p, "bomb.xlsx", book);
    eprintln!(
        "xlsx_over_unpacked_limit_is_refused: peak heap {} MB in {took:?}: {:?}",
        peak / MB,
        losses(&result)
    );
    assert_eq!(
        result.completeness,
        Completeness::Failed,
        "{:?}",
        losses(&result)
    );
    assert!(
        losses(&result)
            .iter()
            .any(|l| l.starts_with("Limit") && l.contains("unpacked")),
        "{:?}",
        losses(&result)
    );
    assert!(peak < 512 * MB, "peak heap {peak} bytes");
}

#[test]
fn xlsx_zip_bomb_is_refused() {
    // One sheet of 64 MB of spaces packs into well under a megabyte: far over the 100:1
    // ratio. The read stops before the sheet is unpacked and says why.
    let mut sheet = format!(
        "<worksheet xmlns=\"{MAIN_NS}\"><sheetData><row r=\"1\"><c r=\"A1\" t=\"inlineStr\"><is><t>BOMB"
    );
    sheet.extend(std::iter::repeat_n(' ', 64 * MB));
    sheet.push_str("</t></is></c></row></sheetData></worksheet>");
    let book = xlsx(&[("Small", small_worksheet()), ("Bomb", sheet)]);
    let (result, peak, reads, took) = measured(sheet_pipeline(), "bomb.xlsx", book);
    eprintln!(
        "xlsx_zip_bomb_is_refused: peak heap {} MB, {reads} clock readings in {took:?}",
        peak / MB
    );
    assert_eq!(
        result.completeness,
        Completeness::Failed,
        "{:?}",
        losses(&result)
    );
    assert!(
        has_loss(&result, LossReason::Limit),
        "{:?}",
        losses(&result)
    );
    assert!(!result.markdown_pages.join("").contains("BOMB"));
    assert!(peak < 512 * MB, "peak heap {peak} bytes");
    // The readings were measured once (2026-10-27): the sheet is never read.
    assert_readings(reads, 0);
    assert!(took < SAFETY, "took {took:?}");
}

#[test]
fn ods_repeat_bomb_is_bounded() {
    // calamine's issue 594: repeat counts that ask for about 3.9 TB of cells.
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus/office/malformed/issue_594_dos.ods");
    // The repeat counts are refused before any time check, so no time limit plays a part:
    // the wall time only catches a hang.
    let p = sheet_pipeline();
    let start = Instant::now();
    let (result, peak) = peak_heap(|| p.run_path(&path, &markdown_request()));
    let took = start.elapsed();
    eprintln!("ods_repeat_bomb: peak heap {} MB in {took:?}", peak / MB);
    assert!(peak < 512 * MB, "peak heap {peak} bytes");
    assert!(took < SAFETY, "took {took:?}");
    assert_eq!(
        result.completeness,
        Completeness::Failed,
        "{:?}",
        losses(&result)
    );
    assert!(
        has_loss(&result, LossReason::Limit),
        "{:?}",
        losses(&result)
    );
}

#[test]
fn sparse_far_cells_do_not_allocate_grid() {
    // A1 and XFD1048576 span 17 billion cells; only the two that exist may cost memory.
    let sheet = worksheet(
        "<dimension ref=\"A1:XFD1048576\"/>",
        "<row r=\"1\"><c r=\"A1\"><v>1</v></c></row><row r=\"1048576\"><c r=\"XFD1048576\"><f>A1*2</f><v>2</v></c></row>",
        "",
    );
    let (result, peak, reads, took) =
        measured(sheet_pipeline(), "sparse.xlsx", xlsx(&[("S", sheet)]));
    eprintln!(
        "sparse_far_cells: peak heap {} MB, {reads} clock readings in {took:?}",
        peak / MB
    );
    assert!(peak < 64 * MB, "peak heap {peak} bytes");
    // The readings were measured once (2026-10-27).
    assert_readings(reads, 16);
    assert!(took < SAFETY, "took {took:?}");
    assert_ne!(
        result.completeness,
        Completeness::Failed,
        "{:?}",
        losses(&result)
    );
    let doc = result.document.as_ref().unwrap();
    // Two regions, one per cell: the empty rows and columns between them part them, and no
    // grid of the used area is built.
    let ranges: Vec<&str> = doc
        .body
        .iter()
        .flat_map(|b| match b {
            rezzer_model::Block::Section { blocks, .. } => blocks.as_slice(),
            _ => &[],
        })
        .filter_map(|b| match b {
            rezzer_model::Block::Table {
                layout: Some(l), ..
            } => Some(l.range.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(ranges, ["A1", "XFD1048576"], "{:?}", losses(&result));
    let far = doc
        .facets
        .formulas
        .iter()
        .find(|f| f.anchor.0 == "S!XFD1048576")
        .expect("the far formula");
    assert_eq!(far.references[0].0, "S!A1");
}

#[test]
fn xlsb_panic_file_is_contained() {
    // calamine's issue 666: a workbook record that once made calamine panic.
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus/office/malformed/issue_666_panic.xlsb");
    let result = sheet_pipeline().run_path(&path, &markdown_request());
    let doc = result.document.as_ref().expect("a document, not an abort");
    assert_eq!(doc.source.format, rezzer_model::FormatId::Xlsb);
    assert_ne!(
        result.completeness,
        Completeness::Failed,
        "{:?}",
        losses(&result)
    );
    assert!(result.markdown_pages.join("").contains("## Sheet1"));
}

#[test]
fn deep_xml_stops_at_depth() {
    // 100,000 nested elements after the cells, in an XLSX sheet and in ODS content. Each
    // element has its own name, so the part stays under the 100:1 ratio and is parsed.
    let names: Vec<String> = (0..100_000u32)
        .map(|i| format!("x:e{}", i.wrapping_mul(2_654_435_761)))
        .collect();
    let mut deep = String::from("<x:e xmlns:x=\"urn:deep\">");
    names.iter().for_each(|n| deep.push_str(&format!("<{n}>")));
    names
        .iter()
        .rev()
        .for_each(|n| deep.push_str(&format!("</{n}>")));
    deep.push_str("</x:e>");
    let sheet = worksheet(
        "",
        "<row r=\"1\"><c r=\"A1\"><v>5</v></c></row>",
        &format!("<extLst><ext uri=\"urn:deep\">{deep}</ext></extLst>"),
    );
    let (result, peak, reads, took) =
        measured(sheet_pipeline(), "deep.xlsx", xlsx(&[("S", sheet)]));
    eprintln!(
        "deep_xml (xlsx): {:?}, peak heap {} MB, {reads} clock readings in {took:?}: {:?}",
        result.completeness,
        peak / MB,
        losses(&result)
    );
    assert!(peak < 512 * MB, "peak heap {peak} bytes");
    // The readings of both reads were measured once (2026-10-27).
    assert_readings(reads, 13);
    assert!(took < SAFETY, "took {took:?}");
    assert_eq!(
        result.completeness,
        Completeness::Partial,
        "{:?}",
        losses(&result)
    );
    assert!(depth_loss(&result), "{:?}", losses(&result));
    // The cells before the deep part are read.
    assert!(result.markdown_pages.join("").contains("| 5 |"));

    // In ODF content namespaces are declared on the root only: nested spans in a cell.
    let mut spans = String::new();
    (0..100_000u32).for_each(|i| {
        spans.push_str(&format!(
            "<text:span text:style-name=\"T{}\">",
            i.wrapping_mul(2_654_435_761)
        ))
    });
    spans.push_str(&"</text:span>".repeat(100_000));
    let body = format!(
        "<table:table table:name=\"S\"><table:table-row><table:table-cell office:value-type=\"float\" office:value=\"5\"><text:p>5</text:p></table:table-cell><table:table-cell office:value-type=\"string\"><text:p>{spans}</text:p></table:table-cell></table:table-row></table:table>"
    );
    let (result, peak, reads, took) =
        measured(sheet_pipeline(), "deep.ods", ods(&ods_content("", &body)));
    eprintln!(
        "deep_xml (ods): {:?}, peak heap {} MB, {reads} clock readings in {took:?}: {:?}",
        result.completeness,
        peak / MB,
        losses(&result)
    );
    assert!(peak < 512 * MB, "peak heap {peak} bytes");
    assert_readings(reads, 0);
    assert!(took < SAFETY, "took {took:?}");
    // ODS content is checked as a whole before any parser reads it: too deep, it is
    // refused, and the loss names the depth limit as the reason.
    assert_eq!(
        result.completeness,
        Completeness::Failed,
        "{:?}",
        losses(&result)
    );
    assert!(depth_loss(&result), "{:?}", losses(&result));
    assert!(
        !losses(&result).iter().any(|l| l.contains("read two ways")),
        "{:?}",
        losses(&result)
    );
}

fn depth_loss(result: &RunResult) -> bool {
    result.document.as_ref().is_some_and(|d| {
        d.losses
            .iter()
            .any(|l| l.why == LossReason::Limit && l.what.contains("nesting deeper than 256"))
    })
}

/// The classic entity bomb: ten levels of ten references, a billion `lol`s when expanded.
fn laughs() -> String {
    let mut dtd = String::from("<!DOCTYPE lolz [<!ENTITY lol \"lol\">");
    for i in 1..=9 {
        let prev = if i == 1 {
            "lol".to_string()
        } else {
            format!("lol{}", i - 1)
        };
        dtd.push_str(&format!(
            "<!ENTITY lol{i} \"{}\">",
            format!("&{prev};").repeat(10)
        ));
    }
    dtd.push_str("]>");
    dtd
}

#[test]
fn billion_laughs_is_refused() {
    let sheet = format!(
        "<?xml version=\"1.0\"?>{}{}",
        laughs(),
        worksheet(
            "",
            "<row r=\"1\"><c r=\"A1\" t=\"inlineStr\"><is><t>&lol9;</t></is></c></row>",
            ""
        )
    );
    let (result, peak, reads, took) =
        measured(sheet_pipeline(), "laughs.xlsx", xlsx(&[("S", sheet)]));
    eprintln!(
        "billion_laughs (xlsx): {:?}, peak heap {} MB, {reads} clock readings in {took:?}: {:?}",
        result.completeness,
        peak / MB,
        losses(&result)
    );
    assert!(peak < 512 * MB, "peak heap {peak} bytes");
    // The readings of both reads were measured once (2026-10-27).
    assert_readings(reads, 10);
    assert!(took < SAFETY, "took {took:?}");
    assert_ne!(
        result.completeness,
        Completeness::Complete,
        "{:?}",
        losses(&result)
    );
    assert!(
        losses(&result).iter().any(|l| l.contains("DOCTYPE")),
        "{:?}",
        losses(&result)
    );
    assert!(!result.markdown_pages.join("").contains("lollol"));

    let content = ods_content(
        &laughs(),
        "<table:table table:name=\"S\"><table:table-row><table:table-cell office:value-type=\"string\"><text:p>&lol9;</text:p></table:table-cell></table:table-row></table:table>",
    );
    let (result, peak, reads, took) = measured(sheet_pipeline(), "laughs.ods", ods(&content));
    eprintln!(
        "billion_laughs (ods): {:?}, peak heap {} MB, {reads} clock readings in {took:?}: {:?}",
        result.completeness,
        peak / MB,
        losses(&result)
    );
    assert!(peak < 512 * MB, "peak heap {peak} bytes");
    assert_readings(reads, 0);
    assert!(took < SAFETY, "took {took:?}");
    assert_ne!(
        result.completeness,
        Completeness::Complete,
        "{:?}",
        losses(&result)
    );
    assert!(
        losses(&result).iter().any(|l| l.contains("DOCTYPE")),
        "{:?}",
        losses(&result)
    );
    assert!(!result.markdown_pages.join("").contains("lollol"));
}

#[test]
fn ods_content_cut_at_a_limit_names_that_limit() {
    // Two sheets of 20 rows; the element limit stops the ODF part reader inside the first
    // one. The read is refused, and the reason is the limit, not a sheet name mismatch.
    let mut body = String::new();
    for s in ["A", "B"] {
        body.push_str(&format!("<table:table table:name=\"{s}\">"));
        for _ in 0..20 {
            body.push_str("<table:table-row><table:table-cell office:value-type=\"float\" office:value=\"5\"><text:p>5</text:p></table:table-cell></table:table-row>");
        }
        body.push_str("</table:table>");
    }
    let mut config = Config {
        cache: false,
        ..Config::default()
    };
    config.limits.max_elements = 40;
    let mut registry = Registry::new();
    registry.register(Box::new(rezzer_read_sheet::SheetReader));
    let p = Pipeline::new(config, registry);
    let result = p.run_bytes(
        "cut.ods",
        ods(&ods_content("", &body)),
        None,
        &markdown_request(),
    );
    assert_eq!(
        result.completeness,
        Completeness::Failed,
        "{:?}",
        losses(&result)
    );
    assert!(
        losses(&result)
            .iter()
            .any(|l| l.starts_with("Limit document") && l.contains("more than 40 items")),
        "{:?}",
        losses(&result)
    );
    assert!(
        !losses(&result).iter().any(|l| l.contains("read two ways")),
        "{:?}",
        losses(&result)
    );
}

// Hostile sheet layouts: many merges, many tiny regions, one merge over the whole sheet. The
// layout works on the sparse cells and on merge intervals, never on a grid of the used area.
// Work is bounded by the counted steps of layout work on the calling thread (every sheet
// reader runs on it), so neither a slow nor a busy machine fails the test; memory by the heap
// peak of that thread, with the RSS of the process as a loose guard.

/// Checks the layout work of a read: at most the `measured` steps of layout work
/// ([`sheetlayout::work_steps`], counted in debug builds) with half of them again as margin,
/// and the wall time under [`SAFETY`]. Each `measured` was taken once (2026-10-27, debug
/// build, `--no-capture`); the count is the same on every machine, so neither a slow nor a
/// busy machine fails the test, and a growth past the margin is a change in the work.
fn assert_layout_work(what: &str, steps: Option<u64>, measured: u64, took: Duration) {
    eprintln!(
        "{what}: {steps:?} layout steps (bound {})",
        measured + measured / 2
    );
    if cfg!(debug_assertions) {
        assert!(
            steps.is_some_and(|n| (measured / 2..=measured + measured / 2).contains(&n)),
            "{what}: {steps:?} layout steps, measured {measured}"
        );
    } else {
        assert_eq!(steps, None);
    }
    assert!(took < SAFETY, "{what}: took {took:?}");
}

/// Runs `input` (the bytes, or the path of a file) as `name` and returns the result, its peak
/// heap, the steps of layout work it did ([`sheetlayout::work_steps`], `None` in a release
/// build) and its wall time. The read runs on this thread, so the count is its own.
fn layout_run(
    name: &str,
    input: Result<Vec<u8>, std::path::PathBuf>,
) -> (RunResult, usize, Option<u64>, Duration) {
    let p = sheet_pipeline();
    let before = sheetlayout::work_steps();
    let start = Instant::now();
    let (result, peak) = peak_heap(|| match input {
        Ok(bytes) => p.run_bytes(name, bytes, None, &markdown_request()),
        Err(path) => p.run_path(&path, &markdown_request()),
    });
    let took = start.elapsed();
    let steps = before.zip(sheetlayout::work_steps()).map(|(b, a)| a - b);
    (result, peak, steps, took)
}

/// The layouts of every table block in the document, in body order.
fn layouts(result: &RunResult) -> Vec<&rezzer_model::TableLayout> {
    result
        .document
        .as_ref()
        .map(|d| d.body.as_slice())
        .unwrap_or(&[])
        .iter()
        .flat_map(|b| match b {
            rezzer_model::Block::Section { blocks, .. } => blocks.as_slice(),
            _ => &[],
        })
        .filter_map(|b| match b {
            rezzer_model::Block::Table {
                layout: Some(l), ..
            } => Some(l.as_ref()),
            _ => None,
        })
        .collect()
}

/// Column letters of a 0-based column: 0 is A, 26 is AA.
fn column_letters(mut col: u32) -> String {
    let mut out = Vec::new();
    loop {
        out.push(b'A' + (col % 26) as u8);
        if col < 26 {
            break;
        }
        col = col / 26 - 1;
    }
    out.reverse();
    String::from_utf8(out).unwrap()
}

#[test]
fn many_merges_without_values_is_bounded() {
    // POI's bug 57893: 50,000 two-cell merges over empty styled cells and no value at all.
    // The merges are occupied areas for the layout; they cost by their count, not their area.
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus/office/malformed/57893-many-merges.xlsx");
    let (result, peak, steps, took) = layout_run("57893-many-merges.xlsx", Err(path));
    eprintln!(
        "many_merges: peak heap {} MB in {took:?}: {:?}",
        peak / MB,
        losses(&result)
    );
    assert!(
        matches!(
            result.completeness,
            Completeness::Complete | Completeness::Partial
        ),
        "{:?}",
        losses(&result)
    );
    assert_layout_work("many_merges", steps, 249_997, took);
    assert!(peak < 512 * MB, "peak heap {peak} bytes");
    assert!(result.markdown_pages.join("").contains("## Sheet1"));
    assert_rss_bounded("many_merges_without_values_is_bounded");
}

#[test]
fn checkerboard_sheet_hits_region_limit() {
    // 40,000 single cells, one wherever row plus column is even: no row or column is empty,
    // every cell touches the next only at a corner, so each would be a region of its own.
    // Past 10,000 regions the rest of the sheet stays one grid with a Limit loss.
    let (rows, cols) = (400u32, 200u32);
    let mut xml = String::new();
    for r in 0..rows {
        xml.push_str(&format!("<row r=\"{}\">", r + 1));
        for c in (r % 2..cols).step_by(2) {
            xml.push_str(&format!(
                "<c r=\"{}{}\"><v>{}</v></c>",
                column_letters(c),
                r + 1,
                (r * cols + c) % 97
            ));
        }
        xml.push_str("</row>");
    }
    let book = xlsx(&[("Board", worksheet("", &xml, ""))]);
    let (result, peak, steps, took) = layout_run("board.xlsx", Ok(book));
    let regions = layouts(&result);
    eprintln!(
        "checkerboard: {} regions, peak heap {} MB in {took:?}: {:?}",
        regions.len(),
        peak / MB,
        losses(&result)
    );
    assert_ne!(
        result.completeness,
        Completeness::Failed,
        "{:?}",
        losses(&result)
    );
    assert_layout_work("checkerboard", steps, 2_507_203, took);
    assert!(peak < 512 * MB, "peak heap {peak} bytes");
    assert!(
        losses(&result)
            .iter()
            .any(|l| l.starts_with("Limit") && l.contains("region limit")),
        "{:?}",
        losses(&result)
    );
    let grids: Vec<_> = regions
        .iter()
        .filter(|l| l.kind == rezzer_model::LayoutKind::Grid)
        .collect();
    assert_eq!(grids.len(), 1, "{:?}", losses(&result));
    // The rest grid holds the cells past the limit: it ends at the last row of the board.
    assert!(
        grids[0].range.ends_with(&rows.to_string()),
        "{}",
        grids[0].range
    );
}

#[test]
fn one_huge_merge_is_bounded() {
    // One merge over the whole sheet, A1:XFD1048576, with a value at its anchor and one
    // under it. The merge is one interval per axis; no cell of its 17 billion is made.
    let sheet = worksheet(
        "<dimension ref=\"A1:XFD1048576\"/>",
        "<row r=\"1\"><c r=\"A1\" t=\"inlineStr\"><is><t>Anchor</t></is></c></row><row r=\"3\"><c r=\"C3\"><v>42</v></c></row>",
        "<mergeCells count=\"1\"><mergeCell ref=\"A1:XFD1048576\"/></mergeCells>",
    );
    let (result, peak, steps, took) = layout_run("merge.xlsx", Ok(xlsx(&[("M", sheet)])));
    eprintln!(
        "one_huge_merge: peak heap {} MB in {took:?}: {:?}",
        peak / MB,
        losses(&result)
    );
    assert_ne!(
        result.completeness,
        Completeness::Failed,
        "{:?}",
        losses(&result)
    );
    assert_layout_work("one_huge_merge", steps, 11, took);
    assert!(peak < 64 * MB, "peak heap {peak} bytes");
    let md = result.markdown_pages.join("");
    assert!(md.contains("Anchor"), "{md}");
    // The value under the merge is not shown, and the output says so.
    assert!(
        losses(&result)
            .iter()
            .any(|l| l.contains("M!C3") && l.contains("under the merged area A1:XFD1048576")),
        "{:?}",
        losses(&result)
    );
}

// Hostile PDFs. The files are written by hand (a classic cross-reference table, or a
// cross-reference stream where an object stream needs one). The PDF reader runs on the calling
// thread, but its barcode decoder runs on threads of its own, so memory is measured as the
// maximum resident set size of the process, not as the heap of the calling thread. The
// decoder threads never read the budget clock: only the calling thread does.

/// Maximum resident set size of the process. It is the figure of one test only under
/// nextest, which runs every test in its own process; under `cargo test` it covers every
/// test that ran before in the same process.
#[cfg(unix)]
fn max_rss_bytes() -> u64 {
    // SAFETY: getrusage fills the struct we pass.
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut ru) };
    let v = ru.ru_maxrss as u64;
    if cfg!(target_os = "macos") {
        v
    } else {
        v * 1024
    }
}

/// No `getrusage` here. Never reached: [`own_process`] stops every RSS check first, so the
/// hostile PDF tests still run and check their result and time, and only the memory bound is
/// not checked.
#[cfg(not(unix))]
fn max_rss_bytes() -> u64 {
    0
}

/// The bound every hostile PDF test holds.
const RSS_BOUND: u64 = 512 * MB as u64;

/// Whether the test runs under nextest, which runs every test in its own process. Only then
/// is the process's maximum RSS the figure of one test; under `cargo test` the RSS checks are
/// skipped (and say so) rather than fail on the tests that ran before. Without `getrusage`
/// (Windows) the RSS is not measured, and the checks say that instead.
fn own_process(test: &str) -> bool {
    if cfg!(not(unix)) {
        eprintln!("{test}: RSS not measured on this OS");
        return false;
    }
    let own = std::env::var_os("NEXTEST").is_some();
    if !own {
        eprintln!("{test}: RSS not checked, the test needs nextest (one process per test)");
    }
    own
}

fn assert_rss_bounded(test: &str) {
    if !own_process(test) {
        return;
    }
    let rss = max_rss_bytes();
    eprintln!("{test}: max RSS {} MiB", rss >> 20);
    assert!(rss < RSS_BOUND, "{test}: max RSS {} MiB", rss >> 20);
}

/// A PDF being written: object `n` is `objects[n - 1]`.
#[derive(Default)]
struct PdfFile {
    objects: Vec<Vec<u8>>,
}

impl PdfFile {
    fn reserve(&mut self) -> u32 {
        self.objects.push(Vec::new());
        self.objects.len() as u32
    }

    fn set(&mut self, n: u32, body: impl Into<Vec<u8>>) {
        self.objects[n as usize - 1] = body.into();
    }

    fn add(&mut self, body: impl Into<Vec<u8>>) -> u32 {
        let n = self.reserve();
        self.set(n, body);
        n
    }

    fn stream(&mut self, dict: &str, data: &[u8]) -> u32 {
        let mut body = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
        body.extend(data);
        body.extend(b"\nendstream");
        self.add(body)
    }

    /// The file with a classic cross-reference table.
    fn finish(self, root: u32) -> Vec<u8> {
        let mut out = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec();
        let mut offsets = Vec::new();
        for (i, body) in self.objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend(format!("{} 0 obj\n", i + 1).as_bytes());
            out.extend(body);
            out.extend(b"\nendobj\n");
        }
        let xref = out.len();
        out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).as_bytes());
        for o in offsets {
            out.extend(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend(
            format!(
                "trailer\n<< /Size {} /Root {root} 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                self.objects.len() + 1
            )
            .as_bytes(),
        );
        out
    }
}

/// A one-page A4 file: Helvetica as `/F1`, `content` as the page's content stream (already
/// packed when `dict` names a filter), `catalog_extra` in the catalog and `build` adding
/// objects and returning more entries for the page's resources.
fn pdf_page(
    content: &[u8],
    dict: &str,
    catalog_extra: &str,
    build: impl FnOnce(&mut PdfFile) -> String,
) -> Vec<u8> {
    let mut b = PdfFile::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let resources = build(&mut b);
    let c = b.stream(dict, content);
    let page = b.add(format!(
        "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] \
         /Resources << /Font << /F1 {font} 0 R >> {resources} >> /Contents {c} 0 R >>"
    ));
    b.set(
        tree,
        format!("<< /Type /Pages /Kids [{page} 0 R] /Count 1 >>"),
    );
    b.set(
        catalog,
        format!("<< /Type /Catalog /Pages {tree} 0 R {catalog_extra} >>"),
    );
    b.finish(catalog)
}

const HELLO: &[u8] = b"BT /F1 12 Tf 72 720 Td (Before the bomb.) Tj ET";

/// `n` bytes of `fill`, packed with zlib in chunks, so building the file never holds them.
fn packed_fill(fill: u8, n: usize) -> Vec<u8> {
    use std::io::Write;
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    let chunk = vec![fill; MB];
    let mut left = n;
    while left > 0 {
        let k = left.min(MB);
        z.write_all(&chunk[..k]).unwrap();
        left -= k;
    }
    z.finish().unwrap()
}

/// Runs a PDF through the pipeline (default limits unless `max_time`) and returns the result
/// and its time.
/// Reads `bytes` as a PDF with a [`still_clock`] and returns the result, the readings of the
/// clock and the wall time.
fn read_pdf(bytes: Vec<u8>, request: &Request) -> (RunResult, u64, Duration) {
    let clock = still_clock();
    let p = pipeline_with(None).with_clock(clock.clone());
    let start = Instant::now();
    let result = p.run_bytes("hostile.pdf", bytes, None, request);
    (result, clock.reads(), start.elapsed())
}

#[test]
fn objstm_bomb_is_bounded() {
    // An object stream of about 1 MB that inflates to 1 GiB. Object 6 lives in it and the
    // catalog points to it, so a reader that trusts the file must unpack the stream. The file
    // uses a cross-reference stream (type 2 entries name the object stream).
    let packed = packed_fill(0, 1 << 30);
    assert!(packed.len() < 2 * MB, "{}", packed.len());
    let content = HELLO;
    let mut objects: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R /Bomb 6 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] \
          /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> \
          /Contents 4 0 R >>"
            .to_vec(),
    ];
    let mut c = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
    c.extend(content);
    c.extend(b"\nendstream");
    objects.push(c);
    let mut objstm = format!(
        "<< /Type /ObjStm /N 1 /First 4 /Filter /FlateDecode /Length {} >>\nstream\n",
        packed.len()
    )
    .into_bytes();
    objstm.extend(&packed);
    objstm.extend(b"\nendstream");
    objects.push(objstm);
    drop(packed);
    let mut out = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend(body);
        out.extend(b"\nendobj\n");
    }
    // Object 7 is the cross-reference stream: entries 0 to 7, 1 + 4 + 2 bytes each.
    let xref_at = out.len();
    let mut rows = vec![0u8, 0, 0, 0, 0, 0xff, 0xff];
    for o in &offsets {
        rows.push(1);
        rows.extend((*o as u32).to_be_bytes());
        rows.extend([0, 0]);
    }
    rows.extend([2, 0, 0, 0, 5, 0, 0]);
    rows.push(1);
    rows.extend((xref_at as u32).to_be_bytes());
    rows.extend([0, 0]);
    out.extend(
        format!(
            "7 0 obj\n<< /Type /XRef /Size 8 /W [1 4 2] /Root 1 0 R /Length {} >>\nstream\n",
            rows.len()
        )
        .as_bytes(),
    );
    out.extend(&rows);
    out.extend(format!("\nendstream\nendobj\nstartxref\n{xref_at}\n%%EOF\n").as_bytes());

    let (result, reads, took) = read_pdf(out, &markdown_request());
    eprintln!(
        "objstm_bomb: {:?}, {reads} clock readings in {took:?}: {:?}",
        result.completeness,
        losses(&result)
    );
    // An object stream belongs to the file's structure: the whole file is refused.
    assert_eq!(
        result.completeness,
        Completeness::Failed,
        "{:?}",
        losses(&result)
    );
    assert!(
        losses(&result).iter().any(|l| l.starts_with("Limit")
            && l.contains("an object stream or cross-reference stream unpacks to more than")),
        "{:?}",
        losses(&result)
    );
    // The readings were measured once (2026-10-27). They come from the PDF reader: measure
    // them again when the PDF reader changes.
    assert_readings(reads, 68);
    assert!(took < SAFETY, "took {took:?}");
    assert_rss_bounded("objstm_bomb_is_bounded");
}

#[test]
fn content_stream_bomb_is_bounded() {
    // A page whose content stream of about 1 MB inflates to 1 GiB of spaces; a second page is
    // plain. The bomb page is refused, the plain page is read.
    let packed = packed_fill(b' ', 1 << 30);
    let mut b = PdfFile::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let bomb = b.stream("/Filter /FlateDecode", &packed);
    drop(packed);
    let plain = b.stream("", b"BT /F1 12 Tf 72 720 Td (The plain page.) Tj ET");
    let mut kids = String::new();
    for c in [bomb, plain] {
        let page = b.add(format!(
            "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] \
             /Resources << /Font << /F1 {font} 0 R >> >> /Contents {c} 0 R >>"
        ));
        kids.push_str(&format!("{page} 0 R "));
    }
    b.set(tree, format!("<< /Type /Pages /Kids [{kids}] /Count 2 >>"));
    b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
    let (result, reads, took) = read_pdf(b.finish(catalog), &markdown_request());
    eprintln!(
        "content_stream_bomb: {:?}, {reads} clock readings in {took:?}: {:?}",
        result.completeness,
        losses(&result)
    );
    assert_eq!(
        result.completeness,
        Completeness::Partial,
        "{:?}",
        losses(&result)
    );
    assert!(
        losses(&result)
            .iter()
            .any(|l| l.starts_with("Limit p1 the page is not read")
                && l.contains("unpacks to more than 100 times its size")),
        "{:?}",
        losses(&result)
    );
    assert!(result.markdown_pages.join("").contains("The plain page."));
    // The readings were measured once (2026-10-27). They come from the PDF reader: measure
    // them again when the PDF reader changes.
    assert_readings(reads, 122);
    assert!(took < SAFETY, "took {took:?}");
    assert_rss_bounded("content_stream_bomb_is_bounded");
}

#[test]
fn page_tree_cycle_is_partial() {
    // The page tree lists itself as its own kid.
    let mut b = PdfFile::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let c = b.stream("", b"BT /F1 12 Tf 72 720 Td (In the loop.) Tj ET");
    let page = b.add(format!(
        "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] \
         /Resources << /Font << /F1 {font} 0 R >> >> /Contents {c} 0 R >>"
    ));
    b.set(
        tree,
        format!("<< /Type /Pages /Kids [{page} 0 R {tree} 0 R] /Count 2 >>"),
    );
    b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
    let (result, reads, took) = read_pdf(b.finish(catalog), &markdown_request());
    eprintln!(
        "page_tree_cycle: {:?}, {reads} clock readings in {took:?}: {:?}",
        result.completeness,
        losses(&result)
    );
    assert_eq!(
        result.completeness,
        Completeness::Partial,
        "{:?}",
        losses(&result)
    );
    assert!(
        losses(&result)
            .iter()
            .any(|l| l.starts_with("Damaged") && l.contains("cycle")),
        "{:?}",
        losses(&result)
    );
    // Other parsers could number the pages of such a tree differently, so no page text is
    // read, and the output says so.
    assert!(
        losses(&result)
            .iter()
            .any(|l| l.contains("text not read on any page")),
        "{:?}",
        losses(&result)
    );
    // The readings were measured once (2026-10-27). They come from the PDF reader: measure
    // them again when the PDF reader changes.
    assert_readings(reads, 13);
    assert!(took < SAFETY, "took {took:?}");
    assert_rss_bounded("page_tree_cycle_is_partial");
}

/// Writes a file of `pages` pages to `path`, built in memory and dropped before the read so
/// that its bytes are not part of the measure. With `own`, every page has its own resources,
/// media box and content stream of one line (`Page N`); else the pages inherit their
/// resources and media box and share one content stream of 40 lines (`Line K of a page`).
fn many_pages(path: &std::path::Path, pages: usize, own: bool) {
    use std::io::Write;
    let mut b = PdfFile::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let mut text = String::from("BT /F1 10 Tf 72 780 Td 14 TL ");
    for line in 0..40 {
        text.push_str(&format!(
            "(Line {line} of a page that is shown again and again.) ' "
        ));
    }
    text.push_str("ET");
    let shared = b.stream("", text.as_bytes());
    let mut kids = String::with_capacity(pages * 10);
    for i in 0..pages {
        let page = if own {
            let c = b.stream(
                "",
                format!("BT /F1 12 Tf 72 720 Td (Page {i}) Tj ET").as_bytes(),
            );
            b.add(format!(
                "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] \
                 /Resources << /Font << /F1 {font} 0 R >> >> /Contents {c} 0 R >>"
            ))
        } else {
            b.add(format!(
                "<< /Type /Page /Parent {tree} 0 R /Contents {shared} 0 R >>"
            ))
        };
        kids.push_str(&format!("{page} 0 R "));
    }
    b.set(
        tree,
        format!(
            "<< /Type /Pages /MediaBox [0 0 595 842] /Resources << /Font << /F1 {font} 0 R >> >> \
             /Kids [{kids}] /Count {pages} >>"
        ),
    );
    b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
    let mut out = std::fs::File::create(path).unwrap();
    out.write_all(&b.finish(catalog)).unwrap();
}

/// A pipeline with the PDF reader only, under `memory` bytes of memory and `time`.
fn pdf_pipeline(memory: u64, time: Duration) -> Pipeline {
    let mut config = Config {
        cache: false,
        ..Config::default()
    };
    config.limits.max_memory_bytes = memory;
    config.limits.max_time = time;
    let mut registry = Registry::new();
    registry.register(Box::new(rezzer_read_pdf::PdfReader));
    Pipeline::new(config, registry)
}

/// The peak RSS of the test stays under the memory limit the read was given.
fn assert_rss_under(test: &str, limit: u64) {
    if !own_process(test) {
        return;
    }
    let rss = max_rss_bytes();
    eprintln!(
        "{test}: max RSS {} MiB, limit {} MiB",
        rss >> 20,
        limit >> 20
    );
    assert!(rss < limit, "{test}: max RSS {} MiB", rss >> 20);
}

/// The pages of a page section with text besides its marker.
fn pages_with_text(result: &RunResult) -> usize {
    result.document.as_ref().map_or(0, |d| {
        d.body
            .iter()
            .filter(
                |b| matches!(b, rezzer_model::Block::Section { blocks, .. } if blocks.len() > 1),
            )
            .count()
    })
}

#[test]
fn hundred_thousand_pages_stop_in_time() {
    // 100,000 pages that share one content stream of 40 lines, far more than 2 s of work, at
    // the default memory limit. The pages read before the stop keep their text, and one loss
    // names the first page without it.
    const PAGES: usize = 100_000;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pages.pdf");
    many_pages(&path, PAGES, false);
    // READS and READ: measured once with this step, printed below (2026-11-14, macOS,
    // debug). Listing the pages takes 200,255 readings; the text stops when the time left
    // is the time kept for what follows it (eleven sixteenths of the time the text took so
    // far, see `layout_time`, `plain_time` and `end_time` in the PDF reader). A longer limit reads more
    // pages, and their memory takes the max RSS toward its 512 MiB bound (472 MiB at 1,948
    // pages, 493 at 3,025, 524 at 4,060: the plain lines take few readings, so more of the
    // object layer of the 100,000 pages is read after them than the layout was once faster), so the step
    // keeps the pages read near 2,000. On a step clock the layout looks at
    // the clock far more often for a page than the text does, so the time kept for it ends
    // while the facts of the file are learned and the pages read are written as plain lines.
    const STEP: Duration = Duration::from_nanos(9_670);
    const READS: u64 = 206_127;
    const READ: usize = 1_948;
    let limit = Duration::from_secs(2);
    let clock = Clock::steps(STEP);
    let p = pipeline_with_clock(limit, clock.clone());
    let start = Instant::now();
    let result = p.run_path(&path, &markdown_request());
    let took = start.elapsed();
    eprintln!(
        "hundred_thousand_pages: {:?}, {} clock readings, {} pages read in {took:?}: {:?}",
        result.completeness,
        clock.reads(),
        pages_with_text(&result),
        losses(&result)
    );
    assert!(took < SAFETY, "took {took:?}");
    assert_reads(&clock, READS);
    assert_eq!(
        result.completeness,
        Completeness::Partial,
        "{:?}",
        losses(&result)
    );
    let read = pages_with_text(&result);
    assert!(read > 0 && read < PAGES, "{read} pages with text");
    assert!(
        read <= READ + READ / 2,
        "{read} pages with text, measured {READ}"
    );
    let md = result.markdown_pages.join("");
    assert!(md.contains("Line 39 of a page"));
    let timed: Vec<String> = losses(&result)
        .into_iter()
        .filter(|l| l.contains("time limit"))
        .collect();
    assert_eq!(
        timed,
        [
            plain_lines_loss(1, read),
            format!(
                "Limit p{} text of pages {} to {PAGES} not read: the time limit was near, and \
                 the pages read before are written in the time left",
                read + 1,
                read + 1
            )
        ]
    );
    assert_rss_bounded("hundred_thousand_pages_stop_in_time");
}

/// The files in the cache dir `dir`.
fn cache_entries(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(dir).map_or_else(
        |_| Vec::new(),
        |entries| entries.map(|e| e.unwrap().path()).collect(),
    )
}

/// Reads `pages` pages of [`many_pages`] with the PDF reader under a time limit of 1 s on a
/// step clock of `step`, with the cache on. Returns the result, the clock readings and the
/// files in the cache. `name` goes into the line printed for measuring.
fn read_near_the_limit(
    name: &str,
    pages: usize,
    step: Duration,
) -> (RunResult, u64, Vec<std::path::PathBuf>) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pages.pdf");
    many_pages(&path, pages, false);
    let cache = dir.path().join("cache");
    let mut config = Config {
        cache: true,
        cache_dir: Some(cache.clone()),
        ..Config::default()
    };
    config.limits.max_time = Duration::from_secs(1);
    let mut registry = Registry::new();
    registry.register(Box::new(rezzer_read_pdf::PdfReader));
    let clock = Clock::steps(step);
    let p = Pipeline::new(config, registry).with_clock(clock.clone());
    let start = Instant::now();
    let result = p.run_path(&path, &markdown_request());
    let took = start.elapsed();
    let reads = clock.reads();
    // The read ends inside its time limit, the pages written as plain lines too: on this
    // clock the time is the readings, and all of them are before the limit of 1 s.
    assert!(
        step * u32::try_from(reads).expect("few readings") <= Duration::from_secs(1),
        "{name}: {reads} readings of {step:?}"
    );
    eprintln!(
        "{name}: {:?}, {reads} clock readings, {} pages read in {took:?}: {:?}",
        result.completeness,
        pages_with_text(&result),
        losses(&result)
    );
    assert!(took < SAFETY, "took {took:?}");
    (result, reads, cache_entries(&cache))
}

/// The losses of `result` that name the time limit.
fn time_losses(result: &RunResult) -> Vec<String> {
    losses(result)
        .into_iter()
        .filter(|l| l.contains("time limit"))
        .collect()
}

/// The loss of the pages `first` to `last` that the time left no layout for. With page 1
/// among them it names the title and the date, which are found on page 1 as it is laid out.
fn plain_lines_loss(first: usize, last: usize) -> String {
    let head = if first == 1 {
        "; the title and the date of page 1 are not looked for either"
    } else {
        ""
    };
    format!(
        "Limit p{first} pages {first} to {last} are written as plain lines, not laid out: the \
         time limit was near; headings, lists, tables and columns are not looked for there, \
         pictures are not listed and links are not attached{head}"
    )
}

#[test]
fn a_text_cut_near_the_time_limit_is_not_cached() {
    // The PDF reader stops its text before the budget's own time is over: it keeps the time
    // to lay out the pages read (half the time their text took), to write as plain lines
    // those the layout does not get to (an eighth of it) and to end the read (a sixteenth
    // of it). That cut depends on the machine's
    // load, so it is not cached.
    //
    // The time runs on a step clock, so the work decides the outcome, not the machine. A
    // step clock counts the looks at the clock, not the time between them: the layout looks
    // far more often for a page than the text does (the facts of the file alone 3 times a
    // page, the text 2), so here the time kept for the layout ends while the facts of the
    // file are learned, and every page read is written as plain lines. None is dropped.
    //
    // READS: measured once with this step (2026-11-14, macOS, debug), as
    // [`read_near_the_limit`] prints them. Listing the 20,000 pages takes 40,000 readings and
    // the text about 2 a page. The text stops after 4,147 pages, and the read ends at 52,565
    // readings; the time limit is at 54,054.
    const STEP: Duration = Duration::from_nanos(18_500);
    const READS: u64 = 52_565;
    const PAGES: usize = 20_000;
    let (result, reads, cached) = read_near_the_limit("text cut near the limit", PAGES, STEP);
    assert_readings(reads, READS);
    let read = pages_with_text(&result);
    assert!(read > 0 && read < PAGES, "{read} pages with text");
    assert_eq!(
        time_losses(&result),
        [
            plain_lines_loss(1, read),
            format!(
                "Limit p{} text of pages {} to {PAGES} not read: the time limit was near, and \
                 the pages read before are written in the time left",
                read + 1,
                read + 1
            )
        ]
    );
    assert_eq!(result.completeness, Completeness::Partial);
    assert!(cached.is_empty(), "{cached:?}");
}

#[test]
fn a_layout_stopped_by_the_time_limit_writes_the_other_pages_as_plain_lines() {
    // The text of all 2,000 pages is read, and their layout takes more than the time left:
    // it stops before a page, with the time kept to write the other pages as plain lines.
    // Every page keeps its text (once the pages past the stop were dropped: 4,972
    // pages read, the layout stopped at page 1,282), one loss names the pages written as
    // plain lines, and the result is not cached. This is what a busy machine does to a file
    // that would fit its time.
    //
    // READS: measured once with this step (2026-11-14, macOS, debug), as
    // [`read_near_the_limit`] prints them: listing the pages takes 4,000 readings, the text
    // about 2 a page, the facts of the file 3 a page and the layout about 13 a page. The
    // layout stops before page 1,164, and the read ends at 26,832 readings; the time limit
    // is at 27,027.
    const STEP: Duration = Duration::from_nanos(37_000);
    const READS: u64 = 26_832;
    const PAGES: usize = 2_000;
    let (result, reads, cached) = read_near_the_limit("layout stopped by the limit", PAGES, STEP);
    assert_readings(reads, READS);
    assert_eq!(pages_with_text(&result), PAGES);
    let md = result.markdown_pages.join("");
    assert_eq!(
        md.matches("Line 39 of a page").count(),
        PAGES,
        "every page keeps its last line once"
    );
    let losses = time_losses(&result);
    let first = match losses.as_slice() {
        [one] => one
            .strip_prefix("Limit p")
            .and_then(|l| l.split(' ').next())
            .and_then(|n| n.parse::<usize>().ok())
            .unwrap_or_else(|| panic!("{losses:?}")),
        _ => panic!("{losses:?}"),
    };
    // Some pages are laid out and some are not.
    assert!(
        first > 100 && first < PAGES - 100,
        "plain from page {first}"
    );
    assert_eq!(losses, [plain_lines_loss(first, PAGES)]);
    assert_eq!(result.completeness, Completeness::Partial);
    assert!(cached.is_empty(), "{cached:?}");
}

#[test]
fn pages_with_their_own_resources_are_read_under_the_memory_limit() {
    // 15,000 pages, each with its own resources, media box and content stream, at a memory
    // limit of 256 MiB: the objects and the text parser's page list fit in the object budget,
    // every page is read, and the process stays under the limit.
    const PAGES: usize = 15_000;
    let limit: u64 = 256 << 20;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pages.pdf");
    many_pages(&path, PAGES, true);
    let p = pdf_pipeline(limit, Duration::from_secs(120));
    let result = p.run_path(&path, &markdown_request());
    eprintln!(
        "own resources: {:?}: {:?}",
        result.completeness,
        losses(&result)
    );
    assert_eq!(pages_with_text(&result), PAGES, "{:?}", losses(&result));
    let md = result.markdown_pages.join("");
    assert!(md.contains("Page 14999"));
    assert_rss_under(
        "pages_with_their_own_resources_are_read_under_the_memory_limit",
        limit,
    );
}

#[test]
fn hundred_thousand_pages_stay_under_the_memory_limit() {
    // 100,000 pages with their own content streams at a memory limit of 512 MiB. The objects
    // take almost all of the object budget; the text parser's list of the pages (about 2 KB a
    // page) does not fit beside them, so the text is not read and the output says why,
    // instead of going over the limit.
    const PAGES: usize = 100_000;
    let limit: u64 = 512 << 20;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pages.pdf");
    {
        // The pages inherit their resources and media box, so the objects fit the budget.
        use std::io::Write;
        let mut b = PdfFile::default();
        let catalog = b.reserve();
        let tree = b.reserve();
        let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
        let mut kids = String::with_capacity(PAGES * 10);
        for i in 0..PAGES {
            let c = b.stream(
                "",
                format!("BT /F1 12 Tf 72 720 Td (Page {i}) Tj ET").as_bytes(),
            );
            let page = b.add(format!(
                "<< /Type /Page /Parent {tree} 0 R /Contents {c} 0 R >>"
            ));
            kids.push_str(&format!("{page} 0 R "));
        }
        b.set(
            tree,
            format!(
                "<< /Type /Pages /MediaBox [0 0 595 842] /Resources << /Font << /F1 {font} 0 R >> >> \
                 /Kids [{kids}] /Count {PAGES} >>"
            ),
        );
        b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
        let mut out = std::fs::File::create(&path).unwrap();
        out.write_all(&b.finish(catalog)).unwrap();
    }
    let p = pdf_pipeline(limit, Duration::from_secs(120));
    let result = p.run_path(&path, &markdown_request());
    eprintln!(
        "page list: {:?}: {:?}",
        result.completeness,
        losses(&result)
    );
    assert_eq!(
        result.completeness,
        Completeness::Partial,
        "{:?}",
        losses(&result)
    );
    assert!(
        losses(&result).iter().any(|l| l
            .starts_with("Limit p1 text of pages 1 to 100000 not read")
            && l.contains("the text parser's list of the 100000 pages")),
        "{:?}",
        losses(&result)
    );
    assert_rss_under("hundred_thousand_pages_stay_under_the_memory_limit", limit);
}

#[test]
fn image_pixel_bomb_skips_render() {
    // A page covered by a picture of 40,000 by 40,000 one-bit pixels from one row of packed
    // data: 200 MB as bits, 1.6 GB as the bytes a renderer decodes. The page needs vision.
    // Pictures are costed as decoded bytes against the room of one render (a quarter of the
    // memory limit, 512 MiB by default), so the render is skipped with a Limit loss and no
    // PNG is written.
    let image = |b: &mut PdfFile| {
        let n = b.stream(
            "/Type /XObject /Subtype /Image /Width 40000 /Height 40000 \
             /ColorSpace /DeviceGray /BitsPerComponent 1 /Filter /FlateDecode",
            &packed_fill(0, 5000),
        );
        format!("/XObject << /Im1 {n} 0 R >>")
    };
    let bytes = pdf_page(b"q 595 0 0 842 0 0 cm /Im1 Do Q", "", "", image);
    let dir = tempfile::tempdir().unwrap();
    let request = Request {
        output_dir: Some(dir.path().to_path_buf()),
        ..markdown_request()
    };
    let (result, reads, took) = read_pdf(bytes, &request);
    eprintln!(
        "image_pixel_bomb: {:?}, {reads} clock readings in {took:?}: {:?}",
        result.completeness,
        losses(&result)
    );
    let doc = result.document.as_ref().expect("a document");
    assert!(
        doc.assets
            .iter()
            .any(|a| a.id == "page-1" && a.needs_vision),
        "{:?}",
        doc.assets
    );
    assert!(
        doc.losses.iter().any(|l| l.location == "p1"
            && l.why == LossReason::Limit
            && l.what.contains("not rendered")
            && l.what.contains("pictures")),
        "{:?}",
        losses(&result)
    );
    let bundle = dir.path().join("hostile.pdf.assets");
    let written = std::fs::read_dir(&bundle).map(|d| d.count()).unwrap_or(0);
    assert_eq!(written, 0, "no render is written");
    // The readings were measured once (2026-10-27). They come from the PDF reader: measure
    // them again when the PDF reader changes.
    assert_readings(reads, 20);
    assert!(took < SAFETY, "took {took:?}");
    assert_rss_bounded("image_pixel_bomb_skips_render");
}

#[test]
fn deep_array_nesting_stops_at_depth() {
    // 100,000 nested arrays in an object the catalog points to.
    let deep = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
    let bytes = pdf_page(HELLO, "", "/Deep 4 0 R", |b| {
        let n = b.add(deep);
        assert_eq!(n, 4);
        String::new()
    });
    let (result, reads, took) = read_pdf(bytes, &markdown_request());
    eprintln!(
        "deep_array_nesting: {:?}, {reads} clock readings in {took:?}: {:?}",
        result.completeness,
        losses(&result)
    );
    assert_eq!(
        result.completeness,
        Completeness::Partial,
        "{:?}",
        losses(&result)
    );
    assert!(
        losses(&result)
            .iter()
            .any(|l| l == "Damaged object 4 0 values are nested too deeply"),
        "{:?}",
        losses(&result)
    );
    // The page does not depend on the deep object and is read.
    assert!(result.markdown_pages.join("").contains("Before the bomb."));
    // The readings were measured once (2026-10-27). They come from the PDF reader: measure
    // them again when the PDF reader changes.
    assert_readings(reads, 18);
    assert!(took < SAFETY, "took {took:?}");
    assert_rss_bounded("deep_array_nesting_stops_at_depth");
}

#[test]
fn huge_script_is_bounded() {
    // A document script of 64 MiB in the JavaScript name tree. Its text varies enough that it
    // packs at less than 100:1, so the stream guard lets it pass and the script cap must hold:
    // a script over its cap is listed without its text and is never unpacked whole.
    let packed = {
        use std::io::Write;
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut x: u64 = 12345;
        let mut line = Vec::with_capacity(64);
        let mut written = 0;
        while written < 64 * MB {
            line.clear();
            line.extend_from_slice(b"app.alert(\"");
            for _ in 0..24 {
                x = x
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                line.push(b'a' + (x >> 59) as u8 % 26);
            }
            line.extend_from_slice(b"\");\n");
            z.write_all(&line).unwrap();
            written += line.len();
        }
        z.finish().unwrap()
    };
    assert!(packed.len() > 64 * MB / 100, "{}", packed.len());
    let bytes = pdf_page(HELLO, "", "/Names << /JavaScript 4 0 R >>", |b| {
        let names = b.reserve();
        assert_eq!(names, 4);
        let js = b.stream("/Filter /FlateDecode", &packed);
        let action = b.add(format!("<< /S /JavaScript /JS {js} 0 R >>"));
        b.set(names, format!("<< /Names [(Huge) {action} 0 R] >>"));
        String::new()
    });
    let (result, reads, took) = read_pdf(bytes, &markdown_request());
    eprintln!(
        "huge_script: {:?}, {reads} clock readings in {took:?}: {:?}",
        result.completeness,
        losses(&result)
    );
    let doc = result.document.as_ref().expect("a document");
    assert_eq!(doc.properties.facts.has_javascript, Some(true));
    let scripts: Vec<_> = doc
        .facets
        .embedded
        .iter()
        .filter(|e| e.kind == "script")
        .collect();
    assert_eq!(scripts.len(), 1, "{scripts:?}");
    assert_eq!(scripts[0].text, None);
    assert!(
        losses(&result)
            .iter()
            .any(|l| l.starts_with("Limit") && l.contains("script")),
        "{:?}",
        losses(&result)
    );
    let md = result.markdown_pages.join("");
    assert!(md.contains("Before the bomb."));
    assert!(!md.contains("app.alert("));
    // The readings were measured once (2026-10-27). They come from the PDF reader: measure
    // them again when the PDF reader changes.
    assert_readings(reads, 123);
    assert!(took < SAFETY, "took {took:?}");
    assert_rss_bounded("huge_script_is_bounded");
}

/// Hostile mail: each shape is read the way `rezzer convert` reads it (a mail file through
/// `rezzer_mail::convert_file`, an mbox in a folder through `rezzer_collection::convert`),
/// ends inside a work bound that grows with the input's length, and names what it did not
/// read. The work is counted, not timed (`mimeparts::work_steps`, `mbox_bytes_split`); both
/// count only in builds with debug assertions (the test profile), elsewhere the bounds are
/// not checked.
#[cfg(feature = "fmt-mail")]
mod mail {
    use std::path::Path;
    use std::sync::Arc;

    use rezzer_model::{Completeness, Registry};
    use rezzer_pipeline::{Config, OutputKind, Pipeline, Request};
    use rezzer_read_mail::MAIL_MIME_DEPTH;

    const GENERATED_AT: &str = "2026-01-01T00:00:00Z";

    /// MIME work steps per input byte of one read without deep nesting: the parse, the id
    /// and address scans and the decode, each a pass or two (as in the reader's own tests of
    /// long header lists).
    const STEPS_PER_BYTE: u64 = 8;

    fn pipeline() -> Pipeline {
        let mut registry = Registry::new();
        registry.register(Box::new(rezzer_read_text::TextReader));
        registry.register(Box::new(rezzer_read_mail::MailReader));
        let config = Config {
            cache: false,
            ..Config::default()
        };
        Pipeline::new(config, registry)
    }

    /// What one mail file gave: the report, the `mail/` and `attachment/` documents, every
    /// Markdown file written (their pages and lists too) as one text, and the MIME work steps
    /// of the run (`None` without debug assertions).
    struct Converted {
        report: rezzer_mail::FileReport,
        mails: Vec<String>,
        attachments: Vec<String>,
        all: String,
        steps: Option<u64>,
        len: u64,
    }

    impl Converted {
        /// Fails unless the steps stay within `per_byte` times the input's length.
        fn assert_steps(&self, per_byte: u64) {
            if let Some(steps) = self.steps {
                assert!(
                    steps <= per_byte * self.len,
                    "{steps} steps for {} bytes",
                    self.len
                );
            }
        }

        fn assert_loss(&self, what: &str) {
            assert!(self.all.contains(what), "no loss {what:?}: {}", self.all);
        }
    }

    /// The `.md` files right in `out/<dir>`, sorted.
    fn docs(out: &Path, dir: &str) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(out.join(dir)) else {
            return Vec::new();
        };
        let mut paths: Vec<_> = entries
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "md"))
            .collect();
        paths.sort();
        paths
            .iter()
            .map(|p| std::fs::read_to_string(p).unwrap())
            .collect()
    }

    /// The paths and sizes of every file below `dir`, sorted.
    fn files_below(dir: &Path) -> Vec<(std::path::PathBuf, u64)> {
        let mut files = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            for entry in std::fs::read_dir(&d).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    let len = std::fs::metadata(&path).unwrap().len();
                    files.push((path, len));
                }
            }
        }
        files.sort();
        files
    }

    fn convert(bytes: &[u8]) -> Converted {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("hostile.eml");
        std::fs::write(&file, bytes).unwrap();
        let out = dir.path().join("out");
        let req = Request {
            output: OutputKind::Markdown,
            output_dir: Some(out.clone()),
            generated_at: Some(GENERATED_AT.to_string()),
            ..Request::default()
        };
        let before = mimeparts::work_steps();
        let report = rezzer_mail::convert_file(&pipeline(), &file, &req, &out)
            .unwrap_or_else(|e| panic!("{e}"));
        let steps = mimeparts::work_steps().zip(before).map(|(a, b)| a - b);
        let all = files_below(&out)
            .iter()
            .filter(|(p, _)| p.extension().is_some_and(|e| e == "md"))
            .map(|(p, _)| std::fs::read_to_string(p).unwrap())
            .collect();
        Converted {
            report,
            mails: docs(&out, "mail"),
            attachments: docs(&out, "attachment"),
            all,
            steps,
            len: bytes.len() as u64,
        }
    }

    /// A mail header block with `extra` after its usual fields (`extra` ends the block and
    /// holds the body when it has a blank line).
    fn head(extra: &str) -> String {
        format!(
            "From: Anne <anne@example.org>\r\n\
             To: Bert <bert@example.net>\r\n\
             Subject: Hostile\r\n\
             Date: Tue, 1 Dec 2026 10:00:00 +0000\r\n\
             Message-ID: <hostile@example.org>\r\n\
             {extra}"
        )
    }

    fn lines_starting(doc: &str, prefix: &str) -> usize {
        doc.lines().filter(|l| l.starts_with(prefix)).count()
    }

    #[test]
    fn ten_thousand_references_are_cut_with_a_loss() {
        let ids: Vec<String> = (0..10_000).map(|i| format!("<{i}@example.org>")).collect();
        let c = convert(
            head(&format!(
                "References: {}\r\n\r\nBody.\r\n",
                ids.join("\r\n ")
            ))
            .as_bytes(),
        );
        assert_eq!(c.mails.len(), 1);
        c.assert_loss("References cut at 1000 ids, 9000 more not written");
        assert_eq!(lines_starting(&c.mails[0], "- references [[mail/"), 1_000);
        c.assert_steps(STEPS_PER_BYTE);
    }

    /// 100,000 To addresses make a header block of about 2 MiB, over the header cap: the
    /// fields past it (Subject, Date and Message-ID after To) are named as not read, the body
    /// is read. Detection sees a mail in a header block still going at its byte bound.
    #[test]
    fn a_hundred_thousand_to_addresses_pass_the_header_cap_with_a_loss() {
        let to: Vec<String> = (0..100_000).map(|i| format!("p{i}@example.net")).collect();
        let mail = format!(
            "From: anne@example.org\r\n\
             To: {}\r\n\
             Subject: Many\r\n\
             Date: Tue, 1 Dec 2026 10:00:00 +0000\r\n\
             Message-ID: <many@example.org>\r\n\r\nBody.\r\n",
            to.join(",\r\n ")
        );
        let c = convert(mail.as_bytes());
        assert_eq!(c.mails.len(), 1);
        assert_eq!(c.report.completeness, Completeness::Partial);
        c.assert_loss(&format!(
            "the header block of {} bytes is over the limit of 262144 bytes: the fields past \
             the limit are not read",
            mail.len() - "Body.\r\n".len()
        ));
        // No Content field lies past the cap: the body is read.
        assert!(c.mails[0].contains("Body."), "{}", c.mails[0]);
        assert!(!c.all.contains("no readable body"));
        c.assert_steps(STEPS_PER_BYTE);
    }

    /// An HTML body of a million nested `div`s: the HTML reader's parser work cap stops it
    /// under the mail's budget, with the HTML reader's loss at the part, and the mail is
    /// partial. The text version is listed, not shown.
    #[test]
    fn an_html_body_of_a_million_nested_divs_is_cut_with_a_loss() {
        let c = convert(million_divs(None).as_bytes());
        assert_eq!(c.mails.len(), 1);
        assert_eq!(c.report.completeness, Completeness::Partial);
        assert!(
            c.mails[0].contains("Before the hostile part."),
            "{:.2000}",
            c.mails[0]
        );
        assert!(!c.mails[0].contains("After the hostile part."));
        c.assert_loss("the parser's work reached its cap");
        assert!(c.mails[0].contains("| body/1"), "{:.4000}", c.mails[0]);
        assert!(!c.mails[0].contains("is shown instead"));
        c.assert_steps(STEPS_PER_BYTE);
    }

    /// The same HTML as the version of an alternative with a complete text version: the text
    /// version is shown and the cut HTML version is named (ruling M-7).
    #[test]
    fn a_cut_html_version_leaves_its_text_version_shown() {
        let c = convert(million_divs(Some("The text version.")).as_bytes());
        assert_eq!(c.mails.len(), 1);
        assert_eq!(c.report.completeness, Completeness::Partial);
        assert!(
            c.mails[0].contains("The text version."),
            "{:.2000}",
            c.mails[0]
        );
        assert!(!c.mails[0].contains("Before the hostile part."));
        assert!(!c.mails[0].contains("After the hostile part."));
        c.assert_loss(
            "the HTML version in part 2 was cut by a limit (the HTML reader: the parser's work \
             reached its cap",
        );
        c.assert_loss("the complete text version in part 1 is shown instead");
        assert!(c.mails[0].contains("html version"), "{:.4000}", c.mails[0]);
        c.assert_steps(STEPS_PER_BYTE);
    }

    /// A mail whose HTML nests a million `div`s: the only body, or the HTML version of an
    /// alternative with a text version.
    fn million_divs(text: Option<&str>) -> String {
        let html = format!(
            "<p>Before the hostile part.</p>{}<p>After the hostile part.</p>",
            "<div>".repeat(1_000_000)
        );
        head(&match text {
            None => format!("MIME-Version: 1.0\r\nContent-Type: text/html\r\n\r\n{html}\r\n"),
            Some(text) => format!(
                "MIME-Version: 1.0\r\n\
                 Content-Type: multipart/alternative; boundary=\"A\"\r\n\r\n\
                 --A\r\nContent-Type: text/plain\r\n\r\n{text}\r\n\
                 --A\r\nContent-Type: text/html\r\n\r\n{html}\r\n--A--\r\n"
            ),
        })
    }

    fn forwarding(n: usize, inner: Option<&str>) -> String {
        let head = format!(
            "From: anne@example.org\r\n\
             Subject: Level {n}\r\n\
             Message-ID: <level{n}@example.org>\r\n\
             MIME-Version: 1.0\r\n"
        );
        match inner {
            None => format!("{head}Content-Type: text/plain\r\n\r\nThe last level.\r\n"),
            Some(inner) => format!(
                "{head}Content-Type: multipart/mixed; boundary=\"f{n}\"\r\n\
                 \r\n\
                 --f{n}\r\n\
                 Content-Type: text/plain\r\n\
                 \r\n\
                 Forwarding level {n}.\r\n\
                 --f{n}\r\n\
                 Content-Type: message/rfc822\r\n\
                 \r\n\
                 {inner}\r\n\
                 --f{n}--\r\n"
            ),
        }
    }

    /// Forwards nested 50 deep: the mails down to the forward depth limit (3) are written, the
    /// next forward is a Warning. Each mail written is one read whose boundary search is
    /// bounded by `MAIL_MIME_DEPTH + 1` times the input (plus the scans of a plain read, and
    /// one pass over the multipart the depth cap leaves closed, for the Content-ID and
    /// Content-Location names inside it).
    #[test]
    fn forwards_nested_fifty_deep_stop_at_the_depth_limit() {
        let mut message = forwarding(49, None);
        for n in (0..49).rev() {
            message = forwarding(n, Some(&message));
        }
        let c = convert(message.as_bytes());
        assert_eq!(c.mails.len(), 4);
        assert_eq!(c.report.completeness, Completeness::Partial);
        c.assert_loss("part 2 is a mail forwarded 4 levels deep, past the limit of 3: not read");
        for n in 0..4 {
            c.assert_loss(&format!("Forwarding level {n}."));
        }
        assert!(!c.all.contains("Forwarding level 4."));
        c.assert_steps(c.mails.len() as u64 * (u64::from(MAIL_MIME_DEPTH) + 1 + 5));
    }

    /// 1,000 attachments with the same bytes: one attachment document, every part listed.
    #[test]
    fn a_thousand_equal_attachments_give_one_document() {
        let mut mail = head(
            "MIME-Version: 1.0\r\n\
             Content-Type: multipart/mixed; boundary=\"b\"\r\n\r\n\
             --b\r\nContent-Type: text/plain\r\n\r\nSee the notes.\r\n",
        );
        for i in 0..1_000 {
            mail.push_str(&format!(
                "--b\r\nContent-Type: text/plain\r\n\
                 Content-Disposition: attachment; filename=\"n{i}.txt\"\r\n\r\n\
                 The same notes.\r\n"
            ));
        }
        mail.push_str("--b--\r\n");
        let c = convert(mail.as_bytes());
        assert_eq!(c.mails.len(), 1);
        assert_eq!(c.attachments.len(), 1);
        assert!(
            c.attachments[0].contains("The same notes."),
            "{}",
            c.attachments[0]
        );
        assert_eq!(c.report.completeness, Completeness::Complete);
        for i in [0, 499, 999] {
            assert!(
                c.all.contains(&format!("| n{i}.txt |")),
                "n{i}.txt not listed"
            );
        }
        assert_eq!(
            lines_starting(&c.mails[0], "- has_attachment [[attachment/"),
            1
        );
        c.assert_steps(STEPS_PER_BYTE);
    }

    #[test]
    fn a_header_block_of_300_kib_is_cut_with_a_loss() {
        let filler: String = (0..3_000)
            .map(|i| format!("X-Filler-{i}: {}\r\n", "f".repeat(90)))
            .collect();
        let mail = head(&format!("{filler}\r\nBody after a big header.\r\n"));
        assert!(mail.len() > 300 << 10);
        let c = convert(mail.as_bytes());
        assert_eq!(c.mails.len(), 1);
        assert_eq!(c.report.completeness, Completeness::Partial);
        c.assert_loss("is over the limit of 262144 bytes: the fields past the limit are not read");
        assert!(
            c.mails[0].contains("Body after a big header."),
            "{}",
            c.mails[0]
        );
        assert!(!c.all.contains("no readable body"));
        assert!(c.mails[0].contains("title: \"Hostile\""), "{}", c.mails[0]);
        c.assert_steps(STEPS_PER_BYTE);
    }

    /// An mbox of 64 MiB with no separator after its first line: one message, split in one
    /// pass over the file, its whole body written (in pages), nothing left out.
    #[test]
    fn a_64_mib_mbox_without_separators_is_one_mail_read_whole() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir(&src).unwrap();
        let path = src.join("big.mbox");
        let mut f = std::io::BufWriter::new(std::fs::File::create(&path).unwrap());
        f.write_all(b"From anne@example.org Tue Dec  1 10:00:00 2026\n")
            .unwrap();
        f.write_all(head("\r\n").replace("\r\n", "\n").as_bytes())
            .unwrap();
        let line = format!("{}\n", "word ".repeat(15));
        let mut body = 0u64;
        while body < 64 << 20 {
            f.write_all(line.as_bytes()).unwrap();
            body += line.len() as u64;
        }
        f.write_all(b"The last line.\n").unwrap();
        f.flush().unwrap();
        drop(f);
        let len = std::fs::metadata(&path).unwrap().len();
        let out = dir.path().join("out");
        let options = rezzer_collection::ConvertOptions {
            source: rezzer_collection::ConvertSource::Path(src.clone()),
            output: out.clone(),
            request: Request {
                generated_at: Some(GENERATED_AT.to_string()),
                ..Request::default()
            },
            workers: 1,
            include_hidden: false,
            progress: Arc::new(rezzer_collection::ProgressCell::new()),
            hooks: rezzer_collection::TestHooks::default(),
        };
        let split = rezzer_collection::mbox_bytes_split();
        let report = rezzer_collection::convert(&pipeline(), &options).unwrap();
        if let (Some(after), Some(before)) = (rezzer_collection::mbox_bytes_split(), split) {
            assert_eq!(after - before, len, "one pass over the file");
        }
        assert_eq!(report.summary.mails, 1, "{:?}", report.summary);
        assert_eq!(report.summary.failed + report.summary.partial, 0);
        let mails = docs(&out, "mail");
        assert_eq!(mails.len(), 1);
        assert!(mails[0].contains("completeness: complete"), "{}", mails[0]);
        assert!(mails[0].contains("losses: 0"), "{}", mails[0]);
        let pages: Vec<_> = files_below(&out.join("mail"))
            .into_iter()
            .filter(|(p, _)| p.extension().is_some_and(|e| e == "md"))
            .collect();
        let written: u64 = pages.iter().map(|(_, n)| n).sum();
        assert!(
            written >= body,
            "{written} bytes written for a body of {body}"
        );
        assert!(
            pages.iter().any(|(p, _)| std::fs::read_to_string(p)
                .unwrap()
                .contains("The last line.")),
            "the last line is written"
        );
    }
}

// Hostile HTML pages (spec section 21), each built here. Every page has a sentinel paragraph
// before and after its hostile part. The read must end inside its caps, and it is Partial
// exactly where a cap cut content the page shows: the text after the hostile part, or the
// structure of the page (spec section 18 counts the tree depth cap as a cut even though the
// deeper content is kept, flat). The shapes of later tasks are added there: a `select` with
// 100,001 options (C2a), 101 JSON-LD blocks and one nested 100,000 deep (C3a), `itemref`
// cycles (C3b) and the MHTML shapes (C5).

/// The HTML reader alone under the default limits, measured by a [`still_clock`]: the
/// result, the readings of the clock, the wall time and the peak heap of the read.
fn read_html(name: &str, bytes: Vec<u8>, mime: Option<&str>) -> (RunResult, u64, Duration, usize) {
    let mut registry = Registry::new();
    registry.register(Box::new(rezzer_read_html::HtmlReader));
    let config = Config {
        cache: false,
        ..Config::default()
    };
    let clock = still_clock();
    let p = Pipeline::new(config, registry).with_clock(clock.clone());
    let start = Instant::now();
    let (result, peak) = peak_heap(|| p.run_bytes(name, bytes, mime, &request()));
    (result, clock.reads(), start.elapsed(), peak)
}

/// The text of the body of a read, blocks joined with new lines.
fn html_text(result: &RunResult) -> String {
    use rezzer_model::Block;
    let doc = result.document.as_ref().expect("a document");
    let mut out = String::new();
    let mut stack: Vec<&Block> = doc.body.iter().rev().collect();
    while let Some(block) = stack.pop() {
        match block {
            Block::Heading { inlines, .. } | Block::Paragraph { inlines, .. } => {
                out.push_str(&rezzer_model::plain_text(inlines));
                out.push('\n');
            }
            Block::Section { blocks, .. }
            | Block::Quote { blocks, .. }
            | Block::Callout { blocks, .. } => stack.extend(blocks.iter().rev()),
            Block::List { items, .. } => {
                for item in items.iter().rev() {
                    stack.extend(item.iter().rev());
                }
            }
            Block::Code { text, .. } => {
                out.push_str(text);
                out.push('\n');
            }
            _ => {}
        }
    }
    out
}

const BEFORE: &str = "<p>Before the hostile part.</p>";
const AFTER: &str = "<p>After the hostile part.</p>";

/// A page with `body` between the two sentinel paragraphs.
fn page(head: &str, body: &str) -> Vec<u8> {
    format!("<!DOCTYPE html><html><head>{head}</head><body>{BEFORE}{body}{AFTER}</body></html>")
        .into_bytes()
}

/// What a hostile read gave: the result, its body text and its losses.
struct HostileRead {
    result: RunResult,
    text: String,
    losses: Vec<String>,
    json: String,
}

impl HostileRead {
    fn completeness(&self) -> Completeness {
        self.result.completeness
    }
    fn has_loss(&self, part: &str) -> bool {
        self.losses.iter().any(|l| l.contains(part))
    }
    fn page(&self) -> &rezzer_model::Page {
        let doc = self.result.document.as_ref().expect("a document");
        doc.facets.page.as_ref().expect("the page facet")
    }
}

/// Reads one hostile page, checks that it ends in time and within [`RSS_BOUND`] of heap with
/// its sentinel before the hostile part, and that it is Partial when the sentinel after it is
/// missing. The heap is measured per page: the pages run one after another in one process,
/// and the allocator keeps pages it freed, so the process RSS would add them up.
fn hostile_read(
    name: &str,
    file: &str,
    bytes: Vec<u8>,
    mime: Option<&str>,
    reads: u64,
) -> HostileRead {
    let (result, seen, took, peak) = read_html(file, bytes, mime);
    let losses = losses(&result);
    eprintln!(
        "{name}: {:?}, {seen} clock readings, peak heap {} MiB in {took:?}: {:?}",
        result.completeness,
        peak >> 20,
        losses
    );
    assert!(took < SAFETY, "{name}: took {took:?}");
    assert!(
        (peak as u64) < RSS_BOUND,
        "{name}: peak heap {} MiB",
        peak >> 20
    );
    let doc = result.document.as_ref().expect("a document");
    let json = serde_json::to_string(doc).unwrap();
    let text = html_text(&result);
    assert!(
        text.contains("Before the hostile part."),
        "{name}: {text:.200}"
    );
    if !text.contains("After the hostile part.") {
        assert_eq!(result.completeness, Completeness::Partial, "{name}");
    }
    // The readings were measured once (2026-12-14, macOS, debug) with `--no-capture`. They
    // come from the HTML reader: measure them again when it changes.
    assert_readings(seen, reads);
    HostileRead {
        result,
        text,
        losses,
        json,
    }
}

#[test]
fn hostile_html_pages_end_within_their_caps() {
    // A million nested `div`s: html5ever's scope checks walk the open elements for each new
    // one, so the work cap stops the parser early and the rest of the page is not read.
    let bytes = page("", &"<div>".repeat(1_000_000));
    let r = hostile_read("nested_divs", "divs.html", bytes, None, 5_061);
    assert_eq!(r.completeness(), Completeness::Partial);
    assert!(!r.text.contains("After the hostile part."));
    assert!(
        r.has_loss("the parser's work reached its cap"),
        "{:?}",
        r.losses
    );

    // 100,000 nested tables: the open-element and formatting caps drop the start tags past
    // them, so the text after them is kept, flat; the depth cap flattens the rest, and makes
    // the read Partial.
    let r = hostile_read(
        "nested_tables",
        "tables.html",
        page("", &"<table><tr><td>".repeat(100_000)),
        None,
        301_577,
    );
    assert_eq!(r.completeness(), Completeness::Partial);
    assert!(r.text.contains("After the hostile part."));
    assert!(
        r.has_loss("cap open_elements was reached"),
        "{:?}",
        r.losses
    );
    assert!(r.has_loss("deeper than the cap of 256"), "{:?}", r.losses);

    // 100,000 misnested `a` and `b` pairs: the adoption agency work hits the work cap.
    let r = hostile_read(
        "misnested_a_b",
        "misnested.html",
        page("", &"<a href=\"#x\"><b>w ".repeat(100_000)),
        None,
        10_789,
    );
    assert_eq!(r.completeness(), Completeness::Partial);
    assert!(!r.text.contains("After the hostile part."));
    assert!(
        r.has_loss("the parser's work reached its cap"),
        "{:?}",
        r.losses
    );

    // An id of 1 MiB and a link to it: the link's address is over the formatting attribute
    // cap and dropped, its text stays; neither long value reaches the output.
    let id = "i".repeat(MB);
    let r = hostile_read(
        "huge_id",
        "id.html",
        page(
            "",
            &format!("<p id=\"{id}\">Target.</p><a href=\"#{id}\">to it</a>"),
        ),
        None,
        57,
    );
    drop(id);
    assert_eq!(r.completeness(), Completeness::Complete);
    assert!(r.text.contains("Target.") && r.text.contains("to it"));
    assert!(
        r.has_loss("past 4096 bytes in total on one element"),
        "{:?}",
        r.losses
    );
    assert!(r.json.len() < 64 * 1024, "{}", r.json.len());

    // 1,000,001 in-page links make two million nodes: the node cap stops the tree first.
    let bytes = page(
        "",
        &format!(
            "<p id=\"t\">T</p>{}",
            "<a href=\"#t\">x</a>".repeat(1_000_001)
        ),
    );
    let r = hostile_read("many_in_page_links", "links.html", bytes, None, 2_008_088);
    assert_eq!(r.completeness(), Completeness::Partial);
    assert!(!r.text.contains("After the hostile part."));
    assert!(r.has_loss("more than the cap of 1000000"), "{:?}", r.losses);
    assert!(r.page().link_list.len() <= 100_000);

    // A `data:` picture of 100 MiB: over the cap, never decoded, the element is kept. The page
    // is written into one buffer, so the test holds no second copy while the reader runs.
    let mut bytes = Vec::with_capacity(100 * MB + 256);
    bytes.extend_from_slice(b"<!DOCTYPE html><html><head></head><body>");
    bytes.extend_from_slice(BEFORE.as_bytes());
    bytes.extend_from_slice(b"<img alt=\"big\" src=\"data:image/png;base64,");
    bytes.resize(bytes.len() + 100 * MB, b'A');
    bytes.extend_from_slice(b"\">");
    bytes.extend_from_slice(AFTER.as_bytes());
    bytes.extend_from_slice(b"</body></html>");
    let r = hostile_read("huge_data_picture", "picture.html", bytes, None, 1_620);
    assert_eq!(r.completeness(), Completeness::Complete);
    assert!(r.text.contains("After the hostile part."));
    assert!(
        r.has_loss("is over the cap of 67108864 bytes"),
        "{:?}",
        r.losses
    );
    assert!(r.json.len() < 64 * 1024, "{}", r.json.len());

    // A style element of 9 MiB: the hiding check stops at its byte cap, the page is read.
    let r = hostile_read(
        "huge_style",
        "style.html",
        page(
            &format!(
                "<style>{}</style>",
                ".a{color:red}\n".repeat(9 * MB / 14 + 1)
            ),
            "",
        ),
        None,
        165,
    );
    assert_eq!(r.completeness(), Completeness::Complete);
    assert!(r.text.contains("After the hostile part."));
    assert!(r.has_loss("cap css_bytes"), "{:?}", r.losses);

    // A billion-laughs subset in an XHTML and in an HTML page: the subset is dropped, the
    // reference stays literal text.
    let mut laughs = String::from("<!ENTITY lol \"lol\">");
    for i in 2..=9 {
        let prev = if i == 2 {
            "lol".to_string()
        } else {
            format!("lol{}", i - 1)
        };
        laughs.push_str(&format!(
            "<!ENTITY lol{i} \"{}\">",
            format!("&{prev};").repeat(10)
        ));
    }
    let r = hostile_read(
        "xhtml_laughs",
        "laughs.xhtml",
        format!(
            "<?xml version=\"1.0\"?>\n<!DOCTYPE html [{laughs}]>\n<html \
             xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>L</title></head><body>\
             {BEFORE}<p>&lol9;</p>{AFTER}</body></html>"
        )
        .into_bytes(),
        None,
        25,
    );
    assert_eq!(r.completeness(), Completeness::Complete);
    assert_eq!(r.page().parser, "xml-then-html");
    assert!(r.text.contains("&lol9;") && !r.text.contains("lollol"));
    assert!(
        r.has_loss("internal subset of the doctype was ignored"),
        "{:?}",
        r.losses
    );
    let r = hostile_read(
        "html_laughs",
        "laughs.html",
        format!(
            "<!DOCTYPE html [{laughs}]>\n<html><head><title>L</title></head><body>{BEFORE}\
             <p>&lol9;</p>{AFTER}</body></html>"
        )
        .into_bytes(),
        None,
        25,
    );
    assert_eq!(r.completeness(), Completeness::Complete);
    assert_eq!(r.page().parser, "html");
    assert!(r.text.contains("&lol9;") && !r.text.contains("lollol"));
    assert!(
        r.has_loss("internal subset of the doctype was ignored"),
        "{:?}",
        r.losses
    );

    // A `meta charset` after the first 1,024 bytes is ignored, as the standard says: the
    // UTF-8 bytes read as UTF-8, not as windows-1252.
    let mut late = format!("<!DOCTYPE html><html><head><!-- {} -->", "x".repeat(1_100));
    late.push_str("<meta charset=\"windows-1252\"></head><body>");
    late.push_str(&format!("{BEFORE}<p>caf\u{e9}</p>{AFTER}</body></html>"));
    let r = hostile_read(
        "late_meta_charset",
        "late.html",
        late.into_bytes(),
        None,
        24,
    );
    assert_eq!(r.completeness(), Completeness::Complete);
    assert_ne!(r.page().encoding_from, "meta");
    assert!(r.text.contains("caf\u{e9}"), "{}", r.text);

    // An encoding label of 10,000 bytes. In a `meta` it runs past the first 1,024 bytes, so
    // the prescan finds no declaration; as a transport parameter it makes the declared type
    // longer than `MAX_MIME_BYTES`, so detection drops the type. Neither long label reaches
    // the output.
    let label = "x".repeat(10_000);
    let long_run = "x".repeat(65);
    let r = hostile_read(
        "long_meta_label",
        "label.html",
        page(&format!("<meta charset=\"{label}\">"), "<p>caf\u{e9}</p>"),
        None,
        24,
    );
    assert_eq!(r.completeness(), Completeness::Complete);
    assert!(r.text.contains("caf\u{e9}"), "{}", r.text);
    assert!(!r.json.contains(&long_run));
    // The standard reads no declaration there, so there is nothing to name.
    assert!(!r.has_loss("declared type"), "{:?}", r.losses);
    assert!(!r.has_loss("encoding label"), "{:?}", r.losses);
    let mime = format!("text/html; charset={label}");
    let r = hostile_read(
        "long_transport_label",
        "label.html",
        page("", "<p>caf\u{e9}</p>"),
        Some(&mime),
        22,
    );
    assert_eq!(r.completeness(), Completeness::Complete);
    assert!(r.text.contains("caf\u{e9}"), "{}", r.text);
    assert!(!r.json.contains(&long_run));
    // The dropped type is named, never shown.
    assert!(
        r.has_loss("the declared type was not used: it is longer than 256 bytes"),
        "{:?}",
        r.losses
    );
    // A label of 900 bytes inside the first 1,024: the note keeps its first 64 bytes.
    let r = hostile_read(
        "cut_meta_label",
        "label.html",
        page(
            &format!("<meta charset=\"{}\">", "y".repeat(900)),
            "<p>caf\u{e9}</p>",
        ),
        None,
        24,
    );
    assert_eq!(r.completeness(), Completeness::Complete);
    let cut = format!(
        "the encoding label \"{}\" names no encoding",
        "y".repeat(64)
    );
    assert!(r.has_loss(&cut), "{:?}", r.losses);
    assert!(!r.json.contains(&"y".repeat(65)));

    // A `select` with 100,001 options: the options cap keeps the first 10,000, the page is
    // read to its end, and a loss names the cut. The form reader reads the clock once per
    // option it counts (100,001), once for the form and twice for the control (found, built):
    // 100,004 of the readings, so the time limit can stop it.
    let options = "<option>o</option>".repeat(100_001);
    let r = hostile_read(
        "many_options",
        "options.html",
        page(
            "",
            &format!("<form><select name=s>{options}</select></form>"),
        ),
        None,
        200_055,
    );
    assert!(r.text.contains("After the hostile part."), "{}", r.text);
    // Options not read are content lost: the read is partial and the loss names the cap.
    assert_eq!(r.completeness(), Completeness::Partial);
    assert!(
        r.has_loss("the form controls have 100001 options, more than the cap of 10000"),
        "{:?}",
        r.losses
    );
    assert!(r.json.len() < 64 * 1024, "{}", r.json.len());

    // 101 JSON-LD blocks: the first 100 are read, one entity each, and an Info loss names the
    // cap; the page is read to its end and is complete (JSON-LD is not shown content). The
    // JSON-LD reader asks the clock once per block and once per entity (200 of the readings).
    let block =
        "<script type=\"application/ld+json\">{\"@type\":\"Thing\",\"name\":\"t\"}</script>";
    let r = hostile_read(
        "many_json_ld_blocks",
        "blocks.html",
        page(&block.repeat(101), ""),
        None,
        521,
    );
    assert_eq!(r.completeness(), Completeness::Complete);
    assert!(r.text.contains("After the hostile part."), "{}", r.text);
    assert_eq!(r.page().entities.len(), 100);
    assert!(
        r.has_loss("the page has 101 JSON-LD blocks, more than the cap of 100"),
        "{:?}",
        r.losses
    );

    // One JSON-LD block nested 100,000 deep: the bracket count stops at the depth cap before
    // serde_json sees it; the block is not read and not kept.
    let deep = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
    let r = hostile_read(
        "deep_json_ld",
        "deep.html",
        page(
            &format!("<script type=\"application/ld+json\">{deep}</script>"),
            "",
        ),
        None,
        25,
    );
    assert_eq!(r.completeness(), Completeness::Complete);
    assert!(r.page().entities.is_empty() && r.page().json_ld_raw.is_empty());
    assert!(
        r.has_loss("nested deeper than the cap of 64"),
        "{:?}",
        r.losses
    );
    assert!(r.json.len() < 64 * 1024, "{}", r.json.len());

    // One JSON-LD block of 5 MiB (spec 21): over the byte cap, not parsed and not kept.
    let big = format!("[{}0]", "0,".repeat((5 * MB - 3) / 2));
    let r = hostile_read(
        "big_json_ld",
        "big.html",
        page(
            &format!("<script type=\"application/ld+json\">{big}</script>"),
            "",
        ),
        None,
        102,
    );
    assert_eq!(r.completeness(), Completeness::Complete);
    assert!(r.page().entities.is_empty() && r.page().json_ld_raw.is_empty());
    assert!(
        r.has_loss("JSON-LD blocks larger than the cap of 4194304 bytes were not read"),
        "{:?}",
        r.losses
    );
    assert!(r.json.len() < 64 * 1024, "{}", r.json.len());

    // One block of about 4 MiB of short distinct contexts on one entity: the contexts are
    // checked against a set, the clock is asked every 4,096 of them, the entity keeps 200
    // properties and counts the rest.
    let list: Vec<String> = (0..380_000).map(|i| format!("\"c:{i}\"")).collect();
    let block = format!("{{\"@context\":[{}],\"@type\":\"T\"}}", list.join(","));
    assert!(block.len() < 4 * MB, "{}", block.len());
    let r = hostile_read(
        "many_json_ld_contexts",
        "contexts.html",
        page(
            &format!("<script type=\"application/ld+json\">{block}</script>"),
            "",
        ),
        None,
        177,
    );
    assert_eq!(r.completeness(), Completeness::Complete);
    assert_eq!(r.page().entities.len(), 1);
    assert_eq!(r.page().entities[0].properties.len(), 200);
    assert!(
        r.has_loss("JSON-LD entities with more than 200 properties"),
        "{:?}",
        r.losses
    );

    // Six blocks under the byte cap of 10,200 entities, each with 200 values under one key of
    // 2,000 characters: every value holds its own copy of the key, so without the page total
    // of entity bytes some 24 MB of blocks would make 4 GB. The total stops the copies at
    // 16 MiB, the rest is counted, and an Info loss names the cap.
    let key = "k".repeat(2_000);
    let values = vec!["1"; 200].join(",");
    let entity = format!("{{\"@type\":\"T\",\"{key}\":[{values}]}}");
    let per_block = (4 * MB - 2) / (entity.len() + 1);
    let block = format!("[{}]", vec![entity.as_str(); per_block].join(","));
    let script = format!("<script type=\"application/ld+json\">{block}</script>");
    let blocks = 10_200usize.div_ceil(per_block);
    let r = hostile_read(
        "json_ld_key_copies",
        "copies.html",
        page(&script.repeat(blocks), ""),
        None,
        10_937,
    );
    assert_eq!(r.completeness(), Completeness::Complete);
    assert!(
        r.has_loss("the entities' keys and values reached the cap of 16777216 bytes"),
        "{:?}",
        r.losses
    );
    assert!(r.json.len() < 40 * MB, "{}", r.json.len());

    // One block of 4 MiB of numbers: no entity, and the parsed tree holds no string per number.
    // The reader asks the clock every 4,096 values (512 of the readings).
    let numbers = format!("[{}0]", "0,".repeat((4 * MB - 3) / 2));
    let r = hostile_read(
        "json_ld_numbers",
        "numbers.html",
        page(
            &format!("<script type=\"application/ld+json\">{numbers}</script>"),
            "",
        ),
        None,
        598,
    );
    assert_eq!(r.completeness(), Completeness::Complete);
    assert!(r.page().entities.is_empty() && r.page().json_ld_raw.is_empty());

    // 20,000 microdata items inside one element, each naming it in `itemref`: every item
    // reaches itself again (the loop is cut, one Info loss), reads at most 1,000 elements
    // through the reference, and the item cap stops at 10,000.
    let items = "<div itemscope itemref=\"all\"><b itemprop=\"n\">v</b></div>".repeat(20_000);
    let r = hostile_read(
        "itemref_to_ancestor",
        "ancestor.html",
        page("", &format!("<div id=\"all\">{items}</div>")),
        None,
        MICRODATA_ANCESTOR_READS,
    );
    assert_eq!(r.completeness(), Completeness::Complete);
    assert_eq!(r.page().entities.len(), 10_000);
    for loss in [
        "a microdata item reached one of its own elements again",
        "the page has more than 10000 microdata items, the cap",
        "microdata items that reach more than 1000 elements through itemref",
    ] {
        assert!(r.has_loss(loss), "{loss}: {:?}", r.losses);
    }

    // A ring of 20,000 items, each the property of the one before through `itemref`, the last
    // naming the first: each item is built once, the ring is edges, and the item cap stops it.
    let ring: String = (0..20_000)
        .map(|i| {
            format!(
                "<div id=\"i{i}\" itemscope itemprop=\"next\" itemref=\"i{}\"></div>",
                (i + 1) % 20_000
            )
        })
        .collect();
    let r = hostile_read(
        "itemref_cycle",
        "ring.html",
        page(
            "",
            &format!("<div itemscope itemref=\"i0\"></div><div hidden>{ring}</div>"),
        ),
        None,
        MICRODATA_RING_READS,
    );
    assert_eq!(r.completeness(), Completeness::Complete);
    assert_eq!(r.page().entities.len(), 10_000);
    assert!(
        r.has_loss("the page has more than 10000 microdata items, the cap"),
        "{:?}",
        r.losses
    );
}

/// The clock readings of the two microdata pages, measured once (see [`hostile_read`]).
const MICRODATA_ANCESTOR_READS: u64 = 152_508;
const MICRODATA_RING_READS: u64 = 50_071;

// Hostile MHTML archives (spec 21), each built here: the archive caps of `mimeparts` (parts,
// nesting, decoded bytes per part) and the shapes around them. Every root page has the two
// sentinel paragraphs.

const MHTML_BOUNDARY: &str = "----MultipartBoundary--hostile----";

/// The top of an MHTML archive in Chrome's form, up to the first part's delimiter.
fn mhtml_top() -> String {
    format!(
        "From: <Saved by Blink>\r\nSnapshot-Content-Location: https://example.org/\r\n\
         Subject: hostile\r\nMIME-Version: 1.0\r\nContent-Type: multipart/related;\r\n\
         \ttype=\"text/html\";\r\n\tboundary=\"{MHTML_BOUNDARY}\"\r\n\r\n"
    )
}

/// One part: its delimiter, its header lines and its body.
fn mhtml_part(out: &mut Vec<u8>, headers: &str, body: &[u8]) {
    out.extend_from_slice(format!("--{MHTML_BOUNDARY}\r\n{headers}\r\n").as_bytes());
    out.extend_from_slice(body);
    out.extend_from_slice(b"\r\n");
}

/// The root page part of an archive: `body` between the sentinels, sent as 8bit.
fn mhtml_root(out: &mut Vec<u8>, body: &str) {
    mhtml_part(
        out,
        "Content-Type: text/html\r\nContent-Location: https://example.org/\r\n",
        &page("", body),
    );
}

fn mhtml_close(out: &mut Vec<u8>) {
    out.extend_from_slice(format!("--{MHTML_BOUNDARY}--\r\n").as_bytes());
}

/// A PNG of 40 by 30 with an empty IDAT, in base64 (RFC 4648): an archive with binary bytes
/// is not detected as MHTML, as saving tools never write them.
fn hostile_png() -> Vec<u8> {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let raw = raw_png();
    let mut out = Vec::new();
    for c in raw.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            out.push(if i <= c.len() {
                A[(n >> (18 - 6 * i) & 63) as usize]
            } else {
                b'='
            });
        }
    }
    out
}

fn raw_png() -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
    v.extend(13u32.to_be_bytes());
    v.extend(b"IHDR");
    v.extend(40u32.to_be_bytes());
    v.extend(30u32.to_be_bytes());
    v.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
    v.extend(0u32.to_be_bytes());
    v.extend(b"IEND");
    v.extend([0xae, 0x42, 0x60, 0x82]);
    v
}

#[test]
fn hostile_mhtml_archives_end_within_their_caps() {
    // 10,001 parts: the part cap of 10,000 stops the archive reader; the page and the parts
    // before the cap are read, the rest are counted in one Info loss.
    let mut bytes = mhtml_top().into_bytes();
    mhtml_root(&mut bytes, "<p>Many parts.</p>");
    for i in 0..10_000 {
        mhtml_part(
            &mut bytes,
            &format!("Content-Type: text/plain\r\nContent-Location: https://example.org/{i}\r\n"),
            b"x",
        );
    }
    mhtml_close(&mut bytes);
    let r = hostile_read(
        "mhtml_many_parts",
        "parts.mhtml",
        bytes,
        None,
        MHTML_PARTS_READS,
    );
    assert_eq!(r.completeness(), Completeness::Complete);
    assert!(r.text.contains("After the hostile part."));
    assert!(
        r.has_loss("the archive has more than 10000 parts"),
        "{:?}",
        r.losses
    );
    let facts = r.page().mhtml.clone().expect("the archive facts");
    assert_eq!(facts.unused_parts + 1, facts.parts);

    // Multiparts nested 5 deep below the root page: the one past 4 levels is not read.
    let mut bytes = mhtml_top().into_bytes();
    mhtml_root(&mut bytes, "<img src=\"cid:deep@x\" alt=\"Deep picture\">");
    let mut nested = Vec::new();
    for level in 0..5 {
        nested.push(format!("{MHTML_BOUNDARY}-{level}"));
    }
    bytes.extend_from_slice(format!("--{MHTML_BOUNDARY}\r\n").as_bytes());
    for (i, b) in nested.iter().enumerate() {
        bytes.extend_from_slice(
            format!("Content-Type: multipart/related; boundary=\"{b}\"\r\n\r\n--{b}\r\n")
                .as_bytes(),
        );
        if i + 1 == nested.len() {
            bytes.extend_from_slice(
                b"Content-Type: image/png\r\nContent-ID: <deep@x>\r\n\
                  Content-Transfer-Encoding: base64\r\n\r\n",
            );
            bytes.extend_from_slice(&hostile_png());
            bytes.extend_from_slice(b"\r\n");
        }
    }
    for b in nested.iter().rev() {
        bytes.extend_from_slice(format!("--{b}--\r\n").as_bytes());
    }
    mhtml_close(&mut bytes);
    let r = hostile_read(
        "mhtml_nested_5",
        "nested.mhtml",
        bytes,
        None,
        MHTML_NESTED_READS,
    );
    assert_eq!(r.completeness(), Completeness::Complete);
    assert!(r.text.contains("After the hostile part."));
    assert!(r.has_loss("nested deeper than 4 levels"), "{:?}", r.losses);

    // A boundary that never comes again: the last part, which has no header block, runs to
    // the end of the file (8 MiB), and the missing close is said.
    let mut bytes = mhtml_top().into_bytes();
    mhtml_root(&mut bytes, "<p>Unterminated.</p>");
    bytes.extend_from_slice(format!("--{MHTML_BOUNDARY}\r\n\r\n").as_bytes());
    bytes.resize(bytes.len() + 8 * MB, b'y');
    let r = hostile_read(
        "mhtml_unterminated",
        "open.mhtml",
        bytes,
        None,
        MHTML_UNTERMINATED_READS,
    );
    assert_eq!(r.completeness(), Completeness::Complete);
    assert!(r.text.contains("After the hostile part."));
    assert!(r.has_loss("no closing delimiter"), "{:?}", r.losses);

    // 200,000 pictures that name one part: the part is looked up and read once, every place
    // shares its asset. (A million pictures pass the heap bound of this test in any page, with
    // or without parts: their model is the cost, not the archive.)
    let mut bytes = mhtml_top().into_bytes();
    mhtml_root(&mut bytes, &"<img src=\"cid:x@y\">".repeat(200_000));
    mhtml_part(
        &mut bytes,
        "Content-Type: image/png\r\nContent-ID: <x@y>\r\nContent-Transfer-Encoding: base64\r\n",
        &hostile_png(),
    );
    mhtml_close(&mut bytes);
    let r = hostile_read(
        "mhtml_one_part_200k_times",
        "one.mhtml",
        bytes,
        None,
        MHTML_ONE_PART_READS,
    );
    let doc = r.result.document.as_ref().expect("a document");
    assert_eq!(doc.assets.len(), 1);
    assert_eq!(r.page().mhtml.as_ref().map(|m| m.unused_parts), Some(0));

    // A quoted-printable root of 72 MiB that decodes to 24 MiB: the part cap is on the decoded
    // size, so the page is read.
    let mut bytes = mhtml_top().into_bytes();
    bytes.extend_from_slice(
        format!(
            "--{MHTML_BOUNDARY}\r\nContent-Type: text/html\r\n\
             Content-Transfer-Encoding: quoted-printable\r\n\r\n<p>Before the hostile part.</p><p>"
        )
        .as_bytes(),
    );
    for _ in 0..(24 * MB / 64) {
        bytes.extend_from_slice("=41".repeat(64).as_bytes());
        bytes.extend_from_slice(b"=\r\n");
    }
    bytes.extend_from_slice(b"</p><p>After the hostile part.</p>\r\n");
    mhtml_close(&mut bytes);
    let r = hostile_read(
        "mhtml_huge_qp_root",
        "qp.mhtml",
        bytes,
        None,
        MHTML_QP_READS,
    );
    assert!(r.text.contains("After the hostile part."));

    // A root page of 65 MiB: over the part cap of 64 MiB, it is not decoded, and the read
    // fails with one Error loss.
    let mut bytes = mhtml_top().into_bytes();
    bytes.extend_from_slice(
        format!("--{MHTML_BOUNDARY}\r\nContent-Type: text/html\r\n\r\n").as_bytes(),
    );
    bytes.resize(bytes.len() + 65 * MB, b'z');
    bytes.extend_from_slice(b"\r\n");
    mhtml_close(&mut bytes);
    let (result, seen, took, peak) = read_html("big.mhtml", bytes, None);
    eprintln!(
        "mhtml_root_over_cap: {seen} clock readings, peak heap {} MiB in {took:?}",
        peak >> 20
    );
    assert!(took < SAFETY);
    assert!((peak as u64) < RSS_BOUND);
    assert_eq!(result.completeness, Completeness::Failed);
    let doc = result.document.as_ref().expect("a document");
    let errors: Vec<_> = doc
        .losses
        .iter()
        .filter(|l| l.severity == rezzer_model::Severity::Error)
        .collect();
    assert_eq!(errors.len(), 1, "{:?}", doc.losses);
    assert!(
        errors[0].what.contains("over the part limit"),
        "{:?}",
        errors[0]
    );
}

/// The clock readings of the MHTML archives, measured once (see [`hostile_read`]).
const MHTML_PARTS_READS: u64 = 22;
const MHTML_NESTED_READS: u64 = 21;
const MHTML_UNTERMINATED_READS: u64 = 22;
const MHTML_ONE_PART_READS: u64 = 400_077;
const MHTML_QP_READS: u64 = 405;
