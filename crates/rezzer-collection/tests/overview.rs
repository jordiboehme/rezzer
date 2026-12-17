// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Overviews per level and the not-read pages: counted from the journal, written at the end of
//! a run, byte-stable, and never moved by the removal step.

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use common::{counting_pipeline, counting_pipeline_with};
use rezzer_collection::overview::{
    LIST_CAP, PAGE_ITEMS, THREADS_DIR, facts, thread_facts, write_overviews,
};
use rezzer_collection::{
    ConvertOptions, ConvertSource, Entry, JournalKind, LinePart, MailLine, Output, PartRank,
    ProgressCell, RunStatus, TestHooks, convert, load,
};
use rezzer_model::FormatId;
use rezzer_pipeline::{Config, Folder, Request};
use rezzer_render::{
    LABEL_NOT_FINISHED, MailChild, MailLevelFacts, OVERVIEW_ITEMS, ThreadFacts, ThreadMail,
    estimate_tokens, render_thread_overview,
};
use sha2::{Digest, Sha256};

const AT: &str = "2026-01-01T00:00:00Z";
const LATER: &str = "2026-02-02T00:00:00Z";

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

/// A source folder `src` with a.txt and sub/b.txt, and an output folder path.
fn tree() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(src.join("sub")).unwrap();
    std::fs::write(src.join("a.txt"), "alpha\n").unwrap();
    std::fs::write(src.join("sub/b.txt"), "bravo\n").unwrap();
    let out = dir.path().join("out");
    (dir, src, out)
}

