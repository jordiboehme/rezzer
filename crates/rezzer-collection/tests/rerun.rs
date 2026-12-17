// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Re-runs: changed, new and removed units, removals into `.rezzer/removed/` and byte
//! stability.

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use common::{counting_pipeline, counting_pipeline_with};
use rezzer_collection::{
    ConvertOptions, ConvertSource, Entry, JournalKind, Output, ProgressCell, RunStatus, TestHooks,
    convert, load,
};
use rezzer_pipeline::{Config, Folder, Request};

const AT: &str = "2026-01-01T00:00:00Z";
const LATER: &str = "2026-02-02T00:00:00Z";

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

fn opts_at(src: &Path, out: &Path, at: &str) -> ConvertOptions {
    ConvertOptions {
        source: ConvertSource::Path(src.to_path_buf()),
        output: out.to_path_buf(),
        request: Request {
            generated_at: Some(at.to_string()),
            ..Request::default()
        },
        workers: 1,
        include_hidden: false,
        progress: Arc::new(ProgressCell::new()),
        hooks: TestHooks::default(),
    }
}

fn opts(src: &Path, out: &Path) -> ConvertOptions {
    opts_at(src, out, AT)
}

fn entries(run: &Path) -> BTreeMap<String, Entry> {
    load(&Folder::open(&run.join(".rezzer")).unwrap().unwrap())
        .unwrap()
        .entries
}

fn mtime(path: &Path) -> SystemTime {
    std::fs::symlink_metadata(path).unwrap().modified().unwrap()
}

/// Every file under `root` with its bytes and modification time, by relative path.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, (Vec<u8>, SystemTime)> {
    let mut files = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(list) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in list {
            let path = entry.unwrap().path();
            let meta = std::fs::symlink_metadata(&path).unwrap();
            if meta.is_dir() {
                stack.push(path);
            } else {
                let rel = path.strip_prefix(root).unwrap().to_path_buf();
                files.insert(
                    rel,
                    (std::fs::read(&path).unwrap(), meta.modified().unwrap()),
                );
            }
        }
    }
    files
}

fn set_mtime(path: &Path, when: SystemTime) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(when)
        .unwrap();
}

#[test]
fn rerun_with_nothing_changed_changes_no_byte() {
    let (_dir, src, out) = tree();
    let (p, reads) = counting_pipeline("1");
    let r = convert(&p, &opts_at(&src, &out, AT)).unwrap();
    let mut before = snapshot(&r.run_dir);
    before.remove(Path::new(".rezzer/run.json"));
    let journal = std::fs::read(r.run_dir.join(".rezzer/journal.jsonl")).unwrap();
    let r = convert(&p, &opts_at(&src, &out, LATER)).unwrap();
    assert_eq!(r.status, RunStatus::Done);
    assert_eq!((r.summary.read, r.summary.unchanged), (0, 3));
    assert_eq!(r.summary.removed, 0);
    assert_eq!(reads.load(Ordering::SeqCst), 3);
    let mut after = snapshot(&r.run_dir);
    after.remove(Path::new(".rezzer/run.json"));
    assert_eq!(before, after);
    assert_eq!(
        std::fs::read(r.run_dir.join(".rezzer/journal.jsonl")).unwrap(),
        journal
    );
    assert!(!r.run_dir.join(".rezzer/removed").exists());
}

#[test]
fn a_changed_file_is_the_only_one_read_again() {
    let (_dir, src, out) = tree();
    let (p, reads) = counting_pipeline("1");
    let r = convert(&p, &opts(&src, &out)).unwrap();
    let a = mtime(&r.run_dir.join("a.txt.md"));
    std::fs::write(src.join("sub/b.txt"), "bravo, longer now\n").unwrap();
    let r = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!((r.summary.read, r.summary.unchanged), (1, 2));
    assert_eq!(reads.load(Ordering::SeqCst), 4);
    assert_eq!(mtime(&r.run_dir.join("a.txt.md")), a);
    let b = std::fs::read_to_string(r.run_dir.join("sub/b.txt.md")).unwrap();
    assert!(b.contains("bravo, longer now"), "{b}");
}

#[test]
fn a_touched_file_with_the_same_bytes_keeps_its_output_unless_a_fact_changed() {
    let (_dir, src, out) = tree();
    let (p, _reads) = counting_pipeline("1");
    let r = convert(&p, &opts(&src, &out)).unwrap();
    let old = std::fs::read_to_string(r.run_dir.join("a.txt.md")).unwrap();
    let others = [
        mtime(&r.run_dir.join("sub/b.txt.md")),
        mtime(&r.run_dir.join("sub/c.txt.md")),
    ];
    let a = src.join("a.txt");
    set_mtime(&a, mtime(&a) + Duration::from_secs(86_400));
    let r = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!((r.summary.read, r.summary.unchanged), (1, 2));
    let new = std::fs::read_to_string(r.run_dir.join("a.txt.md")).unwrap();
    let old_lines: Vec<&str> = old.lines().collect();
    let new_lines: Vec<&str> = new.lines().collect();
    assert_eq!(old_lines.len(), new_lines.len(), "{old}\n{new}");
    for (o, n) in old_lines.iter().zip(&new_lines) {
        if o != n {
            assert!(
                (o.starts_with("file_modified:") && n.starts_with("file_modified:"))
                    || (o.starts_with("source_date:") && n.starts_with("source_date:")),
                "{o} -> {n}"
            );
        }
    }
    assert_eq!(
        [
            mtime(&r.run_dir.join("sub/b.txt.md")),
            mtime(&r.run_dir.join("sub/c.txt.md"))
        ],
        others
    );
}

#[test]
fn a_new_file_is_added_without_renaming_others() {
    let (_dir, src, out) = tree();
    let (p, _reads) = counting_pipeline("1");
    let r = convert(&p, &opts(&src, &out)).unwrap();
    let mut before = snapshot(&r.run_dir);
    // The overviews count the new file; every other output keeps its bytes and time.
    before.retain(|k, _| !k.starts_with(".rezzer") && !k.ends_with("_overview.md"));
    std::fs::write(src.join("sub/d.txt"), "delta\n").unwrap();
    let r = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!((r.summary.read, r.summary.unchanged), (1, 3));
    let after = snapshot(&r.run_dir);
    for (path, old) in &before {
        assert_eq!(after.get(path), Some(old), "{}", path.display());
    }
    assert!(r.run_dir.join("sub/d.txt.md").is_file());
    assert!(entries(&r.run_dir).contains_key("src/sub/d.txt"));
}

/// A source `src` with a.txt and sub/b.txt, whose read gives a picture.
fn tree_with_picture() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(src.join("sub")).unwrap();
    std::fs::write(src.join("a.txt"), "alpha\n").unwrap();
    std::fs::write(src.join("sub/b.txt"), "bravo PIC\n").unwrap();
    let out = dir.path().join("out");
    (dir, src, out)
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn a_removed_file_moves_its_outputs_to_removed() {
    let (_dir, src, out) = tree_with_picture();
    let (p, _reads) = counting_pipeline("1");
    let r = convert(&p, &opts(&src, &out)).unwrap();
    let sub = r.run_dir.join("sub");
    let assets: Vec<String> = names_in(&sub)
        .into_iter()
        .filter(|n| n.ends_with(".assets"))
        .collect();
    assert_eq!(assets.len(), 1, "{:?}", names_in(&sub));
    let pictures = names_in(&sub.join(&assets[0]));
    assert!(!pictures.is_empty());
    let md = std::fs::read(sub.join("b.txt.md")).unwrap();

    std::fs::remove_file(src.join("sub/b.txt")).unwrap();
    let r = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!(r.status, RunStatus::Done);
    assert_eq!(r.summary.removed, 1);
    assert_eq!(r.message, None);
    assert!(!sub.join("b.txt.md").exists());
    let removed = r.run_dir.join(".rezzer/removed/src/sub");
    assert_eq!(std::fs::read(removed.join("b.txt.md")).unwrap(), md);
    assert_eq!(names_in(&removed.join(&assets[0])), pictures);
    // The emptied assets folder is gone; the level folder holds its overview.
    assert_eq!(names_in(&sub), ["_overview.md"]);
    assert!(r.run_dir.join("a.txt.md").is_file());
    let journal = std::fs::read_to_string(r.run_dir.join(".rezzer/journal.jsonl")).unwrap();
    assert!(!journal.contains("b.txt"), "{journal}");
    // The next run has nothing more to remove.
    let r = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!(r.summary.removed, 0);
}

#[test]
fn a_name_already_in_removed_gets_a_number() {
    let (_dir, src, out) = tree();
    let (p, _reads) = counting_pipeline("1");
    let r = convert(&p, &opts(&src, &out)).unwrap();
    let removed = r.run_dir.join(".rezzer/removed/src/sub");
    std::fs::create_dir_all(&removed).unwrap();
    std::fs::write(removed.join("b.txt.md"), "an older copy").unwrap();
    let md = std::fs::read(r.run_dir.join("sub/b.txt.md")).unwrap();
    std::fs::remove_file(src.join("sub/b.txt")).unwrap();
    let r = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!(r.summary.removed, 1);
    assert_eq!(
        std::fs::read_to_string(removed.join("b.txt.md")).unwrap(),
        "an older copy"
    );
    assert_eq!(std::fs::read(removed.join("b.txt (2).md")).unwrap(), md);
    // `sub` still holds c.txt.md.
    assert!(r.run_dir.join("sub/c.txt.md").is_file());
}

