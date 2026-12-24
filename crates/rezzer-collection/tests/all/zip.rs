// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! ZIP archives as levels of a collection. Every archive is built here; none is downloaded.

use crate::common;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use crate::common::{
    counting_pipeline, counting_pipeline_with, mark_encrypted, rename_in_zip, zip_of, zip_stored,
};
use rezzer_collection::{
    ConvertError, ConvertOptions, ConvertSource, Entry, JournalKind, ProgressCell, RunFile,
    RunReport, RunStatus, TestHooks, convert, load,
};
use rezzer_model::FormatId;
use rezzer_pipeline::{Config, Folder, Pipeline, Request};

const AT: &str = "2026-01-01T00:00:00Z";

fn request() -> Request {
    Request {
        generated_at: Some(AT.to_string()),
        ..Request::default()
    }
}

fn opts_for(source: ConvertSource, out: &Path) -> ConvertOptions {
    ConvertOptions {
        source,
        output: out.to_path_buf(),
        request: request(),
        workers: 1,
        include_hidden: false,
        progress: Arc::new(ProgressCell::new()),
        hooks: TestHooks::default(),
    }
}

fn opts(src: &Path, out: &Path) -> ConvertOptions {
    opts_for(ConvertSource::Path(src.to_path_buf()), out)
}

/// A temp dir with a source folder `src` (made) and an output path `out`.
fn dirs() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let out = dir.path().join("out");
    (dir, src, out)
}

fn entries(run: &Path) -> BTreeMap<String, Entry> {
    let state = Folder::open(&run.join(".rezzer")).unwrap().unwrap();
    load(&state).unwrap().entries
}

fn not_read(run: &Path) -> Vec<(String, String)> {
    entries(run)
        .into_iter()
        .filter(|(_, e)| e.kind == JournalKind::NotRead)
        .map(|(k, e)| (k, e.why.unwrap_or_default()))
        .collect()
}

fn units(run: &Path) -> Vec<String> {
    entries(run)
        .into_iter()
        .filter(|(_, e)| e.kind == JournalKind::Unit)
        .map(|(k, _)| k)
        .collect()
}

/// Every file under `root`, relative, with its bytes.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(list) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in list {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let rel = path.strip_prefix(root).unwrap().to_path_buf();
                files.insert(rel, std::fs::read(&path).unwrap_or_default());
            }
        }
    }
    files
}

fn run(p: &Pipeline, o: &ConvertOptions) -> RunReport {
    let r = convert(p, o).unwrap();
    assert_eq!(r.status, RunStatus::Done, "{:?}", r.message);
    r
}

/// Records the events hook's lines.
fn recorded() -> (TestHooks, Arc<Mutex<Vec<String>>>) {
    let events = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = events.clone();
    let hooks = TestHooks {
        events: Some(Arc::new(move |e: &str| {
            sink.lock().unwrap().push(e.to_string())
        })),
        ..TestHooks::default()
    };
    (hooks, events)
}

fn docs_zip() -> Vec<u8> {
    zip_of(&[
        ("a.txt", b"alpha\n"),
        ("specs/", b""),
        ("specs/b.txt", b"bravo\n"),
    ])
}

#[test]
fn a_zip_becomes_a_level_with_one_unit_per_member() {
    let (_dir, src, out) = dirs();
    std::fs::write(src.join("docs.zip"), docs_zip()).unwrap();
    std::fs::write(src.join("c.txt"), "charlie\n").unwrap();
    let (p, reads) = counting_pipeline("1");
    let r = run(&p, &opts(&src, &out));
    assert_eq!(reads.load(Ordering::SeqCst), 3);
    assert_eq!(
        units(&r.run_dir),
        [
            "src/c.txt",
            "src/docs.zip/a.txt",
            "src/docs.zip/specs/b.txt"
        ]
    );
    let e = entries(&r.run_dir);
    // The archive and its folder are levels, the directory entry is no unit.
    assert_eq!(e["src/docs.zip"].kind, JournalKind::Level);
    assert_eq!(e["src/docs.zip/specs"].kind, JournalKind::Level);
    assert!(
        e["src/docs.zip/a.txt"].stamp.starts_with("z:"),
        "{:?}",
        e["src/docs.zip/a.txt"]
    );
    assert!(!out.join("src/docs.zip.md").exists());
    assert!(out.join("src/docs.zip/_overview.md").is_file());
    let zip = quoted_path(&src.join("docs.zip"));
    let md = std::fs::read_to_string(out.join("src/docs.zip/specs/b.txt.md")).unwrap();
    let resource = format!("resource: \"{zip}#specs/b.txt\"");
    assert!(md.contains(&resource), "{md}");
    assert!(md.contains(&format!("container: \"{zip}\"")), "{md}");
    assert!(md.contains("container_member: \"specs/b.txt\""), "{md}");
    assert!(md.contains("address: \"src/docs.zip/specs/b.txt\""), "{md}");
    assert_eq!(r.summary.units, 3);
    assert_eq!(r.summary.not_read, 0);
}

#[test]
fn a_top_level_zip_source_is_one_run() {
    let dir = tempfile::tempdir().unwrap();
    let zip = dir.path().join("docs.zip");
    let bytes = docs_zip();
    std::fs::write(&zip, &bytes).unwrap();
    let out = dir.path().join("out");
    let (p, _) = counting_pipeline("1");
    let r = run(&p, &opts(&zip, &out));
    assert_eq!(r.run_dir, out.join("docs.zip"));
    assert!(out.join("docs.zip/_overview.md").is_file());
    assert!(out.join("docs.zip/specs/b.txt.md").is_file());
    let state = Folder::open(&r.run_dir.join(".rezzer")).unwrap().unwrap();
    let file = RunFile::load(&state).unwrap().unwrap();
    use sha2::Digest;
    let sha: String = sha2::Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(file.source_sha256.as_deref(), Some(sha.as_str()));
    assert_eq!(r.summary.units, 2);
}

#[test]
fn a_zip_given_as_bytes_is_one_run() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    let bytes = |b: Vec<u8>| ConvertSource::Bytes {
        name: "docs.zip".to_string(),
        bytes: b,
    };
    let (p, reads) = counting_pipeline("1");
    let r = run(&p, &opts_for(bytes(docs_zip()), &out));
    assert_eq!(r.run_dir, out.join("docs.zip"));
    let state = Folder::open(&r.run_dir.join(".rezzer")).unwrap().unwrap();
    let file = RunFile::load(&state).unwrap().unwrap();
    assert_eq!(file.source, "data:docs.zip");
    assert!(file.source_sha256.is_some());
    let md = std::fs::read_to_string(out.join("docs.zip/a.txt.md")).unwrap();
    assert!(md.contains("resource: \"data:docs.zip#a.txt\""), "{md}");
    // The same bytes again resume: everything is unchanged.
    let again = run(&p, &opts_for(bytes(docs_zip()), &out));
    assert_eq!(again.summary.unchanged, again.summary.units);
    assert_eq!(again.summary.units, 2);
    assert_eq!(reads.load(Ordering::SeqCst), 2);
    // Other bytes under the same name are another source.
    let other = zip_of(&[("a.txt", b"other\n")]);
    let err = convert(&p, &opts_for(bytes(other), &out)).unwrap_err();
    assert!(matches!(err, ConvertError::OtherSource { .. }), "{err}");
    // Bytes that are not a ZIP archive are no collection.
    let err = convert(&p, &opts_for(bytes(b"just text\n".to_vec()), &out)).unwrap_err();
    assert!(matches!(err, ConvertError::NotAContainer(_)), "{err}");
}

#[test]
fn traversal_absolute_and_drive_names_are_losses_not_files() {
    let (dir, src, out) = dirs();
    std::fs::write(
        src.join("bad.zip"),
        zip_stored(&[
            ("../evil.txt", b"1"),
            ("/etc/x", b"2"),
            ("C:\\x", b"3"),
            ("ok.txt", b"4"),
        ]),
    )
    .unwrap();
    let before: Vec<PathBuf> = snapshot(dir.path()).into_keys().collect();
    let (p, _) = counting_pipeline("1");
    let r = run(&p, &opts(&src, &out));
    let lines = not_read(&r.run_dir);
    let whys: Vec<&str> = lines.iter().map(|(_, w)| w.as_str()).collect();
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(
        whys.contains(&"name climbs out with .., not read"),
        "{whys:?}"
    );
    assert_eq!(
        whys.iter()
            .filter(|w| **w == "name is an absolute path, not read")
            .count(),
        2,
        "{whys:?}"
    );
    assert_eq!(units(&r.run_dir), ["src/bad.zip/ok.txt"]);
    // Nothing was written outside the run folder: every new file lies in out/src.
    for path in snapshot(dir.path()).into_keys() {
        if before.contains(&path) {
            continue;
        }
        assert!(path.starts_with("out/src"), "{}", path.display());
    }
    // No raw NUL or line break of an entry name reaches a page.
    for (path, bytes) in snapshot(&r.run_dir) {
        if path.starts_with(".rezzer") {
            continue;
        }
        assert!(!bytes.contains(&0), "{}", path.display());
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains("evil.txt\n../"), "{}", path.display());
    }
}

/// A NUL byte in a name makes the archive damaged: it is listed with the reason, its files are
/// not read and the NUL reaches no page.
#[test]
fn a_nul_byte_in_a_name_is_a_loss_for_the_archive() {
    let (_dir, src, out) = dirs();
    let zip = zip_stored(&[("ok.txt", b"1"), ("a\0b", b"2")]);
    std::fs::write(src.join("zero.zip"), zip).unwrap();
    let (p, _) = counting_pipeline("1");
    let r = run(&p, &opts(&src, &out));
    let lines = not_read(&r.run_dir);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].0, "src//zero.zip");
    assert!(
        lines[0].1.contains("filename contains null byte"),
        "{lines:?}"
    );
    for (path, bytes) in snapshot(&r.run_dir) {
        let page = !path.starts_with(".rezzer");
        assert!(!page || !bytes.contains(&0), "{}", path.display());
    }
}

#[test]
fn a_symlink_entry_is_not_followed() {
    use std::io::Write;
    use zip::write::{SimpleFileOptions, ZipWriter};
    let (_dir, src, out) = dirs();
    let mut w = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    w.add_symlink("link.txt", "/etc/passwd", SimpleFileOptions::default())
        .unwrap();
    w.start_file("plain.txt", SimpleFileOptions::default())
        .unwrap();
    w.write_all(b"plain\n").unwrap();
    std::fs::write(src.join("l.zip"), w.finish().unwrap().into_inner()).unwrap();
    let (p, _) = counting_pipeline("1");
    let r = run(&p, &opts(&src, &out));
    assert_eq!(
        not_read(&r.run_dir),
        [(
            "src/l.zip//link.txt".to_string(),
            "symbolic link, not followed".to_string()
        )]
    );
    assert!(!out.join("src/l.zip/link.txt.md").exists());
    assert_eq!(units(&r.run_dir), ["src/l.zip/plain.txt"]);
}