fn entries(run: &Path) -> BTreeMap<String, Entry> {
    load(&Folder::open(&run.join(".rezzer")).unwrap().unwrap())
        .unwrap()
        .entries
}

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Every file under `root` with its bytes and modification time, by relative path.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, (Vec<u8>, SystemTime)> {
    let mut files = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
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

/// The files under `root`, relative, sorted.
fn files(root: &Path) -> Vec<String> {
    if !root.exists() {
        return Vec::new();
    }
    snapshot(root)
        .into_keys()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .collect()
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

fn entry(kind: JournalKind, address: &str, parent: &str) -> Entry {
    Entry {
        v: Entry::VERSION,
        kind,
        address: address.to_string(),
        parent: parent.to_string(),
        source: address.split_once('/').map_or("", |(_, r)| r).to_string(),
        size: 0,
        stamp: String::new(),
        sha256: None,
        reader: None,
        settings: "s".to_string(),
        format: None,
        title: None,
        date: None,
        losses: 0,
        completeness: None,
        outputs: Vec::new(),
        what: None,
        why: None,
        time_cut: false,
        encrypted: false,
        settled: false,
        pending: Vec::new(),
        mail: None,
        seen: None,
    }
}

fn level(address: &str, parent: &str) -> Entry {
    let mut e = entry(JournalKind::Level, address, parent);
    e.title = Some(address.rsplit('/').next().unwrap().to_string());
    e
}

fn unit(address: &str, size: u64, format: FormatId, date: Option<&str>) -> Entry {
    let parent = address.rsplit_once('/').unwrap().0;
    let mut e = entry(JournalKind::Unit, address, parent);
    e.size = size;
    e.format = Some(format);
    e.date = date.map(str::to_string);
    e.losses = 1;
    e.completeness = Some("complete".to_string());
    e.outputs = vec![Output {
        path: format!("{address}.md"),
        sha256: "0".repeat(64),
        size: None,
    }];
    e
}

fn map(list: Vec<Entry>) -> BTreeMap<String, Entry> {
    list.into_iter().map(|e| (e.address.clone(), e)).collect()
}

#[test]
fn overviews_are_written_for_every_level_and_stay_byte_stable() {
    let (_dir, src, out) = tree();
    let (p, _reads) = counting_pipeline("1");
    let r = convert(&p, &opts_at(&src, &out, AT)).unwrap();
    assert_eq!(r.status, RunStatus::Done);
    let root = r.run_dir.join("_overview.md");
    let sub = r.run_dir.join("sub/_overview.md");
    assert!(read(&root).starts_with("---\ntype: source\ntitle: \"Overview of src\"\n"));
    assert!(read(&sub).starts_with("---\ntype: source\ntitle: \"Overview of sub\"\n"));
    let e = entries(&r.run_dir);
    assert_eq!(
        e["src"].outputs,
        [Output {
            path: "src/_overview.md".to_string(),
            sha256: sha(&std::fs::read(&root).unwrap()),
            size: None,
        }]
    );
    assert_eq!(
        e["src/sub"].outputs,
        [Output {
            path: "src/sub/_overview.md".to_string(),
            sha256: sha(&std::fs::read(&sub).unwrap()),
            size: None,
        }]
    );
    // Nothing was not read: no not-read page.
    assert!(!r.run_dir.join("_not-read.md").exists());

    let mut before = snapshot(&r.run_dir);
    before.remove(Path::new(".rezzer/run.json"));
    let r = convert(&p, &opts_at(&src, &out, LATER)).unwrap();
    assert_eq!(r.status, RunStatus::Done);
    let mut after = snapshot(&r.run_dir);
    after.remove(Path::new(".rezzer/run.json"));
    assert_eq!(before, after);
    assert!(read(&root).contains(AT));
    assert!(!r.run_dir.join(".rezzer/removed").exists());
}

#[test]
fn a_level_with_no_unit_written_still_gets_its_overview() {
    let (_dir, src, out) = tree();
    std::fs::create_dir_all(src.join("empty")).unwrap();
    std::fs::write(src.join("sub/.hidden"), "h").unwrap();
    std::fs::remove_file(src.join("sub/b.txt")).unwrap();
    let (p, _reads) = counting_pipeline("1");
    let r = convert(&p, &opts_at(&src, &out, AT)).unwrap();
    assert_eq!(files(&r.run_dir.join("empty")), ["_overview.md"]);
    assert_eq!(files(&r.run_dir.join("sub")), ["_overview.md"]);
    let sub = read(&r.run_dir.join("sub/_overview.md"));
    assert!(sub.contains("| Not read | [1](../_not-read.md) |"), "{sub}");
}

#[test]
fn a_walk_loss_key_is_never_an_address() {
    let (_dir, src, out) = tree();
    std::fs::write(src.join("sub/.hidden"), "h").unwrap();
    let (p, _reads) = counting_pipeline("1");
    let r = convert(&p, &opts_at(&src, &out, AT)).unwrap();
    assert!(entries(&r.run_dir).contains_key("src/sub//.hidden"));
    let page = read(&r.run_dir.join("_not-read.md"));
    let row = page
        .lines()
        .find(|l| l.contains("hidden, not read"))
        .unwrap();
    assert!(
        row.starts_with("| src/sub | src/sub/.hidden | file | "),
        "{row}"
    );
    for md in [
        page.as_str(),
        &read(&r.run_dir.join("_overview.md")),
        &read(&r.run_dir.join("sub/_overview.md")),
    ] {
        assert!(!md.contains("//"), "{md}");
    }
    let root = read(&r.run_dir.join("_overview.md"));
    assert!(root.contains("| Not read | [1](_not-read.md) |"), "{root}");
    // The page is an output of the run root's line.
    let e = entries(&r.run_dir);
    let paths: Vec<&str> = e["src"].outputs.iter().map(|o| o.path.as_str()).collect();
    assert_eq!(paths, ["src/_not-read.md", "src/_overview.md"]);
}

#[test]
fn a_cut_walk_writes_overviews_that_say_so() {
    let (_dir, src, out) = tree();
    std::fs::write(src.join("c.txt"), "charlie\n").unwrap();
    let config = Config {
        limits: rezzer_limits::Limits {
            max_container_entries: 2,
            ..rezzer_limits::Limits::default()
        },
        ..Config::default()
    };
    let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let p = counting_pipeline_with("1", reads.clone(), config);
    let r = convert(&p, &opts_at(&src, &out, AT)).unwrap();
    assert!(r.message.unwrap().contains("entry limit"));
    let first_body_line = |md: &str| {
        let rest = md.strip_prefix("---\n").unwrap();
        let end = rest.find("\n---\n").unwrap();
        rest[end + 5..]
            .lines()
            .find(|l| !l.is_empty())
            .unwrap()
            .to_string()
    };
    let root = read(&r.run_dir.join("_overview.md"));
    assert_eq!(first_body_line(&root), LABEL_NOT_FINISHED, "{root}");
    assert!(root.contains("\nrun_finished: false\n"));
    // A full run: the counts are complete and the label goes.
    let p = counting_pipeline_with("1", reads, Config::default());
    let r = convert(&p, &opts_at(&src, &out, AT)).unwrap();
    assert_eq!(r.message, None);
    let root = read(&r.run_dir.join("_overview.md"));
    assert!(!root.contains(LABEL_NOT_FINISHED), "{root}");
    assert!(root.contains("\nrun_finished: true\n"));
    assert!(root.contains("\nunits: 3\n"), "{root}");
    for path in files(&r.run_dir) {
        if path.ends_with("_overview.md") {
            assert!(!read(&r.run_dir.join(&path)).contains(LABEL_NOT_FINISHED));
        }
    }
}

#[test]
fn the_removal_step_never_moves_a_fresh_overview() {
    let (_dir, src, out) = tree();
    std::fs::write(src.join("sub/c.txt"), "charlie\n").unwrap();
    let (p, _reads) = counting_pipeline("1");
    convert(&p, &opts_at(&src, &out, AT)).unwrap();
    std::fs::remove_file(src.join("sub/c.txt")).unwrap();
    let r = convert(&p, &opts_at(&src, &out, LATER)).unwrap();
    assert_eq!(r.summary.removed, 1);
    assert_eq!(
        files(&r.run_dir.join(".rezzer/removed")),
        ["src/sub/c.txt.md"]
    );
    let sub = read(&r.run_dir.join("sub/_overview.md"));
    assert!(sub.contains("\nunits: 1\n"), "{sub}");
    assert!(sub.contains(LATER), "{sub}");
    let e = entries(&r.run_dir);
    assert_eq!(e["src/sub"].outputs[0].path, "src/sub/_overview.md");
    assert!(e.values().all(|e| e.pending.is_empty()));
}

#[test]
fn a_level_case_rename_keeps_its_overview() {
    let (_dir, src, out) = tree();
    let (p, _reads) = counting_pipeline("1");
    convert(&p, &opts_at(&src, &out, AT)).unwrap();
    std::fs::rename(src.join("sub"), src.join("Sub")).unwrap();
    let r = convert(&p, &opts_at(&src, &out, LATER)).unwrap();
    assert_eq!(r.status, RunStatus::Done);
    let e = entries(&r.run_dir);
    assert!(!e.contains_key("src/sub"));
    assert_eq!(e["src/Sub"].outputs[0].path, "src/Sub/_overview.md");
    let fresh = r.run_dir.join("Sub/_overview.md");
    assert!(read(&fresh).contains("title: \"Overview of Sub\""));
    let removed = files(&r.run_dir.join(".rezzer/removed"));
    // On a file system that ignores case the old overview is the fresh one (the same file):
    // it stays. Elsewhere the old one is another file and moves.
    let same_file = r.run_dir.join("SUB").exists();
    assert_eq!(
        removed.contains(&"src/sub/_overview.md".to_string()),
        !same_file,
        "{removed:?}"
    );
}

#[test]
fn a_removed_level_whose_overview_cannot_move_keeps_its_line() {
    let (_dir, src, out) = tree();
    let (p, _reads) = counting_pipeline("1");
    let r = convert(&p, &opts_at(&src, &out, AT)).unwrap();
    std::fs::remove_dir_all(src.join("sub")).unwrap();
    let mut o = opts_at(&src, &out, AT);
    o.hooks.no_file_identity = true;
    let r2 = convert(&p, &o).unwrap();
    assert!(r.run_dir.join("sub/_overview.md").is_file());
    let e = entries(&r.run_dir);
    let line = e.get("src/sub").expect("the level keeps its line");
    assert_eq!(line.kind, JournalKind::Level);
    assert!(line.outputs.is_empty());
    assert_eq!(line.pending[0].path, "src/sub/_overview.md");
    assert!(r2.message.unwrap().contains("src/sub/_overview.md"));
    // A marker counts nowhere.
    let root = read(&r.run_dir.join("_overview.md"));
    assert!(root.contains("\nlevels: 0\n"), "{root}");
    // The next run moves it and drops the line.
    let r3 = convert(&p, &opts_at(&src, &out, AT)).unwrap();
    assert_eq!(r3.message, None);
    assert!(!r.run_dir.join("sub").exists());
    assert!(
        files(&r.run_dir.join(".rezzer/removed")).contains(&"src/sub/_overview.md".to_string())
    );
    assert!(!entries(&r.run_dir).contains_key("src/sub"));
}

#[test]
fn a_removed_level_that_comes_back_takes_its_overview_again() {
    let (_dir, src, out) = tree();
    let (p, _reads) = counting_pipeline("1");
    let r = convert(&p, &opts_at(&src, &out, AT)).unwrap();
    std::fs::rename(src.join("sub"), src.parent().unwrap().join("away")).unwrap();
    let mut o = opts_at(&src, &out, AT);
    o.hooks.no_file_identity = true;
    convert(&p, &o).unwrap();
    std::fs::rename(src.parent().unwrap().join("away"), src.join("sub")).unwrap();
    let r3 = convert(&p, &opts_at(&src, &out, AT)).unwrap();
    assert_eq!(r3.message, None);
    let e = entries(&r.run_dir);
    assert_eq!(e["src/sub"].outputs[0].path, "src/sub/_overview.md");
    assert!(e["src/sub"].pending.is_empty());
    assert_eq!(e["src/sub"].why, None);
    assert!(r.run_dir.join("sub/_overview.md").is_file());
}

#[test]
fn not_read_pages_that_are_no_longer_written_move_aside() {
    let (_dir, src, out) = tree();
    for i in 0..400 {
        std::fs::write(src.join(format!(".hidden-{i:04}")), "h").unwrap();
    }
    let (p, _reads) = counting_pipeline("1");
    let mut o = opts_at(&src, &out, AT);
    o.request.part_size = Some(2500);
    let r = convert(&p, &o).unwrap();
    let pages: Vec<String> = files(&r.run_dir)
        .into_iter()
        .filter(|f| f.starts_with("_not-read"))
        .collect();
    assert!(pages.len() >= 3, "{pages:?}");
    for i in 0..400 {
        std::fs::remove_file(src.join(format!(".hidden-{i:04}"))).unwrap();
    }
    let r = convert(&p, &o).unwrap();
    assert!(!files(&r.run_dir).iter().any(|f| f.starts_with("_not-read")));
    let removed = files(&r.run_dir.join(".rezzer/removed"));
    for page in &pages {
        assert!(removed.contains(&format!("src/{page}")), "{removed:?}");
    }
    let e = entries(&r.run_dir);
    let paths: Vec<&str> = e["src"].outputs.iter().map(|o| o.path.as_str()).collect();
    assert_eq!(paths, ["src/_overview.md"]);
}

#[test]
fn not_read_pages_split_at_the_part_size() {
    let dir = tempfile::tempdir().unwrap();
    let out_root = Folder::create(&dir.path().join("out")).unwrap();
    let mut list = vec![level("src", "")];
    for i in 0..3000 {
        let mut e = entry(JournalKind::NotRead, &format!("src//f{i:04}"), "src");
        e.source = format!("f{i:04}");
        e.what = Some("file".to_string());
        e.why = Some("hidden, not read; use --include-hidden".to_string());
        list.push(e);
    }
    let entries = map(list);
    let outputs = write_overviews(&out_root, "src", &entries, 2500, AT, true).unwrap();
    let run = dir.path().join("out/src");
    let pages: Vec<&Output> = outputs["src"]
        .iter()
        .filter(|o| o.path.starts_with("src/_not-read"))
        .collect();
    assert!(pages.len() > 2, "{}", pages.len());
    let mut seen = BTreeMap::new();
    for n in 1..=pages.len() {
        let name = if n == 1 {
            "_not-read.md".to_string()
        } else {
            format!("_not-read-{n}.md")
        };
        let md = read(&run.join(&name));
        assert!(
            estimate_tokens(&md) < 2500,
            "{name}: {}",
            estimate_tokens(&md)
        );
        assert!(md.starts_with("---\ntype: source\n"), "{name}");
        assert!(md.contains(&format!("\npage: {n}\npages: {}\n", pages.len())));
        if n < pages.len() {
            assert!(
                md.contains(&format!("[Next page](_not-read-{}.md)", n + 1)),
                "{name}"
            );
        } else {
            assert!(!md.contains("Next page"));
        }
        for line in md.lines().filter(|l| l.starts_with("| src | ")) {
            *seen.entry(line.to_string()).or_insert(0) += 1;
        }
    }
    assert_eq!(seen.len(), 3000);
    assert!(seen.values().all(|n| *n == 1));
    // Part size 0 is one file.
    let outputs = write_overviews(&out_root, "src", &entries, 0, AT, true).unwrap();
    assert_eq!(
        outputs["src"]
            .iter()
            .filter(|o| o.path.starts_with("src/_not-read"))
            .count(),
        1
    );
}

#[test]
fn children_page_is_cut_at_page_items() {
    assert_eq!(PAGE_ITEMS, 100);
    let many = |n: usize| {
        let mut list = vec![level("src", "")];
        for i in 0..n {
            list.push(unit(&format!("src/f{i:03}"), 1, FormatId::Text, None));
        }
        map(list)
    };
    let f = facts(&many(101), "src", PAGE_ITEMS);
    assert_eq!((f.children.len(), f.children_total, f.pages), (100, 101, 2));
    assert_eq!(f.children[0].name, "f000");
    assert_eq!(f.children[0].href, "f000.md");
    let f = facts(&many(100), "src", PAGE_ITEMS);
    assert_eq!((f.children.len(), f.children_total, f.pages), (100, 100, 1));
    // The written overview shows OVERVIEW_ITEMS of them (Q15) and names the list command.
    let dir = tempfile::tempdir().unwrap();
    let out_root = Folder::create(&dir.path().join("out")).unwrap();
    write_overviews(&out_root, "src", &many(101), 10_000, AT, true).unwrap();
    let md = read(&dir.path().join("out/src/_overview.md"));
    let rows = md
        .lines()
        .filter(|l| l.starts_with("| [f") && l.contains("| unit |"));
    assert_eq!(rows.count(), OVERVIEW_ITEMS);
    assert!(
        md.lines()
            .any(|l| l == "and 51 more; `rezzer list <DIR> src`"),
        "{md}"
    );
    assert!(md.contains("\npages: 2\n"), "{md}");
}

#[test]
fn a_counted_fact_matches_the_journal() {
    let mut list = vec![
        level("src", ""),
        level("src/a", "src"),
        level("src/a/b", "src/a"),
    ];
    list.push(unit("src/x.pdf", 500, FormatId::Pdf, Some("2021-03-04")));
    list.push(unit("src/a/y.txt", 70, FormatId::Text, Some("2019-01-01")));
    list.push(unit(
        "src/a/b/z.txt",
        900,
        FormatId::Text,
        Some("2025-12-31"),
    ));
    list.push(unit("src/a/b/w.pdf", 900, FormatId::Pdf, None));
    let mut failed = unit("src/a/f.txt", 3, FormatId::Text, None);
    failed.completeness = Some("failed".to_string());
    failed.outputs.clear();
    failed.why = Some("bad".to_string());
    list.push(failed);
    let mut unformatted = unit("src/a/u.bin", 4, FormatId::Text, None);
    unformatted.format = None;
    list.push(unformatted);
    let mut loss = entry(JournalKind::NotRead, "src/a//.h", "src/a");
    loss.what = Some("file".to_string());
    list.push(loss);
    let entries = map(list);

    let f = facts(&entries, "src", PAGE_ITEMS);
    let units: Vec<&Entry> = entries
        .values()
        .filter(|e| e.kind == JournalKind::Unit)
        .collect();
    assert_eq!(f.units, units.len() as u64);
    assert_eq!(f.total_size, units.iter().map(|e| e.size).sum::<u64>());
    assert_eq!(f.losses, units.iter().map(|e| e.losses).sum::<u64>());
    assert_eq!(f.levels, 2);
    // The walk loss and the failed read.
    assert_eq!(f.not_read, 2);
    assert_eq!(f.not_read_href.as_deref(), Some("_not-read.md"));
    assert_eq!(
        f.by_format,
        [
            ("text".to_string(), 3),
            ("pdf".to_string(), 2),
            ("unknown".to_string(), 1)
        ]
    );
    assert_eq!(f.by_format.iter().map(|(_, n)| n).sum::<u64>(), f.units);
    assert_eq!(f.first_date.as_deref(), Some("2019-01-01"));
    assert_eq!(f.last_date.as_deref(), Some("2025-12-31"));
    let largest: Vec<(&str, &str)> = f
        .largest
        .iter()
        .map(|c| (c.name.as_str(), c.href.as_str()))
        .collect();
    assert_eq!(
        &largest[..3],
        [
            ("w.pdf", "a/b/w.pdf.md"),
            ("z.txt", "a/b/z.txt.md"),
            ("x.pdf", "x.pdf.md")
        ]
    );
    assert!(f.largest.len() <= LIST_CAP);
    assert_eq!(f.newest.as_ref().unwrap().href, "a/b/z.txt.md");
    assert_eq!(f.oldest.as_ref().unwrap().href, "a/y.txt.md");
    // Direct children in address order, a level with its subtree's totals.
    let children: Vec<(&str, &str, u64)> = f
        .children
        .iter()
        .map(|c| (c.name.as_str(), c.kind, c.size))
        .collect();
    assert_eq!(children, [("a", "level", 1877), ("x.pdf", "unit", 500)]);
    assert_eq!(f.children[0].href, "a/_overview.md");
    assert_eq!(f.children[0].date.as_deref(), Some("2025-12-31"));

    let a = facts(&entries, "src/a", PAGE_ITEMS);
    assert_eq!((a.units, a.levels, a.not_read), (5, 1, 2));
    assert_eq!(a.not_read_href.as_deref(), Some("../_not-read.md"));
    assert_eq!(a.resource, "src/a");
    // A failed read without output links to where it is checked.
    let failed = a.children.iter().find(|c| c.name == "f.txt").unwrap();
    assert_eq!(failed.href, "../_not-read.md");
    let b = facts(&entries, "src/a/b", PAGE_ITEMS);
    assert_eq!((b.units, b.levels, b.not_read), (2, 0, 0));
    assert_eq!(b.not_read_href, None);
}

#[test]
fn a_second_write_with_another_time_changes_no_file() {
    let dir = tempfile::tempdir().unwrap();
    let out_root = Folder::create(&dir.path().join("out")).unwrap();
    let mut list = vec![level("src", ""), level("src/a", "src")];
    list.push(unit("src/a/y.txt", 70, FormatId::Text, Some("2019-01-01")));
    let mut loss = entry(JournalKind::NotRead, "src//.h", "src");
    loss.why = Some("hidden".to_string());
    list.push(loss);
    let entries = map(list);
    let first = write_overviews(&out_root, "src", &entries, 2500, AT, true).unwrap();
    let before = snapshot(&dir.path().join("out"));
    let second = write_overviews(&out_root, "src", &entries, 2500, LATER, true).unwrap();
    assert_eq!(first, second);
    assert_eq!(before, snapshot(&dir.path().join("out")));
    // The output hash is the hash of the file on disk.
    for o in first.values().flatten() {
        let on_disk = std::fs::read(dir.path().join("out").join(&o.path)).unwrap();
        assert_eq!(o.sha256, sha(&on_disk), "{}", o.path);
    }
}

#[cfg(unix)]
#[test]
fn an_overview_that_cannot_be_written_is_named_and_keeps_its_line() {
    let (dir, src, out) = tree();
    let (p, _reads) = counting_pipeline("1");
    let r = convert(&p, &opts_at(&src, &out, AT)).unwrap();
    let old = entries(&r.run_dir)["src/sub"].outputs.clone();
    let elsewhere = dir.path().join("elsewhere");
    std::fs::rename(r.run_dir.join("sub"), &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, r.run_dir.join("sub")).unwrap();
    std::fs::write(src.join("a.txt"), "alpha, longer\n").unwrap();
    let r = convert(&p, &opts_at(&src, &out, LATER)).unwrap();
    assert_eq!(r.status, RunStatus::Done);
    let message = r.message.unwrap();
    assert!(message.contains("src/sub/_overview.md"), "{message}");
    // Never written through the link; the line keeps what it named, nothing moved.
    assert!(read(&elsewhere.join("_overview.md")).contains(AT));
    assert_eq!(entries(&r.run_dir)["src/sub"].outputs, old);
    assert!(!r.run_dir.join(".rezzer/removed").exists());
    // The other overviews were written.
    assert!(read(&r.run_dir.join("_overview.md")).contains(LATER));
}

#[test]
fn old_not_read_pages_still_move_after_a_crash_mid_removal() {
    let (_dir, src, out) = tree();
    for i in 0..400 {
        std::fs::write(src.join(format!(".hidden-{i:04}")), "h").unwrap();
    }
    let (p, _reads) = counting_pipeline("1");
    let with_part = |mut o: ConvertOptions| {
        o.request.part_size = Some(2500);
        o
    };
    let r = convert(&p, &with_part(opts_at(&src, &out, AT))).unwrap();
    let pages: Vec<String> = files(&r.run_dir)
        .into_iter()
        .filter(|f| f.starts_with("_not-read"))
        .collect();
    assert!(pages.len() >= 3, "{pages:?}");
    for i in 0..400 {
        std::fs::remove_file(src.join(format!(".hidden-{i:04}"))).unwrap();
    }
    // A crash right after the first move, before the journal is compacted.
    let mut o = with_part(opts_at(&src, &out, AT));
    o.hooks.events = Some(Arc::new(|e: &str| {
        if e.starts_with("remove ") {
            panic!("crash");
        }
    }));
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| convert(&p, &o)));
    assert!(crashed.is_err());
    // The journal still names the old pages, so the next run moves the rest.
    let r = convert(&p, &with_part(opts_at(&src, &out, AT))).unwrap();
    assert_eq!(r.message, None);
    assert!(!files(&r.run_dir).iter().any(|f| f.starts_with("_not-read")));
    let removed = files(&r.run_dir.join(".rezzer/removed"));
    for page in &pages {
        assert!(removed.contains(&format!("src/{page}")), "{removed:?}");
    }
}

