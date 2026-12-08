// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use rezzer_collection::{
    ConvertError, FINGERPRINT_LIMITS, FINGERPRINT_SKIPPED_LIMITS, RunFile, RunLock, RunStatus,
    SourceKind, Summary, settings_fingerprint,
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
    settings_fingerprint(p, req).unwrap()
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
        journal_lines: Some(7),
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
    let mut limits = serde_json::to_value(Limits::default()).unwrap();
    for skipped in FINGERPRINT_SKIPPED_LIMITS {
        limits.as_object_mut().unwrap().remove(skipped);
    }
    limits.as_object_mut().unwrap().remove("part_size");
    let input = format!(
        "rezzer/{}\npart_size={}\ntable_style=table\nnotes=brief\nsections=all\nmath=true\nsheets=\noutput=markdown\nenrich=\npassword=no\ngeometry=false\nlimits={}\n",
        VERSION,
        Limits::default().part_size,
        serde_json::to_string(&limits).unwrap()
    );
    assert_eq!(fp(&p, &Request::default()), sha256_hex(input.as_bytes()));

    // With addresses the input gains one line at its end: the normalized addresses.
    let req = Request {
        account_addresses: Some(vec![
            " B@Example.org".to_string(),
            "a@example.com".to_string(),
        ]),
        ..Request::default()
    };
    let with_addresses = format!("{input}account_addresses=a@example.com,b@example.org\n");
    assert_eq!(fp(&p, &req), sha256_hex(with_addresses.as_bytes()));
    // An empty list adds no line.
    let empty = Request {
        account_addresses: Some(Vec::new()),
        ..Request::default()
    };
    assert_eq!(fp(&p, &empty), sha256_hex(input.as_bytes()));
}