#[test]
fn duplicate_names_make_the_zip_one_not_read_line() {
    let (_dir, src, out) = dirs();
    let mut bytes = zip_stored(&[("a.txt", b"first"), ("b.txt", b"second")]);
    assert_eq!(rename_in_zip(&mut bytes, b"b.txt", b"a.txt"), 2);
    std::fs::write(src.join("dup.zip"), bytes).unwrap();
    std::fs::write(src.join("c.txt"), "charlie\n").unwrap();
    let (p, _) = counting_pipeline("1");
    let r = run(&p, &opts(&src, &out));
    let lines = not_read(&r.run_dir);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].0, "src//dup.zip");
    assert!(lines[0].1.contains("duplicate"), "{lines:?}");
    assert_eq!(units(&r.run_dir), ["src/c.txt"]);
    assert!(!out.join("src/dup.zip").exists());
}

#[test]
fn an_encrypted_member_is_a_loss() {
    let (_dir, src, out) = dirs();
    let mut bytes = zip_stored(&[("secret.txt", b"classified"), ("open.txt", b"public")]);
    mark_encrypted(&mut bytes, b"secret.txt");
    std::fs::write(src.join("e.zip"), bytes).unwrap();
    let (p, reads) = counting_pipeline("1");
    let r = run(&p, &opts(&src, &out));
    assert_eq!(
        not_read(&r.run_dir),
        [(
            "src/e.zip//secret.txt".to_string(),
            "encrypted, no password given".to_string()
        )]
    );
    assert_eq!(units(&r.run_dir), ["src/e.zip/open.txt"]);
    assert_eq!(reads.load(Ordering::SeqCst), 1);
}

#[test]
fn ratio_bomb_member_is_a_loss_and_the_rest_is_read() {
    let (_dir, src, out) = dirs();
    let zeros = vec![b'a'; 1 << 20];
    std::fs::write(
        src.join("bomb.zip"),
        zip_of(&[("bomb.txt", &zeros), ("ok.txt", b"fine\n")]),
    )
    .unwrap();
    let (p, reads) = counting_pipeline("1");
    let r = run(&p, &opts(&src, &out));
    let lines = not_read(&r.run_dir);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].0, "src/bomb.zip/bomb.txt");
    assert!(lines[0].1.contains("compression ratio"), "{lines:?}");
    assert!(lines[0].1.contains("max_ratio"), "{lines:?}");
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    assert!(out.join("src/bomb.zip/ok.txt.md").is_file());
    assert!(!out.join("src/bomb.zip/bomb.txt.md").exists());
    // Moved the other way: a ratio limit above the bomb's ratio reads it.
    let config = Config {
        limits: rezzer_limits::Limits {
            max_ratio: 100_000,
            ..rezzer_limits::Limits::default()
        },
        ..Config::default()
    };
    let p = counting_pipeline_with("1", reads.clone(), config);
    let out2 = out.with_file_name("out2");
    let r = run(&p, &opts(&src, &out2));
    assert!(not_read(&r.run_dir).is_empty());
    assert_eq!(units(&r.run_dir).len(), 2);
}

/// `n` bytes that do not compress.
fn noise(n: usize, seed: u64) -> Vec<u8> {
    let mut x = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            // Printable, so the member is text for the counting reader.
            b'a' + (x % 26) as u8
        })
        .collect()
}

#[test]
fn total_unpacked_cap_stops_further_members() {
    let (dir, src, _) = dirs();
    let (a, b, c) = (noise(1 << 20, 1), noise(1 << 20, 2), noise(1 << 20, 3));
    std::fs::write(
        src.join("big.zip"),
        zip_stored(&[("a.txt", &a), ("b.txt", &b), ("c.txt", &c)]),
    )
    .unwrap();
    let with = |max: u64, out: &str| {
        let config = Config {
            limits: rezzer_limits::Limits {
                max_container_bytes: max,
                ..rezzer_limits::Limits::default()
            },
            ..Config::default()
        };
        let p = counting_pipeline_with("1", Arc::default(), config);
        run(&p, &opts(&src, &dir.path().join(out)))
    };
    let r = with(5 << 19, "small");
    assert_eq!(
        units(&r.run_dir),
        ["src/big.zip/a.txt", "src/big.zip/b.txt"]
    );
    let lines = not_read(&r.run_dir);
    assert_eq!(lines.len(), 1, "{lines:?}");
    // Decided from the directory before anything is unpacked: a line of the walk.
    assert_eq!(lines[0].0, "src/big.zip//c.txt");
    assert!(lines[0].1.contains("max_container_bytes"), "{lines:?}");
    // The same archive again gives the same cut, and nothing is read again.
    let before = snapshot(&dir.path().join("small/src"));
    let again = with(5 << 19, "small");
    assert_eq!(again.summary.read, 0);
    assert_eq!(
        units(&again.run_dir),
        ["src/big.zip/a.txt", "src/big.zip/b.txt"]
    );
    assert_eq!(not_read(&again.run_dir), lines);
    let mut after = snapshot(&dir.path().join("small/src"));
    let mut before = before;
    before.retain(|p, _| !p.starts_with(".rezzer"));
    after.retain(|p, _| !p.starts_with(".rezzer"));
    assert_eq!(before, after);
    let r = with(4 << 20, "large");
    assert_eq!(units(&r.run_dir).len(), 3);
    assert!(not_read(&r.run_dir).is_empty());
}

#[test]
fn an_unchanged_zip_is_not_opened_and_nothing_is_removed() {
    let (_dir, src, out) = dirs();
    std::fs::write(src.join("docs.zip"), docs_zip()).unwrap();
    let (p, reads) = counting_pipeline("1");
    let first = run(&p, &opts(&src, &out));
    assert_eq!(reads.load(Ordering::SeqCst), 2);
    let files_before = snapshot(&out.join("src"));

    let (hooks, events) = recorded();
    let second = run(
        &p,
        &ConvertOptions {
            hooks,
            ..opts(&src, &out)
        },
    );
    assert_eq!(reads.load(Ordering::SeqCst), 2);
    assert!(
        !events
            .lock()
            .unwrap()
            .iter()
            .any(|e| e.starts_with("open ")),
        "{:?}",
        events.lock().unwrap()
    );
    assert_eq!(second.summary.removed, 0);
    assert_eq!(second.summary.units, 2);
    assert_eq!(second.summary.unchanged, 2);
    assert_eq!(
        entries(&first.run_dir).len(),
        entries(&second.run_dir).len()
    );
    assert!(out.join("src/docs.zip/a.txt.md").is_file());
    assert!(out.join("src/docs.zip/specs/b.txt.md").is_file());
    let mut files_after = snapshot(&out.join("src"));
    // Only the state may differ.
    files_after.retain(|p, _| !p.starts_with(".rezzer"));
    let mut files_before = files_before;
    files_before.retain(|p, _| !p.starts_with(".rezzer"));
    assert_eq!(files_before, files_after);

    // One member changed, one gone: only the changed one is read, the gone one is removed.
    std::fs::write(
        src.join("docs.zip"),
        zip_of(&[("a.txt", b"alpha two\n"), ("specs/", b"")]),
    )
    .unwrap();
    let (hooks, events) = recorded();
    let third = run(
        &p,
        &ConvertOptions {
            hooks,
            ..opts(&src, &out)
        },
    );
    assert!(
        events
            .lock()
            .unwrap()
            .iter()
            .any(|e| e == "open src/docs.zip")
    );
    assert_eq!(reads.load(Ordering::SeqCst), 3);
    assert_eq!(third.summary.removed, 1);
    assert!(!out.join("src/docs.zip/specs/b.txt.md").exists());
    assert!(
        out.join("src/.rezzer/removed/src/docs.zip/specs/b.txt.md")
            .is_file()
    );
}

#[test]
fn a_reader_bump_reads_every_member_again() {
    let (_dir, src, out) = dirs();
    std::fs::write(src.join("docs.zip"), docs_zip()).unwrap();
    let (p, reads) = counting_pipeline("1");
    run(&p, &opts(&src, &out));
    let p2 = counting_pipeline_with("2", reads.clone(), Config::default());
    let r = run(&p2, &opts(&src, &out));
    assert_eq!(reads.load(Ordering::SeqCst), 4);
    assert_eq!(r.summary.read, 2);
}

#[test]
fn large_members_spill_and_small_ones_do_not() {
    let (dir, src, _) = dirs();
    let csv = b"a,b,c\n1,2,3\n4,5,6\n7,8,9\n10,11,1\n";
    assert_eq!(csv.len(), 32);
    std::fs::write(
        src.join("m.zip"),
        zip_of(&[("x.csv", csv), ("s.txt", b"small\n")]),
    )
    .unwrap();
    let tmp = |out: &Path| out.join("src/.rezzer/tmp");
    let (p, _) = counting_pipeline("1");
    let out = dir.path().join("default");
    let r = run(&p, &opts(&src, &out));
    assert_eq!(r.spills, 0);
    assert_eq!(std::fs::read_dir(tmp(&out)).unwrap().count(), 0);

    let out = dir.path().join("small");
    let r = run(
        &p,
        &ConvertOptions {
            hooks: TestHooks {
                member_in_memory_max: Some(16),
                ..TestHooks::default()
            },
            ..opts(&src, &out)
        },
    );
    assert_eq!(r.spills, 1);
    assert_eq!(std::fs::read_dir(tmp(&out)).unwrap().count(), 0);
    // The member is detected under its own name, never the temporary file's.
    let e = entries(&r.run_dir);
    assert_eq!(
        e["src/m.zip/x.csv"].format,
        Some(FormatId::Csv),
        "{:?}",
        e["src/m.zip/x.csv"]
    );
}

