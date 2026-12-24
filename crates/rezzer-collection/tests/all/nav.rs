// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Overview, list and read over a converted collection, from hand-made journals.

use std::collections::BTreeMap;
use std::path::Path;

use rezzer_collection::{
    Entry, JournalKind, MailLine, Nav, NavError, Output, RunFile, RunStatus, SourceKind, Target,
    rewrite,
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

fn unit(address: &str, parent: &str, paths: &[&str]) -> Entry {
    let mut e = entry(JournalKind::Unit, address, parent);
    e.size = 10;
    e.outputs = paths
        .iter()
        .map(|p| Output {
            path: (*p).to_string(),
            sha256: "0".repeat(64),
            size: None,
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
        journal_lines: None,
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
    // The unit's file lives in the shared mail/ folder and reads.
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
        "run/a\0b",
    ] {
        assert!(
            matches!(nav.read(bad, 1), Err(NavError::BadAddress { .. })),
            "read {bad:?}"
        );
        assert!(
            matches!(nav.list(Some(bad), 1), Err(NavError::BadAddress { .. })),
            "list {bad:?}"
        );
        assert!(
            matches!(nav.overview(Some(bad), 1), Err(NavError::BadAddress { .. })),
            "overview {bad:?}"
        );
        assert!(
            matches!(nav.resolve(Some(bad)), Err(NavError::BadAddress { .. })),
            "resolve {bad:?}"
        );
    }
    let text = nav.read("run/a\0b", 1).unwrap_err().to_string();
    assert!(text.contains("not valid") && text.contains("NUL"), "{text}");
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
    // Only a not-read line may have a walk-loss key, and only under its own parent.
    let unit_key = unit("run//u", "run", &["run/u.md"]);
    let mut wrong_level = entry(JournalKind::NotRead, "other//x", "run");
    wrong_level.why = Some("hidden".to_string());
    let mut loss = entry(JournalKind::NotRead, "run//../x", "run");
    loss.why = Some("name not valid, not read".to_string());
    make_run(
        dir.path(),
        "run",
        RunStatus::Done,
        vec![
            level("run", ""),
            unit("run/ok", "run", &["run/ok.md"]),
            evil,
            evil_parent,
            unit_key,
            wrong_level,
            loss,
        ],
        &[],
    );
    let nav = nav(dir.path());
    let p = nav.list(Some("run"), 1).unwrap();
    assert_eq!(p.total, 1);
    assert_eq!(p.entries_skipped, 4);
    assert!(p.to_markdown().contains("4 journal entries were skipped"));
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
    // Reading stops at the bound: no scan of the rest, so no count of it.
    assert_eq!(nav.entries_read(), 50);
    assert!(p.journal_cut);
    assert!(
        p.to_markdown()
            .contains("The journal has more entries than the limit; they were not read.")
    );
    // At the bound exactly, nothing is cut.
    let limits = Limits {
        max_container_entries: 247,
        ..Limits::default()
    };
    let nav = Nav::open(dir.path(), &limits).unwrap();
    assert!(!nav.list(Some("run"), 1).unwrap().journal_cut);
    assert_eq!(nav.entries_read(), 247);
}

/// A journal cut at the bound is said by read and overview too, not only by list: an address
/// past the cut is not "nothing", and a counted overview may be short.
#[test]
fn a_cut_journal_is_said_by_read_and_overview_too() {
    let dir = tempfile::tempdir().unwrap();
    many(dir.path(), 245, 8);
    let limits = Limits {
        max_container_entries: 50,
        ..Limits::default()
    };
    let nav = Nav::open(dir.path(), &limits).unwrap();
    let err = nav.read("run/dir/0200nnnn", 1).unwrap_err();
    assert!(matches!(err, NavError::JournalCut { .. }), "{err}");
    let text = err.to_string();
    assert!(
        text.contains("run/dir/0200nnnn") && text.contains("they were not read"),
        "{text}"
    );
    let err = nav.overview(Some("run/dir/0200nnnn"), 1).unwrap_err();
    assert!(matches!(err, NavError::JournalCut { .. }), "{err}");
    // A done run without its overview file is counted from the cut journal: said.
    let counted = nav.overview(Some("run/dir"), 1).unwrap();
    assert!(counted.journal_cut);
    // Read whole, nothing is cut.
    let all = Nav::open(dir.path(), &Limits::default()).unwrap();
    assert!(!all.overview(Some("run/dir"), 1).unwrap().journal_cut);
    assert!(matches!(
        all.read("run/dir/0200nnnn", 1).unwrap_err(),
        NavError::Unreadable { .. }
    ));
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

const AT: &str = "2026-03-04T05:06:07Z";

fn nested(status: RunStatus, files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    make_run(
        dir.path(),
        "run",
        status,
        vec![
            level("run", ""),
            level("run/sub", "run"),
            unit("run/sub/a", "run/sub", &["run/sub/a.md"]),
            unit("run/sub/b", "run/sub", &["run/sub/b.md"]),
            unit("run/c", "run", &["run/c.md"]),
        ],
        files,
    );
    dir
}

fn nav_at(out: &Path) -> Nav {
    Nav::open_at(out, &Limits::default(), Some(AT.to_string())).unwrap()
}

#[test]
fn a_done_run_without_its_overview_file_is_counted_as_finished() {
    let dir = nested(RunStatus::Done, &[]);
    let md = nav_at(dir.path())
        .overview(Some("run/sub"), 1)
        .unwrap()
        .markdown;
    assert!(!md.contains(LABEL_NOT_FINISHED), "{md}");
    assert!(md.contains("units: 2"), "{md}");
    assert!(
        md.contains("overview file of this level is missing or was refused"),
        "{md}"
    );
    assert!(md.contains(AT), "{md}");
}

#[cfg(unix)]
#[test]
fn a_done_run_with_a_planted_overview_link_is_counted_and_shows_no_secret() {
    let dir = nested(RunStatus::Done, &[]);
    let secret = dir.path().join("secret.md");
    std::fs::write(&secret, "SECRET\n").unwrap();
    std::os::unix::fs::symlink(&secret, dir.path().join("run/_overview.md")).unwrap();
    let md = nav_at(dir.path())
        .overview(Some("run"), 1)
        .unwrap()
        .markdown;
    assert!(!md.contains("SECRET"), "{md}");
    assert!(!md.contains(LABEL_NOT_FINISHED), "{md}");
    assert!(md.contains("missing or was refused"), "{md}");
}

#[test]
fn a_live_overview_is_stamped_with_the_given_time_and_still_not_finished() {
    let dir = nested(RunStatus::Stopped, &[]);
    let md = nav_at(dir.path())
        .overview(Some("run"), 1)
        .unwrap()
        .markdown;
    assert!(md.contains(AT), "{md}");
    assert!(md.contains(LABEL_NOT_FINISHED));
    assert!(!md.contains("missing or was refused"));
}

#[test]
fn an_output_may_be_read_only_inside_its_own_run_and_never_in_the_state_folder() {
    let dir = tempfile::tempdir().unwrap();
    make_run(
        dir.path(),
        "a",
        RunStatus::Done,
        vec![
            level("a", ""),
            unit("a/x", "a", &["b/y.md"]),
            unit("a/z", "a", &["a/.rezzer/note.md"]),
            unit("a/ok", "a", &["a/ok.md"]),
        ],
        &[("a/ok.md", "fine\n"), ("a/.rezzer/note.md", "STATE\n")],
    );
    make_run(
        dir.path(),
        "b",
        RunStatus::Done,
        vec![level("b", "")],
        &[("b/y.md", "PRIVATE OF B\n")],
    );
    let nav = nav(dir.path());
    for address in ["a/x", "a/z"] {
        let err = nav.read(address, 1).unwrap_err();
        assert!(
            matches!(err, NavError::Unreadable { .. }),
            "{address}: {err}"
        );
        let text = err.to_string();
        assert!(
            !text.contains("PRIVATE") && !text.contains("STATE\n"),
            "{text}"
        );
    }
    assert_eq!(nav.read("a/ok", 1).unwrap().markdown, "fine\n");
}

#[test]
fn an_overview_of_a_nested_level_reads_the_journal_once() {
    for status in [RunStatus::Running, RunStatus::Done] {
        let dir = nested(status, &[]);
        let nav = nav_at(dir.path());
        nav.overview(Some("run/sub"), 1).unwrap();
        assert_eq!(nav.entries_read(), 5, "{status:?}");
    }
    let dir = nested(RunStatus::Running, &[]);
    let nav = nav_at(dir.path());
    nav.overview(Some("run"), 1).unwrap();
    assert_eq!(nav.entries_read(), 5);
}

#[test]
fn a_journal_line_over_the_line_bound_is_said_not_silently_dropped() {
    let dir = nested(RunStatus::Done, &[]);
    let journal = dir.path().join("run/.rezzer/journal.jsonl");
    let mut bytes = std::fs::read(&journal).unwrap();
    bytes.extend(vec![b'x'; 5 * 1024 * 1024]);
    bytes.push(b'\n');
    std::fs::write(&journal, bytes).unwrap();
    let nav = nav(dir.path());
    let p = nav.list(Some("run"), 1).unwrap();
    assert!(p.journal_cut);
    assert_eq!(p.total, 2);
    assert_eq!(nav.entries_read(), 5);
}

#[test]
fn the_page_error_of_the_run_list_is_named_and_counts_one_page() {
    let dir = tempfile::tempdir().unwrap();
    make_run(dir.path(), "a", RunStatus::Done, vec![level("a", "")], &[]);
    make_run(dir.path(), "b", RunStatus::Done, vec![level("b", "")], &[]);
    let text = nav(dir.path()).list(None, 2).unwrap_err().to_string();
    assert!(text.contains("the list of runs has 1 page;"), "{text}");
    assert!(!text.contains("\"\""), "{text}");
}

#[cfg(unix)]
#[test]
fn a_run_behind_a_link_is_listed_as_refused() {
    let dir = tempfile::tempdir().unwrap();
    let real = tempfile::tempdir().unwrap();
    make_run(real.path(), "r", RunStatus::Done, vec![level("r", "")], &[]);
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    std::os::unix::fs::symlink(real.path().join("r"), out.join("linked")).unwrap();
    let nav = nav(&out);
    assert_eq!(nav.runs(), ["linked"]);
    let err = nav.list(Some("linked"), 1).unwrap_err();
    assert!(matches!(err, NavError::Link { .. }), "{err}");
    assert!(err.to_string().contains("is a link"), "{err}");
    // A run folder whose state folder is a link is refused the same way.
    let out2 = dir.path().join("out2");
    make_run(&out2, "q", RunStatus::Done, vec![level("q", "")], &[]);
    std::fs::rename(out2.join("q/.rezzer"), dir.path().join("moved")).unwrap();
    std::os::unix::fs::symlink(dir.path().join("moved"), out2.join("q/.rezzer")).unwrap();
    let nav = Nav::open(&out2, &Limits::default()).unwrap();
    assert!(
        nav.list(Some("q"), 1)
            .unwrap_err()
            .to_string()
            .contains("link")
    );
}

#[test]
fn shared_mail_and_attachment_documents_read_but_no_other_outside_path() {
    let dir = tempfile::tempdir().unwrap();
    make_run(
        dir.path(),
        "a",
        RunStatus::Done,
        vec![
            level("a", ""),
            unit("a/m", "a", &["mail/k1.md"]),
            unit("a/t", "a", &["attachment/h1.md"]),
            unit("a/o", "a", &["b/y.md"]),
            unit("a/s", "a", &["a/.rezzer/note.md"]),
            unit("a/n", "a", &["mailbox/k.md"]),
        ],
        &[
            ("mail/k1.md", "mail\n"),
            ("attachment/h1.md", "attached\n"),
            ("mailbox/k.md", "NOT SHARED\n"),
            ("a/.rezzer/note.md", "STATE\n"),
        ],
    );
    make_run(
        dir.path(),
        "b",
        RunStatus::Done,
        vec![level("b", "")],
        &[("b/y.md", "PRIVATE OF B\n")],
    );
    let nav = nav(dir.path());
    assert_eq!(nav.read("a/m", 1).unwrap().markdown, "mail\n");
    assert_eq!(nav.read("a/t", 1).unwrap().markdown, "attached\n");
    for address in ["a/o", "a/s", "a/n"] {
        let err = nav.read(address, 1).unwrap_err();
        assert!(
            matches!(err, NavError::Unreadable { .. }),
            "{address}: {err}"
        );
        assert!(!err.to_string().contains("PRIVATE"));
    }
}

#[cfg(unix)]
#[test]
fn a_shared_folder_that_is_a_link_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    let secret = dir.path().join("secret");
    std::fs::create_dir_all(&secret).unwrap();
    std::fs::write(secret.join("k1.md"), "SECRET\n").unwrap();
    std::fs::write(secret.join("h1.md"), "SECRET\n").unwrap();
    std::fs::create_dir_all(&out).unwrap();
    make_run(
        &out,
        "a",
        RunStatus::Done,
        vec![
            level("a", ""),
            unit("a/m", "a", &["mail/k1.md"]),
            unit("a/t", "a", &["attachment/h1.md"]),
        ],
        &[],
    );
    std::os::unix::fs::symlink(&secret, out.join("mail")).unwrap();
    std::os::unix::fs::symlink(&secret, out.join("attachment")).unwrap();
    let nav = nav(&out);
    for address in ["a/m", "a/t"] {
        let err = nav.read(address, 1).unwrap_err();
        assert!(
            matches!(err, NavError::Unreadable { .. }),
            "{address}: {err}"
        );
        assert!(!err.to_string().contains("SECRET"));
    }
}

/// Whether the file system ignores letter case (the default on macOS and Windows).
fn ignores_case(dir: &Path) -> bool {
    let probe = dir.join("case-probe-x");
    std::fs::write(&probe, "x").unwrap();
    let same = dir.join("CASE-PROBE-X").exists();
    std::fs::remove_file(&probe).unwrap();
    same
}

#[test]
fn letter_case_does_not_open_a_state_folder_or_another_runs_folder() {
    let dir = tempfile::tempdir().unwrap();
    if !ignores_case(dir.path()) {
        eprintln!("skipped: this file system keeps letter case apart");
        return;
    }
    make_run(
        dir.path(),
        "a",
        RunStatus::Done,
        vec![
            level("a", ""),
            unit("a/s1", "a", &["a/.REZZER/removed/old.md"]),
            unit("a/s2", "a", &["mail/.REZZER/x.md"]),
            unit("a/s3", "a", &["mail/z.md"]),
        ],
        &[
            ("a/.rezzer/removed/old.md", "REMOVED OLD\n"),
            ("mail/.rezzer/x.md", "MAIL STATE\n"),
        ],
    );
    make_run(
        dir.path(),
        "Mail",
        RunStatus::Done,
        vec![level("Mail", "")],
        &[("Mail/z.md", "INSIDE RUN Mail\n")],
    );
    let nav = nav(dir.path());
    for address in ["a/s1", "a/s2", "a/s3"] {
        let err = nav.read(address, 1).unwrap_err();
        assert!(
            matches!(err, NavError::Unreadable { .. }),
            "{address}: {err}"
        );
        let text = err.to_string();
        assert!(
            !text.contains("REMOVED") && !text.contains("MAIL STATE") && !text.contains("INSIDE"),
            "{text}"
        );
    }
}

#[test]
fn a_run_named_mail_in_any_case_is_not_the_shared_tree() {
    for name in ["mail", "attachment", "Mail", "ATTACHMENT"] {
        let dir = tempfile::tempdir().unwrap();
        let shared = name.to_lowercase();
        make_run(
            dir.path(),
            "a",
            RunStatus::Done,
            vec![
                level("a", ""),
                unit("a/u", "a", &[&format!("{shared}/z.md")]),
            ],
            &[],
        );
        make_run(
            dir.path(),
            name,
            RunStatus::Done,
            vec![level(name, "")],
            &[(&format!("{name}/z.md"), "OTHER RUN\n")],
        );
        let err = nav(dir.path()).read("a/u", 1).unwrap_err();
        assert!(matches!(err, NavError::Unreadable { .. }), "{name}: {err}");
        assert!(!err.to_string().contains("OTHER RUN"));
    }
}

#[test]
fn a_journal_line_over_the_bound_stops_the_read_there() {
    use rezzer_collection::load_bounded;
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let state = root.sub(".rezzer", true).unwrap();
    let good = serde_json::to_vec(&level("run", "")).unwrap();
    let mut bytes = good.clone();
    bytes.push(b'\n');
    // A long line without a newline, then more lines that must not be read.
    bytes.extend(vec![b'x'; 3 * 1024 * 1024]);
    bytes.push(b'\n');
    bytes.extend_from_slice(&good);
    bytes.push(b'\n');
    std::fs::write(dir.path().join(".rezzer/journal.jsonl"), &bytes).unwrap();
    let bound = 4096;
    let b = load_bounded(&state, u64::MAX, bound).unwrap();
    assert_eq!((b.lines_read, b.lines_too_long, b.cut), (1, 1, true));
    assert!(
        b.bytes_read <= (good.len() + 1 + bound + 1) as u64,
        "{}",
        b.bytes_read
    );
}

#[cfg(unix)]
#[test]
fn a_run_folder_that_is_a_link_says_so_without_the_convert_advice() {
    let dir = tempfile::tempdir().unwrap();
    let real = tempfile::tempdir().unwrap();
    make_run(real.path(), "r", RunStatus::Done, vec![level("r", "")], &[]);
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    std::os::unix::fs::symlink(real.path().join("r"), out.join("linked")).unwrap();
    let text = nav(&out).list(Some("linked"), 1).unwrap_err().to_string();
    assert!(text.contains("is a link"), "{text}");
    assert!(!text.contains("convert the source again"), "{text}");
}

#[test]
fn a_run_folder_made_after_open_is_still_not_the_shared_tree() {
    let dir = tempfile::tempdir().unwrap();
    if !ignores_case(dir.path()) {
        eprintln!("skipped: this file system keeps letter case apart");
        return;
    }
    make_run(
        dir.path(),
        "a",
        RunStatus::Done,
        vec![level("a", ""), unit("a/s3", "a", &["mail/z.md"])],
        &[],
    );
    let nav = nav(dir.path());
    // A run made while the Nav is open, with a name that only differs in letter case.
    make_run(
        dir.path(),
        "Mail",
        RunStatus::Done,
        vec![level("Mail", "")],
        &[("Mail/z.md", "INSIDE RUN Mail\n")],
    );
    let err = nav.read("a/s3", 1).unwrap_err();
    assert!(matches!(err, NavError::Unreadable { .. }), "{err}");
    assert!(!err.to_string().contains("INSIDE"), "{err}");
}

/// A mail line of `key` in `parent`, dated `utc` (seconds), with its document when `own`.
fn mail_unit(address: &str, parent: &str, key: &str, utc: Option<i64>, own: bool) -> Entry {
    let doc = format!("mail/{key}.md");
    let paths: Vec<&str> = if own { vec![doc.as_str()] } else { Vec::new() };
    let mut e = unit(address, parent, &paths);
    e.mail = Some(MailLine {
        key: key.to_string(),
        utc_seconds: utc,
        ..MailLine::default()
    });
    e
}

/// A copy of a mail that was not read (no outputs, `same_as` the read copy) lists in its own
/// mailbox and reads the read copy's document.
#[test]
fn copy_line_reads_through_same_as() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path();
    let mut copy = mail_unit("a/Sent/m1", "a/Sent", "k1", None, false);
    copy.mail.as_mut().unwrap().same_as = Some("a/Inbox/m1".to_string());
    let mut lost = mail_unit("a/Sent/m2", "a/Sent", "k2", None, false);
    lost.mail.as_mut().unwrap().same_as = Some("a/Inbox/gone".to_string());
    let mut chain = mail_unit("a/Sent/m3", "a/Sent", "k1", None, false);
    chain.mail.as_mut().unwrap().same_as = Some("a/Sent/m1".to_string());
    make_run(
        out,
        "a",
        RunStatus::Done,
        vec![
            level("a", ""),
            level("a/Inbox", "a"),
            level("a/Sent", "a"),
            mail_unit("a/Inbox/m1", "a/Inbox", "k1", None, true),
            copy,
            lost,
            chain,
        ],
        &[("mail/k1.md", "# The mail\n")],
    );
    let nav = nav(out);
    let sent = nav.list(Some("a/Sent"), 1).unwrap();
    let listed: Vec<(&str, &str)> = sent
        .items
        .iter()
        .map(|i| (i.address.as_str(), i.kind.as_str()))
        .collect();
    assert_eq!(
        listed,
        [
            ("a/Sent/m1", "unit"),
            ("a/Sent/m2", "unit"),
            ("a/Sent/m3", "unit")
        ]
    );
    assert_eq!(
        nav.resolve(Some("a/Sent/m1")).unwrap(),
        Target::Unit("a/Sent/m1".into())
    );
    assert_eq!(nav.read("a/Sent/m1", 1).unwrap().markdown, "# The mail\n");
    assert_eq!(nav.read("a/Inbox/m1", 1).unwrap().markdown, "# The mail\n");
    // A copy whose read copy is not in the journal says so; a copy of a copy is not followed.
    for address in ["a/Sent/m2", "a/Sent/m3"] {
        let err = nav.read(address, 1).unwrap_err();
        assert!(
            matches!(err, NavError::Unreadable { .. }),
            "{address}: {err}"
        );
        assert!(err.to_string().contains("same_as"), "{address}: {err}");
    }
}

/// The mails of a mailbox list by their instant (dates with other offsets compare as
/// instants), a mail without a date last; levels and other files keep address order before
/// them. The order holds across pages.
#[test]
fn mailbox_list_is_in_date_order() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path();
    // 2024-01-01T10:00:00+02:00 is 08:00 UTC, 09:00:00+00:00 is 09:00 UTC and
    // 07:30:00-01:00 is 08:30 UTC.
    let eight = 1_704_096_000;
    let mut list = vec![
        level("a", ""),
        level("a/box", "a"),
        level("a/box/zsub", "a/box"),
        unit("a/box/notes.txt", "a/box", &["a/box/notes.txt.md"]),
        mail_unit("a/box/m-a", "a/box", "ka", Some(eight + 3600), true),
        mail_unit("a/box/m-b", "a/box", "kb", Some(eight + 1800), true),
        mail_unit("a/box/m-c", "a/box", "kc", None, true),
        mail_unit("a/box/m-d", "a/box", "kd", Some(eight), true),
        mail_unit("a/box/m-e", "a/box", "ke", Some(eight), true),
    ];
    // Enough dated mails after them for a second page.
    for i in 0..100 {
        list.push(mail_unit(
            &format!("a/box/n{i:03}"),
            "a/box",
            &format!("n{i}"),
            Some(eight + 7200 + i64::from(i)),
            true,
        ));
    }
    make_run(out, "a", RunStatus::Done, list, &[]);
    let nav = nav(out);
    let p1 = nav.list(Some("a/box"), 1).unwrap();
    assert_eq!((p1.total, p1.pages), (107, 2));
    let first: Vec<&str> = p1
        .items
        .iter()
        .take(7)
        .map(|i| i.address.as_str())
        .collect();
    assert_eq!(
        first,
        [
            "a/box/notes.txt",
            "a/box/zsub",
            "a/box/m-d",
            "a/box/m-e",
            "a/box/m-b",
            "a/box/m-a",
            "a/box/n000",
        ]
    );
    let p2 = nav.list(Some("a/box"), 2).unwrap();
    let rest: Vec<&str> = p2.items.iter().map(|i| i.address.as_str()).collect();
    assert_eq!(p1.items[99].address, "a/box/n093");
    assert_eq!(
        rest,
        [
            "a/box/n094",
            "a/box/n095",
            "a/box/n096",
            "a/box/n097",
            "a/box/n098",
            "a/box/n099",
            "a/box/m-c",
        ]
    );
}

