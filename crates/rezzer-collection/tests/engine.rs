// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex};

use common::{counting_pipeline, counting_pipeline_with};
use rezzer_collection::{
    ConvertError, ConvertOptions, ConvertSource, JournalKind, ProgressCell, RunFile, RunStatus,
    Summary, TestHooks, convert, default_workers, load, plan_run,
};
use rezzer_pipeline::{Config, Folder, Pipeline, Request};

const AT: &str = "2026-01-01T00:00:00Z";

/// A source folder `src` with a.txt, sub/b.txt and sub/c.txt, and an output folder path.
fn tree() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(src.join("sub")).unwrap();
    std::fs::write(src.join("a.txt"), "alpha\n").unwrap();
    std::fs::write(src.join("sub/b.txt"), "bravo\n").unwrap();
    std::fs::write(src.join("sub/c.txt"), "charlie\n").unwrap();
    let out = dir.path().join("out");
    (dir, src, out)
}

fn request() -> Request {
    Request {
        generated_at: Some(AT.to_string()),
        ..Request::default()
    }
}

fn opts(src: &Path, out: &Path) -> ConvertOptions {
    ConvertOptions {
        source: ConvertSource::Path(src.to_path_buf()),
        output: out.to_path_buf(),
        request: request(),
        workers: 1,
        include_hidden: false,
        progress: Arc::new(ProgressCell::new()),
        hooks: TestHooks::default(),
    }
}

fn read(path: impl AsRef<Path>) -> String {
    std::fs::read_to_string(path).unwrap()
}

fn state(run: &Path) -> Folder {
    Folder::open(&run.join(".rezzer")).unwrap().unwrap()
}

fn journal_path(run: &Path) -> PathBuf {
    run.join(".rezzer/journal.jsonl")
}

/// Every file under `root` with its bytes, by path relative to `root`.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let rel = path.strip_prefix(root).unwrap().to_path_buf();
                files.insert(rel, std::fs::read(&path).unwrap());
            }
        }
    }
    files
}

#[test]
fn a_folder_becomes_one_unit_file_per_source_file() {
    let (_dir, src, out) = tree();
    let (p, reads) = counting_pipeline("1");
    let progress = Arc::new(ProgressCell::new());
    let r = convert(
        &p,
        &ConvertOptions {
            progress: progress.clone(),
            ..opts(&src, &out)
        },
    )
    .unwrap();
    assert_eq!(r.status, RunStatus::Done);
    assert_eq!(r.address, "src");
    assert_eq!(r.run_dir, out.join("src"));
    assert_eq!(r.summary.units, 3);
    assert_eq!(r.summary.read, 3);
    assert_eq!(r.summary.unchanged, 0);
    assert_eq!(reads.load(Ordering::SeqCst), 3);
    assert!(out.join("src/a.txt.md").is_file());
    let md = read(out.join("src/sub/b.txt.md"));
    assert!(
        md.contains("address: \"src/sub/b.txt\"\nparent_address: \"src/sub\"\n"),
        "{md}"
    );
    assert!(md.contains("- member_of [sub](_overview.md)"), "{md}");
    let a = read(out.join("src/a.txt.md"));
    assert!(a.contains("- member_of [src](_overview.md)"), "{a}");

    let loaded = load(&state(&r.run_dir)).unwrap();
    assert!(!loaded.torn);
    let b = &loaded.entries["src/sub/b.txt"];
    assert_eq!(b.kind, JournalKind::Unit);
    assert_eq!(b.outputs.len(), 1);
    assert_eq!(b.outputs[0].path, "src/sub/b.txt.md");
    assert_eq!(b.reader.as_deref(), Some("counting@1"));
    assert_eq!(b.completeness.as_deref(), Some("complete"));
    assert_eq!(b.source, "sub/b.txt");
    assert!(!b.time_cut);
    // Levels are journalled with their titles, so a stopped run shows its folders.
    assert_eq!(loaded.entries["src/sub"].kind, JournalKind::Level);
    assert_eq!(loaded.entries["src/sub"].title.as_deref(), Some("sub"));
    assert_eq!(loaded.entries["src"].parent, "");
    // Nothing a run writes points outside its own run folder.
    for e in loaded.entries.values() {
        for o in &e.outputs {
            assert!(o.path.starts_with("src/"), "{}", o.path);
            assert!(!o.path.split('/').any(|s| s == ".." || s.is_empty()));
        }
    }
    let run = RunFile::load(&state(&r.run_dir)).unwrap().unwrap();
    assert_eq!(run.status, RunStatus::Done);
    assert_eq!(run.last.unwrap().read, 3);
    let snap = progress.snapshot();
    assert_eq!((snap.done, snap.total), (3, Some(3)));
    assert_eq!(snap.phase, "done");
    // No temporary file is left.
    assert_eq!(
        std::fs::read_dir(r.run_dir.join(".rezzer/tmp"))
            .unwrap()
            .count(),
        0
    );
}

#[test]
fn plan_run_writes_nothing() {
    let (_dir, src, out) = tree();
    assert_eq!(
        plan_run(&ConvertSource::Path(src.clone()), &out).unwrap(),
        "src"
    );
    assert!(!out.exists());
}

#[test]
fn a_rerun_with_nothing_changed_reads_nothing() {
    let (_dir, src, out) = tree();
    let (p, reads) = counting_pipeline("1");
    convert(&p, &opts(&src, &out)).unwrap();
    let journal = std::fs::read(journal_path(&out.join("src"))).unwrap();
    let r = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!((r.summary.read, r.summary.unchanged), (0, 3));
    assert_eq!(reads.load(Ordering::SeqCst), 3);
    assert_eq!(std::fs::read(journal_path(&r.run_dir)).unwrap(), journal);
}

#[test]
fn a_shortened_journal_reads_only_what_it_lacks() {
    let (_dir, src, out) = tree();
    let (p, reads) = counting_pipeline("1");
    let r = convert(&p, &opts(&src, &out)).unwrap();
    // Compacted and sorted: src, src/a.txt, src/sub, src/sub/b.txt, src/sub/c.txt.
    let path = journal_path(&r.run_dir);
    let text = read(&path);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 5);
    assert!(lines[3].contains("\"src/sub/b.txt\"") && lines[4].contains("\"src/sub/c.txt\""));
    std::fs::write(&path, format!("{}\n", lines[..3].join("\n"))).unwrap();
    let r = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!((r.summary.read, r.summary.unchanged), (2, 1));
    assert_eq!(reads.load(Ordering::SeqCst), 5);
}

#[test]
fn a_torn_journal_line_converts_that_unit_again_without_changing_bytes() {
    let (_dir, src, out) = tree();
    let (p, reads) = counting_pipeline("1");
    let r = convert(&p, &opts(&src, &out)).unwrap();
    let before = snapshot(&r.run_dir.join("sub"));
    let path = journal_path(&r.run_dir);
    let text = read(&path);
    let cut = text.trim_end().rfind('\n').unwrap() + 1;
    let last_len = text.len() - cut;
    std::fs::write(&path, &text[..cut + last_len / 2]).unwrap();
    assert!(load(&state(&r.run_dir)).unwrap().torn);

    // Right after the new line is appended (before the end of the run compacts the journal),
    // every line of the file parses: the new line was not glued to the torn one.
    let checked = Arc::new(AtomicUsize::new(0));
    let (seen, journal) = (checked.clone(), path.clone());
    let hooks = TestHooks {
        events: Some(Arc::new(move |e: &str| {
            if e.starts_with("append ") {
                let text = std::fs::read_to_string(&journal).unwrap();
                for line in text.lines() {
                    serde_json::from_str::<serde_json::Value>(line)
                        .unwrap_or_else(|err| panic!("{err}: {line}"));
                }
                seen.fetch_add(1, Ordering::SeqCst);
            }
        })),
        ..TestHooks::default()
    };
    let r = convert(
        &p,
        &ConvertOptions {
            hooks,
            ..opts(&src, &out)
        },
    )
    .unwrap();
    assert_eq!(checked.load(Ordering::SeqCst), 1);
    assert_eq!((r.summary.read, r.summary.unchanged), (1, 2));
    assert_eq!(snapshot(&r.run_dir.join("sub")), before);
    let loaded = load(&state(&r.run_dir)).unwrap();
    assert!(!loaded.torn);
    // No line was glued to the torn one: every line parses.
    assert_eq!(read(&path).lines().count(), 5);

    let r = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!(r.summary.read, 0);
    assert_eq!(reads.load(Ordering::SeqCst), 4);
}