#[test]
fn a_spilled_member_reads_like_one_in_memory() {
    let (dir, src, _) = dirs();
    std::fs::write(
        src.join("m.zip"),
        zip_of(&[("big.txt", &noise(4096, 9)[..])]),
    )
    .unwrap();
    let (p, _) = counting_pipeline("1");
    let a = dir.path().join("a");
    run(&p, &opts(&src, &a));
    let b = dir.path().join("b");
    let r = run(
        &p,
        &ConvertOptions {
            hooks: TestHooks {
                member_in_memory_max: Some(16),
                ..TestHooks::default()
            },
            ..opts(&src, &b)
        },
    );
    assert_eq!(r.spills, 1);
    let in_memory = std::fs::read(a.join("src/m.zip/big.txt.md")).unwrap();
    let spilled = std::fs::read(b.join("src/m.zip/big.txt.md")).unwrap();
    assert_eq!(
        String::from_utf8_lossy(&in_memory),
        String::from_utf8_lossy(&spilled)
    );
    let (ea, eb) = (entries(&a.join("src")), entries(&b.join("src")));
    assert_eq!(ea["src/m.zip/big.txt"], eb["src/m.zip/big.txt"]);
}

/// A minimal OOXML word document: a ZIP file that is one document.
fn docx() -> Vec<u8> {
    zip_of(&[
        (
            "[Content_Types].xml",
            br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#,
        ),
        ("word/document.xml", b"<w:document/>"),
    ])
}

#[test]
fn a_packaged_document_stays_one_unit() {
    let (dir, src, out) = dirs();
    std::fs::write(src.join("letter.docx"), docx()).unwrap();
    let (p, _) = counting_pipeline("1");
    let r = run(&p, &opts(&src, &out));
    let e = entries(&r.run_dir);
    assert_eq!(e["src/letter.docx"].kind, JournalKind::Unit);
    assert!(!e.contains_key("src/letter.docx/word"));
    // As a source of its own it is one file, not a collection.
    let file = dir.path().join("letter.docx");
    std::fs::write(&file, docx()).unwrap();
    let err = convert(&p, &opts(&file, &dir.path().join("o2"))).unwrap_err();
    assert!(matches!(err, ConvertError::NotAContainer(_)), "{err}");
}

#[test]
fn a_zip_larger_than_max_file_bytes_is_still_walked() {
    let (_dir, src, out) = dirs();
    let bytes = zip_stored(&[
        ("a.txt", b"alpha\n"),
        ("b.txt", b"bravo\n"),
        ("c.txt", b"charlie\n"),
    ]);
    let max = 200;
    assert!(bytes.len() as u64 > max);
    std::fs::write(src.join("z.zip"), bytes).unwrap();
    let config = Config {
        limits: rezzer_limits::Limits {
            max_file_bytes: max,
            ..rezzer_limits::Limits::default()
        },
        ..Config::default()
    };
    let p = counting_pipeline_with("1", Arc::default(), config);
    let r = run(&p, &opts(&src, &out));
    assert_eq!(units(&r.run_dir).len(), 3);
    // A member over the file limit is a loss that names it.
    std::fs::write(
        src.join("z.zip"),
        zip_stored(&[("a.txt", &[b'a'; 300][..])]),
    )
    .unwrap();
    let r = run(&p, &opts(&src, &out));
    let lines = not_read(&r.run_dir);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].1.contains("max_file_bytes"), "{lines:?}");
}

#[test]
fn a_zip_named_like_a_unit_output_gets_its_own_level_name() {
    let (_dir, src, out) = dirs();
    std::fs::write(src.join("foo"), "foo text\n").unwrap();
    std::fs::write(src.join("foo.md"), docs_zip()).unwrap();
    let (p, _) = counting_pipeline("1");
    let r = run(&p, &opts(&src, &out));
    let e = entries(&r.run_dir);
    let level = e
        .values()
        .find(|e| e.kind == JournalKind::Level && e.source == "foo.md")
        .expect("the archive is a level");
    // The level never takes the name the unit `foo` writes.
    assert_ne!(level.address, "src/foo.md");
    assert!(out.join("src/foo.md").is_file());
    assert!(
        std::fs::read_to_string(out.join("src/foo.md"))
            .unwrap()
            .contains("foo text")
    );
    let member = format!("{}/a.txt", level.address);
    assert_eq!(e[&member].kind, JournalKind::Unit);
}

#[test]
fn a_path_that_turns_into_a_zip_and_back_keeps_track_of_its_outputs() {
    let (_dir, src, out) = dirs();
    let (p, _) = counting_pipeline("1");
    std::fs::write(src.join("x.dat"), "plain text\n").unwrap();
    run(&p, &opts(&src, &out));
    assert!(out.join("src/x.dat.md").is_file());
    std::fs::write(src.join("x.dat"), docs_zip()).unwrap();
    let r = run(&p, &opts(&src, &out));
    assert_eq!(entries(&r.run_dir)["src/x.dat"].kind, JournalKind::Level);
    assert!(!out.join("src/x.dat.md").exists());
    assert!(out.join("src/.rezzer/removed/src/x.dat.md").is_file());
    assert!(out.join("src/x.dat/a.txt.md").is_file());
    std::fs::write(src.join("x.dat"), "text again\n").unwrap();
    let r = run(&p, &opts(&src, &out));
    let e = entries(&r.run_dir);
    assert_eq!(e["src/x.dat"].kind, JournalKind::Unit);
    assert!(!e.contains_key("src/x.dat/a.txt"));
    assert!(out.join("src/x.dat.md").is_file());
    assert!(!out.join("src/x.dat/a.txt.md").exists());
    assert!(!out.join("src/x.dat/_overview.md").exists());
    // Every output any line named is either named now or in removed/.
    for e in e.values() {
        for o in e.outputs.iter().chain(&e.pending) {
            assert!(out.join(&o.path).exists(), "{}", o.path);
        }
    }
}

#[test]
fn a_damaged_top_level_zip_is_a_run_with_one_not_read_line() {
    let dir = tempfile::tempdir().unwrap();
    let zip = dir.path().join("dup.zip");
    let mut bytes = zip_stored(&[("a.txt", b"first"), ("b.txt", b"second")]);
    rename_in_zip(&mut bytes, b"b.txt", b"a.txt");
    std::fs::write(&zip, bytes).unwrap();
    let out = dir.path().join("out");
    let (p, _) = counting_pipeline("1");
    let r = run(&p, &opts(&zip, &out));
    let lines = not_read(&r.run_dir);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].0, "dup.zip//");
    assert!(lines[0].1.contains("damaged ZIP archive"), "{lines:?}");
    assert!(out.join("dup.zip/_overview.md").is_file());
}

#[cfg(unix)]
#[test]
fn an_unreadable_zip_keeps_its_old_outputs() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, src, out) = dirs();
    let zip = src.join("docs.zip");
    std::fs::write(&zip, docs_zip()).unwrap();
    let (p, _) = counting_pipeline("1");
    run(&p, &opts(&src, &out));
    // Changed and then not readable: the walk cannot open it.
    std::fs::write(&zip, zip_of(&[("a.txt", b"new\n")])).unwrap();
    std::fs::set_permissions(&zip, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::File::open(&zip).is_ok() {
        // Running as a user who reads anything: nothing to check.
        std::fs::set_permissions(&zip, std::fs::Permissions::from_mode(0o644)).unwrap();
        return;
    }
    let r = run(&p, &opts(&src, &out));
    std::fs::set_permissions(&zip, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(r.summary.removed, 0);
    assert!(out.join("src/docs.zip/specs/b.txt.md").is_file());
}

#[test]
fn a_run_cut_inside_a_zip_says_so_and_the_next_run_reads_the_rest() {
    let (_dir, src, out) = dirs();
    std::fs::write(
        src.join("docs.zip"),
        zip_of(&[
            ("a.txt", b"alpha\n"),
            ("b.txt", b"bravo\n"),
            ("c.txt", b"charlie\n"),
        ]),
    )
    .unwrap();
    let (p, reads) = counting_pipeline("1");
    let req = request();
    let cancel = req.cancel.clone();
    let hooks = TestHooks {
        before_read: Some(Arc::new(move |address: &str| {
            if address.ends_with("b.txt") {
                cancel.cancel();
            }
        })),
        ..TestHooks::default()
    };
    let r = convert(
        &p,
        &ConvertOptions {
            request: req,
            hooks,
            ..opts(&src, &out)
        },
    )
    .unwrap();
    assert_eq!(r.status, RunStatus::Stopped);
    let overview = std::fs::read_to_string(out.join("src/docs.zip/_overview.md")).unwrap();
    assert!(
        overview.contains(rezzer_render::LABEL_NOT_FINISHED),
        "{overview}"
    );
    // The level line has no stamp yet, so the next run opens the archive and reads the rest.
    assert_eq!(entries(&r.run_dir)["src/docs.zip"].stamp, "");
    let before = reads.load(Ordering::SeqCst);
    let r = run(&p, &opts(&src, &out));
    assert_eq!(units(&r.run_dir).len(), 3);
    assert!(reads.load(Ordering::SeqCst) > before);
    assert!(entries(&r.run_dir)["src/docs.zip"].stamp.starts_with("f:"));
    let overview = std::fs::read_to_string(out.join("src/docs.zip/_overview.md")).unwrap();
    assert!(
        !overview.contains(rezzer_render::LABEL_NOT_FINISHED),
        "{overview}"
    );
}

#[test]
fn hidden_and_deep_members_are_losses() {
    let (_dir, src, out) = dirs();
    std::fs::write(
        src.join("h.zip"),
        zip_of(&[
            ("__MACOSX/._a.txt", b"x"),
            (".hidden/a.txt", b"x"),
            (".hidden/b.txt", b"x"),
            ("d1/d2/d3/deep.txt", b"x"),
            ("top.txt", b"top\n"),
        ]),
    )
    .unwrap();
    let config = Config {
        limits: rezzer_limits::Limits {
            // src is level 0, h.zip level 1, d1 level 2, d2 level 3.
            max_walk_depth: 3,
            ..rezzer_limits::Limits::default()
        },
        ..Config::default()
    };
    let p = counting_pipeline_with("1", Arc::default(), config);
    let r = run(&p, &opts(&src, &out));
    let lines = not_read(&r.run_dir);
    let keys: Vec<&str> = lines.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(
        keys,
        [
            "src/h.zip//.hidden",
            "src/h.zip/__MACOSX//._a.txt",
            "src/h.zip/d1/d2//d3",
        ],
        "{lines:?}"
    );
    assert_eq!(units(&r.run_dir), ["src/h.zip/top.txt"]);

    // The same archive again with hidden entries: it is walked again, not skipped as unchanged.
    let r = run(
        &p,
        &ConvertOptions {
            include_hidden: true,
            ..opts(&src, &out)
        },
    );
    let all = units(&r.run_dir);
    // `._a.txt` and the two members of `.hidden/` are units now (with hashed leaves).
    assert_eq!(all.len(), 4, "{all:?}");
    let e = entries(&r.run_dir);
    let sources: Vec<&str> = all.iter().map(|u| e[u].source.as_str()).collect();
    assert!(sources.contains(&"h.zip/__MACOSX/._a.txt"), "{sources:?}");
    assert!(sources.contains(&"h.zip/.hidden/b.txt"), "{sources:?}");
    // And back: the hidden members go again.
    let r = run(&p, &opts(&src, &out));
    assert_eq!(units(&r.run_dir), ["src/h.zip/top.txt"]);

    // A deeper walk limit reads the deep member.
    let config = Config {
        limits: rezzer_limits::Limits {
            max_walk_depth: 4,
            ..rezzer_limits::Limits::default()
        },
        ..Config::default()
    };
    let p = counting_pipeline_with("1", Arc::default(), config);
    let r = run(&p, &opts(&src, &out));
    assert!(units(&r.run_dir).contains(&"src/h.zip/d1/d2/d3/deep.txt".to_string()));
}

#[test]
fn an_archive_behind_other_bytes_is_one_not_read_line() {
    let (dir, src, out) = dirs();
    let mut bytes = b"\x01\x02\x03\x04STUB\x00\x00\x00\x00".to_vec();
    bytes.extend(zip_stored(&[("a.txt", b"alpha\n")]));
    std::fs::write(src.join("setup.bin"), &bytes).unwrap();
    let (p, reads) = counting_pipeline("1");
    let r = run(&p, &opts(&src, &out));
    let lines = not_read(&r.run_dir);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].0, "src//setup.bin");
    assert!(lines[0].1.contains("data before the archive"), "{lines:?}");
    assert_eq!(reads.load(Ordering::SeqCst), 0);
    assert!(units(&r.run_dir).is_empty());
    // As a source of its own it is a run with that one line.
    let file = dir.path().join("setup.bin");
    std::fs::write(&file, &bytes).unwrap();
    let r = run(&p, &opts(&file, &dir.path().join("o2")));
    let lines = not_read(&r.run_dir);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].1.contains("data before the archive"), "{lines:?}");
}

