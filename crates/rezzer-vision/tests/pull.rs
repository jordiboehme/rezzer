// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `pull` against the fake server on 127.0.0.1. No test connects to the internet.

mod common;

use std::path::Path;
use std::time::Duration;

use common::{FakeServer, Mode};
use pagevision::model::{ALL_FILES, HubFile};
use rezzer_vision::{
    InstallState, MARKER, PULL_TRIES, PullTimeouts, install_state, pull, pull_with,
};
use sha2::{Digest, Sha256};

/// The four model files under their local names, with small contents and their own sizes and
/// SHA-256 sums. The marker check uses the local names only.
fn tiny_hub_files(len: usize) -> (Vec<HubFile>, Vec<(String, Vec<u8>)>) {
    let mut files = Vec::new();
    let mut served = Vec::new();
    for (i, f) in ALL_FILES.iter().enumerate() {
        let body: Vec<u8> = (0..len + i).map(|b| (b * 7 + i) as u8).collect();
        let hex: String = Sha256::digest(&body)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let sha: &'static str = Box::leak(hex.into_boxed_str());
        files.push(HubFile {
            size: body.len() as u64,
            sha256: sha,
            ..*f
        });
        served.push((f.local.to_string(), body));
    }
    (files, served)
}

fn run(dir: &Path, files: &[HubFile], server: &FakeServer) -> Result<String, String> {
    let port = server.port;
    let url = move |f: &HubFile| format!("http://127.0.0.1:{port}/{}", f.local);
    let mut out = Vec::new();
    let result = pull(dir, files, &url, &mut out);
    let text = String::from_utf8(out).unwrap();
    result.map(|()| text).map_err(|e| e.to_string())
}

fn part(dir: &Path, f: &HubFile) -> std::path::PathBuf {
    dir.join(format!("{}.part", f.local))
}

#[test]
fn pull_writes_files_and_marker() {
    let (files, served) = tiny_hub_files(64);
    let server = FakeServer::start(served.clone(), Mode::Normal);
    let dir = tempfile::tempdir().unwrap();
    let models = dir.path().join("models");
    let text = run(&models, &files, &server).unwrap();
    assert_eq!(install_state(&models), InstallState::Verified);
    for (f, (_, body)) in files.iter().zip(&served) {
        assert_eq!(std::fs::read(models.join(f.local)).unwrap(), *body);
        assert!(!part(&models, f).exists(), "{} left a .part", f.local);
        assert!(text.contains(f.local), "{text}");
    }
    // The licence list comes first.
    assert!(text.contains("Apache-2.0"), "{text}");
    assert!(text.starts_with(files[0].local), "{text}");
    // One request per file, none with a Range.
    assert_eq!(server.seen().len(), files.len());
    assert!(server.seen().iter().all(|s| s.range.is_none()));
}

#[test]
fn a_sha_mismatch_keeps_no_file() {
    let (files, served) = tiny_hub_files(64);
    let server = FakeServer::start(served, Mode::Corrupt);
    let dir = tempfile::tempdir().unwrap();
    let err = run(dir.path(), &files, &server).unwrap_err();
    assert!(err.contains(files[0].local), "{err}");
    assert!(err.contains("SHA-256"), "{err}");
    assert!(!dir.path().join(files[0].local).exists());
    assert!(!part(dir.path(), &files[0]).exists());
    assert!(!dir.path().join(MARKER).exists());
    assert_eq!(install_state(dir.path()), InstallState::Missing);
}

#[test]
fn an_interrupted_download_resumes_with_range() {
    let (files, served) = tiny_hub_files(64);
    let half = 32;
    let server = FakeServer::start(served, Mode::DropOnceAfter(half));
    let dir = tempfile::tempdir().unwrap();
    run(dir.path(), &files, &server).unwrap();
    let first = server.seen_for(files[0].local);
    assert_eq!(first.len(), 2, "{first:?}");
    assert_eq!(first[0].range, None);
    assert_eq!(first[1].range, Some(format!("bytes={half}-")));
    assert_eq!(install_state(dir.path()), InstallState::Verified);
}