/// The overview of a mailbox shows its children in the order of `list`: its contents are the
/// start of list page 1, with each mail's own date (a copy shows its read copy's), so its
/// "and N more" goes on where the overview stops.
#[test]
fn mailbox_overview_contents_are_list_page_one() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path();
    let eight = 1_704_096_000;
    let date = |utc: i64| format!("t{utc}");
    let dated = |address: &str, parent: &str, key: &str, utc: i64| {
        let mut e = mail_unit(address, parent, key, Some(utc), true);
        e.mail.as_mut().unwrap().date = Some(date(utc));
        e
    };
    let mut list = vec![
        level("a", ""),
        level("a/box", "a"),
        level("a/box/zsub", "a/box"),
        level("a/other", "a"),
        unit("a/box/notes.txt", "a/box", &["a/box/notes.txt.md"]),
        mail_unit("a/box/m-none", "a/box", "kn", None, true),
    ];
    // Dates that run against the address order, more mails than the overview shows.
    for i in 0..70 {
        list.push(dated(
            &format!("a/box/m{i:03}"),
            "a/box",
            &format!("k{i}"),
            eight + 3600 * (70 - i64::from(i)),
        ));
    }
    // Copies read in another mailbox sort by their read copy's date.
    for i in 0..3 {
        let read = format!("a/other/r{i}");
        list.push(dated(
            &read,
            "a/other",
            &format!("c{i}"),
            eight + 1800 * i64::from(i),
        ));
        let mut copy = mail_unit(
            &format!("a/box/c{i}"),
            "a/box",
            &format!("c{i}"),
            None,
            false,
        );
        copy.mail.as_mut().unwrap().same_as = Some(read);
        list.push(copy);
    }
    let entries = map(list.clone());
    make_run(out, "a", RunStatus::Done, list, &[]);
    let page = nav(out).list(Some("a/box"), 1).unwrap();
    let counted =
        rezzer_collection::overview::facts(&entries, "a/box", rezzer_render::OVERVIEW_ITEMS);
    let shown: Vec<(String, Option<String>)> = counted
        .children
        .iter()
        .map(|c| (c.name.clone(), c.date.clone()))
        .collect();
    let listed: Vec<(String, Option<String>)> = page
        .items
        .iter()
        .take(shown.len())
        .map(|i| (i.name.clone(), i.date.clone()))
        .collect();
    assert_eq!(shown.len(), rezzer_render::OVERVIEW_ITEMS);
    assert_eq!(shown, listed);
    assert_eq!(shown[0].0, "notes.txt");
    assert_eq!(shown[1].0, "zsub");
    assert_eq!(shown[2], ("c0".to_string(), Some(date(eight))));
    assert_eq!(shown[5], ("m069".to_string(), Some(date(eight + 3600))));
    // Every mail shown has its date.
    assert!(shown[2..].iter().all(|(_, d)| d.is_some()), "{shown:?}");
}

