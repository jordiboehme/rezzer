// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The progress model, its throttled line and the ETA. Time is always given by the test.

mod common;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{counting_pipeline, mark_encrypted, zip_stored};
use rezzer_collection::{
    ConvertOptions, ConvertSource, Progress, ProgressCell, ProgressLine, ProgressUnit, RunStatus,
    Summary, TestHooks, convert, eta, eta_reading, summary_line,
};
use rezzer_pipeline::Request;

const AT: &str = "2026-01-01T00:00:00Z";

fn p() -> Progress {
    Progress {
        phase: "reading".to_string(),
        done: 3,
        total: Some(5),
        unit: ProgressUnit::Items,
        read: 1,
        unchanged: 2,
        not_read: 0,
        eta_seconds: Some(120),
    }
}

fn s(read: u64, unchanged: u64, removed: u64, not_read: u64) -> Summary {
    Summary {
        read,
        unchanged,
        removed,
        not_read,
        ..Summary::default()
    }
}

fn opts(src: &Path, out: &Path) -> ConvertOptions {
    ConvertOptions {
        source: ConvertSource::Path(src.to_path_buf()),
        output: out.to_path_buf(),
        request: Request {
            generated_at: Some(AT.to_string()),
            ..Request::default()
        },
        workers: 1,
        include_hidden: false,
        progress: Arc::new(ProgressCell::new()),
        hooks: TestHooks::default(),
    }
}

/// A source folder with five text files and an output path.
fn five() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    for name in ["a", "b", "c", "d", "e"] {
        std::fs::write(src.join(format!("{name}.txt")), format!("{name}\n")).unwrap();
    }
    let out = dir.path().join("out");
    (dir, src, out)
}

#[test]
fn terminal_lines_come_at_most_four_times_a_second() {
    let mut l = ProgressLine::new(true);
    let shown = (0..20)
        .filter(|i| l.offer(Duration::from_millis(i * 100), &p()).is_some())
        .count();
    // At 0, 300, 600 ... 1800 ms: an offer 250 ms or more after the last one.
    assert_eq!(shown, 7);
    // Exactly 250 ms after the last line is due, 249 ms is not.
    let mut l = ProgressLine::new(true);
    assert!(l.offer(Duration::from_millis(1000), &p()).is_some());
    assert!(l.offer(Duration::from_millis(1249), &p()).is_none());
    assert!(l.offer(Duration::from_millis(1250), &p()).is_some());
}

#[test]
fn plain_lines_come_every_ten_seconds() {
    let mut l = ProgressLine::new(false);
    let at: Vec<u64> = (0..35)
        .filter(|i| l.offer(Duration::from_secs(*i), &p()).is_some())
        .collect();
    assert_eq!(at, [0, 10, 20, 30]);
}

#[test]
fn eta_waits_for_five_percent_and_thirty_seconds() {
    assert_eq!(eta(4, 100, Duration::from_secs(60)), None);
    assert_eq!(eta(5, 100, Duration::from_secs(29)), None);
    assert_eq!(eta(5, 100, Duration::from_secs(30)), Some(570));
    assert_eq!(eta(0, 100, Duration::from_secs(300)), None);
    assert_eq!(eta(5, 0, Duration::from_secs(300)), None);
    assert_eq!(eta(100, 100, Duration::from_secs(300)), Some(0));
}