/// Appends a hand-made unit line for `address` with `outputs` to the run's journal.
fn hand_made(run: &Path, address: &str, outputs: &[&str]) {
    let e = Entry {
        v: Entry::VERSION,
        kind: JournalKind::Unit,
        address: address.to_string(),
        parent: "src".to_string(),
        source: "k1.txt".to_string(),
        size: 1,
        stamp: "f:1:1".to_string(),
        sha256: None,
        reader: None,
        settings: String::new(),
        format: None,
        title: None,
        date: None,
        losses: 0,
        completeness: Some("complete".to_string()),
        outputs: outputs
            .iter()
            .map(|p| Output {
                path: p.to_string(),
                sha256: "0".repeat(64),
                size: None,
            })
            .collect(),
        what: None,
        why: None,
        time_cut: false,
        encrypted: false,
        settled: false,
        pending: Vec::new(),
        mail: None,
        seen: None,
    };
    let mut line = serde_json::to_string(&e).unwrap();
    line.push('\n');
    let path = run.join(".rezzer/journal.jsonl");
    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str(&line);
    std::fs::write(path, text).unwrap();
}

#[test]
fn a_removal_never_moves_a_path_outside_the_run_folder() {
    let (dir, src, out) = tree();
    let (p, _reads) = counting_pipeline("1");
    let r = convert(&p, &opts(&src, &out)).unwrap();
    // `mailbox/` is no shared folder of the output root (those are `mail/` and `attachment/`,
    // see `shared` below): it is outside the run folder like any other.
    std::fs::create_dir_all(out.join("mailbox")).unwrap();
    std::fs::write(out.join("mailbox/k1.md"), "mail").unwrap();
    std::fs::write(out.join("escape.md"), "escape").unwrap();
    std::fs::write(dir.path().join("far.md"), "far").unwrap();
    hand_made(
        &r.run_dir,
        "src/k1.txt",
        &[
            "mailbox/k1.md",
            "src/../escape.md",
            "src/../../far.md",
            "src/.rezzer/run.json",
            "src/.rezzer/journal.jsonl",
            "src//a.txt.md",
            "/src/a.txt.md",
            "src/sub/../a.txt.md",
        ],
    );
    let r = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!(r.status, RunStatus::Done);
    assert_eq!(r.summary.removed, 1);
    assert_eq!(
        std::fs::read_to_string(out.join("mailbox/k1.md")).unwrap(),
        "mail"
    );
    assert_eq!(
        std::fs::read_to_string(out.join("escape.md")).unwrap(),
        "escape"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("far.md")).unwrap(),
        "far"
    );
    assert!(r.run_dir.join(".rezzer/run.json").is_file());
    assert!(r.run_dir.join("a.txt.md").is_file());
    assert!(!r.run_dir.join(".rezzer/removed").exists());
    assert!(!entries(&r.run_dir).contains_key("src/k1.txt"));
}

#[test]
fn a_stopped_walk_removes_nothing() {
    let (_dir, src, out) = tree();
    let reads = Arc::new(AtomicUsize::new(0));
    let p = counting_pipeline_with("1", reads.clone(), Config::default());
    let r = convert(&p, &opts(&src, &out)).unwrap();
    std::fs::remove_file(src.join("a.txt")).unwrap();
    let config = Config {
        limits: rezzer_limits::Limits {
            max_container_entries: 2,
            ..rezzer_limits::Limits::default()
        },
        ..Config::default()
    };
    let p = counting_pipeline_with("1", reads, config);
    let r2 = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!(r2.status, RunStatus::Done);
    assert_eq!(r2.summary.removed, 0);
    let message = r2.message.clone().unwrap();
    assert!(message.contains("entry limit"), "{message}");
    assert!(r.run_dir.join("a.txt.md").is_file());
    assert!(entries(&r.run_dir).contains_key("src/a.txt"));
    assert!(!r.run_dir.join(".rezzer/removed").exists());
    let run = rezzer_collection::RunFile::load(
        &Folder::open(&r.run_dir.join(".rezzer")).unwrap().unwrap(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(run.message, Some(message));
}

#[test]
fn a_changed_setting_converts_everything_again() {
    let (_dir, src, out) = tree();
    let (p, _reads) = counting_pipeline("1");
    let mut o = opts(&src, &out);
    o.request.part_size = Some(0);
    convert(&p, &o).unwrap();
    o.request.part_size = Some(5000);
    let r = convert(&p, &o).unwrap();
    assert_eq!((r.summary.read, r.summary.unchanged), (3, 0));
    assert_eq!(r.summary.removed, 0);
}

#[test]
fn lines_the_walk_no_longer_gives_are_pruned() {
    let (_dir, src, out) = tree();
    std::fs::write(src.join(".hidden"), "h").unwrap();
    std::fs::create_dir_all(src.join("old")).unwrap();
    std::fs::write(src.join("old/x.txt"), "x\n").unwrap();
    let (p, _reads) = counting_pipeline("1");
    let r = convert(&p, &opts(&src, &out)).unwrap();
    let before = entries(&r.run_dir);
    assert!(before.contains_key("src//.hidden"), "{:?}", before.keys());
    assert!(before.contains_key("src/old"));
    std::fs::remove_file(src.join(".hidden")).unwrap();
    std::fs::remove_dir_all(src.join("old")).unwrap();
    let r = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!(r.summary.removed, 1);
    let after = entries(&r.run_dir);
    let keys: Vec<&String> = after.keys().collect();
    assert_eq!(
        keys,
        [
            "src",
            "src/a.txt",
            "src/sub",
            "src/sub/b.txt",
            "src/sub/c.txt"
        ]
    );
    assert!(!r.run_dir.join("old").exists());
    assert!(r.run_dir.join(".rezzer/removed/src/old/x.txt.md").is_file());
}

#[cfg(unix)]
#[test]
fn outputs_under_a_folder_that_cannot_be_read_stay() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, src, out) = tree();
    let (p, _reads) = counting_pipeline("1");
    let r = convert(&p, &opts(&src, &out)).unwrap();
    let before = entries(&r.run_dir);
    let sub = src.join("sub");
    std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o000)).unwrap();
    let readable = std::fs::read_dir(&sub).is_ok();
    let r2 = convert(&p, &opts(&src, &out));
    std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o755)).unwrap();
    let r2 = r2.unwrap();
    if readable {
        eprintln!("SKIP: the folder is readable with mode 000 (running as root?)");
        return;
    }
    assert_eq!(r2.summary.removed, 0);
    assert!(r.run_dir.join("sub/b.txt.md").is_file());
    assert!(r.run_dir.join("sub/c.txt.md").is_file());
    let after = entries(&r.run_dir);
    for key in ["src/sub/b.txt", "src/sub/c.txt"] {
        assert_eq!(after.get(key), before.get(key), "{key}");
    }
    // The level's overview now says its folder was not read (Task 8), so only its hash
    // changed: the line names the same files.
    let paths = |e: &Entry| e.outputs.iter().map(|o| o.path.clone()).collect::<Vec<_>>();
    assert_eq!(paths(&after["src/sub"]), paths(&before["src/sub"]));
    assert!(after["src/sub"].pending.is_empty());
    assert!(!r.run_dir.join(".rezzer/removed").exists());
}

#[test]
fn a_file_changed_during_the_run_keeps_its_outputs() {
    let (_dir, src, out) = tree();
    let (p, _reads) = counting_pipeline("1");
    let r = convert(&p, &opts(&src, &out)).unwrap();
    let md = std::fs::read(r.run_dir.join("sub/b.txt.md")).unwrap();
    std::fs::write(src.join("sub/b.txt"), "bravo two\n").unwrap();
    let path = src.join("sub/b.txt");
    let mut o = opts(&src, &out);
    o.hooks.before_read = Some(Arc::new(move |at: &str| {
        if at == "src/sub/b.txt" {
            std::fs::write(&path, "bravo three, being written\n").unwrap();
        }
    }));
    let r = convert(&p, &o).unwrap();
    assert_eq!((r.summary.not_read, r.summary.removed), (1, 0));
    assert_eq!(std::fs::read(r.run_dir.join("sub/b.txt.md")).unwrap(), md);
    assert!(!r.run_dir.join(".rezzer/removed").exists());
    let b = &entries(&r.run_dir)["src/sub/b.txt"];
    assert_eq!(b.kind, JournalKind::NotRead);
    assert_eq!(b.outputs[0].path, "src/sub/b.txt.md");
}

#[cfg(unix)]
#[test]
fn a_linked_level_folder_in_the_output_is_not_followed() {
    let (dir, src, out) = tree();
    let (p, _reads) = counting_pipeline("1");
    let r = convert(&p, &opts(&src, &out)).unwrap();
    let elsewhere = dir.path().join("elsewhere");
    std::fs::rename(r.run_dir.join("sub"), &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, r.run_dir.join("sub")).unwrap();
    std::fs::remove_file(src.join("sub/b.txt")).unwrap();
    let r = convert(&p, &opts(&src, &out)).unwrap();
    assert!(elsewhere.join("b.txt.md").is_file());
    assert!(!r.run_dir.join(".rezzer/removed/src/sub/b.txt.md").exists());
    // The output that could not be moved keeps a not-read line, and the run says so.
    let b = &entries(&r.run_dir)["src/sub/b.txt"];
    assert_eq!(b.kind, JournalKind::NotRead);
    assert_eq!(b.pending[0].path, "src/sub/b.txt.md");
    // Not counted while its outputs stay.
    assert_eq!(r.summary.removed, 0);
    let message = r.message.unwrap();
    assert!(message.contains("src/sub/b.txt.md"), "{message}");
    // The next run says it again.
    let r = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!(r.summary.removed, 0);
    assert!(r.message.unwrap().contains("src/sub/b.txt.md"));
    assert!(elsewhere.join("b.txt.md").is_file());
}

/// Hooks that record every event.
fn recording() -> (TestHooks, Arc<Mutex<Vec<String>>>) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let seen = events.clone();
    let hooks = TestHooks {
        events: Some(Arc::new(move |e: &str| {
            seen.lock().unwrap().push(e.to_string())
        })),
        ..TestHooks::default()
    };
    (hooks, events)
}

