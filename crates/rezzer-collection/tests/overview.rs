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
use rezzer_collection::overview::{LIST_CAP, PAGE_ITEMS, facts, write_overviews};
use rezzer_collection::{
    ConvertOptions, ConvertSource, Entry, JournalKind, Output, ProgressCell, RunStatus, TestHooks,
    convert, load,
};
use rezzer_model::FormatId;
use rezzer_pipeline::{Config, Folder, Request};
use rezzer_render::{LABEL_NOT_FINISHED, OVERVIEW_ITEMS, estimate_tokens};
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
        }]
    );
    assert_eq!(
        e["src/sub"].outputs,
        [Output {
            path: "src/sub/_overview.md".to_string(),
            sha256: sha(&std::fs::read(&sub).unwrap()),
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
