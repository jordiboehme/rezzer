// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use std::fs::{File, FileTimes};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use pagevision::model::{ALL_FILES, HubFile, hub_url};
use rezzer_vision::{
    InstallState, MARKER, VisionConfig, install_state, licence_list, models_dir, remove, verify,
    verify_files, write_marker,
};
use sha2::{Digest, Sha256};

/// The four files under their local names with a few bytes each, so a test never writes the
/// pinned sizes. The marker check compares against the marker, not the pins.
fn tiny_files(dir: &Path) {
    for (i, f) in ALL_FILES.iter().enumerate() {
        std::fs::write(dir.join(f.local), vec![i as u8; 16 + i]).unwrap();
    }
}

fn touch(path: &Path, secs: u64) {
    let file = File::options().write(true).open(path).unwrap();
    file.set_times(FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(secs)))
        .unwrap();
}

#[test]
#[cfg(unix)]
fn models_dir_follows_the_platform_rules() {
    use rezzer_vision::models_dir_from;

    assert_eq!(
        models_dir_from(true, None, Some("/Users/a".as_ref())),
        Some(PathBuf::from(
            "/Users/a/Library/Application Support/rezzer/models"
        ))
    );
    assert_eq!(
        models_dir_from(false, Some("/x/data".as_ref()), Some("/home/a".as_ref())),
        Some(PathBuf::from("/x/data/rezzer/models"))
    );
    assert_eq!(
        models_dir_from(false, Some("rel".as_ref()), Some("/home/a".as_ref())),
        Some(PathBuf::from("/home/a/.local/share/rezzer/models"))
    );
    assert_eq!(models_dir_from(false, None, None), None);
    assert_eq!(models_dir_from(false, None, Some("".as_ref())), None);
    assert_eq!(models_dir_from(true, None, Some("rel".as_ref())), None);
}

#[test]
fn config_model_dir_overrides_the_default() {
    let cfg = VisionConfig {
        model_dir: Some("/m".into()),
        ..VisionConfig::default()
    };
    assert_eq!(models_dir(&cfg), Some(PathBuf::from("/m")));
    assert_eq!(VisionConfig::default().call_timeout_secs, 300);
}

#[test]
fn an_empty_folder_is_missing() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(install_state(dir.path()), InstallState::Missing);
}

#[test]
fn a_marker_with_matching_files_is_verified() {
    let dir = tempfile::tempdir().unwrap();
    tiny_files(dir.path());
    write_marker(dir.path()).unwrap();
    assert_eq!(install_state(dir.path()), InstallState::Verified);
}

#[test]
fn files_without_a_marker_are_missing() {
    let dir = tempfile::tempdir().unwrap();
    tiny_files(dir.path());
    assert_eq!(install_state(dir.path()), InstallState::Missing);
}

#[test]
fn a_size_mismatch_on_the_marker_check_is_changed() {
    let dir = tempfile::tempdir().unwrap();
    tiny_files(dir.path());
    write_marker(dir.path()).unwrap();
    let path = dir.path().join(ALL_FILES[1].local);
    let len = std::fs::metadata(&path).unwrap().len();
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(len - 1)
        .unwrap();
    assert_eq!(install_state(dir.path()), InstallState::Changed);
}

#[test]
fn a_broken_marker_is_not_installed() {
    let dir = tempfile::tempdir().unwrap();
    tiny_files(dir.path());
    let marker = dir.path().join(MARKER);
    for garbage in [&b""[..], b"not json", b"{}", b"[1,2]", b"\xff\xfe\x00"] {
        std::fs::write(&marker, garbage).unwrap();
        assert_eq!(install_state(dir.path()), InstallState::Missing);
    }

    // A file rewritten with the same size and a new modification time is changed.
    write_marker(dir.path()).unwrap();
    let path = dir.path().join(ALL_FILES[2].local);
    touch(&path, 1_000_000);
    assert_eq!(install_state(dir.path()), InstallState::Changed);

    // So is a deleted file.
    write_marker(dir.path()).unwrap();
    assert_eq!(install_state(dir.path()), InstallState::Verified);
    std::fs::remove_file(dir.path().join(ALL_FILES[3].local)).unwrap();
    assert_eq!(install_state(dir.path()), InstallState::Changed);
}

/// The marker vouches for the model files only. A change in Rezzer's prompts or rules (the
/// rest of pagevision's fingerprint) invalidates cached readings, not the install.
#[test]
fn a_marker_of_another_prompt_stays_verified() {
    let dir = tempfile::tempdir().unwrap();
    tiny_files(dir.path());
    write_marker(dir.path()).unwrap();
    let marker = dir.path().join(MARKER);
    let text = std::fs::read_to_string(&marker).unwrap();
    let mut json: serde_json::Value = serde_json::from_str(&text).unwrap();
    json["fingerprint"]["preprocess"] = serde_json::json!(9999);
    json["fingerprint"]["prompt_sha256"] = serde_json::json!("0".repeat(64));
    std::fs::write(&marker, json.to_string()).unwrap();
    assert_eq!(install_state(dir.path()), InstallState::Verified);
}