/// The first non-empty body line of a page.
fn first_body_line(md: &str) -> String {
    let rest = md.strip_prefix("---\n").unwrap();
    let end = rest.find("\n---\n").unwrap();
    rest[end + 5..]
        .lines()
        .find(|l| !l.is_empty())
        .unwrap()
        .to_string()
}

/// Every `_overview.md` under the run folder, by relative path.
fn overviews(run: &Path) -> Vec<(String, String)> {
    files(run)
        .into_iter()
        .filter(|f| f.ends_with("_overview.md") && !f.starts_with(".rezzer"))
        .map(|f| {
            let md = read(&run.join(&f));
            (f, md)
        })
        .collect()
}

#[test]
fn a_removed_unit_not_moved_yet_is_listed_and_counted() {
    let (_dir, src, out) = tree();
    std::fs::write(src.join("sub/c.txt"), "charlie\n").unwrap();
    let (p, _reads) = counting_pipeline("1");
    let r = convert(&p, &opts_at(&src, &out, AT)).unwrap();
    std::fs::remove_file(src.join("sub/b.txt")).unwrap();
    // As on a file system without file identities (some on Windows): nothing moves.
    let mut o = opts_at(&src, &out, AT);
    o.hooks.no_file_identity = true;
    let message = convert(&p, &o).unwrap().message.unwrap();
    assert!(r.run_dir.join("sub/b.txt.md").is_file());
    // The stuck output is named once, as an output of a removed file.
    assert_eq!(message.matches("src/sub/b.txt.md").count(), 1, "{message}");
    assert!(message.contains("removed files have outputs"), "{message}");
    assert!(!message.contains("read again"), "{message}");
    let sub = read(&r.run_dir.join("sub/_overview.md"));
    assert!(sub.contains("\nunits: 1\n"), "{sub}");
    assert!(sub.contains("\nremoved_not_moved: 1\n"), "{sub}");
    assert!(
        sub.contains("| Removed, not moved yet | [1](../_not-read.md) |"),
        "{sub}"
    );
    let page = read(&r.run_dir.join("_not-read.md"));
    let row = page
        .lines()
        .find(|l| l.starts_with("| src/sub/b.txt |"))
        .unwrap_or_else(|| panic!("{page}"));
    assert!(
        row.starts_with("| src/sub/b.txt | src/sub/b.txt | src/sub/b.txt.md | "),
        "{row}"
    );
    assert!(
        row.contains("not moved yet: this file system gives no file identity"),
        "{row}"
    );

    // A removed folder whose overview stays is listed the same way.
    std::fs::remove_dir_all(src.join("sub")).unwrap();
    convert(&p, &o).unwrap();
    let root = read(&r.run_dir.join("_overview.md"));
    assert!(root.contains("\nremoved_not_moved: 3\n"), "{root}");
    let page = read(&r.run_dir.join("_not-read.md"));
    let row = page
        .lines()
        .find(|l| l.starts_with("| src/sub | "))
        .unwrap_or_else(|| panic!("{page}"));
    assert!(row.contains("src/sub/\\_overview.md"), "{row}");

    // Once the files can move, nothing is listed any more.
    convert(&p, &opts_at(&src, &out, AT)).unwrap();
    let root = read(&r.run_dir.join("_overview.md"));
    assert!(root.contains("\nremoved_not_moved: 0\n"), "{root}");
    assert!(!r.run_dir.join("_not-read.md").exists());
}

