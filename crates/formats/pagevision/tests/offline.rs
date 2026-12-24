// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Tests of the parts that need no feature: the size check, the stop hook, the fingerprint.

use pagevision::PageError;
// Only the sparse file tests use it, and they are Unix only.
#[cfg(unix)]
use pagevision::model::ALL_FILES;
use pagevision::model::{ModelFiles, OwnFiles, PREPROCESS_VERSION, QWEN35_4B};
use pagevision::{StopHook, StopReason};

#[test]
fn check_sizes_names_the_first_missing_file() {
    let dir = tempfile::tempdir().unwrap();
    let files = ModelFiles::in_dir(dir.path());
    match files.check_sizes() {
        Err(PageError::ModelMissing { path }) => assert_eq!(path, files.model),
        other => panic!("{other:?}"),
    }
}

/// Sparse files at the pinned sizes, the second (mmproj) one byte short by `short`.
#[cfg(unix)] // sparse files; Windows would allocate them
fn sparse_files(dir: &std::path::Path, mmproj_short: u64) -> ModelFiles {
    let files = ModelFiles::in_dir(dir);
    let paths = [&files.model, &files.mmproj, &files.layout, &files.text_det];
    for (path, spec) in paths.into_iter().zip(ALL_FILES) {
        let short = if path == &files.mmproj {
            mmproj_short
        } else {
            0
        };
        std::fs::File::create(path)
            .unwrap()
            .set_len(spec.size - short)
            .unwrap();
    }
    files
}

#[test]
#[cfg(unix)] // sparse files at the pinned sizes; Windows would allocate them
fn check_sizes_names_a_file_of_the_wrong_size() {
    let dir = tempfile::tempdir().unwrap();
    let files = sparse_files(dir.path(), 1);
    match files.check_sizes() {
        Err(PageError::ModelSize {
            path,
            expected,
            actual,
        }) => {
            assert_eq!(path, files.mmproj);
            assert_eq!((expected, actual), (672_423_616, 672_423_615));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
#[cfg(unix)] // sparse files at the pinned sizes; Windows would allocate them
fn check_sizes_accepts_the_pinned_sizes() {
    let dir = tempfile::tempdir().unwrap();
    sparse_files(dir.path(), 0).check_sizes().unwrap();
}

#[test]
#[cfg(unix)] // sparse files at the pinned sizes; Windows would allocate them
fn an_own_file_may_have_any_size() {
    let dir = tempfile::tempdir().unwrap();
    let files = sparse_files(dir.path(), 1);
    let own = |model, mmproj| OwnFiles { model, mmproj };
    files.check_sizes_with(own(false, true)).unwrap();
    // Only the named file is let through.
    match files.check_sizes_with(own(true, false)) {
        Err(PageError::ModelSize { path, .. }) => assert_eq!(path, files.mmproj),
        other => panic!("{other:?}"),
    }
}

#[test]
#[cfg(unix)] // sparse files at the pinned sizes; Windows would allocate them
fn an_own_file_must_exist() {
    let dir = tempfile::tempdir().unwrap();
    let files = sparse_files(dir.path(), 0);
    std::fs::remove_file(&files.model).unwrap();
    let own = OwnFiles {
        model: true,
        mmproj: false,
    };
    match files.check_sizes_with(own) {
        Err(PageError::ModelMissing { path }) => assert_eq!(path, files.model),
        other => panic!("{other:?}"),
    }
}

#[test]
fn stop_hook_reports_its_reason() {
    assert_eq!(StopHook::never().check(), None);
    assert_eq!(
        StopHook::new(|| Some(StopReason::Deadline)).check(),
        Some(StopReason::Deadline)
    );
}

#[test]
fn fingerprint_needs_no_engine() {
    let f = pagevision::fingerprint();
    assert_eq!(
        f.model_sha256,
        vec![
            QWEN35_4B.model.sha256.to_string(),
            QWEN35_4B.mmproj.sha256.to_string()
        ]
    );
    assert_eq!(f.preprocess, PREPROCESS_VERSION);
}