#[test]
fn the_moves_are_synced_before_the_journal_drops_their_lines() {
    let (_dir, src, out) = tree_with_picture();
    let (p, _reads) = counting_pipeline("1");
    convert(&p, &opts(&src, &out)).unwrap();
    std::fs::remove_file(src.join("sub/b.txt")).unwrap();
    let (hooks, events) = recording();
    let o = ConvertOptions {
        hooks,
        ..opts(&src, &out)
    };
    convert(&p, &o).unwrap();
    let events = events.lock().unwrap().clone();
    let at = |pred: &dyn Fn(&str) -> bool| events.iter().position(|e| pred(e));
    let last_remove = events
        .iter()
        .rposition(|e| e.starts_with("remove "))
        .unwrap_or_else(|| panic!("{events:?}"));
    let compact = at(&|e| e == "compact").unwrap_or_else(|| panic!("{events:?}"));
    assert!(
        events[last_remove..compact]
            .iter()
            .any(|e| e.starts_with("sync ")
                && Path::new(&e[5..]).ends_with(".rezzer/removed/src/sub"))
    );
    assert!(
        events[last_remove..compact]
            .iter()
            .any(|e| e.starts_with("sync ") && Path::new(&e[5..]).ends_with("out/src/sub"))
    );
    assert!(
        events.contains(&"remove src/sub/b.txt.md".to_string()),
        "{events:?}"
    );
}

/// Runs with a hook that panics at the first move, as a crash right after it would stop.
fn crash_at_first_move(p: &rezzer_pipeline::Pipeline, src: &Path, out: &Path) {
    let o = ConvertOptions {
        hooks: TestHooks {
            events: Some(Arc::new(|e: &str| {
                if e.starts_with("remove ") {
                    panic!("crash");
                }
            })),
            ..TestHooks::default()
        },
        ..opts(src, out)
    };
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| convert(p, &o)));
    assert!(crashed.is_err());
}

#[test]
fn a_file_back_after_a_crash_mid_removal_is_read_again() {
    let (_dir, src, out) = tree();
    let (p, reads) = counting_pipeline("1");
    let r = convert(&p, &opts(&src, &out)).unwrap();
    let b = src.join("sub/b.txt");
    let when = mtime(&b);
    std::fs::remove_file(&b).unwrap();
    crash_at_first_move(&p, &src, &out);
    assert!(r.run_dir.join(".rezzer/removed/src/sub/b.txt.md").is_file());
    // The same file comes back with its old stamp: it must not count as unchanged.
    std::fs::write(&b, "bravo\n").unwrap();
    set_mtime(&b, when);
    let count = reads.load(Ordering::SeqCst);
    let r = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!(r.summary.read, 1);
    assert_eq!(reads.load(Ordering::SeqCst), count + 1);
    assert!(r.run_dir.join("sub/b.txt.md").is_file());
    assert_eq!(entries(&r.run_dir)["src/sub/b.txt"].kind, JournalKind::Unit);
}

#[test]
fn a_crash_mid_removal_settles_on_the_next_run() {
    let (_dir, src, out) = tree();
    let (p, _reads) = counting_pipeline("1");
    let r = convert(&p, &opts(&src, &out)).unwrap();
    std::fs::remove_file(src.join("sub/b.txt")).unwrap();
    crash_at_first_move(&p, &src, &out);
    let r2 = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!(r2.status, RunStatus::Done);
    assert_eq!(r2.summary.removed, 1);
    assert_eq!(
        names_in(&r.run_dir.join(".rezzer/removed/src/sub")),
        ["b.txt.md"]
    );
    assert!(!entries(&r.run_dir).contains_key("src/sub/b.txt"));
}

#[test]
fn a_case_only_rename_keeps_the_fresh_output() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("Report.txt"), "report\n").unwrap();
    let out = dir.path().join("out");
    let (p, _reads) = counting_pipeline("1");
    let r = convert(&p, &opts(&src, &out)).unwrap();
    std::fs::rename(src.join("Report.txt"), src.join("report.txt")).unwrap();
    let r2 = convert(&p, &opts(&src, &out)).unwrap();
    let insensitive = r.run_dir.join("REPORT.TXT.MD").exists();
    let names = names_in(&r.run_dir);
    let fresh: Vec<&String> = names
        .iter()
        .filter(|n| n.ends_with(".md") && !n.starts_with('_'))
        .collect();
    assert_eq!(fresh.len(), 1, "{names:?}");
    let text = std::fs::read_to_string(r.run_dir.join(fresh[0])).unwrap();
    assert!(
        text.contains("source_path: \"report.txt\"") || text.contains("report.txt"),
        "{text}"
    );
    if insensitive {
        // One file holds both names: the fresh output stays, nothing is moved.
        assert!(!r.run_dir.join(".rezzer/removed").exists());
        assert!(r.run_dir.join("report.txt.md").is_file());
    } else {
        eprintln!("SKIP: the file system tells case apart; checked only that the old name moved");
        assert_eq!(r2.summary.removed, 1);
        assert!(
            r.run_dir
                .join(".rezzer/removed/src/Report.txt.md")
                .is_file()
        );
        assert!(r.run_dir.join("report.txt.md").is_file());
    }
    assert!(entries(&r.run_dir).contains_key("src/report.txt"));
}

#[cfg(unix)]
#[test]
fn an_output_that_is_now_a_link_is_left_and_named() {
    let (dir, src, out) = tree();
    let (p, _reads) = counting_pipeline("1");
    let r = convert(&p, &opts(&src, &out)).unwrap();
    let target = dir.path().join("target.md");
    std::fs::write(&target, "not Rezzer's").unwrap();
    std::fs::remove_file(r.run_dir.join("sub/b.txt.md")).unwrap();
    std::os::unix::fs::symlink(&target, r.run_dir.join("sub/b.txt.md")).unwrap();
    std::fs::remove_file(src.join("sub/b.txt")).unwrap();
    let r = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "not Rezzer's");
    assert!(
        std::fs::symlink_metadata(r.run_dir.join("sub/b.txt.md"))
            .unwrap()
            .is_symlink()
    );
    assert!(!r.run_dir.join(".rezzer/removed/src/sub/b.txt.md").exists());
    // Named with a journal line on every run until it is resolved.
    for _ in 0..2 {
        let r = convert(&p, &opts(&src, &out)).unwrap();
        let message = r.message.unwrap();
        assert!(
            message.contains("not a regular file any more") && message.contains("src/sub/b.txt.md"),
            "{message}"
        );
        assert_eq!(
            entries(&r.run_dir)["src/sub/b.txt"].pending[0].path,
            "src/sub/b.txt.md"
        );
    }
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "not Rezzer's");
    // Once the link is gone, the line goes too.
    std::fs::remove_file(r.run_dir.join("sub/b.txt.md")).unwrap();
    let r = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!(r.message, None);
    assert!(!entries(&r.run_dir).contains_key("src/sub/b.txt"));
}

/// Every output a journal line names exists, and no output file in the run folder is unnamed
/// (as an output or a pending one).
/// A file's identity as the file system gives it (on Windows the volume serial number and file
/// id); the path itself where it gives none.
fn file_id(path: &Path) -> String {
    let m = rezzer_pipeline::file_meta(&std::fs::File::open(path).unwrap()).unwrap();
    if m.ino == 0 {
        return path.to_string_lossy().into_owned();
    }
    format!("{}:{}", m.dev, m.ino)
}

fn all_tracked(run: &Path) {
    let lines = entries(run);
    // Asked of the file system: on a case-insensitive one a named path may be listed in
    // another case.
    let mut named = std::collections::BTreeSet::new();
    for e in lines.values() {
        for o in &e.outputs {
            let path = run.parent().unwrap().join(&o.path);
            assert!(path.exists(), "named output missing: {}", o.path);
            named.insert(file_id(&path));
        }
        for o in &e.pending {
            let path = run.parent().unwrap().join(&o.path);
            if path.exists() {
                named.insert(file_id(&path));
            }
        }
    }
    let leaf = run.file_name().unwrap().to_string_lossy().into_owned();
    let mut stack = vec![run.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let rel = path.strip_prefix(run).unwrap();
            if rel.starts_with(".rezzer") {
                continue;
            }
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let rel: Vec<String> = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            let key = format!("{leaf}/{}", rel.join("/"));
            assert!(
                named.contains(&file_id(&path)),
                "an output no line names: {key}"
            );
        }
    }
}

/// A source named `name` (with a picture), renamed to `new` between two runs: the fresh
/// output stays where the file system takes both names for one file.
fn rename_keeps_fresh_output(name: &str, new: &str) {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join(name), "report PIC\n").unwrap();
    let out = dir.path().join("out");
    let (p, _reads) = counting_pipeline("1");
    let r = convert(&p, &opts(&src, &out)).unwrap();
    std::fs::rename(src.join(name), src.join(new)).unwrap();
    let one_file = src.join(name).exists();
    let r2 = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!(r2.message, None);
    let fresh = r.run_dir.join(format!("{new}.md"));
    let text = std::fs::read_to_string(&fresh).unwrap();
    assert!(text.contains(new), "{text}");
    if one_file {
        // The fresh Markdown is the old name's file: it stays. (An assets folder has a name
        // hash, so the old one is another folder and moves.)
        let removed = r.run_dir.join(".rezzer/removed/src");
        let moved_md = removed.exists() && names_in(&removed).iter().any(|n| n.ends_with(".md"));
        assert!(
            !moved_md,
            "the fresh output was moved away: {:?}",
            names_in(&removed)
        );
    } else {
        eprintln!("SKIP: the file system tells {name} and {new} apart; checked the old name moved");
        assert!(
            r.run_dir
                .join(format!(".rezzer/removed/src/{name}.md"))
                .is_file()
        );
    }
    // The next run reads nothing and keeps it.
    let r3 = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!((r3.summary.read, r3.message.as_deref()), (0, None));
    assert!(fresh.is_file());
    all_tracked(&r.run_dir);
}

#[test]
fn a_case_only_rename_with_a_picture_keeps_the_fresh_output() {
    rename_keeps_fresh_output("Report.txt", "report.txt");
}