#[test]
fn a_new_reader_version_reads_its_units_again() {
    let (_dir, src, out) = tree();
    let reads = Arc::new(AtomicUsize::new(0));
    let one = counting_pipeline_with("1", reads.clone(), Config::default());
    convert(&one, &opts(&src, &out)).unwrap();
    let two = counting_pipeline_with("2", reads.clone(), Config::default());
    let r = convert(&two, &opts(&src, &out)).unwrap();
    assert_eq!((r.summary.read, r.summary.unchanged), (3, 0));
    let loaded = load(&state(&r.run_dir)).unwrap();
    assert_eq!(
        loaded.entries["src/a.txt"].reader.as_deref(),
        Some("counting@2")
    );
}

#[test]
fn a_unit_cut_by_a_time_stop_is_read_on_every_run() {
    let (_dir, src, out) = tree();
    std::fs::write(src.join("slow.txt"), "SLOW\n").unwrap();
    let (p, reads) = counting_pipeline("1");
    let r = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!(r.summary.read, 4);
    let loaded = load(&state(&r.run_dir)).unwrap();
    assert!(loaded.entries["src/slow.txt"].time_cut);
    assert!(!loaded.entries["src/a.txt"].time_cut);
    for run in 2..=3 {
        let r = convert(&p, &opts(&src, &out)).unwrap();
        assert_eq!((r.summary.read, r.summary.unchanged), (1, 3), "run {run}");
    }
    assert_eq!(reads.load(Ordering::SeqCst), 6);
    // Without the time stop the unit settles: the time cut line is replaced by a plain one.
    std::fs::write(src.join("slow.txt"), "fast now\n").unwrap();
    assert_eq!(convert(&p, &opts(&src, &out)).unwrap().summary.read, 1);
    assert_eq!(convert(&p, &opts(&src, &out)).unwrap().summary.read, 0);
}

#[test]
fn another_source_with_the_same_name_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a/docs");
    let b = dir.path().join("b/docs");
    for s in [&a, &b] {
        std::fs::create_dir_all(s).unwrap();
        std::fs::write(s.join("x.txt"), "x\n").unwrap();
    }
    let out = dir.path().join("out");
    let (p, reads) = counting_pipeline("1");
    convert(&p, &opts(&a, &out)).unwrap();
    let before = snapshot(&out);
    let err = convert(&p, &opts(&b, &out)).unwrap_err();
    let ConvertError::OtherSource { run, theirs } = &err else {
        panic!("{err}");
    };
    // The run stores the path without the `\\?\` prefix canonicalize gives on Windows.
    let a_real = rezzer_pipeline::strip_verbatim(std::fs::canonicalize(&a).unwrap());
    assert_eq!(theirs, &a_real.to_string_lossy());
    assert_eq!(run, &out.join("docs"));
    let message = err.to_string();
    assert!(message.contains(&*a_real.to_string_lossy()), "{message}");
    assert!(
        message.contains(&*out.join("docs").to_string_lossy()),
        "{message}"
    );
    assert_eq!(snapshot(&out), before);
    assert_eq!(reads.load(Ordering::SeqCst), 1);
}

#[test]
fn a_run_folder_that_differs_only_in_case_gets_the_name_hash() {
    let dir = tempfile::tempdir().unwrap();
    let upper = dir.path().join("a/Docs");
    let lower = dir.path().join("b/docs");
    for s in [&upper, &lower] {
        std::fs::create_dir_all(s).unwrap();
        std::fs::write(s.join("x.txt"), "x\n").unwrap();
    }
    let out = dir.path().join("out");
    let (p, _) = counting_pipeline("1");
    let first = convert(&p, &opts(&upper, &out)).unwrap();
    assert_eq!(first.address, "Docs");
    let planned = plan_run(&ConvertSource::Path(lower.clone()), &out).unwrap();
    let second = convert(&p, &opts(&lower, &out)).unwrap();
    assert_eq!(second.address, planned);
    assert!(second.address.starts_with("docs-"), "{}", second.address);
    assert_eq!(second.summary.read, 1);
    // Both runs again: each finds its own folder and reads nothing.
    let again = convert(&p, &opts(&lower, &out)).unwrap();
    assert_eq!(again.address, second.address);
    assert_eq!((again.summary.read, again.summary.unchanged), (0, 1));
    let again = convert(&p, &opts(&upper, &out)).unwrap();
    assert_eq!(again.address, "Docs");
    assert_eq!(again.summary.read, 0);
}

#[test]
fn an_output_folder_named_mail_is_refused() {
    let (dir, src, _) = tree();
    for name in ["Mail", "attachment", "MAIL"] {
        let out = dir.path().join(name);
        let err = plan_run(&ConvertSource::Path(src.clone()), &out).unwrap_err();
        assert!(matches!(err, ConvertError::OutputName(_)), "{err}");
        let (p, _) = counting_pipeline("1");
        let err = convert(&p, &opts(&src, &out)).unwrap_err();
        assert!(matches!(err, ConvertError::OutputName(_)), "{err}");
        assert!(!out.exists());
    }
    // A name that only starts with it is fine.
    plan_run(&ConvertSource::Path(src), &dir.path().join("mailbox")).unwrap();
}

#[test]
fn a_plain_file_is_not_a_container() {
    let (_dir, src, out) = tree();
    let file = src.join("a.txt");
    let err = plan_run(&ConvertSource::Path(file.clone()), &out).unwrap_err();
    assert!(
        matches!(&err, ConvertError::NotAContainer(p) if *p == file),
        "{err}"
    );
    let message = err.to_string();
    assert!(
        message.contains("is one file: read it with rezzer read"),
        "{message}"
    );
    // Bytes sent inline are a collection only when they are a ZIP archive.
    let bytes = ConvertSource::Bytes {
        name: "a.zip".to_string(),
        bytes: b"not an archive\n".to_vec(),
    };
    assert!(matches!(
        plan_run(&bytes, &out),
        Err(ConvertError::NotAContainer(_))
    ));
    // An empty archive's end record is detected as a ZIP archive: it plans a run of its own
    // (see tests/zip.rs for what a run of a damaged archive gives).
    let stub = ConvertSource::Bytes {
        name: "a.zip".to_string(),
        bytes: b"PK\x05\x06".to_vec(),
    };
    assert_eq!(plan_run(&stub, &out).unwrap(), "a.zip");
    let missing = plan_run(&ConvertSource::Path(src.join("nope")), &out).unwrap_err();
    assert!(matches!(missing, ConvertError::Source(_)), "{missing}");
    assert!(!out.exists());
}

