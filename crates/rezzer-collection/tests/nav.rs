// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Overview, list and read over a converted collection, from hand-made journals.

use std::collections::BTreeMap;
use std::path::Path;

use rezzer_collection::{
    Entry, JournalKind, Nav, NavError, Output, RunFile, RunStatus, SourceKind, Target, rewrite,
};
use rezzer_limits::Limits;
use rezzer_pipeline::Folder;
use rezzer_render::{LABEL_NOT_FINISHED, estimate_tokens};

fn entry(kind: JournalKind, address: &str, parent: &str) -> Entry {
    Entry {
        v: Entry::VERSION,
        kind,
        address: address.to_string(),
        parent: parent.to_string(),
        source: String::new(),
        size: 0,
        stamp: String::new(),
        sha256: None,
        reader: None,
        settings: "s".to_string(),
        format: None,
        title: None,
        date: None,
        losses: 0,
        completeness: Some("complete".to_string()),
        outputs: Vec::new(),
        what: None,
        why: None,
        time_cut: false,
        settled: false,
        pending: Vec::new(),
    }
}

fn level(address: &str, parent: &str) -> Entry {
    let mut e = entry(JournalKind::Level, address, parent);
    e.title = Some(address.rsplit('/').next().unwrap().to_string());
    e
}

fn unit(address: &str, parent: &str, paths: &[&str]) -> Entry {
    let mut e = entry(JournalKind::Unit, address, parent);
    e.size = 10;
    e.outputs = paths
        .iter()
        .map(|p| Output {
            path: (*p).to_string(),
            sha256: "0".repeat(64),
        })
        .collect();
    e
}

fn map(list: Vec<Entry>) -> BTreeMap<String, Entry> {
    list.into_iter().map(|e| (e.address.clone(), e)).collect()
}