#[test]
fn new_page_names_are_journalled_before_a_crash() {
    let (_dir, src, out) = tree();
    std::fs::write(src.join(".hidden-0000"), "h").unwrap();
    let (p, _reads) = counting_pipeline("1");
    let with_part = |mut o: ConvertOptions| {
        o.request.part_size = Some(2500);
        o
    };
    let r = convert(&p, &with_part(opts_at(&src, &out, AT))).unwrap();
    for i in 1..400 {
        std::fs::write(src.join(format!(".hidden-{i:04}")), "h").unwrap();
    }
    std::fs::create_dir_all(src.join("new")).unwrap();
    std::fs::write(src.join("new/x.txt"), "x\n").unwrap();
    // A crash right before the compaction: the new pages are on disk.
    let mut o = with_part(opts_at(&src, &out, AT));
    o.hooks.events = Some(Arc::new(|e: &str| {
        if e == "compact" {
            panic!("crash");
        }
    }));
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| convert(&p, &o)));
    assert!(crashed.is_err());
    let written: Vec<String> = files(&r.run_dir)
        .into_iter()
        .filter(|f| f.starts_with("_not-read") || f == "new/_overview.md")
        .collect();
    assert!(written.len() >= 4, "{written:?}");
    assert!(written.contains(&"new/_overview.md".to_string()));
    // The reason for them goes away before the next run.
    for i in 0..400 {
        std::fs::remove_file(src.join(format!(".hidden-{i:04}"))).unwrap();
    }
    std::fs::remove_dir_all(src.join("new")).unwrap();
    let r = convert(&p, &with_part(opts_at(&src, &out, AT))).unwrap();
    assert_eq!(r.message, None);
    let left = files(&r.run_dir);
    let removed = files(&r.run_dir.join(".rezzer/removed"));
    for f in &written {
        assert!(!left.contains(f), "{f} stayed: {left:?}");
        assert!(removed.contains(&format!("src/{f}")), "{f}: {removed:?}");
    }
}

#[test]
fn a_stopped_or_cancelled_run_writes_counts_so_far() {
    for how in ["cancel mid-run", "cancelled before reading"] {
        let (_dir, src, out) = tree();
        let (p, _reads) = counting_pipeline("1");
        let mut o = opts_at(&src, &out, AT);
        let cancel = o.request.cancel.clone();
        if how == "cancel mid-run" {
            o.hooks.events = Some(Arc::new(move |e: &str| {
                if e.starts_with("append ") {
                    cancel.cancel();
                }
            }));
        } else {
            // After the walk: a cancel before it stops the walk, which journals nothing and
            // writes no page (see tests/stop.rs).
            o.hooks.before_read = Some(Arc::new(move |_: &str| cancel.cancel()));
        }
        let r = convert(&p, &o).unwrap();
        assert_eq!(r.status, RunStatus::Stopped, "{how}");
        let all = overviews(&r.run_dir);
        assert_eq!(all.len(), 2, "{how}: {all:?}");
        for (path, md) in &all {
            assert_eq!(first_body_line(md), LABEL_NOT_FINISHED, "{how}: {path}");
            assert!(md.contains("\nrun_finished: false\n"), "{how}: {path}");
        }
        // A full run: the label goes from every overview.
        let r = convert(&p, &opts_at(&src, &out, AT)).unwrap();
        assert_eq!(r.status, RunStatus::Done);
        for (path, md) in overviews(&r.run_dir) {
            assert!(!md.contains(LABEL_NOT_FINISHED), "{how}: {path}");
            assert!(md.contains("\nrun_finished: true\n"), "{how}: {path}");
        }
    }
}

#[cfg(unix)]
#[test]
fn an_overview_under_an_unread_folder_says_its_counts_are_old() {
    use rezzer_render::LABEL_NOT_READ_THIS_RUN;
    use std::os::unix::fs::PermissionsExt;
    let (_dir, src, out) = tree();
    std::fs::create_dir_all(src.join("sub/deep")).unwrap();
    std::fs::write(src.join("sub/deep/d.txt"), "delta\n").unwrap();
    let (p, _reads) = counting_pipeline("1");
    let r = convert(&p, &opts_at(&src, &out, AT)).unwrap();
    let sub = src.join("sub");
    std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o000)).unwrap();
    let readable = std::fs::read_dir(&sub).is_ok();
    let r2 = convert(&p, &opts_at(&src, &out, LATER));
    std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o755)).unwrap();
    r2.unwrap();
    if readable {
        eprintln!("SKIP: the folder is readable with mode 000 (running as root?)");
        return;
    }
    for path in ["sub/_overview.md", "sub/deep/_overview.md"] {
        let md = read(&r.run_dir.join(path));
        assert_eq!(first_body_line(&md), LABEL_NOT_READ_THIS_RUN, "{path}");
        assert!(md.contains("\ncontents_read: false\n"), "{path}");
    }
    let root = read(&r.run_dir.join("_overview.md"));
    assert!(!root.contains(LABEL_NOT_READ_THIS_RUN), "{root}");
    // Readable again: the label goes.
    let r = convert(&p, &opts_at(&src, &out, LATER)).unwrap();
    for (path, md) in overviews(&r.run_dir) {
        assert!(!md.contains(LABEL_NOT_READ_THIS_RUN), "{path}");
    }
}

#[test]
fn a_level_links_the_first_not_read_page_with_its_lines() {
    let dir = tempfile::tempdir().unwrap();
    let out_root = Folder::create(&dir.path().join("out")).unwrap();
    let mut list = vec![level("src", ""), level("src/zz", "src")];
    for i in 0..3000 {
        let mut e = entry(JournalKind::NotRead, &format!("src//f{i:04}"), "src");
        e.why = Some("hidden, not read; use --include-hidden".to_string());
        list.push(e);
    }
    let mut late = entry(JournalKind::NotRead, "src/zz//late", "src/zz");
    late.why = Some("hidden".to_string());
    list.push(late);
    let entries = map(list);
    let outputs = write_overviews(&out_root, "src", &entries, 2500, AT, true).unwrap();
    let pages = outputs["src"]
        .iter()
        .filter(|o| o.path.starts_with("src/_not-read"))
        .count();
    assert!(pages > 2, "{pages}");
    let run = dir.path().join("out/src");
    let last = format!("_not-read-{pages}.md");
    assert!(read(&run.join(&last)).contains("| src/zz | "));
    let zz = read(&run.join("zz/_overview.md"));
    assert!(
        zz.contains(&format!("| Not read | [1](../{last}) |")),
        "{zz}"
    );
    let root = read(&run.join("_overview.md"));
    assert!(
        root.contains("| Not read | [3001](_not-read.md) |"),
        "{root}"
    );
}

#[test]
fn a_stuck_removal_rewrites_no_journal_on_later_runs() {
    let (_dir, src, out) = tree();
    let (p, _reads) = counting_pipeline("1");
    let r = convert(&p, &opts_at(&src, &out, AT)).unwrap();
    std::fs::remove_file(src.join("sub/b.txt")).unwrap();
    let mut o = opts_at(&src, &out, AT);
    o.hooks.no_file_identity = true;
    convert(&p, &o).unwrap();
    let mut before = snapshot(&r.run_dir);
    before.remove(Path::new(".rezzer/run.json"));
    for _ in 0..2 {
        let again = convert(&p, &o).unwrap();
        assert!(again.message.unwrap().contains("src/sub/b.txt.md"));
        let mut after = snapshot(&r.run_dir);
        after.remove(Path::new(".rezzer/run.json"));
        // Every file, the journal too, keeps its bytes and its time.
        assert_eq!(before, after);
    }
}

/// A part of a mail line: `id` held at `depth` with the media type `mime`.
fn part(id: &str, depth: u32, mime: &str) -> LinePart {
    LinePart {
        id: id.to_string(),
        names: Vec::new(),
        rank: PartRank {
            depth,
            mime: mime.to_string(),
            ..PartRank::default()
        },
    }
}

/// The line of a mail unit at `address`, read: its document `mail/<key>.md` is its output.
fn mail_unit(address: &str, subject: Option<&str>, line: MailLine) -> Entry {
    let mut e = unit(address, 10, FormatId::Eml, line.date.as_deref());
    e.losses = 0;
    e.title = subject.map(str::to_string);
    e.outputs = vec![Output {
        path: format!("mail/{}.md", line.key),
        sha256: "0".repeat(64),
        size: None,
    }];
    e.mail = Some(line);
    e
}

fn mail_line(key: &str, thread: &str, from: &[&str], to: &[&str]) -> MailLine {
    MailLine {
        key: key.to_string(),
        thread: Some(thread.to_string()),
        from: from.iter().map(|a| a.to_string()).collect(),
        to: to.iter().map(|a| a.to_string()).collect(),
        ..MailLine::default()
    }
}

fn dated(mut line: MailLine, date: &str, utc_seconds: i64) -> MailLine {
    line.date = Some(date.to_string());
    line.utc_seconds = Some(utc_seconds);
    line
}

/// A run `src` with a store `Mail` of two mailboxes and a folder `docs` without mail.
/// Addresses are invented.
///
/// - INBOX: k1 and k2 (thread t1, k2 has two more copies in its mailbox), k3 (thread t2, no
///   date) and a copy of k4. The text order of k1's and k2's dates is not their instant order.
///   Attachments a1 (named by k1 as a PDF and by k2 deeper down as another type) and a2.
/// - Sent: k4 (thread t3), with a1.
fn mail_journal() -> BTreeMap<String, Entry> {
    let anne = "anne@example.org";
    let bert = "bert@example.org";
    let mut k1 = dated(
        mail_line("k1", "t1", &[anne], &[bert, "carl@example.net"]),
        "2024-01-01T10:00:00+02:00",
        1_704_096_000,
    );
    k1.parts = vec![
        part("attachment/a1", 0, "application/pdf"),
        part("attachment/a2", 0, "image/png"),
    ];
    let mut k2 = dated(
        mail_line("k2", "t1", &[bert], &[anne]),
        "2024-01-01T09:00:00+00:00",
        1_704_099_600,
    );
    k2.parts = vec![
        part("attachment/a1", 1, "application/octet-stream"),
        part("mail/f1", 0, "message/rfc822"),
    ];
    let k3 = mail_line("k3", "t2", &["dora@example.org"], &[]);
    let copy = MailLine {
        key: "k4".to_string(),
        same_as: Some("src/Mail/Sent/4.eml".to_string()),
        from: vec![anne.to_string()],
        ..MailLine::default()
    };
    let mut k4 = dated(
        mail_line("k4", "t3", &[anne], &["erik@example.org"]),
        "2023-12-31T23:30:00-02:00",
        1_704_072_600,
    );
    k4.parts = vec![part("attachment/a1", 0, "application/pdf")];
    let mut two = mail_unit("src/Mail/INBOX/2.eml", Some("Re: The plan"), k2);
    two.stamp = "m:1:1|c3:abc".to_string();
    let mut copy = mail_unit("src/Mail/INBOX/4.eml", None, copy);
    copy.outputs.clear();
    map(vec![
        level("src", ""),
        level("src/Mail", "src"),
        level("src/Mail/INBOX", "src/Mail"),
        level("src/Mail/Sent", "src/Mail"),
        level("src/docs", "src"),
        mail_unit("src/Mail/INBOX/1.eml", Some("The plan"), k1),
        two,
        mail_unit("src/Mail/INBOX/3.eml", None, k3),
        copy,
        mail_unit("src/Mail/Sent/4.eml", Some("Sent one"), k4),
        unit("src/docs/a.txt", 5, FormatId::Text, None),
    ])
}