#[test]
fn member_names_follow_the_collection_naming_rules() {
    let (_dir, src, out) = dirs();
    std::fs::write(
        src.join("n.zip"),
        zip_stored(&[
            ("Report.txt", b"upper\n"),
            ("report.txt", b"lower\n"),
            ("caf\u{e9}.txt", b"nfc\n"),
            ("cafe\u{301}.txt", b"nfd\n"),
            ("overview", b"o\n"),
            ("not-read", b"n\n"),
        ]),
    )
    .unwrap();
    let (p, _) = counting_pipeline("1");
    let r = run(&p, &opts(&src, &out));
    let all = units(&r.run_dir);
    assert_eq!(all.len(), 6, "{all:?}");
    let e = entries(&r.run_dir);
    // Every member has its own output file, also on a file system that folds case or form.
    let mut outputs: Vec<String> = all
        .iter()
        .map(|u| e[u].outputs[0].path.to_lowercase())
        .collect();
    outputs.sort();
    outputs.dedup();
    assert_eq!(outputs.len(), 6, "{outputs:?}");
    for u in &all {
        assert!(out.join(&e[u].outputs[0].path).is_file(), "{u}");
    }
    // The case pair is hashed, and reserved names never take the level's own pages.
    for name in ["Report.txt", "report.txt", "overview", "not-read"] {
        assert!(
            !e.contains_key(&format!("src/n.zip/{name}")),
            "{name} kept its plain leaf: {all:?}"
        );
    }
    let overview = std::fs::read_to_string(out.join("src/n.zip/_overview.md")).unwrap();
    assert!(
        overview.contains(rezzer_render::HEADING_OVERVIEW),
        "{overview}"
    );
}

#[test]
fn a_reserved_archive_name_gets_a_hashed_run_folder() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    let (p, _) = counting_pipeline("1");
    for name in ["mail", "assets"] {
        let r = run(
            &p,
            &opts_for(
                ConvertSource::Bytes {
                    name: name.to_string(),
                    bytes: docs_zip(),
                },
                &out,
            ),
        );
        assert_ne!(r.address, name);
        assert!(r.address.starts_with(&format!("{name}-")), "{}", r.address);
    }
}

#[test]
fn a_member_name_read_as_cp437_is_a_unit() {
    let (_dir, src, out) = dirs();
    let mut bytes = zip_stored(&[("aXb.txt", b"cp437\n")]);
    // 0x81 is not UTF-8 alone; without the UTF-8 flag it is CP437 for u with diaeresis.
    assert_eq!(rename_in_zip(&mut bytes, b"aXb.txt", b"a\x81b.txt"), 2);
    std::fs::write(src.join("c.zip"), bytes).unwrap();
    let (p, reads) = counting_pipeline("1");
    let r = run(&p, &opts(&src, &out));
    assert!(
        not_read(&r.run_dir).is_empty(),
        "{:?}",
        not_read(&r.run_dir)
    );
    assert_eq!(units(&r.run_dir), ["src/c.zip/a\u{fc}b.txt"]);
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    let md = std::fs::read_to_string(out.join("src/c.zip/a\u{fc}b.txt.md")).unwrap();
    assert!(
        md.contains("container_member: \"a\u{fc}b.txt\"\nname_encoding: \"cp437\"\n"),
        "{md}"
    );
    // A UTF-8 name says nothing about its encoding.
    let (_d2, src2, out2) = dirs();
    std::fs::write(src2.join("u.zip"), zip_of(&[("a.txt", b"a\n")])).unwrap();
    run(&p, &opts(&src2, &out2));
    let md = std::fs::read_to_string(out2.join("src/u.zip/a.txt.md")).unwrap();
    assert!(!md.contains("name_encoding"), "{md}");
}

#[test]
fn the_entry_limit_moves_both_ways_and_keeps_old_outputs() {
    let (_dir, src, out) = dirs();
    std::fs::write(
        src.join("e.zip"),
        zip_of(&[("a.txt", b"a\n"), ("b.txt", b"b\n"), ("c.txt", b"c\n")]),
    )
    .unwrap();
    let with = |max: u64| {
        let config = Config {
            limits: rezzer_limits::Limits {
                max_container_entries: max,
                ..rezzer_limits::Limits::default()
            },
            ..Config::default()
        };
        counting_pipeline_with("1", Arc::default(), config)
    };
    let r = run(&with(3), &opts(&src, &out));
    assert_eq!(units(&r.run_dir).len(), 3);
    let r = run(&with(2), &opts(&src, &out));
    let lines = not_read(&r.run_dir);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].0, "src//e.zip");
    assert!(lines[0].1.contains("max_container_entries"), "{lines:?}");
    // Its contents are unknown now: the old outputs stay.
    assert_eq!(r.summary.removed, 0);
    assert!(out.join("src/e.zip/c.txt.md").is_file());
    let r = run(&with(3), &opts(&src, &out));
    assert!(not_read(&r.run_dir).is_empty());
    assert_eq!(units(&r.run_dir).len(), 3);
}

#[test]
fn a_temporary_file_left_by_a_crash_is_removed() {
    let (_dir, src, out) = dirs();
    std::fs::write(src.join("docs.zip"), docs_zip()).unwrap();
    let (p, _) = counting_pipeline("1");
    let r = run(&p, &opts(&src, &out));
    let left = r
        .run_dir
        .join(".rezzer/tmp/.x.csv.rezzer-1-0-00000000000000ff");
    std::fs::write(&left, b"half a member").unwrap();
    run(&p, &opts(&src, &out));
    assert!(!left.exists());
}

#[test]
fn an_archive_replaced_by_a_folder_and_back_reads_its_files() {
    let (_dir, src, out) = dirs();
    let (p, _) = counting_pipeline("1");
    let md = || std::fs::read_to_string(out.join("src/docs.zip/a.txt.md")).unwrap_or_default();
    std::fs::write(src.join("docs.zip"), zip_of(&[("a.txt", b"zip a\n")])).unwrap();
    run(&p, &opts(&src, &out));
    assert!(md().contains("zip a"), "{}", md());
    // The archive becomes a folder of the same name with the same file in it.
    std::fs::remove_file(src.join("docs.zip")).unwrap();
    std::fs::create_dir(src.join("docs.zip")).unwrap();
    std::fs::write(src.join("docs.zip/a.txt"), "folder a\n").unwrap();
    let r = run(&p, &opts(&src, &out));
    assert!(md().contains("folder a"), "{}", md());
    assert!(md().contains("docs.zip/a.txt\""), "{}", md());
    assert_eq!(
        (r.summary.read, r.summary.removed),
        (1, 1),
        "{:?}",
        r.summary
    );
    assert!(
        not_read(&r.run_dir).is_empty(),
        "{:?}",
        not_read(&r.run_dir)
    );
    let r = run(&p, &opts(&src, &out));
    assert_eq!(
        (r.summary.read, r.summary.unchanged),
        (0, 1),
        "{:?}",
        r.summary
    );
    assert!(md().contains("folder a"), "{}", md());
    // And back to an archive.
    std::fs::remove_dir_all(src.join("docs.zip")).unwrap();
    std::fs::write(src.join("docs.zip"), zip_of(&[("a.txt", b"zip again\n")])).unwrap();
    let r = run(&p, &opts(&src, &out));
    assert!(md().contains("zip again"), "{}", md());
    assert!(md().contains("docs.zip#a.txt\""), "{}", md());
    assert_eq!(
        (r.summary.read, r.summary.removed),
        (1, 1),
        "{:?}",
        r.summary
    );
    let r = run(&p, &opts(&src, &out));
    assert_eq!(
        (r.summary.read, r.summary.unchanged),
        (0, 1),
        "{:?}",
        r.summary
    );
    assert!(md().contains("zip again"), "{}", md());
}

#[test]
fn a_held_output_is_a_not_read_line_that_is_tried_again() {
    let (_dir, src, out) = dirs();
    std::fs::write(src.join("a.txt"), "alpha\n").unwrap();
    std::fs::create_dir_all(out.join("src")).unwrap();
    std::fs::write(out.join("src/a.txt.md"), "my own notes\n").unwrap();
    let (p, reads) = counting_pipeline("1");
    let r = run(&p, &opts(&src, &out));
    let lines = not_read(&r.run_dir);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].0, "src/a.txt");
    assert!(lines[0].1.contains("in the way"), "{lines:?}");
    assert!(units(&r.run_dir).is_empty());
    run(&p, &opts(&src, &out));
    assert_eq!(
        reads.load(Ordering::SeqCst),
        2,
        "a held output is tried again"
    );
    assert_eq!(
        std::fs::read_to_string(out.join("src/a.txt.md")).unwrap(),
        "my own notes\n"
    );
    std::fs::remove_file(out.join("src/a.txt.md")).unwrap();
    let r = run(&p, &opts(&src, &out));
    assert_eq!(units(&r.run_dir), ["src/a.txt"]);
    assert!(not_read(&r.run_dir).is_empty());
}