/// Makes the run folder `name` in `out` with this journal, and writes each `(path, text)`.
fn make_run(out: &Path, name: &str, status: RunStatus, list: Vec<Entry>, files: &[(&str, &str)]) {
    std::fs::create_dir_all(out.join(name).join(".rezzer")).unwrap();
    let state = Folder::open(&out.join(name).join(".rezzer"))
        .unwrap()
        .unwrap();
    RunFile {
        v: RunFile::VERSION,
        source: "/src".to_string(),
        source_kind: SourceKind::Folder,
        source_sha256: None,
        settings: "s".to_string(),
        status,
        message: None,
        last: None,
    }
    .store(&state)
    .unwrap();
    rewrite(&state, &map(list)).unwrap();
    for (path, text) in files {
        let p = out.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
}

fn nav(out: &Path) -> Nav {
    Nav::open(out, &Limits::default()).unwrap()
}

/// A run `run` with `n` files in `run/dir`.
fn many(out: &Path, n: usize, name_len: usize) {
    let mut list = vec![level("run", ""), level("run/dir", "run")];
    for i in 0..n {
        let base = format!("{i:04}{}", "n".repeat(name_len.saturating_sub(4)));
        let address = format!("run/dir/{base}");
        list.push(unit(&address, "run/dir", &[&format!("{address}.md")]));
    }
    make_run(out, "run", RunStatus::Done, list, &[]);
}

#[test]
fn list_pages_children_with_total_and_page_count() {
    let dir = tempfile::tempdir().unwrap();
    many(dir.path(), 245, 8);
    let nav = nav(dir.path());
    let p1 = nav.list(Some("run/dir"), 1).unwrap();
    assert_eq!((p1.items.len(), p1.pages, p1.total), (100, 3, 245));
    assert_eq!(p1.items[0].address, "run/dir/0000nnnn");
    assert_eq!(p1.items[0].kind, "unit");
    let p3 = nav.list(Some("run/dir"), 3).unwrap();
    assert_eq!(p3.items.len(), 45);
    let md = p3.to_markdown();
    assert!(md.contains("Page 3 of 3, 245 items"), "{md}");
    let err = nav.list(Some("run/dir"), 4).unwrap_err();
    assert!(matches!(
        err,
        NavError::PageOutOfRange {
            pages: 3,
            page: 4,
            ..
        }
    ));
    let text = err.to_string();
    assert!(text.contains("run/dir") && text.contains('3'), "{text}");
    assert!(nav.list(Some("run/dir"), 0).is_err());
}

#[test]
fn a_hundred_files_are_one_page() {
    let dir = tempfile::tempdir().unwrap();
    many(dir.path(), 100, 8);
    let p = nav(dir.path()).list(Some("run/dir"), 1).unwrap();
    assert_eq!((p.pages, p.items.len()), (1, 100));
}

#[test]
fn the_levels_of_the_run_root_are_listed_in_address_order() {
    let dir = tempfile::tempdir().unwrap();
    many(dir.path(), 3, 8);
    let p = nav(dir.path()).list(None, 1).unwrap();
    assert_eq!(p.address, "run");
    assert_eq!(p.items.len(), 1);
    assert_eq!(p.items[0].kind, "level");
}

#[test]
fn a_page_of_100_longest_names_stays_under_page_tokens() {
    let dir = tempfile::tempdir().unwrap();
    many(dir.path(), 100, 120);
    let p = nav(dir.path()).list(Some("run/dir"), 1).unwrap();
    assert_eq!(p.items.len(), 100);
    let md = p.to_markdown();
    assert!(estimate_tokens(&md) < Limits::default().page_tokens);
}

#[test]
fn list_follows_the_parent_key_not_the_folder() {
    let dir = tempfile::tempdir().unwrap();
    make_run(
        dir.path(),
        "run",
        RunStatus::Done,
        vec![
            level("run", ""),
            level("run/Inbox", "run"),
            unit("run/mail1", "run/Inbox", &["mail/k1.md"]),
        ],
        &[("mail/k1.md", "# Mail\n")],
    );
    let nav = nav(dir.path());
    let p = nav.list(Some("run/Inbox"), 1).unwrap();
    assert_eq!(p.items.len(), 1);
    assert_eq!(p.items[0].address, "run/mail1");
    // The unit's file lives in mail/, outside the run folder, and still reads.
    assert_eq!(nav.read("run/mail1", 1).unwrap().markdown, "# Mail\n");
}

#[test]
fn read_pages_a_unit_and_reaches_its_parts() {
    let dir = tempfile::tempdir().unwrap();
    let big: String = (0..40)
        .map(|i| format!("## Section {i}\n\n{}\n\n", "word ".repeat(60)))
        .collect();
    make_run(
        dir.path(),
        "run",
        RunStatus::Done,
        vec![
            level("run", ""),
            unit(
                "run/doc",
                "run",
                &[
                    "run/doc.md",
                    "run/doc.parts/doc-2.md",
                    "run/doc.parts/doc-3.md",
                    "run/doc.json",
                ],
            ),
        ],
        &[
            ("run/doc.md", &big),
            ("run/doc.parts/doc-2.md", "part two\n"),
            ("run/doc.parts/doc-3.md", "part three\n"),
        ],
    );
    let limits = Limits {
        page_tokens: 500,
        ..Limits::default()
    };
    let nav = Nav::open(dir.path(), &limits).unwrap();
    let first = nav.read("run/doc", 1).unwrap();
    assert!(first.pages > 1, "{}", first.pages);
    let joined: String = (1..=first.pages)
        .map(|p| nav.read("run/doc", p).unwrap().markdown)
        .collect();
    assert_eq!(joined, big);
    let err = nav.read("run/doc", first.pages + 1).unwrap_err();
    assert!(matches!(err, NavError::PageOutOfRange { .. }));
    let parts = nav.list(Some("run/doc"), 1).unwrap();
    assert_eq!(parts.total, 2);
    assert_eq!(parts.items[0].address, "run/doc.parts/doc-2");
    assert_eq!(parts.items[0].kind, "part");
    assert_eq!(parts.items[0].size, 9);
    assert_eq!(
        nav.resolve(Some("run/doc.parts/doc-3")).unwrap(),
        Target::Part("run/doc.parts/doc-3".into())
    );
    assert_eq!(
        nav.read("run/doc.parts/doc-3", 1).unwrap().markdown,
        "part three\n"
    );
    // A level cannot be read, a part has no children.
    assert!(matches!(
        nav.read("run", 1),
        Err(NavError::WrongKind { .. })
    ));
    assert!(matches!(
        nav.list(Some("run/doc.parts/doc-3"), 1),
        Err(NavError::WrongKind { .. })
    ));
}

#[test]
fn overview_of_a_running_run_is_counted_live() {
    let dir = tempfile::tempdir().unwrap();
    make_run(
        dir.path(),
        "run",
        RunStatus::Running,
        vec![
            level("run", ""),
            unit("run/a", "run", &["run/a.md"]),
            unit("run/b", "run", &["run/b.md"]),
        ],
        &[],
    );
    let md = nav(dir.path()).overview(Some("run"), 1).unwrap().markdown;
    let after = md.split_once("\n---\n").unwrap().1;
    assert!(after.trim_start().starts_with(LABEL_NOT_FINISHED), "{md}");
    assert!(md.contains("units: 2"), "{md}");
}

#[test]
fn overview_of_a_done_run_is_its_file() {
    let dir = tempfile::tempdir().unwrap();
    make_run(
        dir.path(),
        "run",
        RunStatus::Done,
        vec![level("run", "")],
        &[("run/_overview.md", "---\nunits: 7\n---\n\nthe file\n")],
    );
    let md = nav(dir.path()).overview(None, 1).unwrap().markdown;
    assert!(md.contains("the file"));
}

#[test]
fn addresses_that_leave_the_output_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    make_run(
        dir.path(),
        "run",
        RunStatus::Done,
        vec![level("run", ""), unit("run/a", "run", &["run/a.md"])],
        &[("run/a.md", "a\n")],
    );
    let nav = nav(dir.path());
    for bad in [
        "../x",
        "/etc/passwd",
        "run/..",
        "run\\a",
        "",
        "run//a",
        "run/./a",
    ] {
        assert!(nav.read(bad, 1).is_err(), "read {bad}");
        assert!(nav.list(Some(bad), 1).is_err(), "list {bad}");
        assert!(nav.overview(Some(bad), 1).is_err(), "overview {bad}");
    }
    let text = nav.read("../x", 1).unwrap_err().to_string();
    assert!(text.contains("../x"), "{text}");
    assert!(nav.read("run/a", 1).is_ok());
}