fn counted(list: &[(&str, u64)]) -> Vec<(String, u64)> {
    list.iter().map(|(a, n)| (a.to_string(), *n)).collect()
}

#[test]
fn mailbox_overview_counts() {
    let entries = mail_journal();
    let inbox = facts(&entries, "src/Mail/INBOX", PAGE_ITEMS).mail.unwrap();
    assert_eq!(
        inbox,
        MailLevelFacts {
            run: "src".to_string(),
            // k1, k2, k3 and k4, whose copy line is here (its facts are its read line's).
            mails: 4,
            threads: 3,
            // Two more copies of k2 in its mailbox, and the copy line of k4.
            copies: 3,
            // By instant: k4 first; 08:00Z (k1) before 09:00Z (k2), though the text sorts
            // the other way.
            first_date: Some("2023-12-31T23:30:00-02:00".to_string()),
            last_date: Some("2024-01-01T09:00:00+00:00".to_string()),
            top_senders: counted(&[
                ("anne@example.org", 2),
                ("bert@example.org", 1),
                ("dora@example.org", 1),
            ]),
            senders: 3,
            top_recipients: counted(&[
                ("anne@example.org", 1),
                ("bert@example.org", 1),
                ("carl@example.net", 1),
                ("erik@example.org", 1),
            ]),
            recipients: 4,
            // a1 once, by its best holder's type; the forward is no attachment.
            attachments_by_type: counted(&[("application/pdf", 1), ("image/png", 1)]),
            attachments: 2,
        }
    );
    // A folder without mail has no mail facts.
    assert_eq!(facts(&entries, "src/docs", PAGE_ITEMS).mail, None);
}

#[test]
fn mailbox_senders_are_capped_by_count_then_address() {
    let mut list = vec![level("src", ""), level("src/box", "src")];
    for i in 0..25 {
        let line = mail_line(
            &format!("k{i:02}"),
            "t",
            &[&format!("s{i:02}@example.org")],
            &[&format!("r{i:02}@example.org")],
        );
        list.push(mail_unit(&format!("src/box/{i:02}.eml"), None, line));
    }
    // One sender with two mails comes first; an address is counted once per mail.
    let line = mail_line(
        "kz",
        "t",
        &["zed@example.org", "zed@example.org"],
        &["s03@example.org"],
    );
    list.push(mail_unit("src/box/z1.eml", None, line));
    let line = mail_line("ky", "t", &["zed@example.org"], &[]);
    list.push(mail_unit("src/box/z2.eml", None, line));
    let m = facts(&map(list), "src/box", PAGE_ITEMS).mail.unwrap();
    assert_eq!(m.senders, 26);
    assert_eq!(m.top_senders.len(), LIST_CAP);
    assert_eq!(m.top_senders[0], ("zed@example.org".to_string(), 2));
    assert_eq!(m.top_senders[1], ("s00@example.org".to_string(), 1));
    assert_eq!(m.top_senders[19], ("s18@example.org".to_string(), 1));
    // The recipients are capped the same way: s03 (one mail) sorts after r00 to r24.
    assert_eq!(m.recipients, 26);
    assert_eq!(m.top_recipients.len(), LIST_CAP);
    assert_eq!(m.top_recipients[0], ("r00@example.org".to_string(), 1));
    assert_eq!(m.top_recipients[19], ("r19@example.org".to_string(), 1));
    assert_eq!((m.mails, m.threads), (27, 1));
}

#[test]
fn store_overview_sums_its_mailboxes() {
    let entries = mail_journal();
    let sent = facts(&entries, "src/Mail/Sent", PAGE_ITEMS).mail.unwrap();
    assert_eq!(
        (sent.mails, sent.threads, sent.copies, sent.attachments),
        (1, 1, 0, 1)
    );
    let store = facts(&entries, "src/Mail", PAGE_ITEMS).mail.unwrap();
    assert_eq!(
        store,
        MailLevelFacts {
            run: "src".to_string(),
            mails: 4,
            threads: 3,
            copies: 3,
            first_date: Some("2023-12-31T23:30:00-02:00".to_string()),
            last_date: Some("2024-01-01T09:00:00+00:00".to_string()),
            top_senders: counted(&[
                ("anne@example.org", 2),
                ("bert@example.org", 1),
                ("dora@example.org", 1),
            ]),
            senders: 3,
            top_recipients: counted(&[
                ("anne@example.org", 1),
                ("bert@example.org", 1),
                ("carl@example.net", 1),
                ("erik@example.org", 1),
            ]),
            recipients: 4,
            // a1 is named in both mailboxes: one attachment.
            attachments_by_type: counted(&[("application/pdf", 1), ("image/png", 1)]),
            attachments: 2,
        }
    );
    // The run root counts the same mail as the store.
    assert_eq!(facts(&entries, "src", PAGE_ITEMS).mail, Some(store));
}

#[test]
fn overview_links_mails_by_wikilink() {
    let mut entries = mail_journal();
    // A mail whose read failed has no document to link: its line is checked on the not-read
    // page.
    let mut failed = mail_unit(
        "src/Mail/INBOX/5.eml",
        Some("Lost"),
        mail_line("k5", "t5", &[], &[]),
    );
    failed.outputs.clear();
    failed.completeness = Some("failed".to_string());
    entries.insert(failed.address.clone(), failed);
    // A copy of that mail in Sent: its read copy has no document, so no link either.
    let mut lost = mail_unit(
        "src/Mail/Sent/5.eml",
        None,
        MailLine {
            key: "k5".to_string(),
            same_as: Some("src/Mail/INBOX/5.eml".to_string()),
            ..MailLine::default()
        },
    );
    lost.outputs.clear();
    entries.insert(lost.address.clone(), lost);
    let f = facts(&entries, "src/Mail/INBOX", PAGE_ITEMS);
    let mails: Vec<(String, Option<MailChild>)> = f
        .children
        .iter()
        .map(|c| (c.name.clone(), c.mail.clone()))
        .collect();
    let child = |key: &str, subject: Option<&str>| {
        Some(MailChild {
            key: key.to_string(),
            subject: subject.map(str::to_string),
        })
    };
    // In date order by instant: the copy of k4 (its read line's date), k1, k2, then the mails
    // without a date by address.
    assert_eq!(
        mails,
        [
            // A copy that was not read links its mail with the subject of the copy read.
            ("4.eml".to_string(), child("k4", Some("Sent one"))),
            ("1.eml".to_string(), child("k1", Some("The plan"))),
            ("2.eml".to_string(), child("k2", Some("Re: The plan"))),
            ("3.eml".to_string(), child("k3", None)),
            ("5.eml".to_string(), None),
        ]
    );
    // The date of a mail is its own `Date`; a copy shows its read line's.
    let dates: Vec<Option<&str>> = f.children.iter().map(|c| c.date.as_deref()).collect();
    assert_eq!(
        dates,
        [
            Some("2023-12-31T23:30:00-02:00"),
            Some("2024-01-01T10:00:00+02:00"),
            Some("2024-01-01T09:00:00+00:00"),
            None,
            None,
        ]
    );
    let sent = facts(&entries, "src/Mail/Sent", PAGE_ITEMS);
    let lost = sent.children.iter().find(|c| c.name == "5.eml").unwrap();
    assert_eq!(lost.mail, None);
    let md = rezzer_render::render_level_overview(&f, true, AT, "0.2.0");
    assert!(md.contains("| [[mail/k1]] The plan | unit |"), "{md}");
    assert!(md.contains("| [[mail/k4]] Sent one | unit |"), "{md}");
    // Other units keep their relative links.
    let docs = facts(&entries, "src/docs", PAGE_ITEMS);
    assert_eq!(docs.children[0].mail, None);
}

#[test]
fn mail_overview_says_which_run_it_counts() {
    let dir = tempfile::tempdir().unwrap();
    let out = Folder::create(&dir.path().join("out")).unwrap();
    let entries = mail_journal();
    write_overviews(&out, "src", &entries, 10_000, AT, true).unwrap();
    for level in ["src", "src/Mail", "src/Mail/INBOX", "src/Mail/Sent"] {
        let md = read(&dir.path().join("out").join(level).join("_overview.md"));
        assert!(md.contains("\nCounted in run src.\n"), "{level}: {md}");
        assert!(md.contains("\nrun: \"src\"\n"), "{level}: {md}");
    }
    let md = read(&dir.path().join("out/src/docs/_overview.md"));
    assert!(!md.contains("Counted in run"), "{md}");
    assert!(!md.contains("\nrun: "), "{md}");
    assert!(!md.contains("\nmails: "), "{md}");
}

