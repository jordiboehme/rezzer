// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! How a run ends early: a cancel during the walk or the hash of an archive, and a journal
//! write that fails. Work is counted in journal lines and pages written, never in time.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::{counting_pipeline, zip_of};
use rezzer_collection::{
    ConvertOptions, ConvertSource, ProgressCell, RunFile, RunStatus, TestHooks, convert, load,
};
use rezzer_pipeline::{CancelToken, Folder, Request};

fn opts_for(source: ConvertSource, out: &Path, cancel: &CancelToken) -> ConvertOptions {
    ConvertOptions {
        source,
        output: out.to_path_buf(),
        request: Request {
            generated_at: Some("2026-01-01T00:00:00Z".to_string()),
            cancel: cancel.clone(),
            ..Request::default()
        },
        workers: 1,
        include_hidden: false,
        progress: Arc::new(ProgressCell::new()),
        hooks: TestHooks::default(),
    }
}

fn dirs() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let out = dir.path().join("out");
    (dir, src, out)
}

/// The journal lines of the run folder `run` (none when there is no journal).
fn journal_keys(run: &Path) -> Vec<String> {
    let state = Folder::open(&run.join(".rezzer")).unwrap().unwrap();
    load(&state).unwrap().entries.into_keys().collect()
}

/// Calls `cancel` when the events hook sees an event that starts with `at`.
fn cancel_at(at: &'static str, cancel: &CancelToken) -> TestHooks {
    let cancel = cancel.clone();
    TestHooks {
        events: Some(Arc::new(move |event: &str| {
            if event.starts_with(at) {
                cancel.cancel();
            }
        })),
        ..TestHooks::default()
    }
}

/// A cancel before the walk stops it at its first folder: the run ends stopped, with no line
/// journalled and no page written.
#[test]
fn a_cancel_stops_the_folder_walk() {
    let (_dir, src, out) = dirs();
    for sub in ["a", "a/b", "c"] {
        std::fs::create_dir_all(src.join(sub)).unwrap();
        std::fs::write(src.join(sub).join("f.txt"), "text\n").unwrap();
    }
    let cancel = CancelToken::default();
    cancel.cancel();
    let (p, _) = counting_pipeline("1");
    let r = convert(
        &p,
        &opts_for(ConvertSource::Path(src.clone()), &out, &cancel),
    )
    .unwrap();
    assert_eq!(r.status, RunStatus::Stopped, "{:?}", r.message);
    assert_eq!(r.summary.units, 0, "{:?}", r.summary);
    assert!(journal_keys(&r.run_dir).is_empty());
    assert!(!r.run_dir.join("_overview.md").exists());
    let state = Folder::open(&r.run_dir.join(".rezzer")).unwrap().unwrap();
    assert_eq!(
        RunFile::load(&state).unwrap().unwrap().status,
        RunStatus::Stopped
    );
}

/// A cancel while an archive's members are walked stops that walk at the next member.
#[test]
fn a_cancel_stops_the_walk_of_an_archive() {
    let (_dir, src, out) = dirs();
    let inner = zip_of(&[("in.txt", b"inner\n")]);
    std::fs::write(
        src.join("a.zip"),
        zip_of(&[("inner.zip", &inner), ("x.txt", b"x\n"), ("y.txt", b"y\n")]),
    )
    .unwrap();
    let cancel = CancelToken::default();
    let (p, _) = counting_pipeline("1");
    let o = ConvertOptions {
        hooks: cancel_at("detect ", &cancel),
        ..opts_for(ConvertSource::Path(src.clone()), &out, &cancel)
    };
    let r = convert(&p, &o).unwrap();
    assert_eq!(r.status, RunStatus::Stopped, "{:?}", r.message);
    assert!(
        journal_keys(&r.run_dir).is_empty(),
        "{:?}",
        journal_keys(&r.run_dir)
    );
}

/// A cancel while the run's own archive is hashed stops the hash: the run ends stopped before
/// it walks, and its run folder holds no journal line.
#[test]
fn a_cancel_stops_the_hash_of_the_source_archive() {
    let (_dir, src, out) = dirs();
    let zip = src.join("big.zip");
    std::fs::write(&zip, zip_of(&[("x.txt", b"x\n"), ("y.txt", b"y\n")])).unwrap();
    let cancel = CancelToken::default();
    let (p, reads) = counting_pipeline("1");
    let o = ConvertOptions {
        hooks: cancel_at("hash ", &cancel),
        ..opts_for(ConvertSource::Path(zip), &out, &cancel)
    };
    let r = convert(&p, &o).unwrap();
    assert_eq!(r.status, RunStatus::Stopped, "{:?}", r.message);
    assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert!(
        !r.run_dir.join(".rezzer/journal.jsonl").exists() || journal_keys(&r.run_dir).is_empty()
    );
}

/// Once a journal write failed, the run appends no more lines and writes no pages that would
/// need them: it ends stopped and says why.
#[test]
fn no_pages_after_a_failed_journal_write() {
    let (_dir, src, out) = dirs();
    for name in ["a.txt", "b.txt", "c.txt"] {
        std::fs::write(src.join(name), format!("{name}\n")).unwrap();
    }
    let (p, _) = counting_pipeline("1");
    let cancel = CancelToken::default();
    let o = ConvertOptions {
        hooks: TestHooks {
            journal_error: Some(Arc::new(|address: &str| {
                (address == "src/b.txt").then(|| "the disk is full".to_string())
            })),
            ..TestHooks::default()
        },
        ..opts_for(ConvertSource::Path(src.clone()), &out, &cancel)
    };
    let r = convert(&p, &o).unwrap();
    assert_eq!(r.status, RunStatus::Stopped);
    let message = r.message.unwrap_or_default();
    assert!(message.contains("cannot write the journal"), "{message}");
    assert!(!r.run_dir.join("_overview.md").exists());
    // The journal reads back whole, without the line that failed.
    let keys = journal_keys(&r.run_dir);
    assert!(keys.contains(&"src/a.txt".to_string()), "{keys:?}");
    assert!(!keys.contains(&"src/b.txt".to_string()), "{keys:?}");
}