/// Navigation over the thread overviews of a real mail run (built with the `mail` feature).
#[cfg(feature = "mail")]
mod threads {
    use std::path::Path;
    use std::sync::Arc;

    use rezzer_collection::{
        ConvertOptions, ConvertSource, Nav, NavError, ProgressCell, RunReport, TestHooks, convert,
    };
    use rezzer_limits::Limits;
    use rezzer_model::Registry;
    use rezzer_pipeline::{Config, Pipeline, Request};

    const THREADS: usize = 8;

    /// An mbox of `THREADS` mails, none a reply: every mail is a thread of its own.
    fn mbox(src: &Path) {
        std::fs::create_dir_all(src).unwrap();
        let mut text = String::new();
        for i in 0..THREADS {
            text.push_str(&format!(
                "From anne@example.org Mon Jan  1 10:00:00 2024\n\
                 From: Anne <anne@example.org>\n\
                 To: bert@example.org\n\
                 Subject: Topic {i}\n\
                 Date: Mon, 1 Jan 2024 10:0{i}:00 +0000\n\
                 Message-ID: <topic-{i}@example.org>\n\
                 Content-Type: text/plain; charset=utf-8\n\n\
                 Body {i}.\n\n"
            ));
        }
        std::fs::write(src.join("Archive"), text).unwrap();
    }