#[test]
fn fingerprint_changes_with_account_addresses() {
    let p = pipeline(Config::default());
    let with = |list: &[&str]| {
        fp(
            &p,
            &Request {
                account_addresses: Some(list.iter().map(|a| a.to_string()).collect()),
                ..Request::default()
            },
        )
    };
    let base = fp(&p, &Request::default());
    assert_ne!(with(&["me@example.org"]), base);
    assert_ne!(with(&["me@example.org"]), with(&["me@example.net"]));
    // Case, order, spaces and doubles do not change the output, so not the fingerprint.
    assert_eq!(
        with(&["B@example.org", "a@example.org"]),
        with(&[" a@Example.org", "b@example.org", "A@example.org"])
    );
    // Escaping: a plain join would make these lists equal.
    assert_ne!(
        with(&["a,b@example.org"]),
        with(&["a@example.org", "b@example.org"])
    );
    assert_ne!(with(&["a\\"]), with(&["a"]));
    assert_ne!(with(&["a\\", "b"]), with(&["a\\,b"]));
    let escaped = format!(
        "rezzer/{}\npart_size={}\ntable_style=table\nnotes=brief\nsections=all\nmath=true\nsheets=\noutput=markdown\nenrich=\npassword=no\ngeometry=false\nlimits={}\naccount_addresses=a\\,b@example.org\n",
        VERSION,
        Limits::default().part_size,
        {
            let mut limits = serde_json::to_value(Limits::default()).unwrap();
            for skipped in FINGERPRINT_SKIPPED_LIMITS {
                limits.as_object_mut().unwrap().remove(skipped);
            }
            limits.as_object_mut().unwrap().remove("part_size");
            serde_json::to_string(&limits).unwrap()
        }
    );
    assert_eq!(with(&["a,b@example.org"]), sha256_hex(escaped.as_bytes()));
    // The config's addresses count when the request says nothing.
    let mut config = Config::default();
    config.mail.account_addresses = vec!["me@example.org".to_string()];
    let configured = pipeline(config);
    assert_ne!(fp(&configured, &Request::default()), base);
    assert_eq!(
        fp(&configured, &Request::default()),
        fp(
            &configured,
            &Request {
                account_addresses: Some(vec!["ME@example.org".to_string()]),
                ..Request::default()
            }
        )
    );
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
    assert_ne!(with(|r| r.password = Some("secret".to_string())), base);
    assert_ne!(with(|r| r.geometry = true), base);
    // The password itself is never an input: two passwords give the same fingerprint.
    assert_eq!(
        with(|r| r.password = Some("one".to_string())),
        with(|r| r.password = Some("two".to_string())),
    );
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

#[test]
fn disabling_an_enrich_pass_changes_the_fingerprint() {
    let base = fp(&pipeline(Config::default()), &Request::default());
    let mut config = Config::default();
    config.enrich.disabled = vec!["language".to_string()];
    let one = fp(&pipeline(config), &Request::default());
    assert_ne!(one, base);
    // Unknown names and order do not count.
    let mut config = Config::default();
    config.enrich.disabled = vec!["nonsense".to_string()];
    assert_eq!(fp(&pipeline(config), &Request::default()), base);
    let mut a = Config::default();
    a.enrich.disabled = vec!["anchors".to_string(), "language".to_string()];
    let mut b = Config::default();
    b.enrich.disabled = vec!["language".to_string(), "anchors".to_string()];
    assert_eq!(
        fp(&pipeline(a), &Request::default()),
        fp(&pipeline(b), &Request::default())
    );
}

/// Every `Limits` field is classified as in or out of the fingerprint; a new field fails this
/// test until someone decides.
#[test]
fn every_limits_field_is_classified_and_the_fingerprint_follows() {
    let value = serde_json::to_value(Limits::default()).unwrap();
    let fields: Vec<&String> = value.as_object().unwrap().keys().collect();
    for field in &fields {
        let in_ = FINGERPRINT_LIMITS.contains(&field.as_str());
        let out = FINGERPRINT_SKIPPED_LIMITS.contains(&field.as_str());
        assert!(
            in_ ^ out,
            "Limits field {field} must be in exactly one list"
        );
    }
    assert_eq!(
        fields.len(),
        FINGERPRINT_LIMITS.len() + FINGERPRINT_SKIPPED_LIMITS.len(),
        "a listed field is not a Limits field"
    );
    let base = fp(&pipeline(Config::default()), &Request::default());
    for field in fields {
        let mut changed = value.clone();
        let old = changed[field.as_str()].clone();
        changed[field.as_str()] = if old.is_object() || old.is_array() {
            panic!("a Limits field {field} that is not a number needs its own case");
        } else {
            serde_json::json!(old.as_u64().unwrap() + 1)
        };
        let config = Config {
            limits: serde_json::from_value(changed).unwrap(),
            ..Config::default()
        };
        let moved = fp(&pipeline(config), &Request::default()) != base;
        assert_eq!(
            moved,
            FINGERPRINT_LIMITS.contains(&field.as_str()),
            "field {field}"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_tmp_that_is_a_symlink_fails_closed() {
    let (_dir, state) = state();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("target"), b"keep").unwrap();
    std::os::unix::fs::symlink(outside.path(), state.path().join("tmp")).unwrap();
    let lock = RunLock::acquire(&state).unwrap();
    let err = lock.open_tmp(&state).unwrap_err();
    assert!(matches!(err, ConvertError::State(_)), "{err}");
    assert_eq!(
        std::fs::read(outside.path().join("target")).unwrap(),
        b"keep"
    );
    // A state write fails closed too and writes nothing outside.
    let run = RunFile {
        v: 1,
        source: "s".to_string(),
        source_kind: SourceKind::Folder,
        source_sha256: None,
        settings: "x".to_string(),
        status: RunStatus::Running,
        message: None,
        last: None,
        journal_lines: None,
    };
    assert!(run.store(&state).is_err());
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 1);
}

#[test]
fn the_temp_file_of_a_state_write_is_cleaned_by_open_tmp() {
    let (_dir, state) = state();
    let tmp = state.path().join("tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    std::fs::write(tmp.join(".run.json.rezzer-1-0-ab"), b"half").unwrap();
    let lock = RunLock::acquire(&state).unwrap();
    lock.open_tmp(&state).unwrap();
    assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 0);
}

/// The `limits=` keys are sorted (serde_json without `preserve_order`); if that feature is
/// ever turned on, the order would follow the struct and every stored fingerprint would change.
#[test]
fn the_limits_keys_in_the_fingerprint_input_are_sorted() {
    let value = serde_json::to_value(Limits::default()).unwrap();
    let keys: Vec<&String> = value.as_object().unwrap().keys().collect();
    let mut sorted = keys.clone();
    sorted.sort();
    assert_eq!(keys, sorted);
}

/// A run file written before `shared_kept` was counted still loads, with the count 0.
#[test]
fn old_run_json_without_shared_kept_loads() {
    let (_dir, state) = state();
    let old = r#"{
  "v": 1,
  "source": "/src",
  "source_kind": "folder",
  "settings": "abc",
  "status": "done",
  "last": {
    "units": 3,
    "read": 2,
    "unchanged": 1,
    "removed": 0,
    "not_read": 0,
    "partial": 0,
    "failed": 0,
    "seconds": 4
  },
  "journal_lines": 7
}
"#;
    std::fs::write(state.path().join("run.json"), old).unwrap();
    let run = RunFile::load(&state).unwrap().unwrap();
    let last = run.last.unwrap();
    assert_eq!((last.units, last.seconds, last.shared_kept), (3, 4, 0));
    // A count written now reads back.
    let mut newer = RunFile::load(&state).unwrap().unwrap();
    newer.last = Some(Summary {
        shared_kept: 2,
        ..last
    });
    newer.store(&state).unwrap();
    let text = std::fs::read_to_string(state.path().join("run.json")).unwrap();
    assert!(text.contains("\"shared_kept\": 2"), "{text}");
    assert_eq!(
        RunFile::load(&state)
            .unwrap()
            .unwrap()
            .last
            .unwrap()
            .shared_kept,
        2
    );
}

/// A lock held for good still ends in `Locked` after the retries.
#[test]
fn a_lock_held_for_good_ends_in_locked() {
    let (_dir, state) = state();
    let _held = RunLock::acquire(&state).unwrap();
    assert!(matches!(
        RunLock::acquire(&state),
        Err(ConvertError::Locked { .. })
    ));
}

/// Run files written before the mbox source kind (a folder and a ZIP source, as main writes
/// them) load as before, and an mbox source is stored as `mbox`.
#[test]
fn old_run_json_source_kinds_still_load() {
    let (_dir, state) = state();
    let folder = r#"{
  "v": 1,
  "source": "/src",
  "source_kind": "folder",
  "settings": "abc",
  "status": "done",
  "journal_lines": 3
}
"#;
    let zip = r#"{
  "v": 1,
  "source": "/src/a.zip",
  "source_kind": "zip",
  "source_sha256": "00ff",
  "settings": "abc",
  "status": "stopped",
  "message": "stopped by a cancel"
}
"#;
    for (text, kind, sha) in [
        (folder, SourceKind::Folder, None),
        (zip, SourceKind::Zip, Some("00ff".to_string())),
    ] {
        std::fs::write(state.path().join("run.json"), text).unwrap();
        let run = RunFile::load(&state).unwrap().unwrap();
        assert_eq!((run.source_kind, run.source_sha256), (kind, sha));
    }
    let mut run = RunFile::load(&state).unwrap().unwrap();
    run.source_kind = SourceKind::Mbox;
    run.source_sha256 = None;
    run.store(&state).unwrap();
    let text = std::fs::read_to_string(state.path().join("run.json")).unwrap();
    assert!(text.contains("\"source_kind\": \"mbox\""), "{text}");
    assert_eq!(
        RunFile::load(&state).unwrap().unwrap().source_kind,
        SourceKind::Mbox
    );
}