#[test]
fn a_server_that_keeps_failing_stops_after_the_tries() {
    let (files, served) = tiny_hub_files(64);
    let server = FakeServer::start(served, Mode::DropAlways);
    let dir = tempfile::tempdir().unwrap();
    let err = run(dir.path(), &files, &server).unwrap_err();
    assert!(err.contains(files[0].local), "{err}");
    assert_eq!(server.seen_for(files[0].local).len(), PULL_TRIES as usize);
    // Nothing after the first file was asked for.
    assert_eq!(server.seen().len(), PULL_TRIES as usize);
    // The bytes so far stay for a later resume.
    let kept = std::fs::metadata(part(dir.path(), &files[0]))
        .unwrap()
        .len();
    assert!(kept > 0 && kept < files[0].size, "{kept}");
    assert!(!dir.path().join(files[0].local).exists());
    assert!(!dir.path().join(MARKER).exists());
}

#[test]
fn pull_tries_constant_moves_both_ways() {
    let (files, served) = tiny_hub_files(64);
    // One drop fewer than the tries: the last try succeeds.
    let server = FakeServer::start(served.clone(), Mode::DropFirst(PULL_TRIES as usize - 1));
    let dir = tempfile::tempdir().unwrap();
    run(dir.path(), &files, &server).unwrap();
    assert_eq!(install_state(dir.path()), InstallState::Verified);
    // As many drops as tries: the file fails.
    let server = FakeServer::start(served, Mode::DropFirst(PULL_TRIES as usize));
    let dir = tempfile::tempdir().unwrap();
    assert!(run(dir.path(), &files, &server).is_err());
    assert_eq!(server.seen().len(), PULL_TRIES as usize);
}

#[test]
fn a_part_from_an_earlier_run_is_resumed() {
    let (files, served) = tiny_hub_files(64);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(part(dir.path(), &files[0]), &served[0].1[..10]).unwrap();
    let server = FakeServer::start(served, Mode::Normal);
    run(dir.path(), &files, &server).unwrap();
    let first = server.seen_for(files[0].local);
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].range.as_deref(), Some("bytes=10-"));
    assert_eq!(install_state(dir.path()), InstallState::Verified);
}

#[test]
fn a_complete_file_is_not_fetched_again() {
    let (files, served) = tiny_hub_files(64);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(files[0].local), &served[0].1).unwrap();
    let server = FakeServer::start(served, Mode::Normal);
    run(dir.path(), &files, &server).unwrap();
    assert!(server.seen_for(files[0].local).is_empty());
    assert_eq!(server.seen().len(), files.len() - 1);
    assert_eq!(install_state(dir.path()), InstallState::Verified);
}

#[test]
fn a_changed_file_is_fetched_again() {
    let (files, served) = tiny_hub_files(64);
    let dir = tempfile::tempdir().unwrap();
    let mut changed = served[0].1.clone();
    changed[3] ^= 1;
    std::fs::write(dir.path().join(files[0].local), &changed).unwrap();
    let server = FakeServer::start(served.clone(), Mode::Normal);
    run(dir.path(), &files, &server).unwrap();
    assert_eq!(server.seen_for(files[0].local).len(), 1);
    assert_eq!(
        std::fs::read(dir.path().join(files[0].local)).unwrap(),
        served[0].1
    );
}

#[test]
fn a_whole_file_answer_to_a_range_restarts_at_zero() {
    let (files, served) = tiny_hub_files(64);
    let dir = tempfile::tempdir().unwrap();
    // A .part whose bytes are wrong: appending the whole file to it would fail the check.
    std::fs::write(part(dir.path(), &files[0]), [0xaa; 10]).unwrap();
    let server = FakeServer::start(served, Mode::IgnoreRange);
    run(dir.path(), &files, &server).unwrap();
    assert_eq!(
        server.seen_for(files[0].local)[0].range.as_deref(),
        Some("bytes=10-")
    );
    assert_eq!(install_state(dir.path()), InstallState::Verified);
}