    fn opts(src: &Path, out: &Path) -> ConvertOptions {
        ConvertOptions {
            source: ConvertSource::Path(src.to_path_buf()),
            output: out.to_path_buf(),
            request: Request {
                generated_at: Some("2026-12-07T10:00:00Z".to_string()),
                ..Request::default()
            },
            workers: 1,
            include_hidden: false,
            progress: Arc::new(ProgressCell::new()),
            hooks: TestHooks::default(),
        }
    }

    fn pipeline() -> Pipeline {
        let mut registry = Registry::new();
        registry.register(Box::new(rezzer_read_text::TextReader));
        registry.register(Box::new(rezzer_read_mail::MailReader));
        Pipeline::new(
            Config {
                cache: false,
                ..Config::default()
            },
            registry,
        )
    }

    /// The thread pages a list of `<run>/_threads` gives, with a navigation that reads no
    /// more journal lines than the run file allows (a floor of one line).
    fn listed(out: &Path) -> Vec<String> {
        let limits = Limits {
            max_container_entries: 1,
            ..Limits::default()
        };
        let nav = Nav::open(out, &limits).unwrap();
        let page = nav.list(Some("src/_threads"), 1).unwrap();
        assert!(!page.journal_cut, "{page:?}");
        assert_eq!(page.entries_skipped, 0, "{page:?}");
        let items: Vec<String> = page.items.iter().map(|i| i.address.clone()).collect();
        // A read checks the run folders of the output root against the entry limit too.
        let nav = Nav::open(out, &Limits::default()).unwrap();
        for item in &page.items {
            assert_eq!(item.kind, "thread", "{item:?}");
            let md = nav.read(&item.address, 1).unwrap().markdown;
            assert!(md.contains("flowchart BT"), "{md}");
        }
        // The folder of thread pages is no level and no file.
        assert!(matches!(
            nav.overview(Some("src/_threads"), 1),
            Err(NavError::WrongKind { .. })
        ));
        assert!(matches!(
            nav.read("src/_threads", 1),
            Err(NavError::WrongKind { .. })
        ));
        items
    }

    #[test]
    fn nav_lists_every_thread_page_after_a_run() {
        // A crash right before the compaction: the journal holds every line the run appended,
        // the thread page lines too, and its run file must allow all of them.
        let dir = tempfile::tempdir().unwrap();
        let (src, out) = (dir.path().join("src"), dir.path().join("out"));
        mbox(&src);
        let p = pipeline();
        let mut o = opts(&src, &out);
        o.hooks.events = Some(Arc::new(|e: &str| {
            if e == "compact" {
                panic!("crash");
            }
        }));
        let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| convert(&p, &o)));
        assert!(crashed.is_err());
        let items = listed(&out);
        assert_eq!(items.len(), THREADS, "{items:?}");
        assert!(items.iter().all(|a| a.starts_with("src/_threads/")));

        // After a run that ends: the same pages.
        let r: RunReport = convert(&p, &opts(&src, &out)).unwrap();
        assert_eq!(r.message, None);
        assert_eq!(listed(&out), items);
    }
}