#[test]
fn written_files_are_synced_before_their_journal_line() {
    let (_dir, src, out) = tree();
    std::fs::write(src.join("sub/b.txt"), "bravo PIC\n").unwrap();
    let (p, _) = counting_pipeline("1");
    let events = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = events.clone();
    let hooks = TestHooks {
        events: Some(Arc::new(move |e: &str| {
            sink.lock().unwrap().push(e.to_string());
        })),
        ..TestHooks::default()
    };
    let r = convert(
        &p,
        &ConvertOptions {
            hooks,
            ..opts(&src, &out)
        },
    )
    .unwrap();
    assert!(r.run_dir.join("sub/b.txt.assets").is_dir());
    let events = events.lock().unwrap().clone();
    let sync = |p: PathBuf| format!("sync {}", p.display());
    // Joined part by part, as the run joins folder names: a `/` in a joined part would stay a
    // `/` on Windows and never equal the path the run syncs.
    let tmp = sync(r.run_dir.join(".rezzer").join("tmp"));
    // With one worker its own events are in order: a unit's folder syncs lie between the
    // previous unit's `synced` marker and its own. The calling thread appends the line after
    // the marker, at a time the test does not fix.
    let mut since_synced: Vec<&String> = Vec::new();
    let mut appended = 0;
    for (i, e) in events.iter().enumerate() {
        if let Some(address) = e.strip_prefix("synced ") {
            let (level, folders) = match address {
                "src/a.txt" => (r.run_dir.clone(), vec![]),
                "src/sub/b.txt" => (
                    r.run_dir.join("sub"),
                    vec![r.run_dir.join("sub").join("b.txt.assets")],
                ),
                "src/sub/c.txt" => (r.run_dir.join("sub"), vec![]),
                other => panic!("{other}"),
            };
            for folder in folders.into_iter().chain([level]) {
                assert!(
                    since_synced.contains(&&sync(folder.clone())),
                    "{folder:?} in {events:?}"
                );
            }
            assert!(since_synced.contains(&&tmp), "{events:?}");
            since_synced.clear();
        } else if let Some(address) = e.strip_prefix("append ") {
            let marker = format!("synced {address}");
            assert!(events[..i].contains(&marker), "{address} in {events:?}");
            appended += 1;
        } else {
            since_synced.push(e);
        }
    }
    assert_eq!(appended, 3);
    // The level folder `sub` was made in this run: its parent was synced before a file in it
    // was claimed.
    let first_b = events
        .iter()
        .position(|e| e == "append src/sub/b.txt")
        .unwrap();
    assert!(events[..first_b].contains(&sync(r.run_dir.clone())));
}

#[test]
fn a_password_leaves_no_trace_in_the_output() {
    let (_dir, src, out) = tree();
    let (p, _) = counting_pipeline("1");
    let secret = "pw-9d41-do-not-store";
    let mut o = opts(&src, &out);
    o.request.password = Some(secret.to_string());
    let r = convert(&p, &o).unwrap();
    assert_eq!(r.summary.read, 3);
    let files = snapshot(&out);
    assert!(files.keys().any(|k| k.ends_with(".rezzer/journal.jsonl")));
    assert!(files.keys().any(|k| k.ends_with(".rezzer/run.json")));
    for (path, bytes) in &files {
        let hit = bytes.windows(secret.len()).any(|w| w == secret.as_bytes());
        assert!(!hit, "{} holds the password", path.display());
    }
}

#[test]
fn an_entry_limit_loss_keeps_the_level_line() {
    let (_dir, src, out) = tree();
    let config = Config {
        limits: rezzer_limits::Limits {
            max_container_entries: 2,
            ..rezzer_limits::Limits::default()
        },
        ..Config::default()
    };
    let p: Pipeline = counting_pipeline_with("1", Arc::new(AtomicUsize::new(0)), config);
    let r = convert(&p, &opts(&src, &out)).unwrap();
    let loaded = load(&state(&r.run_dir)).unwrap();
    // The root lists 2 entries; `sub` hits the limit with its 2 files. The loss of its rest
    // and the level itself are two lines.
    assert_eq!(loaded.entries["src/sub"].kind, JournalKind::Level);
    let rest = &loaded.entries["src/sub//"];
    assert_eq!(rest.kind, JournalKind::NotRead);
    assert_eq!(rest.parent, "src/sub");
    assert!(
        rest.why.as_deref().unwrap().contains("2 more entries"),
        "{rest:?}"
    );
    assert_eq!(r.summary.not_read, 1);
    assert_eq!(r.summary.read, 1);
}

#[test]
fn a_run_folder_that_is_the_source_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a");
    let docs = a.join("docs");
    std::fs::create_dir_all(&docs).unwrap();
    std::fs::write(docs.join("x.txt"), "x\n").unwrap();
    let before = snapshot(&a);
    let err = plan_run(&ConvertSource::Path(docs.clone()), &a).unwrap_err();
    assert!(matches!(err, ConvertError::OutputName(_)), "{err}");
    let (p, reads) = counting_pipeline("1");
    let err = convert(&p, &opts(&docs, &a)).unwrap_err();
    assert!(matches!(err, ConvertError::OutputName(_)), "{err}");
    assert!(err.to_string().contains("source folder itself"), "{err}");
    assert_eq!(snapshot(&a), before);
    assert_eq!(reads.load(Ordering::SeqCst), 0);
}

#[test]
fn a_source_folder_named_like_the_run_folder_is_never_written() {
    // `convert src -o src` would plan src/src, which is a folder of the source.
    let (_dir, src, _) = tree();
    std::fs::create_dir_all(src.join("src")).unwrap();
    std::fs::write(src.join("src/inner.txt"), "inner\n").unwrap();
    let before = snapshot(&src);
    let (p, _) = counting_pipeline("1");
    let err = convert(&p, &opts(&src, &src)).unwrap_err();
    assert!(matches!(err, ConvertError::OutputName(_)), "{err}");
    assert!(
        err.to_string().contains("is a folder of the source"),
        "{err}"
    );
    assert_eq!(snapshot(&src), before);
}

#[test]
fn an_output_that_is_the_source_skips_its_run_folder() {
    let (_dir, src, _) = tree();
    let (p, _) = counting_pipeline("1");
    let first = convert(&p, &opts(&src, &src)).unwrap();
    assert_eq!(first.run_dir, src.join("src"));
    assert_eq!(first.summary.units, 3);
    let second = convert(&p, &opts(&src, &src)).unwrap();
    assert_eq!((second.summary.units, second.summary.read), (3, 0));
    let loaded = load(&state(&second.run_dir)).unwrap();
    assert!(!loaded.entries.keys().any(|k| k.starts_with("src/src")));
}

#[test]
fn an_output_inside_the_source_is_not_converted_again() {
    let (_dir, src, _) = tree();
    let out = src.join("out");
    let (p, _) = counting_pipeline("1");
    let first = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!(first.summary.units, 3);
    let second = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!((second.summary.units, second.summary.read), (3, 0));
    let loaded = load(&state(&second.run_dir)).unwrap();
    assert!(!loaded.entries.keys().any(|k| k.starts_with("src/out")));
}