#[test]
fn a_final_sigma_rename_keeps_the_fresh_output() {
    // A name rule (lower case per character) takes these apart; APFS takes them for one name.
    rename_keeps_fresh_output("\u{391}\u{3a3}.txt", "\u{3b1}\u{3c2}.txt");
}

#[test]
fn a_partly_failed_removal_keeps_a_not_read_line() {
    let (_dir, src, out) = tree_with_picture();
    let (p, reads) = counting_pipeline("1");
    let r = convert(&p, &opts(&src, &out)).unwrap();
    let b = src.join("sub/b.txt");
    let when = mtime(&b);
    let picture = entries(&r.run_dir)["src/sub/b.txt"]
        .outputs
        .iter()
        .map(|o| o.path.clone())
        .find(|p| p.contains(".assets/"))
        .unwrap();
    std::fs::remove_file(&b).unwrap();
    // A file where the picture's folder in removed/ would be made blocks that move.
    let removed = r.run_dir.join(".rezzer/removed/src/sub");
    std::fs::create_dir_all(&removed).unwrap();
    let assets_dir = Path::new(&picture).parent().unwrap().file_name().unwrap();
    std::fs::write(removed.join(assets_dir), "blocker").unwrap();
    let r2 = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!(r2.summary.removed, 0);
    let message = r2.message.unwrap();
    assert!(
        message.contains("src/sub/b.txt: moved src/sub/b.txt.md; stayed ")
            && message.contains(&picture),
        "{message}"
    );
    let line = &entries(&r.run_dir)["src/sub/b.txt"];
    assert_eq!(line.kind, JournalKind::NotRead);
    assert!(line.outputs.is_empty());
    let pending: Vec<&str> = line.pending.iter().map(|o| o.path.as_str()).collect();
    assert_eq!(pending, [picture.as_str()]);
    // The file comes back with its old stamp: it is read again and its outputs are back.
    std::fs::write(&b, "bravo PIC\n").unwrap();
    set_mtime(&b, when);
    let count = reads.load(Ordering::SeqCst);
    let r3 = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!(reads.load(Ordering::SeqCst), count + 1);
    assert_eq!(r3.message, None);
    assert!(r.run_dir.join("sub/b.txt.md").is_file());
    assert!(r.run_dir.join(&picture[4..]).is_file());
    assert_eq!(entries(&r.run_dir)["src/sub/b.txt"].kind, JournalKind::Unit);
    all_tracked(&r.run_dir);
}

/// sub/b.txt loses its picture and c.txt changes; run 2 ends early by `how`; run 3 is clean
/// and moves the old picture.
fn picture_dropped_then(how: &str) {
    let (_dir, src, out) = tree_with_picture();
    std::fs::write(src.join("sub/c.txt"), "charlie\n").unwrap();
    let (p, _reads) = counting_pipeline("1");
    let r = convert(&p, &opts(&src, &out)).unwrap();
    let picture = entries(&r.run_dir)["src/sub/b.txt"]
        .outputs
        .iter()
        .map(|o| o.path.clone())
        .find(|p| p.contains(".assets/"))
        .unwrap();
    std::fs::write(src.join("sub/b.txt"), "bravo no picture now\n").unwrap();
    std::fs::write(src.join("sub/c.txt"), "charlie two\n").unwrap();
    match how {
        "cancel" => {
            let mut o = opts(&src, &out);
            let cancel = o.request.cancel.clone();
            o.hooks.events = Some(Arc::new(move |e: &str| {
                if e == "append src/sub/b.txt" {
                    cancel.cancel();
                }
            }));
            let r2 = convert(&p, &o).unwrap();
            assert_eq!(r2.status, RunStatus::Stopped);
        }
        "crash" => {
            let mut o = opts(&src, &out);
            o.hooks.events = Some(Arc::new(|e: &str| {
                if e == "append src/sub/b.txt" {
                    panic!("crash");
                }
            }));
            let crashed =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| convert(&p, &o)));
            assert!(crashed.is_err());
        }
        "cut" => {
            let config = Config {
                limits: rezzer_limits::Limits {
                    max_container_entries: 3,
                    ..rezzer_limits::Limits::default()
                },
                ..Config::default()
            };
            let cut = counting_pipeline_with("1", Arc::new(AtomicUsize::new(0)), config);
            let r2 = convert(&cut, &opts(&src, &out)).unwrap();
            assert!(r2.message.unwrap().contains("entry limit"));
        }
        _ => unreachable!(),
    }
    // The early end left the old picture in place and named.
    assert!(r.run_dir.join(&picture[4..]).is_file());
    assert!(
        entries(&r.run_dir).values().any(|e| e
            .outputs
            .iter()
            .chain(&e.pending)
            .any(|o| o.path == picture)),
        "{how}: the old picture lost its line"
    );
    let r3 = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!(r3.status, RunStatus::Done, "{how}");
    assert_eq!(r3.message, None, "{how}");
    assert!(!r.run_dir.join(&picture[4..]).exists(), "{how}");
    assert!(
        r.run_dir.join(".rezzer/removed").join(&picture).is_file(),
        "{how}"
    );
    assert!(
        entries(&r.run_dir).values().all(|e| e.pending.is_empty()),
        "{how}"
    );
    all_tracked(&r.run_dir);
}

#[test]
fn an_old_picture_moves_after_a_cancelled_run() {
    picture_dropped_then("cancel");
}

#[test]
fn an_old_picture_moves_after_a_crash() {
    picture_dropped_then("crash");
}

#[test]
fn an_old_picture_moves_after_a_cut_walk() {
    picture_dropped_then("cut");
}

#[test]
fn an_old_picture_moves_in_a_complete_run() {
    let (_dir, src, out) = tree_with_picture();
    let (p, _reads) = counting_pipeline("1");
    let r = convert(&p, &opts(&src, &out)).unwrap();
    std::fs::write(src.join("sub/b.txt"), "bravo no picture now\n").unwrap();
    let r2 = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!(r2.message, None);
    assert!(entries(&r.run_dir).values().all(|e| e.pending.is_empty()));
    all_tracked(&r.run_dir);
}

#[test]
fn without_a_file_identity_nothing_moves_and_every_run_says_so() {
    let (_dir, src, out) = tree();
    let (p, _reads) = counting_pipeline("1");
    let r = convert(&p, &opts(&src, &out)).unwrap();
    std::fs::remove_file(src.join("sub/b.txt")).unwrap();
    let blind = || ConvertOptions {
        hooks: TestHooks {
            no_file_identity: true,
            ..TestHooks::default()
        },
        ..opts(&src, &out)
    };
    for run in 0..2 {
        let r = convert(&p, &blind()).unwrap();
        assert_eq!(r.summary.removed, 0, "run {run}");
        let message = r.message.unwrap();
        assert!(
            message.contains("no file identity") && message.contains("src/sub/b.txt.md"),
            "{message}"
        );
        assert!(r.run_dir.join("sub/b.txt.md").is_file());
        assert_eq!(
            entries(&r.run_dir)["src/sub/b.txt"].pending[0].path,
            "src/sub/b.txt.md"
        );
    }
    // With identities the next run moves it, and counts the unit then.
    let r2 = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!(r2.message, None);
    assert_eq!(r2.summary.removed, 1);
    assert!(r.run_dir.join(".rezzer/removed/src/sub/b.txt.md").is_file());
    assert!(!entries(&r.run_dir).contains_key("src/sub/b.txt"));
}

#[test]
fn outputs_of_hidden_files_left_out_are_moved_and_counted() {
    let (_dir, src, out) = tree();
    std::fs::write(src.join(".notes.txt"), "hidden\n").unwrap();
    let (p, _reads) = counting_pipeline("1");
    let mut o = opts(&src, &out);
    o.include_hidden = true;
    let r = convert(&p, &o).unwrap();
    let line = entries(&r.run_dir)
        .into_values()
        .find(|e| e.source == ".notes.txt")
        .unwrap();
    let outputs = line.outputs.len();
    assert!(outputs >= 1);
    let r2 = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!(r2.summary.removed, 1);
    let message = r2.message.unwrap();
    assert!(
        message.contains(&format!("{outputs} outputs of hidden files")),
        "{message}"
    );
    for o in &line.outputs {
        let moved = r.run_dir.join(".rezzer/removed").join(&o.path);
        assert!(moved.is_file(), "{}", o.path);
    }
    assert!(src.join(".notes.txt").is_file());
}

#[test]
fn an_old_picture_that_cannot_move_keeps_its_line_and_is_named_every_run() {
    let (_dir, src, out) = tree_with_picture();
    let (p, _reads) = counting_pipeline("1");
    let r = convert(&p, &opts(&src, &out)).unwrap();
    let picture = entries(&r.run_dir)["src/sub/b.txt"]
        .outputs
        .iter()
        .map(|o| o.path.clone())
        .find(|p| p.contains(".assets/"))
        .unwrap();
    // A file where the picture's folder in removed/ would be made blocks the move.
    let blocker = r
        .run_dir
        .join(".rezzer/removed")
        .join(Path::new(&picture).parent().unwrap());
    std::fs::create_dir_all(blocker.parent().unwrap()).unwrap();
    std::fs::write(&blocker, "blocker").unwrap();
    std::fs::write(src.join("sub/b.txt"), "bravo no picture now\n").unwrap();
    for run in 0..2 {
        let r = convert(&p, &opts(&src, &out)).unwrap();
        assert_eq!(r.status, RunStatus::Done);
        let message = r.message.unwrap();
        assert!(
            message.contains("old outputs of files read again") && message.contains(&picture),
            "run {run}: {message}"
        );
        let b = &entries(&r.run_dir)["src/sub/b.txt"];
        assert_eq!(b.kind, JournalKind::Unit);
        let pending: Vec<&str> = b.pending.iter().map(|o| o.path.as_str()).collect();
        assert_eq!(pending, [picture.as_str()], "run {run}");
        assert!(r.run_dir.join(&picture[4..]).is_file());
    }
    std::fs::remove_file(&blocker).unwrap();
    let r = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!(r.message, None);
    assert!(r.run_dir.join(".rezzer/removed").join(&picture).is_file());
    assert!(entries(&r.run_dir)["src/sub/b.txt"].pending.is_empty());
    all_tracked(&r.run_dir);
}