/// A mailbox whose mails were all read from another one (an All Mail folder beside INBOX)
/// counts them, with the facts of their read lines; the store counts each mail once, so the
/// mailbox counts may sum above it.
#[test]
fn a_mailbox_of_only_copies_counts_its_mails() {
    let mut entries = mail_journal();
    entries.insert(
        "src/Mail/All".to_string(),
        level("src/Mail/All", "src/Mail"),
    );
    for (n, read) in [("1", "src/Mail/INBOX/1.eml"), ("4", "src/Mail/Sent/4.eml")] {
        let key = entries[read].mail.as_ref().unwrap().key.clone();
        let mut copy = mail_unit(
            &format!("src/Mail/All/{n}.eml"),
            None,
            MailLine {
                key,
                same_as: Some(read.to_string()),
                ..MailLine::default()
            },
        );
        copy.outputs.clear();
        entries.insert(copy.address.clone(), copy);
    }
    let all = facts(&entries, "src/Mail/All", PAGE_ITEMS).mail.unwrap();
    assert_eq!(
        all,
        MailLevelFacts {
            run: "src".to_string(),
            mails: 2,
            threads: 2,
            copies: 2,
            first_date: Some("2023-12-31T23:30:00-02:00".to_string()),
            last_date: Some("2024-01-01T10:00:00+02:00".to_string()),
            top_senders: counted(&[("anne@example.org", 2)]),
            senders: 1,
            top_recipients: counted(&[
                ("bert@example.org", 1),
                ("carl@example.net", 1),
                ("erik@example.org", 1),
            ]),
            recipients: 3,
            attachments_by_type: counted(&[("application/pdf", 1), ("image/png", 1)]),
            attachments: 2,
        }
    );
    // The store and the run root count each mail once; the copies are the copy lines.
    for level in ["src/Mail", "src"] {
        let m = facts(&entries, level, PAGE_ITEMS).mail.unwrap();
        assert_eq!((m.mails, m.threads, m.copies), (4, 3, 5), "{level}");
        assert_eq!(m.attachments, 2, "{level}");
    }
}

/// Two mails of the same instant with other offsets: first and last both go to the smaller
/// address, whatever the line order, so the picked date text does not depend on it.
#[test]
fn same_instant_dates_tie_to_the_smaller_address() {
    let at = 1_704_096_000;
    let pick = |a: &str, b: &str| {
        let list = vec![
            level("src", ""),
            level("src/box", "src"),
            mail_unit(
                &format!("src/box/{a}"),
                None,
                dated(
                    mail_line("ka", "t", &[], &[]),
                    "2024-01-01T10:00:00+02:00",
                    at,
                ),
            ),
            mail_unit(
                &format!("src/box/{b}"),
                None,
                dated(
                    mail_line("kb", "t", &[], &[]),
                    "2024-01-01T08:00:00+00:00",
                    at,
                ),
            ),
        ];
        let m = facts(&map(list), "src/box", PAGE_ITEMS).mail.unwrap();
        (m.first_date.unwrap(), m.last_date.unwrap())
    };
    let plus_two = "2024-01-01T10:00:00+02:00".to_string();
    let utc = "2024-01-01T08:00:00+00:00".to_string();
    assert_eq!(pick("1.eml", "2.eml"), (plus_two.clone(), plus_two));
    assert_eq!(pick("2.eml", "1.eml"), (utc.clone(), utc));
}

fn thread_mail(
    key: &str,
    date: Option<&str>,
    from: Option<&str>,
    subject: Option<&str>,
) -> ThreadMail {
    ThreadMail {
        key: key.to_string(),
        date: date.map(str::to_string),
        from: from.map(str::to_string),
        subject: subject.map(str::to_string),
        replies_to: None,
    }
}

#[test]
fn every_thread_of_the_run_gets_its_facts() {
    let mut entries = mail_journal();
    entries
        .get_mut("src/Mail/INBOX/2.eml")
        .and_then(|e| e.mail.as_mut())
        .unwrap()
        .replies_to = Some("k1".to_string());
    let threads = thread_facts(&entries, "src");
    let mut k2 = thread_mail(
        "k2",
        Some("2024-01-01T09:00:00+00:00"),
        Some("bert@example.org"),
        Some("Re: The plan"),
    );
    k2.replies_to = Some("k1".to_string());
    let strings = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(
        threads,
        [
            ThreadFacts {
                key: "t1".to_string(),
                run: "src".to_string(),
                // By instant: 08:00Z before 09:00Z, though the text sorts the other way.
                mails: vec![
                    thread_mail(
                        "k1",
                        Some("2024-01-01T10:00:00+02:00"),
                        Some("anne@example.org"),
                        Some("The plan"),
                    ),
                    k2,
                ],
                more: 0,
                participants: strings(&[
                    "anne@example.org",
                    "bert@example.org",
                    "carl@example.net"
                ]),
                more_participants: 0,
                first_date: Some("2024-01-01T10:00:00+02:00".to_string()),
                last_date: Some("2024-01-01T09:00:00+00:00".to_string()),
            },
            ThreadFacts {
                key: "t2".to_string(),
                run: "src".to_string(),
                mails: vec![thread_mail("k3", None, Some("dora@example.org"), None)],
                more: 0,
                participants: strings(&["dora@example.org"]),
                more_participants: 0,
                first_date: None,
                last_date: None,
            },
            // The copy of k4 in INBOX is the same mail: listed once.
            ThreadFacts {
                key: "t3".to_string(),
                run: "src".to_string(),
                mails: vec![thread_mail(
                    "k4",
                    Some("2023-12-31T23:30:00-02:00"),
                    Some("anne@example.org"),
                    Some("Sent one"),
                )],
                more: 0,
                participants: strings(&["anne@example.org", "erik@example.org"]),
                more_participants: 0,
                first_date: Some("2023-12-31T23:30:00-02:00".to_string()),
                last_date: Some("2023-12-31T23:30:00-02:00".to_string()),
            },
        ]
    );
}

#[test]
fn a_thread_key_that_is_no_safe_file_name_gets_no_page() {
    // A journal is a file on disk: a thread key from it names a file only when it is a key
    // Rezzer makes (lower case letters and digits).
    let mut entries = mail_journal();
    for (address, thread) in [
        ("src/Mail/INBOX/1.eml", "../x"),
        ("src/Mail/INBOX/2.eml", "T1"),
        ("src/Mail/INBOX/3.eml", ""),
    ] {
        entries
            .get_mut(address)
            .and_then(|e| e.mail.as_mut())
            .unwrap()
            .thread = Some(thread.to_string());
    }
    let keys: Vec<String> = thread_facts(&entries, "src")
        .into_iter()
        .map(|t| t.key)
        .collect();
    assert_eq!(keys, ["t3"]);

    // A mail key or a reply key that could break a wikilink is never written into one.
    let mut entries = mail_journal();
    for (address, key, replies_to) in [
        ("src/Mail/INBOX/1.eml", "k1|x", None),
        ("src/Mail/INBOX/2.eml", "k2", Some("k1]]")),
    ] {
        let line = entries
            .get_mut(address)
            .and_then(|e| e.mail.as_mut())
            .unwrap();
        line.key = key.to_string();
        line.replies_to = replies_to.map(str::to_string);
    }
    let t1 = thread_facts(&entries, "src").remove(0);
    assert_eq!(t1.key, "t1");
    let mails: Vec<(&str, Option<&str>)> = t1
        .mails
        .iter()
        .map(|m| (m.key.as_str(), m.replies_to.as_deref()))
        .collect();
    assert_eq!(mails, [("k2", None)]);
}

#[test]
fn a_long_thread_is_capped_under_the_part_size() {
    // Review Focus 5: 5,000 mails of one thread with 120-byte subjects and 300 participants.
    let subject = |i: usize| {
        let mut s = format!("{i:05} {}", "Re: ".repeat(40));
        s.truncate(120);
        s
    };
    let mut list = vec![level("src", ""), level("src/box", "src")];
    for i in 0..5_000 {
        let from = format!("p{:03}@example.org", i % 300);
        let to = format!("p{:03}@example.org", (i + 1) % 300);
        let mut line = dated(
            mail_line(&format!("k{i:05}"), "t", &[&from], &[&to]),
            "2024-01-01T00:00:00+00:00",
            1_704_067_200 + i as i64,
        );
        line.replies_to = (i > 0).then(|| format!("k{:05}", i - 1));
        list.push(mail_unit(
            &format!("src/box/{i:05}.eml"),
            Some(&subject(i)),
            line,
        ));
    }
    let threads = thread_facts(&map(list), "src");
    assert_eq!(threads.len(), 1);
    let t = &threads[0];
    assert_eq!(t.mails.len(), LIST_CAP);
    assert_eq!(t.more, 5_000 - LIST_CAP as u64);
    assert_eq!(t.mails[0].key, "k00000");
    assert_eq!(t.participants.len(), LIST_CAP);
    assert_eq!(t.more_participants, 300 - LIST_CAP as u64);
    let md = render_thread_overview(t, true, AT, "0.2.0");
    let tokens = estimate_tokens(&md);
    assert!(tokens < rezzer_limits::DEFAULT_PART_SIZE, "{tokens}");
}

#[test]
fn thread_overviews_are_written_in_the_run_folder() {
    let dir = tempfile::tempdir().unwrap();
    let out = Folder::create(&dir.path().join("out")).unwrap();
    let entries = mail_journal();
    let outputs = write_overviews(&out, "src", &entries, 10_000, AT, true).unwrap();
    let dir_address = format!("src/{THREADS_DIR}");
    let paths: Vec<&str> = outputs[&dir_address]
        .iter()
        .map(|o| o.path.as_str())
        .collect();
    assert_eq!(
        paths,
        [
            "src/_threads/t1.md",
            "src/_threads/t2.md",
            "src/_threads/t3.md"
        ]
    );
    let md = read(&dir.path().join("out/src/_threads/t1.md"));
    assert!(md.contains("\nthread: \"t1\"\n"), "{md}");
    assert!(md.contains("[[mail/k1]] The plan"), "{md}");
    // Nothing under the shared mail folder.
    assert!(!dir.path().join("out/mail").exists());
    // A folder without mail: no thread folder.
    let dir = tempfile::tempdir().unwrap();
    let out = Folder::create(&dir.path().join("out")).unwrap();
    let plain = map(vec![
        level("src", ""),
        unit("src/a.txt", 5, FormatId::Text, None),
    ]);
    let outputs = write_overviews(&out, "src", &plain, 10_000, AT, true).unwrap();
    assert!(!outputs.contains_key(&dir_address), "{outputs:?}");
    assert!(!dir.path().join("out/src/_threads").exists());
}