#[test]
fn a_file_changed_during_the_run_keeps_its_old_outputs_named() {
    let (_dir, src, out) = tree();
    let (p, _) = counting_pipeline("1");
    convert(&p, &opts(&src, &out)).unwrap();
    std::fs::write(src.join("a.txt"), "alpha two\n").unwrap();
    let file = src.join("a.txt");
    let hooks = TestHooks {
        before_read: Some(Arc::new(move |address: &str| {
            if address == "src/a.txt" {
                std::fs::write(&file, "alpha three, longer\n").unwrap();
            }
        })),
        ..TestHooks::default()
    };
    let r = convert(
        &p,
        &ConvertOptions {
            hooks,
            ..opts(&src, &out)
        },
    )
    .unwrap();
    assert_eq!((r.summary.read, r.summary.not_read), (0, 1));
    let loaded = load(&state(&r.run_dir)).unwrap();
    let a = &loaded.entries["src/a.txt"];
    assert_eq!(a.kind, JournalKind::NotRead);
    assert_eq!(
        a.why.as_deref(),
        Some("changed while Rezzer was reading: size or time changed")
    );
    assert_eq!(a.outputs.len(), 1);
    assert_eq!(a.outputs[0].path, "src/a.txt.md");
    // The next run reads it.
    assert_eq!(convert(&p, &opts(&src, &out)).unwrap().summary.read, 1);
}

/// The names in `dir`, sorted.
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// A source folder `Docs` with one file, and an output folder that exists.
fn docs_tree() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("a/Docs");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("x.txt"), "x\n").unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    (dir, src, out)
}

#[test]
fn a_clashing_folder_made_between_plan_and_lock_moves_the_run_once() {
    let (_dir, src, out) = docs_tree();
    let (p, _) = counting_pipeline("1");
    let calls = Arc::new(AtomicUsize::new(0));
    let (seen, root) = (calls.clone(), out.clone());
    let hooks = TestHooks {
        after_plan: Some(Arc::new(move |leaf: &str| {
            if seen.fetch_add(1, Ordering::SeqCst) == 0 {
                std::fs::create_dir(root.join(leaf.to_lowercase())).unwrap();
            }
        })),
        ..TestHooks::default()
    };
    let r = convert(
        &p,
        &ConvertOptions {
            hooks,
            ..opts(&src, &out)
        },
    )
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(r.address.starts_with("Docs-"), "{}", r.address);
    assert_eq!(r.summary.read, 1);
    // The other folder keeps nothing of this run, and no empty first try is left.
    let mut want = vec!["docs".to_string(), r.address.clone()];
    want.sort();
    assert_eq!(names(&out), want);
    assert_eq!(names(&out.join("docs")), left_by_a_moved_run());
}

/// What a run that moved to another leaf leaves in the folder it first locked. Windows cannot
/// remove the lock file while the lock is held, and removing it after would let another run
/// that took the lock in between lose its lock file, so there `.rezzer/` with only the lock
/// stays (the folder then counts as an unfinished run folder, see `is_run_state`).
fn left_by_a_moved_run() -> Vec<String> {
    if cfg!(windows) {
        vec![".rezzer".to_string()]
    } else {
        Vec::new()
    }
}

#[test]
fn an_output_that_keeps_changing_while_planning_is_refused() {
    let (_dir, src, out) = docs_tree();
    let (p, reads) = counting_pipeline("1");
    let root = out.clone();
    let hooks = TestHooks {
        after_plan: Some(Arc::new(move |leaf: &str| {
            std::fs::create_dir(root.join(leaf.to_lowercase())).unwrap();
        })),
        ..TestHooks::default()
    };
    let err = convert(
        &p,
        &ConvertOptions {
            hooks,
            ..opts(&src, &out)
        },
    )
    .unwrap_err();
    assert!(matches!(err, ConvertError::OutputName(_)), "{err}");
    assert!(
        err.to_string()
            .contains("changed while the run was planned"),
        "{err}"
    );
    assert_eq!(reads.load(Ordering::SeqCst), 0);
    // Only the two folders the other side made, each empty: nothing of this run is left.
    let left = names(&out);
    assert_eq!(left.len(), 2, "{left:?}");
    for name in left {
        let inside = names(&out.join(&name));
        assert!(
            inside.is_empty() || inside == left_by_a_moved_run(),
            "{name}: {inside:?}"
        );
    }
}

#[test]
fn a_failure_after_the_run_started_leaves_it_stopped() {
    let (_dir, src, out) = tree();
    let (p, _) = counting_pipeline("1");
    let r = convert(&p, &opts(&src, &out)).unwrap();
    let path = journal_path(&r.run_dir);
    let text = read(&path);
    let mut lines: Vec<&str> = text.lines().collect();
    lines[1] = "{not json";
    std::fs::write(&path, format!("{}\n", lines.join("\n"))).unwrap();
    let err = convert(&p, &opts(&src, &out)).unwrap_err();
    assert!(matches!(err, ConvertError::State(_)), "{err}");
    let run = RunFile::load(&state(&r.run_dir)).unwrap().unwrap();
    assert_eq!(run.status, RunStatus::Stopped);
    assert!(run.message.unwrap().contains("line 2"));
    // The lock was released: the next run takes it and fails the same way, not as locked.
    assert!(matches!(
        convert(&p, &opts(&src, &out)),
        Err(ConvertError::State(_))
    ));
}

#[test]
fn an_output_inside_the_source_is_one_not_read_line() {
    let (_dir, src, _) = tree();
    std::fs::create_dir_all(src.join("a")).unwrap();
    std::fs::write(src.join("a/x.txt"), "x\n").unwrap();
    let (p, _) = counting_pipeline("1");
    let r = convert(&p, &opts(&src, &src.join("a"))).unwrap();
    assert_eq!(r.summary.units, 3);
    assert_eq!(r.summary.not_read, 1);
    let loaded = load(&state(&r.run_dir)).unwrap();
    let line = &loaded.entries["src//a"];
    assert_eq!(line.kind, JournalKind::NotRead);
    assert_eq!(
        line.why.as_deref(),
        Some("the output folder, not read as source")
    );
    assert!(!loaded.entries.keys().any(|k| k.starts_with("src/a/")));
}

#[test]
fn another_run_folder_inside_the_source_is_not_read_as_source() {
    let (dir, src, out) = tree();
    let other = dir.path().join("other");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("y.txt"), "y\n").unwrap();
    let (p, _) = counting_pipeline("1");
    // A run of `other` whose run folder lies in the source: src/other/.
    convert(&p, &opts(&other, &src)).unwrap();
    assert!(src.join("other/.rezzer/run.json").is_file());
    let r = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!(r.summary.units, 3);
    let loaded = load(&state(&r.run_dir)).unwrap();
    let line = &loaded.entries["src//other"];
    assert_eq!(
        line.why.as_deref(),
        Some("a Rezzer run folder, not read as source")
    );
    assert!(!loaded.entries.keys().any(|k| k.starts_with("src/other")));
}

#[test]
fn a_reader_panic_is_a_failed_line_with_its_files() {
    let (_dir, src, out) = tree();
    std::fs::write(src.join("sub/b.txt"), "PANIC\n").unwrap();
    let (p, reads) = counting_pipeline("1");
    let r = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!((r.summary.read, r.summary.failed), (3, 1));
    let loaded = load(&state(&r.run_dir)).unwrap();
    let b = &loaded.entries["src/sub/b.txt"];
    assert_eq!(b.completeness.as_deref(), Some("failed"));
    for o in &b.outputs {
        assert!(out.join(&o.path).is_file(), "{}", o.path);
    }
    // Not retried until its stamp changes.
    assert_eq!(convert(&p, &opts(&src, &out)).unwrap().summary.read, 0);
    assert_eq!(reads.load(Ordering::SeqCst), 3);
}