#[test]
fn engine_phases_and_counts_add_up() {
    let (_dir, src, out) = five();
    let (pipe, _) = counting_pipeline("1");
    let first = convert(&pipe, &opts(&src, &out)).unwrap();
    assert_eq!(first.summary.read, 5);
    // Two files stay as they are; three change their size.
    for name in ["a", "b", "c"] {
        std::fs::write(
            src.join(format!("{name}.txt")),
            format!("{name} is longer now\n"),
        )
        .unwrap();
    }
    let progress = Arc::new(ProgressCell::new());
    let phases = Arc::new(Mutex::new(Vec::<String>::new()));
    let mut o = opts(&src, &out);
    o.progress = progress.clone();
    let (cell, log) = (progress.clone(), phases.clone());
    let (cell2, log2) = (progress.clone(), phases.clone());
    o.hooks = TestHooks {
        before_read: Some(Arc::new(move |_| {
            let mut log = log.lock().unwrap();
            let phase = cell.snapshot().phase;
            if log.last() != Some(&phase) {
                log.push(phase);
            }
        })),
        events: Some(Arc::new(move |what: &str| {
            if what == "compact" {
                log2.lock().unwrap().push(cell2.snapshot().phase);
            }
        })),
        ..TestHooks::default()
    };
    assert!(!progress.finished());
    let r = convert(&pipe, &o).unwrap();
    assert_eq!(r.status, RunStatus::Done);
    let snap = progress.snapshot();
    assert_eq!((snap.done, snap.total), (5, Some(5)));
    assert_eq!((snap.read, snap.unchanged, snap.not_read), (3, 2, 0));
    assert_eq!(snap.unit, ProgressUnit::Items);
    assert_eq!(snap.eta_seconds, None);
    assert_eq!(snap.phase, "done");
    assert!(progress.finished());
    assert_eq!(
        *phases.lock().unwrap(),
        ["reading", "writing overviews"],
        "the phases a read and the end of the run see"
    );
}

#[test]
fn the_walk_is_a_phase_of_its_own() {
    let (_dir, src, out) = five();
    std::fs::write(src.join("z.zip"), zip_stored(&[("m.txt", b"member\n")])).unwrap();
    let (pipe, _) = counting_pipeline("1");
    let progress = Arc::new(ProgressCell::new());
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let (cell, log) = (progress.clone(), seen.clone());
    let mut o = opts(&src, &out);
    o.progress = progress.clone();
    o.hooks = TestHooks {
        after_plan: Some(Arc::new({
            let (cell, log) = (cell.clone(), log.clone());
            move |_| log.lock().unwrap().push(cell.snapshot().phase)
        })),
        archive_read_error: Some(Arc::new(move |_| {
            log.lock().unwrap().push(cell.snapshot().phase);
            None
        })),
        ..TestHooks::default()
    };
    convert(&pipe, &o).unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen.first().map(String::as_str), Some("planning"));
    assert!(seen.iter().any(|p| p == "walking"), "{seen:?}");
}

#[test]
fn a_stopped_run_is_finished_too() {
    let (_dir, src, out) = five();
    let (pipe, _) = counting_pipeline("1");
    let mut o = opts(&src, &out);
    let cancel = o.request.cancel.clone();
    o.hooks = TestHooks {
        before_read: Some(Arc::new(move |_| cancel.cancel())),
        ..TestHooks::default()
    };
    let progress = o.progress.clone();
    let r = convert(&pipe, &o).unwrap();
    assert_eq!(r.status, RunStatus::Stopped);
    assert!(progress.finished());
}

#[test]
fn a_failed_run_is_finished_too() {
    let dir = tempfile::tempdir().unwrap();
    let (pipe, _) = counting_pipeline("1");
    let o = opts(&dir.path().join("missing"), &dir.path().join("out"));
    let progress = o.progress.clone();
    assert!(convert(&pipe, &o).is_err());
    assert!(progress.finished());
}

#[test]
fn a_reader_panic_is_contained_and_the_run_finishes() {
    let (_dir, src, out) = five();
    std::fs::write(src.join("c.txt"), "PANIC\n").unwrap();
    let (pipe, _) = counting_pipeline("1");
    let o = opts(&src, &out);
    let progress = o.progress.clone();
    let r = convert(&pipe, &o).unwrap();
    assert_eq!(r.status, RunStatus::Done);
    let snap = progress.snapshot();
    assert_eq!((snap.done, snap.total), (5, Some(5)));
    assert!(progress.finished());
}