/// The root overview of a real store counts the mails as the run's summary does, at 1 and 4
/// workers, fresh, after a run that adds to an earlier one and after one over a store that lost
/// mails, and every overview is the bytes of a fresh run of the same store (built with the
/// `mail` feature).
#[cfg(feature = "mail")]
mod mail_runs {
    use std::collections::BTreeMap;
    use std::path::Path;
    use std::sync::Arc;

    use rezzer_collection::{
        ConvertOptions, ConvertSource, ProgressCell, RunReport, TestHooks, convert,
    };
    use rezzer_model::Registry;
    use rezzer_pipeline::{Config, Pipeline, Request};

    /// A mail with the Message-ID `id` from `from`, delivered at `received`, with the body
    /// `body`; with `attachment` a text attachment of that name whose bytes are the same in
    /// every mail.
    fn mail(id: &str, from: &str, received: &str, body: &str, attachment: Option<&str>) -> String {
        let head = format!(
            "Received: from mx.example.org by mail.example.org; {received}\n\
             From: Someone <{from}>\n\
             To: bert@example.org\n\
             Subject: Notes {id}\n\
             Date: Mon, 1 Jan 2024 10:00:00 +0200\n\
             Message-ID: <{id}>\n"
        );
        match attachment {
            None => format!("{head}Content-Type: text/plain; charset=utf-8\n\n{body}\n"),
            Some(name) => format!(
                "{head}MIME-Version: 1.0\n\
                 Content-Type: multipart/mixed; boundary=\"b\"\n\n\
                 --b\n\
                 Content-Type: text/plain; charset=utf-8\n\n\
                 {body}\n\
                 --b\n\
                 Content-Type: text/plain; name=\"{name}\"\n\
                 Content-Disposition: attachment; filename=\"{name}\"\n\n\
                 The shared notes.\n\
                 --b--\n"
            ),
        }
    }

    fn in_mbox(message: &str) -> String {
        format!("From anne@example.org Mon Jan  1 10:00:00 2024\n{message}\n")
    }