#[test]
fn a_read_that_panics_after_placing_files_names_them() {
    let (_dir, src, out) = tree();
    std::fs::write(src.join("sub/b.txt"), "bravo PIC\n").unwrap();
    let (p, _) = counting_pipeline("1");
    let hooks = TestHooks {
        after_run_into: Some(Arc::new(|address: &str| {
            if address == "src/sub/b.txt" {
                panic!("a stop after the files were placed");
            }
        })),
        ..TestHooks::default()
    };
    let r = convert(
        &p,
        &ConvertOptions {
            hooks,
            ..opts(&src, &out)
        },
    )
    .unwrap();
    assert_eq!((r.summary.read, r.summary.failed), (3, 1));
    let loaded = load(&state(&r.run_dir)).unwrap();
    let b = &loaded.entries["src/sub/b.txt"];
    assert_eq!(b.completeness.as_deref(), Some("failed"));
    assert_eq!(
        b.why.as_deref(),
        Some("the read stopped with an internal error")
    );
    let paths: Vec<&str> = b.outputs.iter().map(|o| o.path.as_str()).collect();
    assert!(paths.contains(&"src/sub/b.txt.md"), "{paths:?}");
    assert!(
        paths.iter().any(|p| p.starts_with("src/sub/b.txt.assets/")),
        "{paths:?}"
    );
    for o in &b.outputs {
        let bytes = std::fs::read(out.join(&o.path)).unwrap();
        let sha: String = <sha2::Sha256 as sha2::Digest>::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(sha, o.sha256);
    }
}

#[test]
fn a_changed_setting_reads_every_unit_again() {
    let (_dir, src, out) = tree();
    let (p, reads) = counting_pipeline("1");
    convert(&p, &opts(&src, &out)).unwrap();
    let mut o = opts(&src, &out);
    o.request.part_size = Some(5000);
    let r = convert(&p, &o).unwrap();
    assert_eq!((r.summary.read, r.summary.unchanged), (3, 0));
    assert_eq!(reads.load(Ordering::SeqCst), 6);
    assert_eq!(convert(&p, &o).unwrap().summary.read, 0);
}

#[test]
fn a_file_that_cannot_be_opened_waits_for_a_new_stamp() {
    let (_dir, src, out) = tree();
    // c.txt (8 bytes) is over the limit, a.txt and b.txt (6 bytes) are not.
    let config = Config {
        limits: rezzer_limits::Limits {
            max_file_bytes: 7,
            ..rezzer_limits::Limits::default()
        },
        ..Config::default()
    };
    let reads = Arc::new(AtomicUsize::new(0));
    let p = counting_pipeline_with("1", reads.clone(), config);
    let r = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!((r.summary.read, r.summary.failed), (3, 1));
    let loaded = load(&state(&r.run_dir)).unwrap();
    let c = &loaded.entries["src/sub/c.txt"];
    assert_eq!(c.kind, JournalKind::Unit);
    assert_eq!(c.completeness.as_deref(), Some("failed"));
    assert_eq!((c.format, c.reader.as_deref()), (None, None));
    assert!(c.why.is_some());
    assert_eq!(reads.load(Ordering::SeqCst), 2);
    let r = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!((r.summary.read, r.summary.unchanged), (0, 3));
    std::fs::write(src.join("sub/c.txt"), "charlie two\n").unwrap();
    let r = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!((r.summary.read, r.summary.failed), (1, 1));
}

#[test]
fn a_source_moved_into_the_run_folder_after_planning_is_refused() {
    // The plan sees no out/docs; the source is moved there before the run folder is opened.
    // Only the identity check of the open folders can tell.
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("x/docs");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("y.txt"), "y\n").unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    let (from, to) = (src.clone(), out.join("docs"));
    let hooks = TestHooks {
        after_plan: Some(Arc::new(move |_: &str| {
            std::fs::rename(&from, &to).unwrap();
        })),
        ..TestHooks::default()
    };
    let (p, reads) = counting_pipeline("1");
    let err = convert(
        &p,
        &ConvertOptions {
            hooks,
            ..opts(&src, &out)
        },
    )
    .unwrap_err();
    assert!(matches!(err, ConvertError::OutputName(_)), "{err}");
    assert!(err.to_string().contains("source folder itself"), "{err}");
    assert_eq!(names(&out.join("docs")), ["y.txt".to_string()]);
    assert_eq!(reads.load(Ordering::SeqCst), 0);
}

#[cfg(unix)]
#[test]
fn a_moved_run_folder_loses_its_lock_file_before_the_lock_is_free() {
    let (_dir, src, out) = docs_tree();
    let (p, _) = counting_pipeline("1");
    let calls = Arc::new(AtomicUsize::new(0));
    let (seen, root) = (calls.clone(), out.clone());
    type Seen = Vec<(bool, Option<rezzer_collection::RunLock>)>;
    let free = Arc::new(Mutex::new(Seen::new()));
    let (taken, root2) = (free.clone(), out.clone());
    let hooks = TestHooks {
        after_plan: Some(Arc::new(move |leaf: &str| {
            if seen.fetch_add(1, Ordering::SeqCst) == 0 {
                std::fs::create_dir(root.join(leaf.to_lowercase())).unwrap();
            }
        })),
        // The lock of the first attempt was just released: another run tries to take it.
        after_unlock: Some(Arc::new(move |leaf: &str| {
            let state = root2.join(leaf).join(".rezzer");
            let lock = Folder::open(&state)
                .ok()
                .flatten()
                .and_then(|f| rezzer_collection::RunLock::acquire(&f).ok());
            taken
                .lock()
                .unwrap()
                .push((state.join("lock").exists(), lock));
        })),
        ..TestHooks::default()
    };
    let r = convert(
        &p,
        &ConvertOptions {
            hooks,
            ..opts(&src, &out)
        },
    )
    .unwrap();
    assert!(r.address.starts_with("Docs-"), "{}", r.address);
    let free = free.lock().unwrap();
    assert_eq!(free.len(), 1);
    // When the lock was free, its file and folder were already gone: nobody could take it.
    assert!(!free[0].0);
    assert!(free[0].1.is_none());
}

#[test]
fn a_first_run_that_stopped_before_its_run_file_is_taken_up_again() {
    // `convert src -o src` stopped between making src/src/.rezzer/ and storing run.json.
    let (_dir, src, _) = tree();
    std::fs::create_dir_all(src.join("src/.rezzer/tmp")).unwrap();
    std::fs::write(src.join("src/.rezzer/lock"), "").unwrap();
    let (p, _) = counting_pipeline("1");
    let r = convert(&p, &opts(&src, &src)).unwrap();
    assert_eq!(r.run_dir, src.join("src"));
    assert_eq!((r.summary.units, r.summary.read), (3, 3));
    assert!(src.join("src/.rezzer/run.json").is_file());
}

#[test]
fn a_source_folder_with_a_stray_state_folder_is_still_source() {
    let (_dir, src, _) = tree();
    for extra in ["notes", "tmp/left.bin"] {
        let state = src.join("src/.rezzer");
        let _ = std::fs::remove_dir_all(src.join("src"));
        std::fs::create_dir_all(state.join("tmp")).unwrap();
        std::fs::write(state.join("lock"), "").unwrap();
        std::fs::write(state.join(extra), "x").unwrap();
        let before = snapshot(&src);
        let (p, _) = counting_pipeline("1");
        let err = convert(&p, &opts(&src, &src)).unwrap_err();
        assert!(matches!(err, ConvertError::OutputName(_)), "{extra}: {err}");
        assert_eq!(snapshot(&src), before);
    }
}

/// Every folder under `root`, by path relative to `root`, sorted.
fn folders(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() && !path.is_symlink() {
                found.push(path.strip_prefix(root).unwrap().to_path_buf());
                stack.push(path);
            }
        }
    }
    found.sort();
    found
}