#[test]
fn a_half_written_archive_keeps_its_outputs_until_it_is_whole() {
    let (_dir, src, out) = dirs();
    let whole = docs_zip();
    let zip = src.join("docs.zip");
    std::fs::write(&zip, &whole).unwrap();
    let (p, reads) = counting_pipeline("1");
    run(&p, &opts(&src, &out));
    assert_eq!(reads.load(Ordering::SeqCst), 2);
    for broken in [
        whole[..whole.len() / 2].to_vec(),
        whole[..whole.len() - 10].to_vec(),
        {
            let mut dup = zip_stored(&[("a.txt", b"first"), ("b.txt", b"second")]);
            rename_in_zip(&mut dup, b"b.txt", b"a.txt");
            dup
        },
    ] {
        std::fs::write(&zip, &broken).unwrap();
        let r = run(&p, &opts(&src, &out));
        let lines = not_read(&r.run_dir);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!(lines[0].0, "src//docs.zip");
        assert_eq!(r.summary.removed, 0);
        assert!(out.join("src/docs.zip/a.txt.md").is_file());
        assert!(out.join("src/docs.zip/specs/b.txt.md").is_file());
    }
    // The finished copy: its members did not change, so nothing is read again.
    std::fs::write(&zip, &whole).unwrap();
    let r = run(&p, &opts(&src, &out));
    assert!(not_read(&r.run_dir).is_empty());
    assert_eq!(units(&r.run_dir).len(), 2);
    assert_eq!(reads.load(Ordering::SeqCst), 2);
}

/// Sets the declared unpacked size of the entry `name` to `size` in its local and central
/// header.
fn declare_size(bytes: &mut [u8], name: &[u8], size: u32) {
    for (signature, size_at, name_at) in [
        ([0x50u8, 0x4b, 0x03, 0x04], 22usize, 30usize),
        ([0x50, 0x4b, 0x01, 0x02], 24, 46),
    ] {
        let mut i = 0;
        while i + name_at + name.len() <= bytes.len() {
            if bytes[i..i + 4] == signature && &bytes[i + name_at..i + name_at + name.len()] == name
            {
                bytes[i + size_at..i + size_at + 4].copy_from_slice(&size.to_le_bytes());
            }
            i += 1;
        }
    }
}

#[test]
fn a_member_larger_than_it_declares_is_a_loss_of_its_own() {
    let (_dir, src, out) = dirs();
    let mut bytes = zip_of(&[("liar.txt", &[b'x'; 1000][..]), ("ok.txt", b"fine\n")]);
    declare_size(&mut bytes, b"liar.txt", 10);
    std::fs::write(src.join("l.zip"), bytes).unwrap();
    let (p, _) = counting_pipeline("1");
    let r = run(&p, &opts(&src, &out));
    let lines = not_read(&r.run_dir);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].0, "src/l.zip/liar.txt");
    assert!(lines[0].1.contains("declare"), "{lines:?}");
    assert_eq!(units(&r.run_dir), ["src/l.zip/ok.txt"]);
}

#[test]
fn an_archive_that_changes_between_the_walk_and_the_read_is_not_read() {
    let (_dir, src, out) = dirs();
    let zip = src.join("docs.zip");
    std::fs::write(
        &zip,
        zip_stored(&[("a.txt", b"alpha\n"), ("b.txt", b"bravo\n")]),
    )
    .unwrap();
    let mtime = std::fs::metadata(&zip).unwrap().modified().unwrap();
    let (p, reads) = counting_pipeline("1");
    let opens = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (path, seen) = (zip.clone(), opens.clone());
    let hooks = TestHooks {
        events: Some(Arc::new(move |e: &str| {
            // The second open is the feed's: the bytes change, the size and time do not.
            if e == "open src/docs.zip" && seen.fetch_add(1, Ordering::SeqCst) == 1 {
                std::fs::write(
                    &path,
                    zip_stored(&[("a.txt", b"ALPHA\n"), ("b.txt", b"bravo\n")]),
                )
                .unwrap();
                let f = std::fs::File::options().write(true).open(&path).unwrap();
                f.set_modified(mtime).unwrap();
            }
        })),
        ..TestHooks::default()
    };
    let r = run(
        &p,
        &ConvertOptions {
            hooks,
            ..opts(&src, &out)
        },
    );
    assert_eq!(opens.load(Ordering::SeqCst), 2);
    let lines = not_read(&r.run_dir);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].0, "src/docs.zip/a.txt");
    assert!(
        lines[0].1.contains("changed while Rezzer was reading"),
        "{lines:?}"
    );
    assert_eq!(units(&r.run_dir), ["src/docs.zip/b.txt"]);
    assert_eq!(reads.load(Ordering::SeqCst), 1);
}

#[test]
fn a_member_stopped_by_a_limit_is_settled_until_its_stamp_or_a_limit_changes() {
    let (_dir, src, out) = dirs();
    let zeros = vec![b'a'; 1 << 20];
    std::fs::write(
        src.join("bomb.zip"),
        zip_of(&[("bomb.txt", &zeros), ("ok.txt", b"fine\n")]),
    )
    .unwrap();
    let (p, reads) = counting_pipeline("1");
    run(&p, &opts(&src, &out));
    // Nothing changed: the archive is not opened, the bomb not unpacked again.
    let (hooks, events) = recorded();
    let r = run(
        &p,
        &ConvertOptions {
            hooks,
            ..opts(&src, &out)
        },
    );
    let events = events.lock().unwrap().clone();
    assert!(!events.iter().any(|e| e.starts_with("open ")), "{events:?}");
    assert_eq!(not_read(&r.run_dir).len(), 1);
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    // A raised ratio limit reads it.
    let p = counting_pipeline_with("1", reads.clone(), limits_with(|l| l.max_ratio = 100_000));
    let r = run(&p, &opts(&src, &out));
    assert!(
        not_read(&r.run_dir).is_empty(),
        "{:?}",
        not_read(&r.run_dir)
    );
    // Other settings read every member again: the bomb and ok.txt.
    assert_eq!(reads.load(Ordering::SeqCst), 3);
    assert_eq!(units(&r.run_dir).len(), 2);
}

#[test]
fn an_io_error_in_an_archive_is_unreadable_not_damaged() {
    let (_dir, src, out) = dirs();
    let zip = src.join("docs.zip");
    std::fs::write(&zip, docs_zip()).unwrap();
    let (p, _) = counting_pipeline("1");
    run(&p, &opts(&src, &out));
    std::fs::write(&zip, zip_of(&[("a.txt", b"alpha two\n")])).unwrap();
    let hooks = TestHooks {
        archive_read_error: Some(Arc::new(|address: &str| {
            (address == "src/docs.zip").then(|| "the disk went away".to_string())
        })),
        ..TestHooks::default()
    };
    let r = run(
        &p,
        &ConvertOptions {
            hooks,
            ..opts(&src, &out)
        },
    );
    let lines = not_read(&r.run_dir);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].0, "src//docs.zip");
    assert!(lines[0].1.starts_with("could not be read"), "{lines:?}");
    assert!(lines[0].1.contains("the disk went away"), "{lines:?}");
    assert_eq!(r.summary.removed, 0);
    assert!(out.join("src/docs.zip/specs/b.txt.md").is_file());
}

static DETECTED_ON: Mutex<Vec<std::thread::ThreadId>> = Mutex::new(Vec::new());

fn detect_noting(
    name: &str,
    mime: Option<&str>,
    bytes: &[u8],
) -> (FormatId, rezzer_model::Detection) {
    if name == "letter.docx" {
        DETECTED_ON
            .lock()
            .unwrap()
            .push(std::thread::current().id());
    }
    rezzer_detect::detect_with_hints(name, mime, bytes)
}

#[test]
fn a_zip_signature_file_is_detected_once_on_the_walk() {
    let (_dir, src, out) = dirs();
    std::fs::write(src.join("letter.docx"), docx()).unwrap();
    let (mut p, _) = counting_pipeline("1");
    p.set_detector(detect_noting);
    run(&p, &opts(&src, &out));
    let seen = DETECTED_ON.lock().unwrap().clone();
    assert_eq!(seen, [std::thread::current().id()]);
}

#[test]
fn a_flip_whose_first_read_is_held_is_counted_when_its_output_is_replaced() {
    let (_dir, src, out) = dirs();
    let (p, _) = counting_pipeline("1");
    let md_path = out.join("src/docs.zip/a.txt.md");
    std::fs::write(src.join("docs.zip"), zip_of(&[("a.txt", b"zip a\n")])).unwrap();
    run(&p, &opts(&src, &out));
    std::fs::remove_file(src.join("docs.zip")).unwrap();
    std::fs::create_dir(src.join("docs.zip")).unwrap();
    std::fs::write(src.join("docs.zip/a.txt"), "folder a\n").unwrap();
    // A file Rezzer did not write holds the output: the first read after the flip is held.
    std::fs::write(&md_path, "my own notes\n").unwrap();
    let r = run(&p, &opts(&src, &out));
    assert_eq!(r.summary.removed, 0, "{:?}", r.summary);
    assert_eq!(not_read(&r.run_dir).len(), 1);
    std::fs::remove_file(&md_path).unwrap();
    let r = run(&p, &opts(&src, &out));
    assert_eq!(
        (r.summary.read, r.summary.removed),
        (1, 1),
        "{:?}",
        r.summary
    );
    assert!(
        std::fs::read_to_string(&md_path)
            .unwrap()
            .contains("folder a")
    );
    let r = run(&p, &opts(&src, &out));
    assert_eq!(
        (r.summary.read, r.summary.removed),
        (0, 0),
        "{:?}",
        r.summary
    );
}

// Task 9c: archives inside archives.

fn limits_with(f: impl FnOnce(&mut rezzer_limits::Limits)) -> Config {
    let mut limits = rezzer_limits::Limits::default();
    f(&mut limits);
    Config {
        limits,
        ..Config::default()
    }
}

/// `a.txt` in a ZIP, wrapped in `levels - 1` more ZIPs: z<n>.zip holds z<n+1>.zip.
fn chain(levels: usize) -> Vec<u8> {
    let mut bytes = zip_of(&[("a.txt", b"innermost\n")]);
    for n in (2..=levels).rev() {
        let name = format!("z{n}.zip");
        bytes = zip_stored(&[(name.as_str(), &bytes)]);
    }
    bytes
}