#[cfg(unix)]
#[test]
fn a_planted_symlink_reads_no_byte() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    let secret = dir.path().join("secret");
    std::fs::create_dir_all(&secret).unwrap();
    std::fs::write(secret.join("passwd"), "SECRET\n").unwrap();
    std::fs::write(secret.join("x.md"), "SECRET\n").unwrap();
    std::fs::create_dir_all(&out).unwrap();
    make_run(
        &out,
        "run",
        RunStatus::Done,
        vec![
            level("run", ""),
            level("run/sub", "run"),
            unit("run/sub/x", "run/sub", &["run/sub/x.md"]),
            unit("run/f", "run", &["run/f.md"]),
        ],
        &[],
    );
    std::os::unix::fs::symlink(&secret, out.join("run/sub")).unwrap();
    std::os::unix::fs::symlink(secret.join("x.md"), out.join("run/f.md")).unwrap();
    let nav = nav(&out);
    // Not in the journal at all.
    assert!(nav.read("run/sub/passwd", 1).is_err());
    // In the journal, but the folder and the file are links.
    for address in ["run/sub/x", "run/f"] {
        let err = nav.read(address, 1).unwrap_err();
        assert!(
            matches!(err, NavError::Unreadable { .. }),
            "{address}: {err}"
        );
        assert!(!err.to_string().contains("SECRET"));
    }
}