/// [`tree`] with two more files: src/d.txt and src/sub/e.txt. In walk order the units are
/// src/a.txt, src/d.txt, src/sub/b.txt, src/sub/c.txt and src/sub/e.txt.
fn five() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let (dir, src, out) = tree();
    std::fs::write(src.join("d.txt"), "delta\n").unwrap();
    std::fs::write(src.join("sub/e.txt"), "echo\n").unwrap();
    (dir, src, out)
}

/// The addresses of the journal's lines, in file order.
fn journal_addresses(run: &Path) -> Vec<String> {
    read(journal_path(run))
        .lines()
        .map(|line| {
            let v: serde_json::Value = serde_json::from_str(line).unwrap();
            v["address"].as_str().unwrap().to_string()
        })
        .collect()
}

#[test]
fn resume_after_a_stop_reads_only_the_rest_and_keeps_no_cut_unit() {
    let (_dir, src, out) = five();
    let (p, _) = counting_pipeline("1");
    let req = request();
    let cancel = req.cancel.clone();
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let log = seen.clone();
    let hooks = TestHooks {
        before_read: Some(Arc::new(move |address: &str| {
            let mut log = log.lock().unwrap();
            log.push(address.to_string());
            if log.len() == 3 {
                cancel.cancel();
            }
        })),
        ..TestHooks::default()
    };
    let first = convert(
        &p,
        &ConvertOptions {
            request: req,
            hooks,
            ..opts(&src, &out)
        },
    )
    .unwrap();
    assert_eq!(first.status, RunStatus::Stopped);
    assert_eq!(first.summary.read, 2);
    let cut = seen.lock().unwrap()[2].clone();
    assert_eq!(cut, "src/sub/b.txt");
    // The cut unit is not journalled and the file its read made is gone.
    let loaded = load(&state(&first.run_dir)).unwrap();
    assert!(!loaded.entries.contains_key(&cut));
    assert!(!out.join("src/sub/b.txt.md").exists());
    assert_eq!(
        names(&first.run_dir.join(".rezzer/tmp")),
        Vec::<String>::new()
    );
    let run = RunFile::load(&state(&first.run_dir)).unwrap().unwrap();
    assert_eq!(run.status, RunStatus::Stopped);

    let second = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!(second.status, RunStatus::Done);
    assert_eq!(first.summary.read + second.summary.read, 5);
    assert_eq!(second.summary.unchanged, first.summary.read);
    let addresses = journal_addresses(&second.run_dir);
    let unique: std::collections::BTreeSet<&String> = addresses.iter().collect();
    assert_eq!(unique.len(), addresses.len(), "{addresses:?}");
    for unit in [
        "src/a.txt",
        "src/d.txt",
        "src/sub/b.txt",
        "src/sub/c.txt",
        "src/sub/e.txt",
    ] {
        assert!(addresses.iter().any(|a| a == unit), "{unit}");
        let md = read(out.join(format!("{unit}.md")));
        assert!(md.contains("completeness: complete\n"), "{unit}: {md}");
    }
}

#[cfg(unix)]
#[test]
fn a_file_swapped_for_a_symlink_after_the_walk_is_not_read() {
    let (_dir, src, out) = tree();
    let (p, reads) = counting_pipeline("1");
    let b = src.join("sub/b.txt");
    let target = src.join("a.txt");
    let hooks = TestHooks {
        before_read: Some(Arc::new(move |address: &str| {
            if address == "src/sub/b.txt" {
                std::fs::remove_file(&b).unwrap();
                std::os::unix::fs::symlink(&target, &b).unwrap();
            }
        })),
        ..TestHooks::default()
    };
    let r = convert(
        &p,
        &ConvertOptions {
            hooks,
            ..opts(&src, &out)
        },
    )
    .unwrap();
    assert_eq!(r.status, RunStatus::Done);
    assert_eq!((r.summary.read, r.summary.not_read), (2, 1));
    assert_eq!(reads.load(Ordering::SeqCst), 2);
    let loaded = load(&state(&r.run_dir)).unwrap();
    let b = &loaded.entries["src/sub/b.txt"];
    assert_eq!(b.kind, JournalKind::NotRead);
    assert_eq!(
        b.why.as_deref(),
        Some("changed while Rezzer was reading: now a symbolic link")
    );
    assert!(!out.join("src/sub/b.txt.md").exists());
    assert!(out.join("src/a.txt.md").is_file());
    assert!(out.join("src/sub/c.txt.md").is_file());
}

/// Gives a folder its write permission back when dropped, so a failed assert still lets the
/// temporary folder go.
#[cfg(unix)]
struct Writable(PathBuf);

#[cfg(unix)]
impl Drop for Writable {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
    }
}

#[cfg(unix)]
#[test]
fn a_write_error_stops_cleanly_and_resume_finishes() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, src, out) = tree();
    let sub = out.join("src/sub");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o555)).unwrap();
    let guard = Writable(sub.clone());
    // Root (or a file system that ignores modes) writes anyway: the test cannot bind there.
    if std::fs::File::create(sub.join("probe")).is_ok() {
        eprintln!(
            "a_write_error_stops_cleanly_and_resume_finishes: skipped, permissions are ignored for this user"
        );
        return;
    }
    let (p, _) = counting_pipeline("1");
    let r = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!(r.status, RunStatus::Stopped);
    let run = RunFile::load(&state(&r.run_dir)).unwrap().unwrap();
    assert_eq!(run.status, RunStatus::Stopped);
    let message = run.message.unwrap();
    assert!(message.contains("b.txt.md"), "{message}");
    // The operating system's own text of the error.
    assert!(message.contains("Permission denied"), "{message}");
    assert_eq!(names(&r.run_dir.join(".rezzer/tmp")), Vec::<String>::new());
    // The unit that could not be written is no failed line: it has no line at all.
    let loaded = load(&state(&r.run_dir)).unwrap();
    assert!(!loaded.entries.contains_key("src/sub/b.txt"));
    assert!(!loaded.entries.contains_key("src/sub/c.txt"));
    assert_eq!(r.summary.read, 1);
    assert_eq!(r.summary.failed, 0);

    drop(guard);
    let again = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!(again.status, RunStatus::Done);
    assert_eq!((again.summary.read, again.summary.unchanged), (2, 1));
    assert!(out.join("src/sub/b.txt.md").is_file());
    assert!(out.join("src/sub/c.txt.md").is_file());
}