#[test]
fn nested_zip_depth_is_bounded() {
    let (dir, src, _) = dirs();
    std::fs::write(src.join("z1.zip"), chain(4)).unwrap();
    let p = counting_pipeline_with(
        "1",
        Arc::default(),
        limits_with(|l| l.max_container_depth = 3),
    );
    let r = run(&p, &opts(&src, &dir.path().join("three")));
    let lines = not_read(&r.run_dir);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].0, "src/z1.zip/z2.zip/z3.zip//z4.zip");
    assert!(lines[0].1.contains("max_container_depth"), "{lines:?}");
    assert!(units(&r.run_dir).is_empty());
    let p = counting_pipeline_with(
        "1",
        Arc::default(),
        limits_with(|l| l.max_container_depth = 4),
    );
    let r = run(&p, &opts(&src, &dir.path().join("four")));
    assert!(
        not_read(&r.run_dir).is_empty(),
        "{:?}",
        not_read(&r.run_dir)
    );
    assert_eq!(units(&r.run_dir), ["src/z1.zip/z2.zip/z3.zip/z4.zip/a.txt"]);
}

#[test]
fn nested_zip_over_the_nested_size_limit_is_a_loss() {
    let (dir, src, _) = dirs();
    let inner = zip_stored(&[("n.txt", &noise(2 << 20, 4)[..])]);
    std::fs::write(src.join("outer.zip"), zip_stored(&[("inner.zip", &inner)])).unwrap();
    let p = counting_pipeline_with(
        "1",
        Arc::default(),
        limits_with(|l| l.max_nested_container_bytes = 1 << 20),
    );
    let r = run(&p, &opts(&src, &dir.path().join("small")));
    let lines = not_read(&r.run_dir);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].0.starts_with("src/outer.zip"), "{lines:?}");
    assert!(
        lines[0].1.contains("max_nested_container_bytes"),
        "{lines:?}"
    );
    assert!(units(&r.run_dir).is_empty());
    let p = counting_pipeline_with(
        "1",
        Arc::default(),
        limits_with(|l| l.max_nested_container_bytes = 4 << 20),
    );
    let r = run(&p, &opts(&src, &dir.path().join("large")));
    assert!(
        not_read(&r.run_dir).is_empty(),
        "{:?}",
        not_read(&r.run_dir)
    );
    assert_eq!(units(&r.run_dir), ["src/outer.zip/inner.zip/n.txt"]);
}

#[test]
fn a_nested_member_keeps_its_full_path() {
    let (_dir, src, out) = dirs();
    let inner = zip_of(&[("a.txt", b"inner a\n")]);
    std::fs::write(
        src.join("outer.zip"),
        zip_of(&[("inner.zip", &inner), ("b.txt", b"outer b\n")]),
    )
    .unwrap();
    let (p, _) = counting_pipeline("1");
    let r = run(&p, &opts(&src, &out));
    assert_eq!(
        units(&r.run_dir),
        ["src/outer.zip/b.txt", "src/outer.zip/inner.zip/a.txt"]
    );
    assert_eq!(
        entries(&r.run_dir)["src/outer.zip/inner.zip"].kind,
        JournalKind::Level
    );
    let outer = quoted_path(&src.join("outer.zip"));
    let md = std::fs::read_to_string(out.join("src/outer.zip/inner.zip/a.txt.md")).unwrap();
    assert!(
        md.contains("address: \"src/outer.zip/inner.zip/a.txt\""),
        "{md}"
    );
    assert!(md.contains(&format!("container: \"{outer}\"")), "{md}");
    assert!(md.contains("container_member: \"inner.zip/a.txt\""), "{md}");
    assert!(
        md.contains(&format!("resource: \"{outer}#inner.zip/a.txt\"")),
        "{md}"
    );
    assert!(out.join("src/outer.zip/inner.zip/_overview.md").is_file());
    assert!(!out.join("src/outer.zip/inner.zip.md").exists());
}

#[test]
fn an_unchanged_inner_archive_is_not_opened_and_a_changed_one_drops_gone_members() {
    let (_dir, src, out) = dirs();
    let inner = zip_of(&[("a.txt", b"a\n"), ("c.txt", b"c\n")]);
    let outer = |inner: &[u8], b: &[u8]| zip_of(&[("inner.zip", inner), ("b.txt", b)]);
    std::fs::write(src.join("outer.zip"), outer(&inner, b"b one\n")).unwrap();
    let (p, reads) = counting_pipeline("1");
    run(&p, &opts(&src, &out));
    assert_eq!(reads.load(Ordering::SeqCst), 3);
    // Only b.txt changed: the outer archive is read again, the inner one not opened.
    std::fs::write(src.join("outer.zip"), outer(&inner, b"b two\n")).unwrap();
    let (hooks, events) = recorded();
    let r = run(
        &p,
        &ConvertOptions {
            hooks,
            ..opts(&src, &out)
        },
    );
    let events = events.lock().unwrap().clone();
    assert!(
        events.iter().any(|e| e == "open src/outer.zip"),
        "{events:?}"
    );
    assert!(
        !events.iter().any(|e| e == "open src/outer.zip/inner.zip"),
        "{events:?}"
    );
    assert_eq!(reads.load(Ordering::SeqCst), 4);
    assert_eq!(r.summary.units, 3);
    assert_eq!(r.summary.removed, 0);
    // The inner archive loses c.txt: it is removed, a.txt is not read again.
    let smaller = zip_of(&[("a.txt", b"a\n")]);
    std::fs::write(src.join("outer.zip"), outer(&smaller, b"b two\n")).unwrap();
    let r = run(&p, &opts(&src, &out));
    assert_eq!(reads.load(Ordering::SeqCst), 4);
    assert_eq!(r.summary.removed, 1);
    assert!(!out.join("src/outer.zip/inner.zip/c.txt.md").exists());
    assert!(
        out.join("src/.rezzer/removed/src/outer.zip/inner.zip/c.txt.md")
            .is_file()
    );
}

#[test]
fn a_damaged_inner_archive_keeps_its_outputs_and_is_tried_again() {
    let (_dir, src, out) = dirs();
    let inner = zip_stored(&[("a.txt", b"first"), ("b.txt", b"secnd")]);
    let outer = |inner: &[u8]| zip_stored(&[("inner.zip", inner), ("o.txt", b"outer\n")]);
    std::fs::write(src.join("outer.zip"), outer(&inner)).unwrap();
    let (p, reads) = counting_pipeline("1");
    run(&p, &opts(&src, &out));
    assert_eq!(reads.load(Ordering::SeqCst), 3);
    let mut dup = inner.clone();
    rename_in_zip(&mut dup, b"b.txt", b"a.txt");
    std::fs::write(src.join("outer.zip"), outer(&dup)).unwrap();
    let r = run(&p, &opts(&src, &out));
    let lines = not_read(&r.run_dir);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].0, "src/outer.zip//inner.zip");
    assert!(lines[0].1.contains("damaged ZIP archive"), "{lines:?}");
    assert_eq!(r.summary.removed, 0);
    assert!(out.join("src/outer.zip/inner.zip/b.txt.md").is_file());
    std::fs::write(src.join("outer.zip"), outer(&inner)).unwrap();
    let r = run(&p, &opts(&src, &out));
    assert!(not_read(&r.run_dir).is_empty());
    assert_eq!(units(&r.run_dir).len(), 3);
    assert_eq!(reads.load(Ordering::SeqCst), 3);
}

#[test]
fn the_container_total_counts_nested_bytes_the_same_way_every_run() {
    let (_dir, src, out) = dirs();
    let i1 = zip_stored(&[("m.txt", &noise(1 << 20, 11)[..])]);
    let i2 = zip_stored(&[("m.txt", &noise(1 << 20, 12)[..])]);
    let outer = |b: &[u8]| zip_stored(&[("i1.zip", &i1), ("i2.zip", &i2), ("b.txt", b)]);
    std::fs::write(src.join("outer.zip"), outer(b"b one\n")).unwrap();
    // The two inner archives (about 1 MiB each) and i1's member fit, i2's member does not.
    let config = limits_with(|l| l.max_container_bytes = 7 << 19);
    let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let p = counting_pipeline_with("1", reads.clone(), config);
    let first = run(&p, &opts(&src, &out));
    let lines = not_read(&first.run_dir);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].0, "src/outer.zip/i2.zip//m.txt");
    assert!(lines[0].1.contains("max_container_bytes"), "{lines:?}");
    let units_first = units(&first.run_dir);
    assert_eq!(
        units_first,
        ["src/outer.zip/b.txt", "src/outer.zip/i1.zip/m.txt"]
    );
    // The same archive: nothing read, the same cut.
    let again = run(&p, &opts(&src, &out));
    assert_eq!(again.summary.read, 0);
    assert_eq!(not_read(&again.run_dir), lines);
    // Only b.txt changes: i1 is carried with its bytes counted, so i2 is cut the same way.
    std::fs::write(src.join("outer.zip"), outer(b"b two\n")).unwrap();
    let (hooks, events) = recorded();
    let third = run(
        &p,
        &ConvertOptions {
            hooks,
            ..opts(&src, &out)
        },
    );
    assert!(
        !events
            .lock()
            .unwrap()
            .iter()
            .any(|e| e == "open src/outer.zip/i1.zip")
    );
    assert_eq!(third.summary.read, 1);
    assert_eq!(not_read(&third.run_dir), lines);
    assert_eq!(units(&third.run_dir), units_first);
}

#[test]
fn many_small_nested_zips_share_the_entry_limit() {
    let (dir, src, _) = dirs();
    let inner = |n: u8| {
        zip_of(&[
            ("a.txt", &[b'a', n][..]),
            ("b.txt", &[b'b', n][..]),
            ("c.txt", &[b'c', n][..]),
        ])
    };
    let (i1, i2, i3, i4) = (inner(1), inner(2), inner(3), inner(4));
    std::fs::write(
        src.join("outer.zip"),
        zip_of(&[
            ("i1.zip", &i1),
            ("i2.zip", &i2),
            ("i3.zip", &i3),
            ("i4.zip", &i4),
        ]),
    )
    .unwrap();
    // The outer level and two inner levels of four lines each fit in 12; the third does not.
    let p = counting_pipeline_with(
        "1",
        Arc::default(),
        limits_with(|l| l.max_container_entries = 12),
    );
    let r = run(&p, &opts(&src, &dir.path().join("small")));
    let lines = not_read(&r.run_dir);
    let keys: Vec<&str> = lines.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(
        keys,
        ["src/outer.zip//i3.zip", "src/outer.zip//i4.zip"],
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .all(|(_, w)| w.contains("max_container_entries")),
        "{lines:?}"
    );
    // It counts journal lines, and the reason says so.
    assert!(lines.iter().all(|(_, w)| w.contains("lines")), "{lines:?}");
    assert_eq!(units(&r.run_dir).len(), 6);
    let p = counting_pipeline_with(
        "1",
        Arc::default(),
        limits_with(|l| l.max_container_entries = 100),
    );
    let r = run(&p, &opts(&src, &dir.path().join("large")));
    assert!(not_read(&r.run_dir).is_empty());
    assert_eq!(units(&r.run_dir).len(), 12);
}