    fn put(root: &Path, rel: &str, bytes: &[u8]) {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn maildir(root: &Path, rel: &str) {
        for sub in ["cur", "new", "tmp"] {
            std::fs::create_dir_all(root.join(rel).join(sub)).unwrap();
        }
    }

    /// A Maildir with INBOX and `.Sent` and an mbox `Archive`: a mail with a sent copy in
    /// another mailbox, two mails with an attachment of the same bytes, a mail twice in the
    /// mbox (folded into one line) and one more. Without `whole`, the copies and one of the
    /// attachment mails are left out.
    fn store(src: &Path, whole: bool) {
        maildir(src, "Mail");
        maildir(src, "Mail/.Sent");
        let at = |hour: u32| format!("Tue, 2 Jan 2024 {hour:02}:00:00 +0000");
        let anne = "anne@example.org";
        put(
            src,
            "Mail/cur/1.host:2,S",
            mail("plan@example.org", anne, &at(8), "The plan.", None).as_bytes(),
        );
        put(
            src,
            "Mail/cur/2.host:2,S",
            mail(
                "one@example.org",
                "carl@example.net",
                &at(8),
                "One.",
                Some("one.txt"),
            )
            .as_bytes(),
        );
        let old = |hour, body| mail("old@example.org", "dora@example.org", &at(hour), body, None);
        let mut archive = in_mbox(&old(6, "Old."));
        if whole {
            put(
                src,
                "Mail/.Sent/cur/3.host:2,S",
                mail("plan@example.org", anne, &at(7), "The plan, sent.", None).as_bytes(),
            );
            put(
                src,
                "Mail/cur/4.host:2,S",
                mail("two@example.org", anne, &at(9), "Two.", Some("two.txt")).as_bytes(),
            );
            archive.push_str(&in_mbox(&old(7, "Old again.")));
        }
        archive.push_str(&in_mbox(&mail(
            "last@example.org",
            anne,
            &at(10),
            "Last.",
            None,
        )));
        put(src, "Archive", archive.as_bytes());
    }

    fn run(src: &Path, out: &Path, workers: usize) -> RunReport {
        let mut registry = Registry::new();
        registry.register(Box::new(rezzer_read_text::TextReader));
        registry.register(Box::new(rezzer_read_mail::MailReader));
        let pipeline = Pipeline::new(
            Config {
                cache: false,
                ..Config::default()
            },
            registry,
        );
        let opts = ConvertOptions {
            source: ConvertSource::Path(src.to_path_buf()),
            output: out.to_path_buf(),
            request: Request {
                generated_at: Some("2026-12-07T10:00:00Z".to_string()),
                ..Request::default()
            },
            workers,
            include_hidden: false,
            progress: Arc::new(ProgressCell::new()),
            hooks: TestHooks::default(),
        };
        convert(&pipeline, &opts).unwrap()
    }

    /// Every overview of the run, the thread overviews too, by relative path.
    fn overviews(run_dir: &Path) -> BTreeMap<String, String> {
        let mut all: BTreeMap<String, String> = super::overviews(run_dir).into_iter().collect();
        all.extend(threads(run_dir));
        all
    }

    /// The thread overviews of the run, by relative path.
    fn threads(run_dir: &Path) -> BTreeMap<String, String> {
        super::files(run_dir)
            .into_iter()
            .filter(|f| f.starts_with("_threads/"))
            .map(|f| {
                let md = super::read(&run_dir.join(&f));
                (f, md)
            })
            .collect()
    }

    /// The value of the frontmatter key `key` of `md`.
    fn key(md: &str, key: &str) -> u64 {
        let line = md
            .lines()
            .find_map(|l| l.strip_prefix(&format!("{key}: ")))
            .unwrap_or_else(|| panic!("no {key}: {md}"));
        line.parse().unwrap()
    }

    fn agrees(r: &RunReport) {
        let root = std::fs::read_to_string(r.run_dir.join("_overview.md")).unwrap();
        assert_eq!(
            (
                key(&root, "mails"),
                key(&root, "attachments"),
                key(&root, "copies")
            ),
            (r.summary.mails, r.summary.attachments, r.summary.copies),
            "{root}"
        );
    }

    #[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
    #[test]
    fn root_overview_agrees_with_the_summary() {
        let mut fresh_overviews: Option<BTreeMap<String, String>> = None;
        for workers in [1, 4] {
            let dir = tempfile::tempdir().unwrap();
            let (src, out) = (dir.path().join("src"), dir.path().join("out"));
            store(&src, true);
            let fresh = run(&src, &out, workers);
            assert_eq!(
                (
                    fresh.summary.mails,
                    fresh.summary.attachments,
                    fresh.summary.copies
                ),
                (5, 1, 2),
                "{workers}: {fresh:?}"
            );
            agrees(&fresh);
            let pages = overviews(&fresh.run_dir);
            assert!(pages.len() > 1, "{pages:?}");
            match &fresh_overviews {
                None => fresh_overviews = Some(pages.clone()),
                Some(first) => assert_eq!(first, &pages, "{workers} workers"),
            }
            let again = run(&src, &out, workers);
            assert_eq!(again.summary.read, 0, "{workers}: {again:?}");
            agrees(&again);
            assert_eq!(overviews(&again.run_dir), pages, "{workers}: re-run");

            // A run that adds to an earlier one gives the overviews of a fresh run.
            let dir = tempfile::tempdir().unwrap();
            let (src, out) = (dir.path().join("src"), dir.path().join("out"));
            store(&src, false);
            let first = run(&src, &out, workers);
            agrees(&first);
            store(&src, true);
            let added = run(&src, &out, workers);
            assert!(added.summary.unchanged > 0, "{workers}: {added:?}");
            agrees(&added);
            assert_eq!(overviews(&added.run_dir), pages, "{workers}: added");

            // A run over a store that lost mails gives the overviews of a fresh run of what is
            // left: the lines of removed files count nowhere.
            let dir = tempfile::tempdir().unwrap();
            let (src, out) = (dir.path().join("src"), dir.path().join("out"));
            store(&src, false);
            let small = run(&src, &out, workers);
            let small_pages = overviews(&small.run_dir);
            let dir = tempfile::tempdir().unwrap();
            let (src, out) = (dir.path().join("src"), dir.path().join("out"));
            store(&src, true);
            run(&src, &out, workers);
            std::fs::remove_file(src.join("Mail/.Sent/cur/3.host:2,S")).unwrap();
            std::fs::remove_file(src.join("Mail/cur/4.host:2,S")).unwrap();
            // The mbox without the second copy of its old mail.
            store(&src, false);
            let shrunk = run(&src, &out, workers);
            assert_eq!(
                (
                    shrunk.summary.mails,
                    shrunk.summary.attachments,
                    shrunk.summary.copies
                ),
                (4, 1, 0),
                "{workers}: {shrunk:?}"
            );
            agrees(&shrunk);
            assert_eq!(overviews(&shrunk.run_dir), small_pages, "{workers}: shrunk");

            // A run over a store whose mail changed (another sender, the attachment gone)
            // gives the overviews of a fresh run of the changed store.
            let changed = |src: &Path| {
                put(
                    src,
                    "Mail/cur/4.host:2,S",
                    mail(
                        "two@example.org",
                        "erik@example.org",
                        &at9(),
                        "Two, again.",
                        None,
                    )
                    .as_bytes(),
                );
            };
            let dir = tempfile::tempdir().unwrap();
            let (src, out) = (dir.path().join("src"), dir.path().join("out"));
            store(&src, true);
            changed(&src);
            let fresh_changed = overviews(&run(&src, &out, workers).run_dir);
            let dir = tempfile::tempdir().unwrap();
            let (src, out) = (dir.path().join("src"), dir.path().join("out"));
            store(&src, true);
            run(&src, &out, workers);
            changed(&src);
            let rerun = run(&src, &out, workers);
            agrees(&rerun);
            assert_eq!(
                overviews(&rerun.run_dir),
                fresh_changed,
                "{workers}: changed"
            );
        }
    }

    fn at9() -> String {
        "Tue, 2 Jan 2024 09:00:00 +0000".to_string()
    }

    #[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
    #[test]
    fn every_mail_of_the_run_is_in_a_thread_overview() {
        let dir = tempfile::tempdir().unwrap();
        let (src, out) = (dir.path().join("src"), dir.path().join("out"));
        store(&src, true);
        let r = run(&src, &out, 1);
        let pages = threads(&r.run_dir);
        // No mail names another: every mail is a thread of its own.
        assert_eq!(pages.len() as u64, r.summary.mails, "{pages:?}");
        for md in pages.values() {
            assert!(md.contains("\nmails: 1\n"), "{md}");
            assert!(
                md.contains("\n```mermaid\nflowchart BT\n  m0[\"Notes "),
                "{md}"
            );
        }
        // The pages are outputs of their own journal lines, never of a unit.
        let entries = super::entries(&r.run_dir);
        for path in pages.keys() {
            let address = format!("src/{}", path.strip_suffix(".md").unwrap());
            let e = &entries[&address];
            assert_eq!(e.kind, super::JournalKind::Page, "{e:?}");
            assert_eq!(e.outputs.len(), 1, "{e:?}");
            assert_eq!(e.outputs[0].path, format!("src/{path}"));
        }
    }

    /// An mbox `Archive` of the mails `(id, replies to)`, in that order.
    fn chain(src: &Path, mails: &[(&str, Option<&str>)]) {
        let mut text = String::new();
        for (i, (id, parent)) in mails.iter().enumerate() {
            let reply = parent.map_or_else(String::new, |p| {
                format!("In-Reply-To: <{p}>\nReferences: <{p}>\n")
            });
            text.push_str(&in_mbox(&format!(
                "From: Anne <anne@example.org>\n\
                 To: bert@example.org\n\
                 Subject: Topic {id}\n\
                 Date: Mon, 1 Jan 2024 10:0{i}:00 +0000\n\
                 Message-ID: <{id}>\n\
                 {reply}Content-Type: text/plain; charset=utf-8\n\n\
                 Body {i}.\n"
            )));
        }
        put(src, "Archive", text.as_bytes());
    }

    #[test]
    fn a_reply_added_later_gives_the_thread_page_of_a_fresh_run() {
        let whole = [
            ("a@example.org", None),
            ("b@example.org", Some("a@example.org")),
        ];
        for workers in [1, 4] {
            let dir = tempfile::tempdir().unwrap();
            let (src, out) = (dir.path().join("src"), dir.path().join("out"));
            chain(&src, &whole);
            let fresh = threads(&run(&src, &out, workers).run_dir);
            assert_eq!(fresh.len(), 1, "{fresh:?}");
            let page = fresh.values().next().unwrap();
            assert!(page.contains("\nmails: 2\n"), "{page}");
            assert!(page.contains("  m1 -->|in-reply-to| m0\n"), "{page}");

            let dir = tempfile::tempdir().unwrap();
            let (src, out) = (dir.path().join("src"), dir.path().join("out"));
            chain(&src, &whole[..1]);
            let first = threads(&run(&src, &out, workers).run_dir);
            assert_eq!(
                first.keys().collect::<Vec<_>>(),
                fresh.keys().collect::<Vec<_>>()
            );
            assert_ne!(first, fresh);
            chain(&src, &whole);
            let added = run(&src, &out, workers);
            assert_eq!(threads(&added.run_dir), fresh, "{workers} workers");
        }
    }

    #[test]
    fn a_thread_page_that_cannot_be_written_leaves_the_others() {
        let all = [
            ("a@example.org", None),
            ("b@example.org", None),
            ("c@example.org", None),
        ];
        let dir = tempfile::tempdir().unwrap();
        let (src, out) = (dir.path().join("src"), dir.path().join("out"));
        chain(&src, &all[..1]);
        let first = run(&src, &out, 1);
        let old = threads(&first.run_dir);
        let fresh_dir = tempfile::tempdir().unwrap();
        let (fresh_src, fresh_out) = (fresh_dir.path().join("src"), fresh_dir.path().join("out"));
        chain(&fresh_src, &all);
        let fresh = threads(&run(&fresh_src, &fresh_out, 1).run_dir);
        let new: Vec<&String> = fresh.keys().filter(|k| !old.contains_key(*k)).collect();
        assert_eq!(new.len(), 2, "{fresh:?}");
        // A folder where one new page goes: that page cannot be written.
        std::fs::create_dir_all(first.run_dir.join(new[0]).join("x")).unwrap();
        chain(&src, &all);
        let r = run(&src, &out, 1);
        let message = r.message.clone().unwrap_or_default();
        assert!(message.contains("could not be written"), "{r:?}");
        // The other new page is in place and named by its line.
        let page = r.run_dir.join(new[1]);
        assert_eq!(std::fs::read_to_string(&page).unwrap(), fresh[new[1]]);
        let entries = super::entries(&r.run_dir);
        let line = &entries[&format!("src/{}", new[1].strip_suffix(".md").unwrap())];
        assert_eq!(line.outputs.len(), 1, "{line:?}");
        assert!(line.pending.is_empty(), "{line:?}");
    }

    #[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
    #[test]
    fn stale_thread_overview_is_removed_on_rerun() {
        let dir = tempfile::tempdir().unwrap();
        let (src, out) = (dir.path().join("src"), dir.path().join("out"));
        store(&src, true);
        let first = run(&src, &out, 1);
        let before = threads(&first.run_dir);
        let root = std::fs::read_to_string(first.run_dir.join("_overview.md")).unwrap();
        // The mail `two` is the only one of its thread; `plan` has a copy in Sent.
        std::fs::remove_file(src.join("Mail/cur/4.host:2,S")).unwrap();
        let again = run(&src, &out, 1);
        assert_eq!(again.status, super::RunStatus::Done, "{again:?}");
        assert_eq!(again.message, None);
        let after = threads(&again.run_dir);
        let gone: Vec<&String> = before.keys().filter(|k| !after.contains_key(*k)).collect();
        assert_eq!(gone.len(), 1, "{before:?} {after:?}");
        assert_eq!(after.len(), before.len() - 1);
        // The other pages stay as they were, with their lines.
        for (path, md) in &after {
            assert_eq!(Some(md), before.get(path), "{path}");
        }
        // The stale page moved into `.rezzer/removed/` like the run's other pages, and is no
        // line of the journal any more.
        let removed = super::files(&again.run_dir.join(".rezzer/removed"));
        assert!(removed.contains(&format!("src/{}", gone[0])), "{removed:?}");
        let entries = super::entries(&again.run_dir);
        let stale = format!("src/{}", gone[0].strip_suffix(".md").unwrap());
        assert!(!entries.contains_key(&stale), "{:?}", entries.get(&stale));
        // Nothing is said to be not read, and the root counts only the mail that went.
        assert!(!again.run_dir.join("_not-read.md").exists());
        let now = std::fs::read_to_string(again.run_dir.join("_overview.md")).unwrap();
        assert_eq!(key(&now, "mails"), key(&root, "mails") - 1, "{now}");
        assert_eq!(key(&now, "not_read"), 0, "{now}");
        assert_eq!(key(&now, "units"), key(&root, "units") - 1, "{now}");
        // A run with nothing changed keeps every page and line.
        let same = run(&src, &out, 1);
        assert_eq!(threads(&same.run_dir), after);
        assert_eq!(super::files(&same.run_dir.join(".rezzer/removed")), removed);
    }
}

/// Final wave C (Task 21a leftovers): Largest lists each mail key once, by its largest unit (a
/// read line and its copy lines are one mail), whatever the address order of the lines, and
/// "and N more" counts each mail once. The list links a mail by its wikilink.
#[test]
fn largest_lists_each_mail_once() {
    // 21 mails, each read in INBOX (size 100 + i) with a copy line in Sent. Copies of even
    // mails are larger (size 300 + i); their addresses sort before or after the read line.
    for copy_box in ["A-Sent", "Z-Sent"] {
        let mut list = vec![
            level("src", ""),
            level("src/INBOX", "src"),
            level(&format!("src/{copy_box}"), "src"),
        ];
        for i in 0..21u64 {
            let key = format!("k{i:02}");
            let read = format!("src/INBOX/{i:02}.eml");
            let mut e = mail_unit(&read, Some("Notes"), mail_line(&key, &key, &[], &[]));
            e.size = 100 + i;
            e.date = None;
            list.push(e);
            let copy = MailLine {
                key: key.clone(),
                same_as: Some(read),
                ..MailLine::default()
            };
            let mut c = mail_unit(&format!("src/{copy_box}/{i:02}.eml"), None, copy);
            c.outputs.clear();
            c.size = if i % 2 == 0 { 300 + i } else { 50 + i };
            c.date = None;
            list.push(c);
        }
        let entries = map(list);
        let f = facts(&entries, "src", PAGE_ITEMS);
        assert_eq!(f.units, 42, "{copy_box}");
        assert_eq!(f.largest_total, 21, "{copy_box}");
        let keys: Vec<&str> = f
            .largest
            .iter()
            .map(|c| c.mail.as_ref().expect("a linked mail").key.as_str())
            .collect();
        assert_eq!(keys.len(), LIST_CAP, "{copy_box}");
        let mut seen = keys.clone();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), keys.len(), "{copy_box}: {keys:?}");
        // The even mails by their copies (300 + i, largest first), then the odd mails by
        // their read lines (100 + i); k01 is the one left out.
        let sizes: Vec<u64> = f.largest.iter().map(|c| c.size).collect();
        let mut want: Vec<u64> = (0..21).filter(|i| i % 2 == 0).map(|i| 300 + i).collect();
        want.reverse();
        want.extend((3..21).rev().filter(|i| i % 2 == 1).map(|i| 100 + i));
        assert_eq!(sizes, want, "{copy_box}");
        assert!(!keys.contains(&"k01"), "{copy_box}");
        let md = rezzer_render::render_level_overview(&f, true, AT, "0.2.0");
        let at = md.find("\n## Largest\n").unwrap();
        let section = &md[at..md[at + 1..].find("\n## ").map_or(md.len(), |n| at + 1 + n)];
        assert!(
            section.contains("| [[mail/k20]] Notes | 320 |"),
            "{section}"
        );
        assert!(!section.contains("../"), "{section}");
        assert!(section.contains("1 more"), "{section}");
    }
}