/// A marker for other pinned model files (this Rezzer pins new ones) is outdated, not
/// "changed": the files on disk did not change.
#[test]
fn a_marker_of_other_pins_is_outdated() {
    let dir = tempfile::tempdir().unwrap();
    tiny_files(dir.path());
    write_marker(dir.path()).unwrap();
    let marker = dir.path().join(MARKER);
    let text = std::fs::read_to_string(&marker).unwrap();
    let mut json: serde_json::Value = serde_json::from_str(&text).unwrap();
    json["pins"][0]["sha256"] = serde_json::json!("0".repeat(64));
    std::fs::write(&marker, json.to_string()).unwrap();
    assert_eq!(install_state(dir.path()), InstallState::Outdated);
}

#[test]
fn remove_deletes_only_the_model_files() {
    let dir = tempfile::tempdir().unwrap();
    tiny_files(dir.path());
    write_marker(dir.path()).unwrap();
    std::fs::write(dir.path().join("notes.txt"), "keep").unwrap();
    std::fs::write(
        dir.path().join(format!("{}.part", ALL_FILES[0].local)),
        "half",
    )
    .unwrap();
    remove(dir.path()).unwrap();
    assert!(dir.path().join("notes.txt").exists());
    for f in &ALL_FILES {
        assert!(!dir.path().join(f.local).exists());
        assert!(!dir.path().join(format!("{}.part", f.local)).exists());
    }
    assert!(!dir.path().join(MARKER).exists());
    assert_eq!(install_state(dir.path()), InstallState::Missing);
    // Nothing left to remove is not an error.
    remove(dir.path()).unwrap();
}

#[test]
fn the_licence_list_names_every_file() {
    let list = licence_list(&ALL_FILES);
    for f in &ALL_FILES {
        assert!(list.contains(f.local) && list.contains(&hub_url(f)) && list.contains(f.licensor));
    }
    assert!(list.contains("Apache-2.0") && list.contains("3.56 GB"));
}

#[test]
#[cfg(unix)]
fn verify_rejects_a_wrong_sha() {
    let dir = tempfile::tempdir().unwrap();
    for f in &ALL_FILES {
        File::create(dir.path().join(f.local))
            .unwrap()
            .set_len(f.size)
            .unwrap();
    }
    std::fs::write(dir.path().join(MARKER), "old").unwrap();
    let mut out = Vec::new();
    let err = verify(dir.path(), &mut out).unwrap_err().to_string();
    assert!(err.contains(ALL_FILES[0].local), "{err}");
    assert!(err.contains("SHA-256"), "{err}");
    assert!(!dir.path().join(MARKER).exists());
}

#[test]
fn verify_names_a_missing_file_and_a_wrong_size() {
    let dir = tempfile::tempdir().unwrap();
    let mut out = Vec::new();
    let err = verify(dir.path(), &mut out).unwrap_err().to_string();
    assert!(err.contains(ALL_FILES[0].local), "{err}");
    tiny_files(dir.path());
    let err = verify(dir.path(), &mut out).unwrap_err().to_string();
    assert!(
        err.contains(ALL_FILES[0].local) && err.contains("size"),
        "{err}"
    );
}

/// Files with known content and a pin list that matches them: verify writes the marker, and a
/// changed byte takes it away again.
#[test]
fn verify_writes_the_marker_and_a_change_removes_it() {
    let dir = tempfile::tempdir().unwrap();
    tiny_files(dir.path());
    let pins: Vec<HubFile> = ALL_FILES
        .iter()
        .map(|f| {
            let bytes = std::fs::read(dir.path().join(f.local)).unwrap();
            let sha: String = Sha256::digest(&bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            HubFile {
                size: bytes.len() as u64,
                sha256: Box::leak(sha.into_boxed_str()),
                ..*f
            }
        })
        .collect();
    let mut out = Vec::new();
    verify_files(dir.path(), &pins, &mut out).unwrap();
    assert_eq!(install_state(dir.path()), InstallState::Verified);
    assert!(!out.is_empty());

    let path = dir.path().join(pins[3].local);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[0] ^= 1;
    std::fs::write(&path, bytes).unwrap();
    assert!(verify_files(dir.path(), &pins, &mut out).is_err());
    assert!(!dir.path().join(MARKER).exists());
}