#[test]
fn a_hostile_journal_entry_is_skipped_and_counted() {
    let dir = tempfile::tempdir().unwrap();
    let mut evil = unit("run/evil", "run", &["../../etc/passwd"]);
    evil.parent = "run".to_string();
    let evil_parent = unit("run/e2", "run/../..", &["run/e2.md"]);
    make_run(
        dir.path(),
        "run",
        RunStatus::Done,
        vec![
            level("run", ""),
            unit("run/ok", "run", &["run/ok.md"]),
            evil,
            evil_parent,
        ],
        &[],
    );
    let nav = nav(dir.path());
    let p = nav.list(Some("run"), 1).unwrap();
    assert_eq!(p.total, 1);
    assert_eq!(p.entries_skipped, 2);
    assert!(p.to_markdown().contains("2 journal entries were skipped"));
    assert!(nav.read("run/evil", 1).is_err());
}

#[test]
fn the_journal_is_read_once_per_call_and_bounded() {
    let dir = tempfile::tempdir().unwrap();
    many(dir.path(), 245, 8);
    let nav = nav(dir.path());
    assert_eq!(nav.entries_read(), 0);
    nav.list(Some("run/dir"), 1).unwrap();
    // 245 units and two levels, each line once.
    assert_eq!(nav.entries_read(), 247);
    nav.list(Some("run/dir"), 2).unwrap();
    assert_eq!(nav.entries_read(), 494);

    let limits = Limits {
        max_container_entries: 50,
        ..Limits::default()
    };
    let nav = Nav::open(dir.path(), &limits).unwrap();
    let p = nav.list(Some("run"), 1).unwrap();
    assert_eq!(nav.entries_read(), 50);
    assert_eq!(p.entries_not_read, 197);
    assert!(
        p.to_markdown()
            .contains("197 journal entries were not read")
    );
}

#[test]
fn several_runs_list_the_runs_at_the_root() {
    let dir = tempfile::tempdir().unwrap();
    make_run(dir.path(), "b", RunStatus::Done, vec![level("b", "")], &[]);
    make_run(
        dir.path(),
        "a",
        RunStatus::Running,
        vec![level("a", "")],
        &[],
    );
    std::fs::create_dir_all(dir.path().join("not-a-run")).unwrap();
    let nav = nav(dir.path());
    assert_eq!(nav.resolve(None).unwrap(), Target::Root);
    let p = nav.list(None, 1).unwrap();
    let names: Vec<&str> = p.items.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(names, ["a", "b"]);
    assert!(p.items.iter().all(|i| i.kind == "run"));
    let md = nav.overview(None, 1).unwrap().markdown;
    assert!(
        md.contains("| a | running |") && md.contains("| b | done |"),
        "{md}"
    );
}

#[test]
fn an_output_without_runs_or_a_missing_one_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let err = Nav::open(dir.path(), &Limits::default()).unwrap_err();
    assert!(matches!(err, NavError::NoRuns { .. }));
    let err = Nav::open(&dir.path().join("gone"), &Limits::default()).unwrap_err();
    assert!(matches!(err, NavError::Output { .. }));
}

#[test]
fn paged_and_list_page_serialize() {
    let dir = tempfile::tempdir().unwrap();
    many(dir.path(), 3, 8);
    let nav = nav(dir.path());
    let v = serde_json::to_value(nav.list(Some("run/dir"), 1).unwrap()).unwrap();
    assert_eq!(v["total"], 3);
    assert_eq!(v["items"].as_array().unwrap().len(), 3);
    let v = serde_json::to_value(nav.overview(Some("run"), 1).unwrap()).unwrap();
    assert_eq!(v["page"], 1);
    assert!(v["markdown"].is_string());
}

#[test]
fn a_unit_that_was_not_converted_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let mut failed = unit("run/bad", "run", &[]);
    failed.why = Some("damaged".to_string());
    make_run(
        dir.path(),
        "run",
        RunStatus::Done,
        vec![level("run", ""), failed],
        &[],
    );
    let err = nav(dir.path()).read("run/bad", 1).unwrap_err();
    assert!(matches!(err, NavError::NotConverted { .. }));
    assert!(err.to_string().contains("damaged"));
}