#[test]
fn a_complete_part_is_checked_without_a_request() {
    let (files, served) = tiny_hub_files(64);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(part(dir.path(), &files[0]), &served[0].1).unwrap();
    let server = FakeServer::start(served, Mode::Normal);
    run(dir.path(), &files, &server).unwrap();
    assert!(server.seen_for(files[0].local).is_empty());
    assert!(!part(dir.path(), &files[0]).exists());
    assert_eq!(install_state(dir.path()), InstallState::Verified);
}

/// Timeouts small enough that a stalled connection ends the try quickly. Only where every try
/// stalls and the timeout is the expected outcome.
fn short() -> PullTimeouts {
    PullTimeouts {
        connect: Duration::from_millis(500),
        per_read: Duration::from_millis(300),
    }
}

/// Timeouts for tests whose transfers must succeed: far from anything a loaded machine needs for
/// a few bytes on 127.0.0.1.
fn generous() -> PullTimeouts {
    PullTimeouts {
        connect: Duration::from_secs(5),
        per_read: Duration::from_secs(5),
    }
}

fn run_with(
    dir: &Path,
    files: &[HubFile],
    server: &FakeServer,
    timeouts: PullTimeouts,
) -> Result<String, String> {
    let port = server.port;
    let url = move |f: &HubFile| format!("http://127.0.0.1:{port}/{}", f.local);
    let mut out = Vec::new();
    let result = pull_with(dir, files, &url, timeouts, &mut out);
    let text = String::from_utf8(out).unwrap();
    result.map(|()| text).map_err(|e| e.to_string())
}

#[test]
fn a_stalled_server_ends_each_try_and_keeps_the_part() {
    let (files, served) = tiny_hub_files(64);
    let server = FakeServer::start(served, Mode::StallAlways);
    let dir = tempfile::tempdir().unwrap();
    let err = run_with(dir.path(), &files, &server, short()).unwrap_err();
    assert!(err.contains(files[0].local), "{err}");
    assert_eq!(server.seen().len(), PULL_TRIES as usize);
    let kept = std::fs::metadata(part(dir.path(), &files[0]))
        .unwrap()
        .len();
    assert!(kept > 0 && kept < files[0].size, "{kept}");
    assert!(!dir.path().join(MARKER).exists());
}

#[test]
fn a_stall_resumes_with_range() {
    // Only the first connection stalls. One per-read timeout serves all tries, so it is short
    // enough that the stall ends soon and long enough that a slow resume rarely trips it; if it
    // does, the tries left still finish the file, so only the outcome is checked.
    let timeouts = PullTimeouts {
        connect: Duration::from_secs(5),
        per_read: Duration::from_secs(1),
    };
    let (files, served) = tiny_hub_files(64);
    let server = FakeServer::start(served, Mode::StallOnceAfter(20));
    let dir = tempfile::tempdir().unwrap();
    run_with(dir.path(), &files, &server, timeouts).unwrap();
    let first = server.seen_for(files[0].local);
    assert!(first.len() >= 2, "{first:?}");
    // The first resume starts after the 20 bytes the stalled try kept.
    assert_eq!(first[1].range.as_deref(), Some("bytes=20-"));
    assert_eq!(install_state(dir.path()), InstallState::Verified);
}

#[test]
fn a_held_connection_after_the_whole_body_is_no_stall() {
    // The server sends exactly the pinned size and keeps the connection open. Reading must
    // stop at the size instead of waiting for one more byte: one request per file. If it
    // waited, each try would end in the timeout and the request count would grow.
    let (files, served) = tiny_hub_files(64);
    let server = FakeServer::start(served, Mode::HoldAfterBody);
    let dir = tempfile::tempdir().unwrap();
    run_with(dir.path(), &files, &server, generous()).unwrap();
    assert_eq!(server.seen().len(), files.len());
    assert_eq!(install_state(dir.path()), InstallState::Verified);
}