#[test]
fn workers_do_not_change_the_output() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    for (path, text) in [
        ("a.txt", "alpha\n"),
        ("b.txt", "bravo PIC\n"),
        ("sub/a.txt", "alpha in sub\n"),
        ("sub/c.txt", "charlie PIC\n"),
        ("sub/deep/e.txt", "echo\n"),
        ("x/a.txt", "alpha in x\n"),
        (".hidden", "not read\n"),
    ] {
        let path = src.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    const WORKERS: usize = 4;
    let (p, _) = counting_pipeline("1");
    let one = dir.path().join("one");
    let r1 = convert(&p, &opts(&src, &one)).unwrap();

    // The first WORKERS reads wait for each other, so they provably run at once.
    let barrier = Arc::new(Barrier::new(WORKERS));
    let started = Arc::new(AtomicUsize::new(0));
    let events = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = events.clone();
    let hooks = TestHooks {
        before_read: Some(Arc::new(move |_: &str| {
            if started.fetch_add(1, Ordering::SeqCst) < WORKERS {
                barrier.wait();
            }
        })),
        events: Some(Arc::new(move |e: &str| {
            sink.lock().unwrap().push(e.to_string());
        })),
        ..TestHooks::default()
    };
    let many = dir.path().join("many");
    let r4 = convert(
        &p,
        &ConvertOptions {
            workers: WORKERS,
            hooks,
            ..opts(&src, &many)
        },
    )
    .unwrap();
    assert_eq!(r1.status, RunStatus::Done);
    assert_eq!(r4.status, RunStatus::Done);
    assert_eq!(r1.summary.read, 6);
    assert_eq!(
        r1.summary,
        Summary {
            seconds: r1.summary.seconds,
            ..r4.summary
        }
    );
    let without_run_file = |root: &Path| {
        let mut files = snapshot(root);
        assert!(files.remove(Path::new("src/.rezzer/run.json")).is_some());
        files
    };
    let a = without_run_file(&one);
    let b = without_run_file(&many);
    // The run files agree but for the time the run took.
    let run_file = |root: &Path| {
        let mut run = RunFile::load(&state(&root.join("src"))).unwrap().unwrap();
        if let Some(last) = run.last.as_mut() {
            last.seconds = 0;
        }
        run
    };
    assert_eq!(run_file(&one), run_file(&many));
    // So do the folders, empty ones included.
    assert_eq!(folders(&one), folders(&many));
    assert_eq!(a.keys().collect::<Vec<_>>(), b.keys().collect::<Vec<_>>());
    for (path, bytes) in &a {
        assert!(b[path] == *bytes, "{} differs", path.display());
    }
    // The pictures are part of what is compared.
    assert!(
        a.keys().any(|k| k.starts_with("src/sub/c.txt.assets")),
        "{:?}",
        a.keys()
    );

    // Each unit's files were synced on its worker before the calling thread journalled it.
    let events = events.lock().unwrap().clone();
    let mut appended = 0;
    for (i, e) in events.iter().enumerate() {
        if let Some(address) = e.strip_prefix("append ") {
            let synced = format!("synced {address}");
            assert!(events[..i].contains(&synced), "{address} in {events:?}");
            appended += 1;
        }
    }
    assert_eq!(appended, 6);
}

#[test]
fn default_workers_is_at_least_one() {
    assert!(default_workers() >= 1);
}

/// Hooks whose `open_error` gives `error` for the unit `address` and counts its calls.
fn failing_read(address: &'static str, error: &'static str) -> (TestHooks, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let hooks = TestHooks {
        open_error: Some(Arc::new(move |at: &str| {
            (at == address).then(|| {
                count.fetch_add(1, Ordering::SeqCst);
                error.to_string()
            })
        })),
        ..TestHooks::default()
    };
    (hooks, calls)
}

#[test]
fn a_source_file_that_cannot_be_read_is_not_read_and_the_run_goes_on() {
    let (_dir, src, out) = tree();
    let (p, reads) = counting_pipeline("1");
    let (hooks, calls) = failing_read("src/sub/b.txt", "Input/output error (os error 5)");
    let with_error = || ConvertOptions {
        hooks: hooks.clone(),
        ..opts(&src, &out)
    };
    let r = convert(&p, &with_error()).unwrap();
    assert_eq!(r.status, RunStatus::Done);
    assert_eq!((r.summary.read, r.summary.not_read), (2, 1));
    assert_eq!(r.summary.failed, 0);
    assert!(out.join("src/a.txt.md").is_file());
    assert!(out.join("src/sub/c.txt.md").is_file());
    assert!(!out.join("src/sub/b.txt.md").exists());
    let run = RunFile::load(&state(&r.run_dir)).unwrap().unwrap();
    assert_eq!(run.message, None);
    let loaded = load(&state(&r.run_dir)).unwrap();
    let b = &loaded.entries["src/sub/b.txt"];
    assert_eq!(b.kind, JournalKind::NotRead);
    assert_eq!(
        b.why.as_deref(),
        Some("could not be read: Input/output error (os error 5)")
    );
    // Every later run opens the file again, like a time cut.
    let again = convert(&p, &with_error()).unwrap();
    assert_eq!(again.status, RunStatus::Done);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        (
            again.summary.read,
            again.summary.unchanged,
            again.summary.not_read
        ),
        (0, 2, 1)
    );
    // Once it can be read, it is converted.
    let healed = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!((healed.summary.read, healed.summary.unchanged), (1, 2));
    assert!(out.join("src/sub/b.txt.md").is_file());
    assert_eq!(reads.load(Ordering::SeqCst), 3);
}

#[test]
fn a_file_that_grew_while_it_was_read_is_not_read_as_changed() {
    let (_dir, src, out) = tree();
    let (p, _) = counting_pipeline("1");
    let file = src.join("sub/b.txt");
    let hooks = TestHooks {
        open_error: Some(Arc::new(move |at: &str| {
            (at == "src/sub/b.txt").then(|| {
                use std::io::Write;
                let mut f = std::fs::OpenOptions::new()
                    .append(true)
                    .open(&file)
                    .unwrap();
                f.write_all(b"+").unwrap();
                "file changed while reading".to_string()
            })
        })),
        ..TestHooks::default()
    };
    let r = convert(
        &p,
        &ConvertOptions {
            hooks,
            ..opts(&src, &out)
        },
    )
    .unwrap();
    assert_eq!(r.status, RunStatus::Done);
    assert_eq!((r.summary.read, r.summary.not_read), (2, 1));
    let loaded = load(&state(&r.run_dir)).unwrap();
    assert_eq!(
        loaded.entries["src/sub/b.txt"].why.as_deref(),
        Some("changed while Rezzer was reading: size or time changed")
    );
    assert_eq!(convert(&p, &opts(&src, &out)).unwrap().summary.read, 1);
}

#[test]
fn a_level_whose_units_are_all_not_read_holds_only_its_overview() {
    let (_dir, src, out) = tree();
    let (p, _) = counting_pipeline("1");
    let hooks = TestHooks {
        open_error: Some(Arc::new(|at: &str| {
            at.starts_with("src/sub/")
                .then(|| "Input/output error (os error 5)".to_string())
        })),
        ..TestHooks::default()
    };
    let r = convert(
        &p,
        &ConvertOptions {
            hooks,
            ..opts(&src, &out)
        },
    )
    .unwrap();
    assert_eq!((r.summary.read, r.summary.not_read), (1, 2));
    assert!(out.join("src/a.txt.md").is_file());
    // Every level has an overview (Task 8); no unit file was left in it.
    let names: Vec<_> = std::fs::read_dir(out.join("src/sub"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, ["_overview.md"]);
    // The next run reads them.
    assert_eq!(convert(&p, &opts(&src, &out)).unwrap().summary.read, 2);
    assert!(out.join("src/sub/b.txt.md").is_file());
}

/// A source folder with six units: src/a.txt, src/b.txt, src/sub/c.txt, then src/x/d.txt,
/// src/x/e.txt and src/x/f.txt.
fn six() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    for name in [
        "a.txt",
        "b.txt",
        "sub/c.txt",
        "x/d.txt",
        "x/e.txt",
        "x/f.txt",
    ] {
        let path = src.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("{name}\n")).unwrap();
    }
    let out = dir.path().join("out");
    (dir, src, out)
}

const SIX: [&str; 6] = [
    "src/a.txt",
    "src/b.txt",
    "src/sub/c.txt",
    "src/x/d.txt",
    "src/x/e.txt",
    "src/x/f.txt",
];