#[test]
fn counters_add_up_for_a_folder_with_a_zip_run_twice() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let out = dir.path().join("out");
    let mut bytes = zip_stored(&[
        ("one.txt", b"one\n"),
        ("two.txt", b"two\n"),
        ("secret.txt", b"classified"),
    ]);
    mark_encrypted(&mut bytes, b"secret.txt");
    std::fs::write(src.join("pack.zip"), bytes).unwrap();
    let (pipe, _) = counting_pipeline("1");

    let o = opts(&src, &out);
    let progress = o.progress.clone();
    let r = convert(&pipe, &o).unwrap();
    let snap = progress.snapshot();
    assert_eq!((snap.done, snap.total), (2, Some(2)));
    assert_eq!((snap.read, snap.unchanged, snap.not_read), (2, 0, 1));
    assert_eq!(
        (snap.read, snap.unchanged, snap.not_read),
        (r.summary.read, r.summary.unchanged, r.summary.not_read)
    );

    let o = opts(&src, &out);
    let progress = o.progress.clone();
    let r = convert(&pipe, &o).unwrap();
    assert_eq!((r.summary.read, r.summary.unchanged), (0, 2));
    let snap = progress.snapshot();
    assert_eq!((snap.done, snap.total), (2, Some(2)));
    assert_eq!((snap.read, snap.unchanged, snap.not_read), (0, 2, 1));
    assert_eq!(snap.not_read, r.summary.not_read);
    assert!(progress.finished());
}

#[test]
fn the_line_names_counts_and_phase_in_plain_words() {
    let mut l = ProgressLine::new(true);
    let line = l.offer(Duration::ZERO, &p()).unwrap();
    assert_eq!(
        line,
        "reading: 3 of 5 items, 2 unchanged, 0 not read, about 2 min left"
    );
    assert!(!line.contains(['\u{2014}', '\u{2013}']));
    let mut early = p();
    early.eta_seconds = None;
    early.total = None;
    early.phase = "walking".to_string();
    assert_eq!(
        ProgressLine::new(true)
            .offer(Duration::ZERO, &early)
            .unwrap(),
        "walking: 3 items, 2 unchanged, 0 not read"
    );
    early.eta_seconds = Some(45);
    assert!(
        ProgressLine::new(true)
            .offer(Duration::ZERO, &early)
            .unwrap()
            .ends_with("about 45 s left")
    );
    assert_eq!(
        summary_line("src", &s(3, 0, 0, 0)),
        "converted src: 3 read, 0 unchanged, 0 removed, 0 not read"
    );
    assert_eq!(
        summary_line("src", &s(1, 2, 3, 4)),
        "converted src: 1 read, 2 unchanged, 3 removed, 4 not read"
    );
}

#[test]
fn progress_serializes_in_snake_case() {
    let v = serde_json::to_value(p()).unwrap();
    assert_eq!(v["eta_seconds"], 120);
    assert_eq!(v["unit"], "items");
    assert_eq!(v["not_read"], 0);
    assert_eq!(
        serde_json::to_value(ProgressUnit::Bytes).unwrap(),
        serde_json::json!("bytes")
    );
}

#[test]
fn eta_counts_only_units_that_are_read() {
    // 1000 units, 900 unchanged at once, 100 to read at 1 s each. After 30 s: 30 read,
    // 930 done, 70 left. The rate is 1 unit a second, so 70 s are left, not 2.
    assert_eq!(eta_reading(30, 100, 70, Duration::from_secs(30)), Some(70));
    assert_eq!(eta(930, 1000, Duration::from_secs(30)), Some(2));
    // The gate is 5 percent of the units to read, and 30 s.
    assert_eq!(eta_reading(4, 100, 96, Duration::from_secs(60)), None);
    assert_eq!(eta_reading(5, 100, 95, Duration::from_secs(29)), None);
    assert_eq!(eta_reading(5, 100, 95, Duration::from_secs(30)), Some(570));
    assert_eq!(eta_reading(0, 100, 100, Duration::from_secs(60)), None);
    assert_eq!(eta_reading(5, 0, 0, Duration::from_secs(60)), None);
}

