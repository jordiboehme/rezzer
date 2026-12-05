// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Overview, list and read over collections the engine wrote: what navigation says must match
//! what the run journalled, with walk losses, archives and the not-read pages.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::counting_pipeline;
use rezzer_collection::{
    ConvertOptions, ConvertSource, Nav, NavError, ProgressCell, RunReport, RunStatus, Target,
    TestHooks, convert,
};
use rezzer_limits::Limits;
use rezzer_pipeline::{Pipeline, Request};

const AT: &str = "2026-01-01T00:00:00Z";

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

fn run(p: &Pipeline, o: &ConvertOptions) -> RunReport {
    let r = convert(p, o).unwrap();
    assert_eq!(r.status, RunStatus::Done, "{:?}", r.message);
    r
}

/// A temp dir with a source folder `src` (made) and an output path `out`.
fn dirs() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let out = dir.path().join("out");
    (dir, src, out)
}

/// The value of the `Not read` row of an overview's counts table.
fn not_read_count(overview: &str) -> String {
    overview
        .lines()
        .find(|l| l.starts_with("| Not read |"))
        .unwrap_or_else(|| panic!("no Not read row: {overview}"))
        .to_string()
}

/// A source with the walk losses every real folder has: a hidden file, a hidden folder and a
/// symbolic link, next to two files that are read.
#[cfg(unix)]
fn tree_with_walk_losses(src: &Path) {
    std::fs::write(src.join("a.txt"), "alpha\n").unwrap();
    std::fs::write(src.join("b.txt"), "bravo\n").unwrap();
    std::fs::write(src.join(".DS_Store"), "finder\n").unwrap();
    std::fs::create_dir(src.join(".git")).unwrap();
    std::fs::write(src.join(".git/HEAD"), "ref\n").unwrap();
    std::os::unix::fs::symlink(src.join("a.txt"), src.join("link.txt")).unwrap();
}

/// I1: a walk-loss line (`<level>//<name>`) is a journal key, not an unsafe entry: nothing is
/// skipped, and the live overview counts it as not read, as the stored one does.
#[cfg(unix)]
#[test]
fn walk_losses_are_journal_keys_and_count_as_not_read() {
    let (_dir, src, out) = dirs();
    tree_with_walk_losses(&src);
    let (p, _) = counting_pipeline("1");
    let r = run(&p, &opts(&src, &out));
    assert_eq!(r.summary.not_read, 3, "{:?}", r.summary);

    let nav = Nav::open(&out, &Limits::default()).unwrap();
    let listed = nav.list(Some("src"), 1).unwrap();
    assert_eq!(listed.entries_skipped, 0, "{listed:?}");
    assert!(
        !listed.to_markdown().contains("skipped"),
        "{}",
        listed.to_markdown()
    );
    let stored = nav.overview(Some("src"), 1).unwrap().markdown;
    assert!(not_read_count(&stored).contains('3'), "{stored}");

    // Without the overview file the overview is counted from the journal: the same count.
    std::fs::remove_file(out.join("src/_overview.md")).unwrap();
    let live = nav.overview(Some("src"), 1).unwrap().markdown;
    assert_eq!(not_read_count(&live), not_read_count(&stored), "{live}");
}

/// I4: the not-read page the overview links (`_not-read.md` at the run root) is reachable at
/// the address `<run>/_not-read`, and a walk loss answers with its reason.
#[cfg(unix)]
#[test]
fn the_not_read_page_is_reachable_by_its_address() {
    let (_dir, src, out) = dirs();
    tree_with_walk_losses(&src);
    let (p, _) = counting_pipeline("1");
    run(&p, &opts(&src, &out));
    let nav = Nav::open(&out, &Limits::default()).unwrap();

    let page = nav.read("src/_not-read", 1).unwrap();
    assert_eq!(
        page.markdown,
        std::fs::read_to_string(out.join("src/_not-read.md")).unwrap()
    );
    assert!(page.markdown.contains("link.txt"), "{}", page.markdown);
    assert_eq!(
        nav.resolve(Some("src/_not-read")).unwrap(),
        Target::NotReadPage("src/_not-read".to_string())
    );
    // Only the pages there are.
    let err = nav.read("src/_not-read-2", 1).unwrap_err();
    assert!(matches!(err, NavError::NotFound { .. }), "{err}");
    let err = nav.read("src/_not-read-1", 1).unwrap_err();
    assert!(matches!(err, NavError::NotFound { .. }), "{err}");

    // The overview and the list name the address.
    let overview = nav.overview(Some("src"), 1).unwrap().markdown;
    assert!(overview.contains("src/_not-read"), "{overview}");
    let listed = nav.list(Some("src"), 1).unwrap();
    assert_eq!(listed.not_read.as_deref(), Some("src/_not-read"));
    assert!(
        listed.to_markdown().contains("src/_not-read"),
        "{}",
        listed.to_markdown()
    );

    // A walk loss answers with its reason and names the page.
    let err = nav.read("src/link.txt", 1).unwrap_err();
    assert!(matches!(err, NavError::NotConverted { .. }), "{err}");
    let text = err.to_string();
    assert!(
        text.contains("symbolic link") && text.contains("src/_not-read"),
        "{text}"
    );

    // While the run is not finished (or the page file is gone) the page is counted live.
    std::fs::remove_file(out.join("src/_not-read.md")).unwrap();
    let live = nav.read("src/_not-read", 1).unwrap().markdown;
    assert!(live.contains("link.txt"), "{live}");
    assert!(live.contains("src/.git"), "{live}");
    assert!(live.contains("counted from the journal"), "{live}");
}