/// Without the mail feature a path in a shared folder is not this run's, as any path outside
/// its folder: a line that names one leaves the file in place.
#[cfg(not(feature = "mail"))]
#[test]
fn without_mail_a_shared_path_is_left_in_place() {
    let (_dir, src, out) = tree();
    let (p, _reads) = counting_pipeline("1");
    let r = convert(&p, &opts(&src, &out)).unwrap();
    std::fs::create_dir_all(out.join("mail")).unwrap();
    std::fs::write(out.join("mail/k1.md"), "mail").unwrap();
    hand_made(&r.run_dir, "src/k1.txt", &["mail/k1.md"]);
    let r = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!(r.status, RunStatus::Done);
    assert_eq!(r.summary.removed, 1);
    assert_eq!(
        std::fs::read_to_string(out.join("mail/k1.md")).unwrap(),
        "mail"
    );
    assert!(!r.run_dir.join(".rezzer/removed").exists());
}

/// A unit whose line names an output that is not there any more is read again (so a file
/// moved or deleted by mistake is written back), and only that unit.
#[test]
fn a_unit_whose_output_is_missing_is_read_again() {
    let (_dir, src, out) = tree();
    let (p, reads) = counting_pipeline("1");
    let r = convert(&p, &opts(&src, &out)).unwrap();
    let md = r.run_dir.join("sub/b.txt.md");
    let bytes = std::fs::read(&md).unwrap();
    std::fs::remove_file(&md).unwrap();
    let before = reads.load(Ordering::SeqCst);
    let r = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!(reads.load(Ordering::SeqCst), before + 1);
    assert_eq!((r.summary.read, r.summary.unchanged), (1, 2));
    assert_eq!(std::fs::read(&md).unwrap(), bytes);
    let r = convert(&p, &opts(&src, &out)).unwrap();
    assert_eq!(reads.load(Ordering::SeqCst), before + 1);
    assert_eq!((r.summary.read, r.summary.unchanged), (0, 3));
}

/// Files under the shared folders `mail/` and `attachment/` of the output root, which every run
/// in the root writes into (folder plan Q16): a run moves one only when no other line of its
/// own journal and no line of another run's journal names it, and no other run is working.
#[cfg(feature = "mail")]
mod shared {
    use super::*;
    use rezzer_model::Registry;
    use rezzer_pipeline::Pipeline;

    /// A pipeline that reads text and mail, without a cache.
    fn mail_pipeline(config: Config) -> Pipeline {
        let mut registry = Registry::new();
        registry.register(Box::new(rezzer_read_text::TextReader));
        registry.register(Box::new(rezzer_read_mail::MailReader));
        Pipeline::new(
            Config {
                cache: false,
                ..config
            },
            registry,
        )
    }

    /// A mail `id` with one text attachment `(name, text)`.
    fn mail(id: &str, attachment: (&str, &str)) -> String {
        let (name, body) = attachment;
        format!(
            "From: Anne <anne@example.org>\r\nTo: bert@example.org\r\nSubject: Plans\r\n\
             Date: Mon, 1 Jan 2024 10:00:00 +0200\r\nMessage-ID: <{id}>\r\nMIME-Version: 1.0\r\n\
             Content-Type: multipart/mixed; boundary=\"b1\"\r\n\r\n--b1\r\n\
             Content-Type: text/plain; charset=utf-8\r\n\r\nThe plans are attached.\r\n\
             --b1\r\nContent-Type: text/plain; charset=utf-8; name=\"{name}\"\r\n\
             Content-Disposition: attachment; filename=\"{name}\"\r\n\r\n{body}\r\n--b1--\r\n"
        )
    }