#[test]
fn an_inner_archive_behind_other_bytes_is_a_named_loss() {
    let (_dir, src, out) = dirs();
    let mut stub = b"\x01\x02\x03\x04STUB\x00\x00\x00\x00".to_vec();
    stub.extend(zip_stored(&[("a.txt", b"alpha\n")]));
    std::fs::write(
        src.join("outer.zip"),
        zip_stored(&[("setup.bin", &stub), ("ok.txt", b"ok\n")]),
    )
    .unwrap();
    let (p, _) = counting_pipeline("1");
    let r = run(&p, &opts(&src, &out));
    let lines = not_read(&r.run_dir);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].0, "src/outer.zip/setup.bin");
    assert!(lines[0].1.contains("data before the archive"), "{lines:?}");
    assert_eq!(units(&r.run_dir), ["src/outer.zip/ok.txt"]);
}

#[test]
fn a_long_chain_of_archives_stops_at_the_depth_and_the_total() {
    // Ten archives deep, each a stored copy of the next: the depth ends it with one line,
    // and a small total ends it earlier, never in a loop.
    let (dir, src, _) = dirs();
    std::fs::write(src.join("z1.zip"), chain(10)).unwrap();
    let (p, _) = counting_pipeline("1");
    let r = run(&p, &opts(&src, &dir.path().join("depth")));
    let lines = not_read(&r.run_dir);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].0, "src/z1.zip/z2.zip/z3.zip//z4.zip");
    let p = counting_pipeline_with(
        "1",
        Arc::default(),
        limits_with(|l| l.max_container_bytes = 100),
    );
    let r = run(&p, &opts(&src, &dir.path().join("total")));
    let lines = not_read(&r.run_dir);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].0, "src/z1.zip//z2.zip");
    assert!(lines[0].1.contains("max_container_bytes"), "{lines:?}");
}

// Task 9c fix round 1.

/// The events of one run.
fn run_events(p: &Pipeline, o: ConvertOptions) -> (RunReport, Vec<String>) {
    let (hooks, events) = recorded();
    let r = run(p, &ConvertOptions { hooks, ..o });
    let events = events.lock().unwrap().clone();
    (r, events)
}

fn opens(events: &[String]) -> Vec<&String> {
    events.iter().filter(|e| e.starts_with("open ")).collect()
}

#[test]
fn a_member_loss_found_by_its_read_is_settled_until_it_changes() {
    let big_inner = zip_stored(&[("n.txt", &noise(2 << 20, 21)[..])]);
    let mut stub = b"\x01\x02\x03\x04STUB\x00\x00\x00\x00".to_vec();
    stub.extend(zip_stored(&[("a.txt", b"alpha\n")]));
    for (name, member) in [("inner.zip", big_inner), ("setup.bin", stub)] {
        let (_dir, src, out) = dirs();
        let outer = |b: &[u8]| zip_stored(&[(name, &member[..]), ("b.txt", b)]);
        std::fs::write(src.join("outer.zip"), outer(b"b one\n")).unwrap();
        let config = limits_with(|l| l.max_nested_container_bytes = 1 << 20);
        let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let p = counting_pipeline_with("1", reads.clone(), config);
        let (first, events) = run_events(&p, opts(&src, &out));
        let lines = not_read(&first.run_dir);
        assert_eq!(lines.len(), 1, "{name}: {lines:?}");
        assert_eq!(lines[0].0, format!("src/outer.zip/{name}"));
        // The walk never unpacks a member past the nested limit to detect it.
        assert!(
            !events.iter().any(|e| e.starts_with("detect ")),
            "{name}: {events:?}"
        );
        // Nothing changed: nothing is opened, and the line stays.
        let (again, events) = run_events(&p, opts(&src, &out));
        assert!(opens(&events).is_empty(), "{name}: {events:?}");
        assert_eq!(not_read(&again.run_dir), lines);
        assert_eq!(again.summary.not_read, 1);
        // Only b.txt changes: the outer archive is read for it, the member is not fed again.
        std::fs::write(src.join("outer.zip"), outer(b"b two\n")).unwrap();
        let before = reads.load(Ordering::SeqCst);
        let fed = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = fed.clone();
        let (hooks, events) = recorded();
        let third = run(
            &p,
            &ConvertOptions {
                hooks: TestHooks {
                    before_read: Some(Arc::new(move |a: &str| {
                        sink.lock().unwrap().push(a.to_string())
                    })),
                    ..hooks
                },
                ..opts(&src, &out)
            },
        );
        let events = events.lock().unwrap().clone();
        assert_eq!(*fed.lock().unwrap(), ["src/outer.zip/b.txt"], "{name}");
        assert_eq!(reads.load(Ordering::SeqCst), before + 1, "{name}");
        assert_eq!(third.summary.read, 1, "{name}: {:?}", third.summary);
        assert!(
            !events.iter().any(|e| e.starts_with("detect ")),
            "{name}: {events:?}"
        );
        assert_eq!(not_read(&third.run_dir), lines);
        // Another limit is another read.
        let p = counting_pipeline_with(
            "1",
            reads.clone(),
            limits_with(|l| l.max_nested_container_bytes = 4 << 20),
        );
        let fourth = run(&p, &opts(&src, &out));
        if name == "inner.zip" {
            assert!(
                not_read(&fourth.run_dir).is_empty(),
                "{:?}",
                not_read(&fourth.run_dir)
            );
        } else {
            assert_eq!(not_read(&fourth.run_dir).len(), 1);
        }
    }
}

#[test]
fn a_lower_nested_limit_turns_a_known_inner_archive_into_a_loss() {
    let (_dir, src, out) = dirs();
    let inner = zip_stored(&[("n.txt", &noise(2 << 20, 22)[..])]);
    std::fs::write(src.join("outer.zip"), zip_stored(&[("inner.zip", &inner)])).unwrap();
    let with = |max: u64| {
        counting_pipeline_with(
            "1",
            Arc::default(),
            limits_with(|l| l.max_nested_container_bytes = max),
        )
    };
    let r = run(&with(4 << 20), &opts(&src, &out));
    assert_eq!(units(&r.run_dir), ["src/outer.zip/inner.zip/n.txt"]);
    // The journal says inner.zip is an archive; with a lower limit it is not unpacked.
    let (r, events) = run_events(&with(1 << 20), opts(&src, &out));
    let lines = not_read(&r.run_dir);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].0, "src/outer.zip//inner.zip");
    assert!(
        lines[0].1.contains("max_nested_container_bytes"),
        "{lines:?}"
    );
    assert!(
        !events.iter().any(|e| e.starts_with("unpack ")),
        "{events:?}"
    );
}

#[test]
fn a_nested_archive_is_unpacked_once_on_the_walk() {
    let (_dir, src, out) = dirs();
    let inner = zip_of(&[("a.txt", b"a\n")]);
    let outer = |b: &[u8]| zip_of(&[("inner.zip", &inner[..]), ("b.txt", b)]);
    std::fs::write(src.join("outer.zip"), outer(b"one\n")).unwrap();
    let (p, _) = counting_pipeline("1");
    let (_, events) = run_events(&p, opts(&src, &out));
    let detects: Vec<&String> = events.iter().filter(|e| e.starts_with("detect ")).collect();
    assert_eq!(detects, ["detect outer.zip/inner.zip"], "{events:?}");
    // The walk opens it from the bytes it detected; only the feed unpacks it again.
    let unpacks = events
        .iter()
        .filter(|e| *e == "unpack src/outer.zip/inner.zip")
        .count();
    assert_eq!(unpacks, 1, "{events:?}");
    // The outer archive changes, the inner one not: the journal answers, nothing is detected.
    std::fs::write(src.join("outer.zip"), outer(b"two\n")).unwrap();
    let (_, events) = run_events(&p, opts(&src, &out));
    assert!(
        !events.iter().any(|e| e.starts_with("detect ")),
        "{events:?}"
    );
    assert!(
        !events.iter().any(|e| e.starts_with("unpack ")),
        "{events:?}"
    );
}

#[test]
fn an_inner_archive_that_changes_between_the_walk_and_the_read_is_not_read() {
    let (_dir, src, out) = dirs();
    let zip = src.join("outer.zip");
    let inner = |a: &[u8]| zip_stored(&[("a.txt", a), ("b.txt", b"bravo\n")]);
    std::fs::write(&zip, zip_stored(&[("inner.zip", &inner(b"alpha\n"))])).unwrap();
    let mtime = std::fs::metadata(&zip).unwrap().modified().unwrap();
    let (p, reads) = counting_pipeline("1");
    let seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (path, count) = (zip.clone(), seen.clone());
    let hooks = TestHooks {
        events: Some(Arc::new(move |e: &str| {
            // The second open of the outer archive is the feed's: the inner archive changes,
            // the outer archive keeps its size and time.
            if e == "open src/outer.zip" && count.fetch_add(1, Ordering::SeqCst) == 1 {
                std::fs::write(&path, zip_stored(&[("inner.zip", &inner(b"ALPHA\n"))])).unwrap();
                let f = std::fs::File::options().write(true).open(&path).unwrap();
                f.set_modified(mtime).unwrap();
            }
        })),
        ..TestHooks::default()
    };
    let r = run(
        &p,
        &ConvertOptions {
            hooks,
            ..opts(&src, &out)
        },
    );
    let lines = not_read(&r.run_dir);
    // The inner archive's stamp changed: none of its members is read, also the unchanged one.
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        lines
            .iter()
            .all(|(_, w)| w.contains("changed while Rezzer was reading")),
        "{lines:?}"
    );
    assert_eq!(reads.load(Ordering::SeqCst), 0);
}