#[test]
fn a_run_with_only_losses_shows_them() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let mut bytes = zip_stored(&[("secret.txt", b"classified")]);
    mark_encrypted(&mut bytes, b"secret.txt");
    std::fs::write(src.join("e.zip"), bytes).unwrap();
    let (pipe, _) = counting_pipeline("1");
    let o = opts(&src, &dir.path().join("out"));
    let progress = o.progress.clone();
    let r = convert(&pipe, &o).unwrap();
    assert_eq!(r.summary.not_read, 1);
    let snap = progress.snapshot();
    assert_eq!((snap.done, snap.total, snap.not_read), (0, Some(0), 1));
}

#[test]
fn a_panic_that_unwinds_through_convert_leaves_the_run_finished() {
    let (_dir, src, out) = five();
    let (pipe, _) = counting_pipeline("1");
    let mut o = opts(&src, &out);
    o.hooks = TestHooks {
        after_plan: Some(Arc::new(|_| panic!("a hook on the calling thread"))),
        ..TestHooks::default()
    };
    let progress = o.progress.clone();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| convert(&pipe, &o)));
    assert!(result.is_err());
    assert!(progress.finished());
}

#[test]
fn a_watcher_that_sees_finished_then_snapshots_sees_the_end() {
    let (_dir, src, out) = five();
    let (pipe, _) = counting_pipeline("1");
    let o = opts(&src, &out);
    let progress = o.progress.clone();
    std::thread::scope(|scope| {
        let watcher = scope.spawn(|| {
            while !progress.finished() {
                std::thread::yield_now();
            }
            progress.snapshot()
        });
        convert(&pipe, &o).unwrap();
        let snap = watcher.join().unwrap();
        assert_eq!(snap.phase, "done");
        assert_eq!((snap.done, snap.total, snap.read), (5, Some(5), 5));
    });
}

/// A ZIP archive is hashed once the run has passed its refusals (one file, lock, other
/// source): that step is a phase of its own, so a watcher can show it, and a refused run
/// never leaves `planning`.
#[test]
fn hashing_an_archive_is_a_phase_after_the_refusals() {
    let dir = tempfile::tempdir().unwrap();
    let zip = dir.path().join("docs.zip");
    std::fs::write(&zip, zip_stored(&[("m.txt", b"member\n")])).unwrap();
    let out = dir.path().join("out");
    let (pipe, _) = counting_pipeline("1");
    let progress = Arc::new(ProgressCell::new());
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let (cell, log) = (progress.clone(), seen.clone());
    let mut o = opts(&zip, &out);
    o.progress = progress.clone();
    o.hooks = TestHooks {
        events: Some(Arc::new(move |what: &str| {
            if what.starts_with("hash ") {
                log.lock().unwrap().push(cell.snapshot().phase);
            }
        })),
        ..TestHooks::default()
    };
    let first = convert(&pipe, &o).unwrap();
    assert_eq!(first.status, RunStatus::Done);
    assert_eq!(*seen.lock().unwrap(), ["hashing"]);

    // The run folder now belongs to another source: refused before the hash.
    let run = first.run_dir.join(".rezzer/run.json");
    let text = std::fs::read_to_string(&run).unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&text).unwrap();
    v["source"] = serde_json::Value::String("/somewhere/else/docs.zip".to_string());
    std::fs::write(&run, serde_json::to_vec(&v).unwrap()).unwrap();
    seen.lock().unwrap().clear();
    assert!(convert(&pipe, &o).is_err());
    assert!(seen.lock().unwrap().is_empty());
    assert_eq!(progress.snapshot().phase, "planning");
}

/// The progress of a stopped run stays in the last phase it was in, as [`Progress::phase`]
/// says: `done` is only for a run that is done.
#[test]
fn a_stopped_run_keeps_its_phase() {
    let (_dir, src, out) = five();
    let (pipe, _) = counting_pipeline("1");
    let mut o = opts(&src, &out);
    let cancel = o.request.cancel.clone();
    o.hooks = TestHooks {
        before_read: Some(Arc::new(move |_| cancel.cancel())),
        ..TestHooks::default()
    };
    let r = convert(&pipe, &o).unwrap();
    assert_eq!(r.status, RunStatus::Stopped);
    // It ends its overviews after the stop, then stays there.
    assert_eq!(o.progress.snapshot().phase, "writing overviews");
}
