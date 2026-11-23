// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use rezzer_collection::{
    ConvertError, RunFile, RunLock, RunStatus, SourceKind, Summary, settings_fingerprint,
};
use rezzer_limits::Limits;
use rezzer_model::Registry;
use rezzer_pipeline::{
    Config, Folder, NoteLevel, OutputKind, OutputSection, Pipeline, Request, TableStyle, VERSION,
};
use sha2::{Digest, Sha256};

fn state() -> (tempfile::TempDir, Folder) {
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let state = root.sub(".rezzer", true).unwrap();
    (dir, state)
}

fn pipeline(config: Config) -> Pipeline {
    Pipeline::new(config, Registry::new())
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn fp(p: &Pipeline, req: &Request) -> String {
    settings_fingerprint(p, req)
}

#[test]
fn a_second_lock_is_refused() {
    let (_dir, state) = state();
    let _first = RunLock::acquire(&state).unwrap();
    let err = RunLock::acquire(&state).unwrap_err();
    assert!(matches!(err, ConvertError::Locked { .. }));
    assert!(
        err.to_string().contains("another Rezzer run is using"),
        "{err}"
    );
    assert!(
        err.to_string()
            .contains(&*state.path().parent().unwrap().to_string_lossy())
    );
}

#[test]
fn the_lock_is_free_again_after_a_drop() {
    let (_dir, state) = state();
    drop(RunLock::acquire(&state).unwrap());
    RunLock::acquire(&state).unwrap();
}

#[test]
fn opening_a_run_empties_tmp_of_a_crashed_runs_leftovers() {
    let (_dir, state) = state();
    let tmp = state.path().join("tmp");
    std::fs::create_dir_all(tmp.join("unit/assets")).unwrap();
    std::fs::write(tmp.join(".a.md.rezzer-1-0-ab"), b"half").unwrap();
    std::fs::write(tmp.join("unit/assets/p.png"), b"x").unwrap();
    // Next to tmp: must stay.
    std::fs::write(state.path().join("run.json"), b"keep").unwrap();
    std::fs::create_dir_all(state.path().join("removed")).unwrap();
    std::fs::write(state.path().join("removed/old.md"), b"keep").unwrap();
    #[cfg(unix)]
    {
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("target"), b"keep").unwrap();
        std::os::unix::fs::symlink(outside.path(), tmp.join("link")).unwrap();
        let lock = RunLock::acquire(&state).unwrap();
        let folder = lock.open_tmp(&state).unwrap();
        assert!(folder.entries().unwrap().is_empty());
        assert_eq!(
            std::fs::read(outside.path().join("target")).unwrap(),
            b"keep"
        );
    }
    #[cfg(not(unix))]
    {
        let lock = RunLock::acquire(&state).unwrap();
        assert!(lock.open_tmp(&state).unwrap().entries().unwrap().is_empty());
    }
    assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 0);
    assert_eq!(
        std::fs::read(state.path().join("run.json")).unwrap(),
        b"keep"
    );
    assert_eq!(
        std::fs::read(state.path().join("removed/old.md")).unwrap(),
        b"keep"
    );
}

#[test]
fn opening_tmp_makes_it_when_missing_and_refuses_another_folders_lock() {
    let (_dir, state) = state();
    let lock = RunLock::acquire(&state).unwrap();
    assert!(lock.open_tmp(&state).unwrap().entries().unwrap().is_empty());
    assert!(state.path().join("tmp").is_dir());
    let (_other_dir, other) = self::state();
    assert!(matches!(lock.open_tmp(&other), Err(ConvertError::State(_))));
}