#[test]
fn a_carried_inner_archive_that_no_longer_fits_the_total_is_cut() {
    let (_dir, src, out) = dirs();
    let i2 = zip_stored(&[("m.txt", &noise(1 << 20, 32)[..])]);
    let outer = |i1_size: usize| {
        let i1 = zip_stored(&[("m.txt", &noise(i1_size, 31)[..])]);
        zip_stored(&[("i1.zip", &i1[..]), ("i2.zip", &i2[..])])
    };
    std::fs::write(src.join("outer.zip"), outer(1 << 19)).unwrap();
    let config = limits_with(|l| l.max_container_bytes = 7 << 19);
    let p = counting_pipeline_with("1", Arc::default(), config);
    let r = run(&p, &opts(&src, &out));
    assert!(
        not_read(&r.run_dir).is_empty(),
        "{:?}",
        not_read(&r.run_dir)
    );
    assert_eq!(units(&r.run_dir).len(), 2);
    // i1 grows; i2 is unchanged but no longer fits what is left.
    std::fs::write(src.join("outer.zip"), outer(1 << 20)).unwrap();
    let r = run(&p, &opts(&src, &out));
    let lines = not_read(&r.run_dir);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].0, "src/outer.zip/i2.zip//m.txt");
    assert!(lines[0].1.contains("max_container_bytes"), "{lines:?}");
}

#[test]
fn a_zip_quine_stops_at_the_depth_and_the_total_and_settles() {
    let quine = common::quine::quine();
    // The member is the archive itself.
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(quine.clone())).unwrap();
    let mut member = Vec::new();
    std::io::Read::read_to_end(&mut z.by_name("r.zip").unwrap(), &mut member).unwrap();
    assert_eq!(member, quine);

    let cases: [(&str, Config, usize, &str); 3] = [
        ("depth 3", Config::default(), 3, "max_container_depth"),
        (
            "depth 10",
            limits_with(|l| l.max_container_depth = 10),
            10,
            "max_container_depth",
        ),
        (
            "total",
            limits_with(|l| l.max_container_bytes = 2000),
            3,
            "max_container_bytes",
        ),
    ];
    for (case, config, levels, limit) in cases {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("r.zip"), &quine).unwrap();
        let file = dir.path().join("r.zip");
        std::fs::write(&file, &quine).unwrap();
        let sources = [
            (
                "folder",
                ConvertSource::Path(src.clone()),
                "src/r.zip".to_string(),
            ),
            (
                "file",
                ConvertSource::Path(file.clone()),
                "r.zip".to_string(),
            ),
            (
                "bytes",
                ConvertSource::Bytes {
                    name: "r.zip".to_string(),
                    bytes: quine.clone(),
                },
                "r.zip".to_string(),
            ),
        ];
        for (kind, source, root) in sources {
            let p = counting_pipeline_with("1", Arc::default(), config.clone());
            let out = dir.path().join(format!("out-{kind}"));
            let r = run(&p, &opts_for(source.clone(), &out));
            let lines = not_read(&r.run_dir);
            assert_eq!(lines.len(), 1, "{case} {kind}: {lines:?}");
            // `levels` archives deep are walked; the next one is the line.
            let mut at = root.clone();
            for _ in 1..levels {
                at.push_str("/r.zip");
            }
            assert_eq!(lines[0].0, format!("{at}//r.zip"), "{case} {kind}");
            assert!(lines[0].1.contains(limit), "{case} {kind}: {lines:?}");
            assert!(units(&r.run_dir).is_empty(), "{case} {kind}");
            let (_, events) = run_events(&p, opts_for(source, &out));
            assert!(opens(&events).is_empty(), "{case} {kind}: {events:?}");
        }
    }
}

// Task 9c fix round 2.

#[test]
fn ratio_bombs_outside_and_inside_an_inner_archive_are_settled() {
    let (_dir, src, out) = dirs();
    let bomb = vec![b'a'; 1 << 20];
    let inner = zip_of(&[("bomb.txt", &bomb[..]), ("y.txt", b"y\n")]);
    std::fs::write(
        src.join("o.zip"),
        zip_of(&[
            ("bomb.txt", &bomb[..]),
            ("x.txt", b"x\n"),
            ("inner.zip", &inner[..]),
        ]),
    )
    .unwrap();
    let (p, reads) = counting_pipeline("1");
    let r = run(&p, &opts(&src, &out));
    let lines = not_read(&r.run_dir);
    let keys: Vec<&str> = lines.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(
        keys,
        ["src/o.zip/bomb.txt", "src/o.zip/inner.zip/bomb.txt"],
        "{lines:?}"
    );
    // The inner bomb's reason names its path in the outer archive.
    assert!(lines[1].1.contains("inner.zip/bomb.txt"), "{lines:?}");
    assert!(!lines[0].1.contains("inner.zip"), "{lines:?}");
    assert_eq!(reads.load(Ordering::SeqCst), 2);
    let (r, events) = run_events(&p, opts(&src, &out));
    assert!(opens(&events).is_empty(), "{events:?}");
    assert!(
        !events.iter().any(|e| e.starts_with("unpack ")),
        "{events:?}"
    );
    assert_eq!(not_read(&r.run_dir), lines);
    assert_eq!(reads.load(Ordering::SeqCst), 2);
}

#[test]
fn a_member_with_damaged_data_is_settled() {
    let (_dir, src, out) = dirs();
    let mut bytes = zip_of(&[("bad.txt", &noise(4096, 41)[..]), ("ok.txt", b"ok\n")]);
    // Flip bytes inside bad.txt's compressed data (after its 30-byte header and name).
    let at = 30 + "bad.txt".len() + 100;
    for b in &mut bytes[at..at + 8] {
        *b ^= 0x5a;
    }
    std::fs::write(src.join("d.zip"), bytes).unwrap();
    let (p, _) = counting_pipeline("1");
    let r = run(&p, &opts(&src, &out));
    let lines = not_read(&r.run_dir);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].0, "src/d.zip/bad.txt");
    let (_, events) = run_events(&p, opts(&src, &out));
    assert!(opens(&events).is_empty(), "{events:?}");
}

#[test]
fn a_member_read_error_is_tried_again() {
    let (_dir, src, out) = dirs();
    std::fs::write(
        src.join("m.zip"),
        zip_of(&[("a.txt", b"a\n"), ("b.txt", b"b\n")]),
    )
    .unwrap();
    let (p, reads) = counting_pipeline("1");
    let hooks = TestHooks {
        member_read_error: Some(Arc::new(|address: &str| {
            (address == "src/m.zip/a.txt").then(|| "the disk went away".to_string())
        })),
        ..TestHooks::default()
    };
    let r = run(
        &p,
        &ConvertOptions {
            hooks,
            ..opts(&src, &out)
        },
    );
    let lines = not_read(&r.run_dir);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].1.contains("the disk went away"), "{lines:?}");
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    // An I/O error can pass: the next run opens the archive and reads the member.
    let (r, events) = run_events(&p, opts(&src, &out));
    assert!(events.iter().any(|e| e == "open src/m.zip"), "{events:?}");
    assert!(not_read(&r.run_dir).is_empty());
    assert_eq!(reads.load(Ordering::SeqCst), 2);
}

// Task 9c fix round 3: the walk's unpack of a nested archive.

#[test]
fn an_io_error_while_the_walk_unpacks_an_inner_archive_is_tried_again() {
    let (_dir, src, out) = dirs();
    let inner = zip_stored(&[("a.txt", b"a\n"), ("b.txt", b"b\n")]);
    let outer = |x: &[u8]| zip_stored(&[("inner.zip", &inner[..]), ("x.txt", x)]);
    std::fs::write(src.join("outer.zip"), outer(b"one\n")).unwrap();
    let (p, _) = counting_pipeline("1");
    run(&p, &opts(&src, &out));
    // x.txt changes and a new reader version reads every member again, so the walk opens the
    // outer archive and unpacks the inner one it knows from the journal.
    std::fs::write(src.join("outer.zip"), outer(b"two\n")).unwrap();
    let p = counting_pipeline_with("2", Arc::default(), Config::default());
    let hooks = TestHooks {
        nested_read_error: Some(Arc::new(|address: &str| {
            (address == "src/outer.zip/inner.zip").then(|| "bad sector".to_string())
        })),
        ..TestHooks::default()
    };
    let r = run(
        &p,
        &ConvertOptions {
            hooks,
            ..opts(&src, &out)
        },
    );
    let lines = not_read(&r.run_dir);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].0, "src/outer.zip//inner.zip");
    assert!(lines[0].1.starts_with("could not be read"), "{lines:?}");
    assert!(lines[0].1.contains("bad sector"), "{lines:?}");
    assert!(out.join("src/outer.zip/inner.zip/a.txt.md").is_file());
    // Nothing changed since, but the read error may have passed: the walk tries again.
    let (r, events) = run_events(&p, opts(&src, &out));
    assert!(
        events.iter().any(|e| e == "open src/outer.zip/inner.zip"),
        "{events:?}"
    );
    assert!(
        not_read(&r.run_dir).is_empty(),
        "{:?}",
        not_read(&r.run_dir)
    );
    assert_eq!(units(&r.run_dir).len(), 3);
}

#[test]
fn damaged_inner_bytes_found_by_the_walk_are_settled() {
    let (_dir, src, out) = dirs();
    let inner = zip_stored(&[("a.txt", &noise(4096, 51)[..])]);
    let bytes = zip_stored(&[("inner.zip", &inner[..]), ("x.txt", b"x\n")]);
    std::fs::write(src.join("outer.zip"), &bytes).unwrap();
    let (p, _) = counting_pipeline("1");
    run(&p, &opts(&src, &out));
    // One byte of the stored inner archive's data flips: the outer directory, and so the
    // inner archive's member stamp, stay the same, but its CRC fails when it is unpacked.
    let mut broken = bytes.clone();
    let at = 30 + "inner.zip".len() + 200;
    broken[at] ^= 0x5a;
    std::fs::write(src.join("outer.zip"), &broken).unwrap();
    // A new reader version reads the members again, so the walk opens the inner archive
    // instead of carrying it: the journal says it is an archive, and the walk unpacks it.
    let p = counting_pipeline_with("2", Arc::default(), Config::default());
    let r = run(&p, &opts(&src, &out));
    let lines = not_read(&r.run_dir);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].0, "src/outer.zip//inner.zip");
    assert!(!lines[0].1.starts_with("could not be read"), "{lines:?}");
    // The bytes stay damaged: the next run opens nothing.
    let (_, events) = run_events(&p, opts(&src, &out));
    assert!(opens(&events).is_empty(), "{events:?}");
}

/// The real path of the source file `path` as the frontmatter quotes it: the source's own path
/// (without the `\\?\` prefix canonicalize gives on Windows), each backslash escaped.
fn quoted_path(path: &Path) -> String {
    rezzer_pipeline::strip_verbatim(std::fs::canonicalize(path).unwrap())
        .display()
        .to_string()
        .replace('\\', "\\\\")
}