    /// The source folder `name` in `dir` holding `m.eml` with `text`.
    fn source(dir: &Path, name: &str, text: &str) -> PathBuf {
        let src = dir.join(name);
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("m.eml"), text).unwrap();
        src
    }

    /// The `attachment/` and `mail/` documents of the mail line of `run`.
    fn mail_outputs(run: &Path) -> (String, String) {
        let lines = entries(run);
        let line = lines
            .values()
            .find(|e| e.mail.is_some())
            .expect("a mail line");
        let find = |top: &str| {
            line.outputs
                .iter()
                .map(|o| o.path.clone())
                .find(|p| p.starts_with(top) && p.ends_with(".md"))
                .unwrap_or_else(|| panic!("no {top} output in {:?}", line.outputs))
        };
        (find("attachment/"), find("mail/"))
    }

    const MAIL_ONE: &str = "one@example.org";
    const SHARED: (&str, &str) = ("shared.txt", "The same notes.");

    /// Runs `src1` (a mail with the attachment [`SHARED`]) and `src2` (another mail with the
    /// attachment `b`) into one output root, then takes the mail out of `src1`. Gives the
    /// folder, the output root, `src1`, and src1's attachment and mail document paths.
    fn two_runs(b: (&str, &str)) -> (tempfile::TempDir, PathBuf, PathBuf, String, String) {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        let src1 = source(dir.path(), "src1", &mail(MAIL_ONE, SHARED));
        let src2 = source(dir.path(), "src2", &mail("two@example.org", b));
        let p = mail_pipeline(Config::default());
        let r1 = convert(&p, &opts(&src1, &out)).unwrap();
        assert_eq!(r1.status, RunStatus::Done, "{:?}", r1.message);
        let r2 = convert(&p, &opts(&src2, &out)).unwrap();
        assert_eq!(r2.status, RunStatus::Done, "{:?}", r2.message);
        let (attachment, doc) = mail_outputs(&r1.run_dir);
        std::fs::remove_file(src1.join("m.eml")).unwrap();
        (dir, out, src1, attachment, doc)
    }

    fn set_status(run: &Path, from: &str, to: &str) {
        let path = run.join(".rezzer/run.json");
        let text = std::fs::read_to_string(&path).unwrap();
        let from = format!("\"status\": \"{from}\"");
        assert!(text.contains(&from), "{text}");
        let to = format!("\"status\": \"{to}\"");
        std::fs::write(&path, text.replace(&from, &to)).unwrap();
    }

    #[test]
    fn shared_file_named_by_another_run_is_kept() {
        let (_dir, out, src1, attachment, doc) = two_runs(("same.txt", "The same notes."));
        let (_, other) = mail_outputs(&out.join("src2"));
        assert!(
            entries(&out.join("src2"))
                .values()
                .any(|e| e.outputs.iter().any(|o| o.path == attachment))
        );
        let p = mail_pipeline(Config::default());
        let r = convert(&p, &opts(&src1, &out)).unwrap();
        assert_eq!(r.status, RunStatus::Done, "{:?}", r.message);
        assert_eq!(r.summary.shared_kept, 1);
        assert_eq!(r.summary.removed, 1);
        // The attachment run B names stays; the mail's own document moved.
        let removed = r.run_dir.join(".rezzer/removed");
        assert!(out.join(&attachment).is_file());
        assert!(!removed.join(&attachment).exists());
        assert!(!out.join(&doc).exists());
        assert!(removed.join(&doc).is_file());
        assert!(out.join(&other).is_file());
        // The line is gone, and no line is left naming the kept file.
        let lines = entries(&r.run_dir);
        assert!(!lines.contains_key("src1/m.eml"), "{lines:#?}");
        assert!(
            lines.values().all(|e| e
                .outputs
                .iter()
                .chain(&e.pending)
                .all(|o| o.path != attachment)),
            "{lines:#?}"
        );
        let state = Folder::open(&r.run_dir.join(".rezzer")).unwrap().unwrap();
        let last = rezzer_collection::RunFile::load(&state)
            .unwrap()
            .unwrap()
            .last
            .unwrap();
        assert_eq!(last.shared_kept, 1);
        // The next run has nothing to keep or move.
        let r = convert(&p, &opts(&src1, &out)).unwrap();
        assert_eq!((r.summary.shared_kept, r.summary.removed), (0, 0));
        assert!(out.join(&attachment).is_file());
    }

    #[test]
    fn shared_file_named_by_nobody_is_moved() {
        let (_dir, out, src1, attachment, doc) = two_runs(("other.txt", "Other notes."));
        let (other_attachment, other_doc) = mail_outputs(&out.join("src2"));
        assert_ne!(other_attachment, attachment);
        let r = convert(&mail_pipeline(Config::default()), &opts(&src1, &out)).unwrap();
        assert_eq!(r.status, RunStatus::Done, "{:?}", r.message);
        assert_eq!((r.summary.shared_kept, r.summary.removed), (0, 1));
        assert_eq!(r.message, None);
        let removed = r.run_dir.join(".rezzer/removed");
        for path in [&attachment, &doc] {
            assert!(!out.join(path).exists(), "{path}");
            assert!(removed.join(path).is_file(), "{path}");
        }
        // Run B's files and the shared folders themselves stay.
        assert!(out.join(&other_attachment).is_file());
        assert!(out.join(&other_doc).is_file());
        assert!(out.join("mail").is_dir() && out.join("attachment").is_dir());
    }

    /// Final wave B: a mail whose source is gone, with its document `mail/<key>.md` replaced by
    /// another file (`case`): longer, of the same size, or longer with a journal of an older
    /// Rezzer whose output records have no size. Gives whether the document moved, the recorded
    /// files hashed by the removal, and the size the first run recorded for the document.
    fn size_case(case: &str) -> (bool, u64, Option<u64>) {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        let src = source(dir.path(), "src1", &mail(MAIL_ONE, SHARED));
        let p = mail_pipeline(Config::default());
        let r = convert(&p, &opts(&src, &out)).unwrap();
        let (_, doc) = mail_outputs(&r.run_dir);
        let journal = r.run_dir.join(".rezzer/journal.jsonl");
        let text = std::fs::read_to_string(&journal).unwrap();
        let recorded = text
            .lines()
            .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
            .flat_map(|v| v["outputs"].as_array().cloned().unwrap_or_default())
            .find(|o| o["path"] == doc.as_str())
            .and_then(|o| o["size"].as_u64());
        if case == "old" {
            let old: String = text
                .lines()
                .map(|l| {
                    let mut v: serde_json::Value = serde_json::from_str(l).unwrap();
                    if let Some(outputs) = v["outputs"].as_array_mut() {
                        for o in outputs {
                            o.as_object_mut().unwrap().remove("size");
                        }
                    }
                    format!("{}\n", serde_json::to_string(&v).unwrap())
                })
                .collect();
            std::fs::write(&journal, old).unwrap();
        }
        let len = std::fs::metadata(out.join(&doc)).unwrap().len() as usize;
        let other = match case {
            "same" => "x".repeat(len),
            _ => "x".repeat(len + 7),
        };
        std::fs::write(out.join(&doc), other).unwrap();
        std::fs::remove_file(src.join("m.eml")).unwrap();
        let before = rezzer_collection::recorded_hashes().expect("counted in a debug build");
        let r = convert(&p, &opts(&src, &out)).unwrap();
        assert_eq!(r.status, RunStatus::Done, "{:?}", r.message);
        let hashed = rezzer_collection::recorded_hashes().unwrap() - before;
        let moved = r.run_dir.join(".rezzer/removed").join(&doc).exists();
        assert_eq!(moved, !out.join(&doc).exists(), "{case}");
        (moved, hashed, recorded)
    }

    /// The size of each output is recorded next to its hash, so a recorded shared file of
    /// another size is not the recorded file without hashing it: it stays and only the
    /// attachment, which is the recorded file, is hashed (and moved). A file of the same size is
    /// hashed; a record of an older Rezzer without a size is hashed as before.
    #[test]
    fn a_recorded_file_of_another_size_stays_without_a_hash() {
        let (moved, hashed, recorded) = size_case("longer");
        assert_eq!((moved, hashed), (false, 1));
        assert!(recorded.is_some(), "no size recorded");
        let (moved, hashed, _) = size_case("same");
        assert_eq!((moved, hashed), (false, 2));
        let (moved, hashed, _) = size_case("old");
        assert_eq!((moved, hashed), (false, 2));
    }

    /// Holds the lock of the run folder `run` (as a working run does) until dropped.
    fn hold_lock(run: &Path) -> rezzer_collection::RunLock {
        std::fs::create_dir_all(run.join(".rezzer")).unwrap();
        let state = Folder::open(&run.join(".rezzer")).unwrap().unwrap();
        rezzer_collection::RunLock::acquire(&state).unwrap()
    }

    /// The pending outputs of the run root's line of `run`.
    fn root_pending(run: &Path, leaf: &str) -> Vec<String> {
        entries(run)[leaf]
            .pending
            .iter()
            .map(|o| o.path.clone())
            .collect()
    }

    /// Another run that is working (its lock is held, whatever its run file says) holds every
    /// shared file. The files stay recorded in this run's journal, so a later run moves them.
    #[test]
    fn shared_file_is_kept_while_another_run_is_running() {
        let (_dir, out, src1, attachment, doc) = two_runs(("other.txt", "Other notes."));
        set_status(&out.join("src2"), "done", "running");
        let lock = hold_lock(&out.join("src2"));
        let p = mail_pipeline(Config::default());
        let r = convert(&p, &opts(&src1, &out)).unwrap();
        assert_eq!(r.status, RunStatus::Done, "{:?}", r.message);
        assert_eq!((r.summary.shared_kept, r.summary.removed), (2, 1));
        for path in [&attachment, &doc] {
            assert!(out.join(path).is_file(), "{path}");
        }
        let message = r.message.unwrap_or_default();
        assert!(
            message.contains("src2") && message.contains("running"),
            "{message}"
        );
        assert!(!entries(&r.run_dir).contains_key("src1/m.eml"));
        let mut held = vec![attachment.clone(), doc.clone()];
        held.sort();
        assert_eq!(root_pending(&r.run_dir, "src1"), held);
        // A run file that says done does not help while the lock is held: the recorded files
        // are tried again and kept again (counted once in this run).
        set_status(&out.join("src2"), "running", "done");
        let r = convert(&p, &opts(&src1, &out)).unwrap();
        assert_eq!(r.summary.shared_kept, 2);
        assert!(out.join(&attachment).is_file());
        assert_eq!(root_pending(&r.run_dir, "src1"), held);
        // Once the other run let go of its lock, the recorded files go.
        drop(lock);
        let r = convert(&p, &opts(&src1, &out)).unwrap();
        assert_eq!((r.summary.shared_kept, r.summary.removed), (0, 0));
        let removed = r.run_dir.join(".rezzer/removed");
        for path in [&attachment, &doc] {
            assert!(!out.join(path).exists(), "{path}");
            assert!(removed.join(path).is_file(), "{path}");
        }
        assert!(root_pending(&r.run_dir, "src1").is_empty());
    }

    /// A run file that says running with no process holding its lock is a crashed run: it
    /// holds nothing, its journal still counts, and the message names it.
    #[test]
    fn a_crashed_run_does_not_hold_shared_files() {
        let (_dir, out, src1, attachment, doc) = two_runs(("other.txt", "Other notes."));
        set_status(&out.join("src2"), "done", "running");
        let r = convert(&mail_pipeline(Config::default()), &opts(&src1, &out)).unwrap();
        assert_eq!(r.status, RunStatus::Done, "{:?}", r.message);
        assert_eq!((r.summary.shared_kept, r.summary.removed), (0, 1));
        for path in [&attachment, &doc] {
            assert!(!out.join(path).exists(), "{path}");
        }
        let (other_attachment, _) = mail_outputs(&out.join("src2"));
        assert!(out.join(other_attachment).is_file());
        let message = r.message.unwrap_or_default();
        assert!(
            message.contains("src2") && message.contains("lock"),
            "{message}"
        );
    }

    /// A run folder whose lock is held but that has no run file yet (a first run that just
    /// started) holds every shared file.
    #[test]
    fn a_starting_run_without_a_run_file_holds_shared_files() {
        let (_dir, out, src1, attachment, doc) = two_runs(("other.txt", "Other notes."));
        let _lock = hold_lock(&out.join("fresh"));
        let r = convert(&mail_pipeline(Config::default()), &opts(&src1, &out)).unwrap();
        assert_eq!(r.status, RunStatus::Done, "{:?}", r.message);
        assert_eq!(r.summary.shared_kept, 2);
        for path in [&attachment, &doc] {
            assert!(out.join(path).is_file(), "{path}");
        }
        let message = r.message.unwrap_or_default();
        assert!(message.contains("fresh"), "{message}");
    }

    /// Run A's mail, then a hand-made run B whose journal has [`FLOOR`] lines that name
    /// nothing of A's and then one that names A's attachment, with `journal_lines` in its run
    /// file. Gives whether A's re-run kept the attachment, the journal events and the message.
    fn bound_case(journal_lines: u64) -> (bool, Vec<String>, String) {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        let src = source(dir.path(), "src1", &mail(MAIL_ONE, SHARED));
        let mut config = Config::default();
        config.limits.max_container_entries = FLOOR;
        let p = mail_pipeline(config);
        let r = convert(&p, &opts(&src, &out)).unwrap();
        assert_eq!(r.status, RunStatus::Done, "{:?}", r.message);
        let (attachment, _) = mail_outputs(&r.run_dir);
        let model = entries(&r.run_dir)["src1/m.eml"].clone();
        let mut lines = Vec::new();
        for i in 0..=FLOOR {
            let mut e = model.clone();
            e.parent = "b".to_string();
            e.address = format!("b/{i}");
            e.mail = None;
            e.outputs = Vec::new();
            if i == FLOOR {
                e.outputs.push(Output {
                    path: attachment.clone(),
                    sha256: "0".repeat(64),
                    size: None,
                });
            }
            lines.push(serde_json::to_string(&e).unwrap());
        }
        hand_run(&out, "b", Some(journal_lines), &lines);
        std::fs::remove_file(src.join("m.eml")).unwrap();
        let (hooks, events) = recording();
        let r = convert(
            &p,
            &ConvertOptions {
                hooks,
                ..opts(&src, &out)
            },
        )
        .unwrap();
        assert_eq!(r.status, RunStatus::Done, "{:?}", r.message);
        let kept = out.join(&attachment).is_file();
        // Only the attachment is named in B; a hold keeps the mail's document as well.
        let held = r
            .message
            .as_deref()
            .is_some_and(|m| m.contains("the run b"));
        assert_eq!(r.summary.shared_kept, u64::from(kept) + u64::from(held));
        let journals = events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e.starts_with("journal "))
            .cloned()
            .collect();
        (kept, journals, r.message.unwrap_or_default())
    }

    /// A hand-made run `name` in `out`: a done run file with `journal_lines` and a journal of
    /// `lines` (each without its newline).
    fn hand_run(out: &Path, name: &str, journal_lines: Option<u64>, lines: &[String]) {
        std::fs::create_dir_all(out.join(name).join(".rezzer")).unwrap();
        let state = Folder::open(&out.join(name).join(".rezzer"))
            .unwrap()
            .unwrap();
        rezzer_collection::RunFile {
            v: rezzer_collection::RunFile::VERSION,
            source: format!("/{name}"),
            source_kind: rezzer_collection::SourceKind::Folder,
            source_sha256: None,
            settings: "s".to_string(),
            status: RunStatus::Done,
            message: None,
            last: None,
            journal_lines,
        }
        .store(&state)
        .unwrap();
        let mut text = String::new();
        for line in lines {
            text.push_str(line);
            text.push('\n');
        }
        std::fs::write(state.path().join("journal.jsonl"), text).unwrap();
    }

    /// The bound of another run's journal is at least `max_container_entries`, so it is small
    /// in [`bound_case`].
    const FLOOR: u64 = 6;

    /// Another run's journal is read up to the lines its run file allows (at least
    /// `max_container_entries`), as navigation reads it, and the lines read are counted. A
    /// journal with more lines than that is in a state no run leaves: what the lines past the
    /// bound name is not known, so it holds every shared file, and the run says so.
    #[test]
    fn other_journals_are_read_within_their_bound() {
        // The bound is the floor of 6 lines: the seventh line is not read, the journal is cut.
        let (kept, journals, message) = bound_case(1);
        assert!(kept, "{message}");
        assert_eq!(journals, ["journal b 6"]);
        assert!(
            message.contains("the run b") && message.contains("more lines"),
            "{message}"
        );
        // A run file that allows 7 lines: the seventh is read and keeps the file.
        let (kept, journals, message) = bound_case(FLOOR + 1);
        assert!(kept);
        assert_eq!(journals, ["journal b 7"]);
        assert!(!message.contains("the run b"), "{message}");
    }

    /// Runs `src1` (a mail with an attachment), puts `setup` into the output root, then takes
    /// the mail out of `src1` and runs it again. Gives the attachment, whether it stayed, the
    /// count of kept files and the message.
    fn guard_case(setup: impl FnOnce(&Path, &str)) -> (bool, u64, String) {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        let src = source(dir.path(), "src1", &mail(MAIL_ONE, SHARED));
        let p = mail_pipeline(Config::default());
        let r = convert(&p, &opts(&src, &out)).unwrap();
        assert_eq!(r.status, RunStatus::Done, "{:?}", r.message);
        let (attachment, _) = mail_outputs(&r.run_dir);
        setup(&out, &attachment);
        std::fs::remove_file(src.join("m.eml")).unwrap();
        let r = convert(&p, &opts(&src, &out)).unwrap();
        assert_eq!(r.status, RunStatus::Done, "{:?}", r.message);
        (
            out.join(&attachment).is_file(),
            r.summary.shared_kept,
            r.message.unwrap_or_default(),
        )
    }

    /// A line of a hand-made run that names `path`.
    fn naming_line(run: &str, path: &str) -> String {
        let e = Entry {
            v: Entry::VERSION,
            kind: JournalKind::Unit,
            address: format!("{run}/x"),
            parent: run.to_string(),
            source: "x".to_string(),
            size: 1,
            stamp: "f:1:1".to_string(),
            sha256: None,
            reader: None,
            settings: String::new(),
            format: None,
            title: None,
            date: None,
            losses: 0,
            completeness: Some("complete".to_string()),
            outputs: vec![Output {
                path: path.to_string(),
                sha256: "0".repeat(64),
                size: None,
            }],
            what: None,
            why: None,
            time_cut: false,
            encrypted: false,
            settled: false,
            pending: Vec::new(),
            mail: None,
            seen: None,
        };
        serde_json::to_string(&e).unwrap()
    }

    /// The control for the guards: a well-formed other run that names nothing of A's.
    #[test]
    fn a_readable_run_that_names_nothing_holds_nothing() {
        let (kept, shared, message) = guard_case(|out, _| {
            hand_run(out, "b", None, &[naming_line("b", "attachment/zzz.md")]);
        });
        assert!(!kept, "{message}");
        assert_eq!(shared, 0);
    }

    /// A run folder that is a link (to a run that names the file) is never followed: it holds.
    #[cfg(unix)]
    #[test]
    fn a_linked_run_folder_holds_shared_files() {
        let (kept, shared, message) = guard_case(|out, attachment| {
            let far = out.parent().unwrap().join("far");
            hand_run(&far, "b", None, &[naming_line("b", attachment)]);
            std::os::unix::fs::symlink(far.join("b"), out.join("b")).unwrap();
        });
        assert!(kept, "{message}");
        // The attachment and the mail's document.
        assert_eq!(shared, 2);
        assert!(
            message.contains("the run b") && message.contains("link"),
            "{message}"
        );
    }

    /// A run file that cannot be read holds: what that run names is not known.
    #[test]
    fn an_unreadable_run_file_holds_shared_files() {
        let (kept, shared, message) = guard_case(|out, _| {
            hand_run(out, "b", None, &[]);
            std::fs::write(out.join("b/.rezzer/run.json"), "{oops").unwrap();
        });
        assert!(kept, "{message}");
        // The attachment and the mail's document.
        assert_eq!(shared, 2);
        assert!(
            message.contains("the run b") && message.contains("cannot be read"),
            "{message}"
        );
    }

    /// A journal line over the line bound ends the read there: the lines after it are not
    /// known, so it holds.
    #[test]
    fn an_overlong_journal_line_holds_shared_files() {
        let (kept, shared, message) = guard_case(|out, _| {
            let long = format!("{{\"x\":\"{}\"}}", "a".repeat(4 * 1024 * 1024 + 1));
            hand_run(
                out,
                "b",
                None,
                &[long, naming_line("b", "attachment/zzz.md")],
            );
        });
        assert!(kept, "{message}");
        // The attachment and the mail's document.
        assert_eq!(shared, 2);
        assert!(
            message.contains("the run b") && message.contains("longer"),
            "{message}"
        );
    }

    /// A run folder named like a shared folder (in any case; on a file system that ignores case
    /// it is the shared folder itself) holds.
    #[test]
    fn a_run_named_like_a_shared_folder_holds_shared_files() {
        let (kept, shared, message) = guard_case(|out, _| {
            hand_run(out, "Mail", None, &[]);
        });
        assert!(kept, "{message}");
        // The attachment and the mail's document.
        assert_eq!(shared, 2);
        // On a file system that ignores case the folder lists as `mail`.
        assert!(
            message.to_lowercase().contains("run folder mail")
                && message.contains("name of a shared folder"),
            "{message}"
        );
    }

    /// Files a single-file conversion (the pipeline mode, spec 6a) wrote into the shared
    /// folders have no journal. A folder run into the same root never moves them, also on a
    /// re-run, and counts nothing for them.
    #[test]
    fn pipeline_files_in_the_shared_folders_stay() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        let file = dir.path().join("x.eml");
        std::fs::write(&file, mail("single@example.org", ("alone.txt", "Alone."))).unwrap();
        let p = mail_pipeline(Config::default());
        rezzer_mail::convert_file(&p, &file, &Request::default(), &out).unwrap();
        let made = |top: &str| -> Vec<PathBuf> {
            std::fs::read_dir(out.join(top))
                .unwrap()
                .map(|e| e.unwrap().path())
                .filter(|p| p.is_file())
                .collect()
        };
        let (docs, attachments) = (made("mail"), made("attachment"));
        assert!(!docs.is_empty() && !attachments.is_empty());
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("a.txt"), "alpha\n").unwrap();
        for _ in 0..2 {
            let r = convert(&p, &opts(&src, &out)).unwrap();
            assert_eq!(r.status, RunStatus::Done, "{:?}", r.message);
            assert_eq!((r.summary.removed, r.summary.shared_kept), (0, 0));
            assert_eq!(r.message, None);
            for path in docs.iter().chain(&attachments) {
                assert!(path.is_file(), "{}", path.display());
            }
        }
    }

    /// A file in a shared folder that no journal records (a crash orphan) stays on disk.
    #[test]
    fn an_unrecorded_file_in_a_shared_folder_stays() {
        let (_dir, out, src1, _, _) = two_runs(("other.txt", "Other notes."));
        std::fs::write(src1.join("m.eml"), mail(MAIL_ONE, SHARED)).unwrap();
        std::fs::write(out.join("attachment/stray.md"), "stray").unwrap();
        let r = convert(&mail_pipeline(Config::default()), &opts(&src1, &out)).unwrap();
        assert_eq!(r.status, RunStatus::Done, "{:?}", r.message);
        assert_eq!((r.summary.removed, r.summary.shared_kept), (0, 0));
        assert!(out.join("attachment/stray.md").is_file());
    }

    /// A mail read that fails (a panic right after the mail's own document was written) under
    /// the derived phase of Task 18b: it removes its own document, and it never wrote the
    /// attachment (only the derived phase writes attachments, for the mails read): nothing is
    /// left and nothing is recorded. With `other`, another run names the attachment, which is not
    /// on disk. Gives the attachment path, whether it is in place, the summary and the run
    /// root's pending outputs after the run.
    fn left_case(other: bool) -> (String, bool, rezzer_collection::Summary, Vec<String>) {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        let src = source(dir.path(), "src1", &mail(MAIL_ONE, SHARED));
        let p = mail_pipeline(Config::default());
        // The attachment path, learnt from a run into another root.
        let probe = dir.path().join("probe");
        let r = convert(&p, &opts(&src, &probe)).unwrap();
        let (attachment, _) = mail_outputs(&r.run_dir);
        if other {
            hand_run(&out, "b", None, &[naming_line("b", &attachment)]);
        }
        let hooks = TestHooks {
            after_run_into: Some(Arc::new(|address: &str| {
                if address == "src1/m.eml" {
                    panic!("the read stops here");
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
        assert_eq!(r.status, RunStatus::Done, "{:?}", r.message);
        let line = &entries(&r.run_dir)["src1/m.eml"];
        assert_eq!(line.completeness.as_deref(), Some("failed"));
        let there = out.join(&attachment).is_file();
        let pending = root_pending(&r.run_dir, "src1");
        (attachment, there, r.summary, pending)
    }

    /// A recorded left file that was replaced by a different file of the same name before the
    /// removal step (another writer, a single-file conversion) is not the file the record is
    /// about: it stays, and the record is dropped. The record comes from a run that stopped
    /// between the mail phase and the derived phase: the mail's new document has no line yet.
    #[test]
    fn a_recorded_file_that_changed_stays() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        let src = source(dir.path(), "src1", &mail(MAIL_ONE, SHARED));
        let p = mail_pipeline(Config::default());
        let probe = dir.path().join("probe");
        let r = convert(&p, &opts(&src, &probe)).unwrap();
        let (_, doc) = mail_outputs(&r.run_dir);
        let mut stopping = opts(&src, &out);
        let cancel = stopping.request.cancel.clone();
        stopping.hooks.events = Some(Arc::new(move |what: &str| {
            if what == "derived phase" {
                cancel.cancel();
            }
        }));
        let r = convert(&p, &stopping).unwrap();
        assert_eq!(r.status, RunStatus::Stopped, "{:?}", r.message);
        assert_eq!(root_pending(&r.run_dir, "src1"), std::slice::from_ref(&doc));
        std::fs::write(out.join(&doc), "another file\n").unwrap();
        std::fs::remove_file(src.join("m.eml")).unwrap();
        let r = convert(&p, &opts(&src, &out)).unwrap();
        assert_eq!(r.status, RunStatus::Done, "{:?}", r.message);
        assert_eq!(
            std::fs::read_to_string(out.join(&doc)).unwrap(),
            "another file\n"
        );
        assert!(!r.run_dir.join(".rezzer/removed").join(&doc).exists());
        assert!(root_pending(&r.run_dir, "src1").is_empty());
    }

    /// A stop inside the derived phase, right after the first attachment was written (the
    /// second read is cancelled), records the written attachment as pending. Another run names
    /// it: a complete run without the mail keeps it, counts it as kept and drops the record.
    #[test]
    fn a_derived_file_a_stop_left_stays_while_another_run_names_it() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        let text = format!(
            "From: Anne <anne@example.org>\r\nTo: bert@example.org\r\nSubject: Plans\r\n\
             Message-ID: <{MAIL_ONE}>\r\nMIME-Version: 1.0\r\n\
             Content-Type: multipart/mixed; boundary=\"b1\"\r\n\r\n--b1\r\n\
             Content-Type: text/plain; charset=utf-8\r\n\r\nTwo files.\r\n\
             --b1\r\nContent-Type: text/plain; charset=utf-8; name=\"one.txt\"\r\n\
             Content-Disposition: attachment; filename=\"one.txt\"\r\n\r\nFirst notes.\r\n\
             --b1\r\nContent-Type: text/plain; charset=utf-8; name=\"two.txt\"\r\n\
             Content-Disposition: attachment; filename=\"two.txt\"\r\n\r\nSecond notes.\r\n\
             --b1--\r\n"
        );
        let src = source(dir.path(), "src1", &text);
        let p = mail_pipeline(Config::default());
        // The order of the derived reads, learnt from a run into another root.
        let reads: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
        let mut probe = opts(&src, &dir.path().join("probe"));
        probe.workers = 1;
        {
            let reads = reads.clone();
            probe.hooks.events = Some(Arc::new(move |what: &str| {
                if let Some(id) = what.strip_prefix("derived attachment/") {
                    reads.lock().unwrap().push(format!("attachment/{id}.md"));
                }
            }));
        }
        convert(&p, &probe).unwrap();
        let reads = reads.lock().unwrap().clone();
        assert_eq!(reads.len(), 2, "{reads:?}");
        let first = reads[0].clone();
        hand_run(&out, "b", None, &[naming_line("b", &first)]);
        let mut stopping = opts(&src, &out);
        stopping.workers = 1;
        let cancel = stopping.request.cancel.clone();
        let seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let written = out.join(&first);
        // The second read is given out only after the first one's file is there; the cancel
        // comes before it, so the worker skips it.
        stopping.hooks.events = Some(Arc::new(move |what: &str| {
            if what.starts_with("derived attachment/")
                && seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 1
            {
                let start = std::time::Instant::now();
                while !written.is_file() && start.elapsed() < std::time::Duration::from_secs(10) {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                cancel.cancel();
            }
        }));
        let r = convert(&p, &stopping).unwrap();
        assert_eq!(r.status, RunStatus::Stopped, "{:?}", r.message);
        assert!(out.join(&first).is_file());
        assert!(!out.join(&reads[1]).exists());
        let pending = root_pending(&r.run_dir, "src1");
        assert!(pending.contains(&first), "{pending:?}");
        std::fs::remove_file(src.join("m.eml")).unwrap();
        let r = convert(&p, &opts(&src, &out)).unwrap();
        assert_eq!(r.status, RunStatus::Done, "{:?}", r.message);
        assert!(out.join(&first).is_file());
        assert_eq!(r.summary.shared_kept, 1);
        assert!(root_pending(&r.run_dir, "src1").is_empty());
    }

    /// A stop between the mail phase and the derived phase records the mail's new document; a
    /// complete run after it that no longer has the mail moves it (it is unchanged).
    #[test]
    fn a_document_a_stop_left_is_moved_when_its_mail_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        let src = source(dir.path(), "src1", &mail(MAIL_ONE, SHARED));
        let p = mail_pipeline(Config::default());
        let mut stopping = opts(&src, &out);
        let cancel = stopping.request.cancel.clone();
        stopping.hooks.events = Some(Arc::new(move |what: &str| {
            if what == "derived phase" {
                cancel.cancel();
            }
        }));
        let r = convert(&p, &stopping).unwrap();
        assert_eq!(r.status, RunStatus::Stopped, "{:?}", r.message);
        let pending = root_pending(&r.run_dir, "src1");
        assert_eq!(pending.len(), 1, "{pending:?}");
        assert!(out.join(&pending[0]).is_file());
        std::fs::remove_file(src.join("m.eml")).unwrap();
        let r = convert(&p, &opts(&src, &out)).unwrap();
        assert_eq!(r.status, RunStatus::Done, "{:?}", r.message);
        assert!(!out.join(&pending[0]).exists());
        assert!(root_pending(&r.run_dir, "src1").is_empty());
    }

    /// A recorded shared file whose bytes cannot be read cannot be shown to be the recorded
    /// file: it stays with its record, the run says why, and a later run tries again. Skipped
    /// where the test runs as root (the mode does not stop root from reading).
    #[cfg(unix)]
    #[test]
    fn a_recorded_file_that_cannot_be_read_stays() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, out, src1, attachment, doc) = two_runs(("other.txt", "Other notes."));
        let lock = hold_lock(&out.join("src2"));
        let p = mail_pipeline(Config::default());
        convert(&p, &opts(&src1, &out)).unwrap();
        drop(lock);
        let file = out.join(&attachment);
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read(&file).is_ok() {
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
            return;
        }
        let r = convert(&p, &opts(&src1, &out)).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(r.status, RunStatus::Done, "{:?}", r.message);
        assert!(file.is_file());
        assert!(!r.run_dir.join(".rezzer/removed").join(&attachment).exists());
        assert_eq!(
            root_pending(&r.run_dir, "src1"),
            std::slice::from_ref(&attachment)
        );
        let message = r.message.unwrap_or_default();
        assert!(
            message.contains(&attachment) && message.contains("cannot check"),
            "{message}"
        );
        // The unchanged mail document moved; once readable again, the attachment goes too.
        assert!(!out.join(&doc).exists());
        let r = convert(&p, &opts(&src1, &out)).unwrap();
        assert!(!file.exists());
        assert!(root_pending(&r.run_dir, "src1").is_empty());
    }

    /// A file held back while another run worked is recorded with its hash; when it changed
    /// before a later run, it stays and the record goes. The unchanged one moves.
    #[test]
    fn a_held_file_that_changed_stays() {
        let (_dir, out, src1, attachment, doc) = two_runs(("other.txt", "Other notes."));
        let lock = hold_lock(&out.join("src2"));
        let p = mail_pipeline(Config::default());
        let r = convert(&p, &opts(&src1, &out)).unwrap();
        assert_eq!(r.summary.shared_kept, 2);
        let line = &entries(&r.run_dir)["src1"];
        assert!(
            line.pending.iter().all(|o| o.sha256.len() == 64),
            "{line:?}"
        );
        std::fs::write(out.join(&attachment), "another file\n").unwrap();
        drop(lock);
        let r = convert(&p, &opts(&src1, &out)).unwrap();
        assert_eq!(r.status, RunStatus::Done, "{:?}", r.message);
        assert_eq!(
            std::fs::read_to_string(out.join(&attachment)).unwrap(),
            "another file\n"
        );
        assert!(!out.join(&doc).exists());
        assert!(r.run_dir.join(".rezzer/removed").join(&doc).is_file());
        assert!(root_pending(&r.run_dir, "src1").is_empty());
    }

    #[test]
    fn a_failed_read_leaves_no_shared_file() {
        let (attachment, there, summary, pending) = left_case(false);
        assert!(!there, "{attachment}");
        assert_eq!(summary.shared_kept, 0);
        assert!(pending.is_empty(), "{pending:?}");
    }

    #[test]
    fn a_failed_read_leaves_no_shared_file_while_another_run_names_it() {
        let (attachment, there, summary, pending) = left_case(true);
        assert!(!there, "{attachment}");
        assert_eq!(summary.shared_kept, 0);
        assert!(pending.is_empty(), "{pending:?}");
    }

    /// A unit whose line names an output that is not there any more is read again, so a file
    /// that was moved by mistake is written back.
    #[test]
    fn a_missing_attachment_is_written_back() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        let src = source(dir.path(), "src1", &mail(MAIL_ONE, SHARED));
        let p = mail_pipeline(Config::default());
        let r = convert(&p, &opts(&src, &out)).unwrap();
        let (attachment, _) = mail_outputs(&r.run_dir);
        let bytes = std::fs::read(out.join(&attachment)).unwrap();
        std::fs::remove_file(out.join(&attachment)).unwrap();
        let r = convert(&p, &opts(&src, &out)).unwrap();
        assert_eq!((r.summary.read, r.summary.unchanged), (1, 0));
        assert_eq!(std::fs::read(out.join(&attachment)).unwrap(), bytes);
        let r = convert(&p, &opts(&src, &out)).unwrap();
        assert_eq!((r.summary.read, r.summary.unchanged), (0, 1));
    }
}