/// After a stopped run with several workers, whatever the timing: each unit line is there
/// once, a unit has a file exactly when it has a line, tmp is empty, and the resume reads
/// exactly the rest and ends done.
fn check_stop_and_resume(
    p: &Pipeline,
    src: &Path,
    out: &Path,
    first: &rezzer_collection::RunReport,
) {
    assert_eq!(first.status, RunStatus::Stopped);
    let addresses = journal_addresses(&first.run_dir);
    let unique: std::collections::BTreeSet<&String> = addresses.iter().collect();
    assert_eq!(unique.len(), addresses.len(), "{addresses:?}");
    let units: Vec<&str> = SIX
        .iter()
        .copied()
        .filter(|u| addresses.iter().any(|a| a == u))
        .collect();
    assert_eq!(units.len() as u64, first.summary.read, "{addresses:?}");
    for unit in SIX {
        assert_eq!(
            out.join(format!("{unit}.md")).exists(),
            units.contains(&unit),
            "{unit}"
        );
    }
    assert_eq!(
        names(&first.run_dir.join(".rezzer/tmp")),
        Vec::<String>::new()
    );
    let resume = convert(
        p,
        &ConvertOptions {
            workers: 3,
            ..opts(src, out)
        },
    )
    .unwrap();
    assert_eq!(resume.status, RunStatus::Done);
    assert_eq!(resume.summary.read, 6 - first.summary.read);
    assert_eq!(resume.summary.unchanged, first.summary.read);
    for unit in SIX {
        let md = read(out.join(format!("{unit}.md")));
        assert!(md.contains("completeness: complete\n"), "{unit}: {md}");
    }
}

/// `before_read` hooks that make the first `n` reads wait for each other, then call `then`
/// on the one the barrier picks as leader.
fn together(n: usize, then: impl Fn() + Send + Sync + 'static) -> TestHooks {
    let barrier = Arc::new(Barrier::new(n));
    let started = Arc::new(AtomicUsize::new(0));
    TestHooks {
        before_read: Some(Arc::new(move |_: &str| {
            if started.fetch_add(1, Ordering::SeqCst) < n && barrier.wait().is_leader() {
                then();
            }
        })),
        ..TestHooks::default()
    }
}

#[test]
fn a_cancel_with_several_workers_keeps_each_line_once_and_resume_reads_the_rest() {
    let (_dir, src, out) = six();
    let (p, _) = counting_pipeline("1");
    let req = request();
    let cancel = req.cancel.clone();
    let first = convert(
        &p,
        &ConvertOptions {
            workers: 3,
            request: req,
            hooks: together(3, move || cancel.cancel()),
            ..opts(&src, &out)
        },
    )
    .unwrap();
    // The leader cancels before its own read: at least that unit is cut.
    assert!(first.summary.read < 6);
    check_stop_and_resume(&p, &src, &out, &first);
}

#[cfg(unix)]
#[test]
fn a_write_error_with_several_workers_keeps_each_line_once_and_resume_reads_the_rest() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, src, out) = six();
    let sub = out.join("src/sub");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o555)).unwrap();
    let guard = Writable(sub.clone());
    if std::fs::File::create(sub.join("probe")).is_ok() {
        eprintln!(
            "a_write_error_with_several_workers_keeps_each_line_once_and_resume_reads_the_rest: skipped, permissions are ignored for this user"
        );
        return;
    }
    let (p, _) = counting_pipeline("1");
    // a, b and sub/c are read at once; sub/c cannot be written.
    let first = convert(
        &p,
        &ConvertOptions {
            workers: 3,
            hooks: together(3, || {}),
            ..opts(&src, &out)
        },
    )
    .unwrap();
    let run = RunFile::load(&state(&first.run_dir)).unwrap().unwrap();
    let message = run.message.unwrap();
    assert!(message.contains("c.txt.md"), "{message}");
    assert_eq!(first.summary.failed, 0);
    drop(guard);
    check_stop_and_resume(&p, &src, &out, &first);
}

/// Without the `mail` feature an mbox file is a file unit, as before mailboxes: no level, no
/// mail layout. Run it with `cargo nextest run -p rezzer-collection --no-default-features`.
#[cfg(not(feature = "mail"))]
#[test]
fn without_the_mail_feature_an_mbox_is_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("Inbox"),
        "From anne@example.org Mon Jan  1 10:00:00 2024\nFrom: anne@example.org\n\
         Subject: s\nMessage-ID: <x@example.org>\n\nbody\n",
    )
    .unwrap();
    let (pipeline, _) = counting_pipeline("1");
    let report = convert(&pipeline, &opts(&src, &out)).unwrap();
    let lines = load(&state(&report.run_dir)).unwrap();
    let line = lines
        .entries
        .get("src/Inbox")
        .unwrap_or_else(|| panic!("no line src/Inbox"));
    assert_ne!(line.kind, JournalKind::Level, "{line:?}");
    assert!(!out.join("mail").exists());
}

/// Without the `mail` feature an mbox file is no source (it is one file, as before) and a mail
/// file in a folder is a file unit like any other: no mail layout. Run it with
/// `cargo nextest run -p rezzer-collection --no-default-features`.
#[cfg(not(feature = "mail"))]
#[test]
fn without_the_mail_feature_an_mbox_is_no_source_and_an_eml_is_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    std::fs::create_dir_all(&src).unwrap();
    let mbox = src.join("Inbox");
    std::fs::write(
        &mbox,
        "From anne@example.org Mon Jan  1 10:00:00 2024\nFrom: anne@example.org\n\
         Subject: s\nMessage-ID: <x@example.org>\n\nbody\n",
    )
    .unwrap();
    let err = plan_run(&ConvertSource::Path(mbox.clone()), &out).unwrap_err();
    assert!(
        matches!(&err, ConvertError::NotAContainer(p) if *p == mbox),
        "{err}"
    );
    assert!(
        err.to_string()
            .contains("is one file: read it with rezzer read"),
        "{err}"
    );
    std::fs::write(
        src.join("a.eml"),
        "From: anne@example.org\r\nSubject: s\r\nMessage-ID: <y@example.org>\r\n\r\nbody\r\n",
    )
    .unwrap();
    let (pipeline, _) = counting_pipeline("1");
    let report = convert(&pipeline, &opts(&src, &out)).unwrap();
    let lines = load(&state(&report.run_dir)).unwrap();
    let line = lines
        .entries
        .get("src/a.eml")
        .unwrap_or_else(|| panic!("no line src/a.eml"));
    assert_eq!(line.kind, JournalKind::Unit, "{line:?}");
    assert!(line.mail.is_none(), "{line:?}");
    assert!(!out.join("mail").exists());
}

#[test]
fn a_journal_with_a_line_of_an_unknown_kind_refuses_the_run_and_stays() {
    // The last line sorts last (`_`) and is whole: a later Rezzer wrote it. The run stops with
    // a message and changes no byte of the journal.
    let (_dir, src, out) = tree();
    let (p, _reads) = counting_pipeline("1");
    let r = convert(&p, &opts(&src, &out)).unwrap();
    let path = journal_path(&r.run_dir);
    let mut text = read(&path);
    text.push_str(
        &serde_json::json!({
            "v": 1,
            "kind": "future",
            "address": "src/_future/x",
            "parent": "src/_future",
            "source": "",
            "size": 0,
            "stamp": "",
            "settings": "s",
            "losses": 0,
            "outputs": [{ "path": "src/_future/x.md", "sha256": "" }],
        })
        .to_string(),
    );
    text.push('\n');
    std::fs::write(&path, &text).unwrap();
    let before = std::fs::read(&path).unwrap();
    let err = convert(&p, &opts(&src, &out)).unwrap_err();
    let message = err.to_string();
    assert!(message.contains("newer Rezzer"), "{message}");
    assert_eq!(std::fs::read(&path).unwrap(), before);
}
