// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A wrong password can be corrected by running again: a unit that failed for a password
//! reason is read again when the new request has a password. The password is never stored.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use common::{RIGHT_PASSWORD, counting_pipeline, mark_encrypted, zip_stored};
use rezzer_collection::{
    ConvertOptions, ConvertSource, ProgressCell, RunReport, RunStatus, TestHooks, convert,
};
use rezzer_pipeline::{Pipeline, Request};

const WRONG_PASSWORD: &str = "pw-wrnog-731";

fn opts(src: &Path, out: &Path, password: Option<&str>) -> ConvertOptions {
    ConvertOptions {
        source: ConvertSource::Path(src.to_path_buf()),
        output: out.to_path_buf(),
        request: Request {
            generated_at: Some("2026-01-01T00:00:00Z".to_string()),
            password: password.map(str::to_string),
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

fn dirs() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let out = dir.path().join("out");
    (dir, src, out)
}

/// Every file under `root` holds neither password.
fn no_password_in(root: &Path) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let bytes = std::fs::read(&path).unwrap();
            let text = String::from_utf8_lossy(&bytes);
            for word in [WRONG_PASSWORD, RIGHT_PASSWORD] {
                assert!(!text.contains(word), "{} holds a password", path.display());
            }
        }
    }
}

#[test]
fn a_wrong_password_is_corrected_by_running_again() {
    let (_dir, src, out) = dirs();
    std::fs::write(src.join("locked.txt"), "LOCKED secret\n").unwrap();
    std::fs::write(src.join("plain.txt"), "plain\n").unwrap();
    // A file that fails for another reason is not read again for a password.
    std::fs::write(src.join("broken.txt"), "PANIC\n").unwrap();
    let (p, reads) = counting_pipeline("1");

    let first = run(&p, &opts(&src, &out, Some(WRONG_PASSWORD)));
    assert_eq!(
        (first.summary.read, first.summary.failed),
        (3, 2),
        "{:?}",
        first.summary
    );
    reads.store(0, Ordering::SeqCst);

    let second = run(&p, &opts(&src, &out, Some(RIGHT_PASSWORD)));
    assert_eq!(
        (
            second.summary.read,
            second.summary.unchanged,
            second.summary.failed
        ),
        (1, 2, 0),
        "{:?}",
        second.summary
    );
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    let text = std::fs::read_to_string(out.join("src/locked.txt.md")).unwrap();
    assert!(text.contains("LOCKED secret"), "{text}");

    // Read whole now: nothing is read again.
    reads.store(0, Ordering::SeqCst);
    let third = run(&p, &opts(&src, &out, Some(RIGHT_PASSWORD)));
    assert_eq!(third.summary.unchanged, 3, "{:?}", third.summary);
    assert_eq!(reads.load(Ordering::SeqCst), 0);
    no_password_in(&out);
}

/// A member of an archive that did not change is not carried with the archive while it failed
/// for a password reason and the request has a password: the archive is opened again.
#[test]
fn a_member_that_failed_for_a_password_is_read_again() {
    let (_dir, src, out) = dirs();
    std::fs::write(
        src.join("a.zip"),
        zip_stored(&[("locked.txt", b"LOCKED member\n"), ("open.txt", b"open\n")]),
    )
    .unwrap();
    let (p, reads) = counting_pipeline("1");
    let first = run(&p, &opts(&src, &out, Some(WRONG_PASSWORD)));
    assert_eq!(first.summary.failed, 1, "{:?}", first.summary);
    reads.store(0, Ordering::SeqCst);
    let second = run(&p, &opts(&src, &out, Some(RIGHT_PASSWORD)));
    assert_eq!(
        (second.summary.read, second.summary.failed),
        (1, 0),
        "{:?}",
        second.summary
    );
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    no_password_in(&out);
}

/// ZIP member passwords are not supported: with a password given, the reason says so instead
/// of "no password given".
#[test]
fn an_encrypted_member_with_a_password_says_member_passwords_are_not_supported() {
    let (_dir, src, out) = dirs();
    let mut bytes = zip_stored(&[("secret.txt", b"classified"), ("open.txt", b"public")]);
    mark_encrypted(&mut bytes, b"secret.txt");
    std::fs::write(src.join("e.zip"), bytes).unwrap();
    let (p, _) = counting_pipeline("1");
    let r = run(&p, &opts(&src, &out, Some(RIGHT_PASSWORD)));
    let journal = std::fs::read_to_string(r.run_dir.join(".rezzer").join("journal.jsonl")).unwrap();
    let line = journal
        .lines()
        .find(|l| l.contains("secret.txt"))
        .unwrap_or_else(|| panic!("{journal}"));
    assert!(
        line.contains("ZIP member passwords are not supported"),
        "{line}"
    );
    assert!(!line.contains("no password given"), "{line}");
}