#[test]
fn the_run_file_round_trips_and_a_missing_one_is_none() {
    let (_dir, state) = state();
    assert_eq!(RunFile::load(&state).unwrap(), None);
    let run = RunFile {
        v: 1,
        source: "/src".to_string(),
        source_kind: SourceKind::Folder,
        source_sha256: None,
        settings: "abc".to_string(),
        status: RunStatus::Done,
        message: None,
        last: Some(Summary {
            units: 3,
            read: 2,
            unchanged: 1,
            ..Summary::default()
        }),
    };
    run.store(&state).unwrap();
    assert_eq!(RunFile::load(&state).unwrap(), Some(run.clone()));
    let text = std::fs::read_to_string(state.path().join("run.json")).unwrap();
    assert!(text.contains("\"status\": \"done\"") && text.contains("\"source_kind\": \"folder\""));
    assert!(!text.contains("null"));
    let mut changed = run;
    changed.status = RunStatus::Running;
    changed.store(&state).unwrap();
    assert_eq!(
        RunFile::load(&state).unwrap().unwrap().status,
        RunStatus::Running
    );
}

#[test]
fn a_broken_run_file_is_a_state_error_naming_the_file() {
    let (_dir, state) = state();
    std::fs::write(state.path().join("run.json"), b"{oops").unwrap();
    let err = RunFile::load(&state).unwrap_err();
    assert!(matches!(err, ConvertError::State(_)));
    assert!(err.to_string().contains("run.json"), "{err}");
}

#[test]
fn settings_fingerprint_is_the_hash_of_the_documented_input() {
    let p = pipeline(Config::default());
    let input = format!(
        "rezzer/{}\npart_size={}\ntable_style=table\nnotes=brief\nsections=all\nmath=true\nsheets=\noutput=markdown\nlimits={}\n",
        VERSION,
        Limits::default().part_size,
        serde_json::to_string(&Limits::default()).unwrap()
    );
    assert_eq!(fp(&p, &Request::default()), sha256_hex(input.as_bytes()));
}

#[test]
fn settings_fingerprint_moves_with_request_and_config_values() {
    let p = pipeline(Config::default());
    let base = fp(&p, &Request::default());
    let with = |f: fn(&mut Request)| {
        let mut r = Request::default();
        f(&mut r);
        fp(&p, &r)
    };
    assert_ne!(with(|r| r.part_size = Some(5000)), base);
    assert_ne!(with(|r| r.table_style = Some(TableStyle::Records)), base);
    assert_ne!(with(|r| r.notes = Some(NoteLevel::Full)), base);
    assert_ne!(
        with(|r| r.sections = Some(vec![OutputSection::Content])),
        base
    );
    assert_ne!(with(|r| r.math = false), base);
    assert_ne!(with(|r| r.sheets = vec!["a".to_string()]), base);
    assert_ne!(with(|r| r.output = OutputKind::Json), base);
    // The same sections in another order are the same output.
    assert_eq!(
        with(|r| r.sections = Some(vec![OutputSection::Content, OutputSection::Logic])),
        with(|r| r.sections = Some(vec![OutputSection::Logic, OutputSection::Content])),
    );
    // One sheet "a,b" is not the two sheets "a" and "b".
    assert_ne!(
        with(|r| r.sheets = vec!["a,b".to_string()]),
        with(|r| r.sheets = vec!["a".to_string(), "b".to_string()]),
    );
    // The config's values count when the request says nothing; the request wins when it does.
    let mut config = Config::default();
    config.limits.part_size = 5000;
    let small = pipeline(config);
    assert_ne!(fp(&small, &Request::default()), base);
    // The limits are part of the input too, so compare on the same pipeline: a request value
    // equal to the config's is the same as none, and another one differs.
    assert_eq!(
        fp(
            &small,
            &Request {
                part_size: Some(5000),
                ..Request::default()
            }
        ),
        fp(&small, &Request::default())
    );
    assert_ne!(
        fp(
            &small,
            &Request {
                part_size: Some(6000),
                ..Request::default()
            }
        ),
        fp(&small, &Request::default())
    );
    let mut config = Config::default();
    config.read.table_style = TableStyle::Records;
    assert_ne!(fp(&pipeline(config), &Request::default()), base);
    let mut config = Config::default();
    config.limits.max_depth += 1;
    assert_ne!(fp(&pipeline(config), &Request::default()), base);
}
