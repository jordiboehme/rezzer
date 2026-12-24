// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use std::collections::BTreeMap;
use std::io::Write;
use std::time::Duration;

use rezzer_collection::{
    ConvertError, Entry, Journal, JournalKind, LineAttachment, LinePart, MailLine, Output,
    PartRank, compact, load, load_bounded, removals, rewrite, unit_outputs,
};
use rezzer_pipeline::{Clock, Folder};

fn state() -> (tempfile::TempDir, Folder) {
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let state = root.sub(".rezzer", true).unwrap();
    (dir, state)
}

fn e(address: &str) -> Entry {
    Entry {
        v: 1,
        kind: JournalKind::Unit,
        address: address.to_string(),
        parent: "run".to_string(),
        source: format!("{address}.txt"),
        size: 3,
        stamp: "f:3:1".to_string(),
        sha256: None,
        reader: Some("text@0.1.0".to_string()),
        settings: "s".to_string(),
        format: Some(rezzer_model::FormatId::Text),
        title: None,
        date: None,
        losses: 0,
        completeness: None,
        outputs: vec![],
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

fn with_outputs(address: &str, paths: &[&str]) -> Entry {
    let mut entry = e(address);
    entry.outputs = paths
        .iter()
        .map(|p| Output {
            path: p.to_string(),
            sha256: "00".to_string(),
            size: None,
        })
        .collect();
    entry
}

#[test]
fn a_time_cut_is_written_only_when_set() {
    let plain = serde_json::to_string(&e("a")).unwrap();
    assert!(!plain.contains("time_cut"), "{plain}");
    let mut cut = e("a");
    cut.time_cut = true;
    let line = serde_json::to_string(&cut).unwrap();
    assert!(line.ends_with(",\"time_cut\":true}"), "{line}");
    let back: Entry = serde_json::from_str(&plain).unwrap();
    assert!(!back.time_cut);
}

fn journal_bytes(state: &Folder) -> Vec<u8> {
    std::fs::read(state.path().join("journal.jsonl")).unwrap()
}

fn lines_of(entries: &[Entry]) -> Vec<u8> {
    let mut out = Vec::new();
    for entry in entries {
        out.extend(serde_json::to_vec(entry).unwrap());
        out.push(b'\n');
    }
    out
}

#[test]
fn a_torn_last_line_is_dropped_and_reported() {
    let (_dir, state) = state();
    let mut bytes = lines_of(&[e("a"), e("b")]);
    bytes.extend_from_slice(&serde_json::to_vec(&e("c")).unwrap()[..20]);
    std::fs::write(state.path().join("journal.jsonl"), bytes).unwrap();
    let loaded = load(&state).unwrap();
    assert_eq!(loaded.entries.len(), 2);
    assert!(loaded.torn);
}

#[test]
fn a_last_line_without_its_newline_counts_as_torn() {
    let (_dir, state) = state();
    let mut bytes = lines_of(&[e("a")]);
    bytes.pop();
    std::fs::write(state.path().join("journal.jsonl"), bytes).unwrap();
    let loaded = load(&state).unwrap();
    assert_eq!(loaded.entries.len(), 1);
    assert!(loaded.torn);
}

#[test]
fn a_whole_journal_is_not_torn_and_a_missing_one_is_empty() {
    let (_dir, state) = state();
    assert!(load(&state).unwrap().entries.is_empty());
    std::fs::write(state.path().join("journal.jsonl"), lines_of(&[e("a")])).unwrap();
    let loaded = load(&state).unwrap();
    assert_eq!(loaded.entries.len(), 1);
    assert!(!loaded.torn);
}

/// The line of `entry` as a later Rezzer might write it: a kind this one does not know.
fn future_line(entry: &Entry) -> Vec<u8> {
    let text = String::from_utf8(serde_json::to_vec(entry).unwrap()).unwrap();
    let text = text.replace("\"kind\":\"unit\"", "\"kind\":\"future\"");
    assert!(text.contains("\"kind\":\"future\""), "{text}");
    text.into_bytes()
}

#[test]
fn a_cut_last_line_of_any_kind_is_still_torn() {
    let (_dir, state) = state();
    let mut bytes = lines_of(&[e("a"), e("b")]);
    let line = future_line(&e("c"));
    bytes.extend_from_slice(&line[..line.len() - 5]);
    std::fs::write(state.path().join("journal.jsonl"), &bytes).unwrap();
    let loaded = load(&state).unwrap();
    assert_eq!(loaded.entries.len(), 2);
    assert!(loaded.torn);
}

#[test]
fn a_whole_last_line_of_an_unknown_kind_is_refused() {
    // Written whole (with its newline, or a complete JSON value without it): a line a newer
    // Rezzer wrote, never a torn write. Dropping it would lose the outputs it names.
    for newline in [true, false] {
        let (_dir, state) = state();
        let mut bytes = lines_of(&[e("a"), e("b")]);
        bytes.extend(future_line(&e("c")));
        if newline {
            bytes.push(b'\n');
        }
        std::fs::write(state.path().join("journal.jsonl"), &bytes).unwrap();
        let err = load(&state).unwrap_err();
        assert!(matches!(err, ConvertError::State(_)), "{err}");
        let text = err.to_string();
        assert!(text.contains("line 3"), "{text}");
        assert!(text.contains("newer Rezzer"), "{text}");
        assert!(text.contains("update Rezzer"), "{text}");
        let bounded = load_bounded(&state, u64::MAX, usize::MAX).unwrap_err();
        assert!(bounded.to_string().contains("newer Rezzer"), "{bounded}");
        assert_eq!(journal_bytes(&state), bytes, "newline {newline}");
    }
}

#[test]
fn a_whole_last_line_of_a_newer_version_is_refused() {
    let (_dir, state) = state();
    let mut newer = e("b");
    newer.v = 99;
    let bytes = lines_of(&[e("a"), newer]);
    std::fs::write(state.path().join("journal.jsonl"), &bytes).unwrap();
    let err = load(&state).unwrap_err();
    assert!(err.to_string().contains("newer Rezzer"), "{err}");
    assert_eq!(journal_bytes(&state), bytes);
}

#[test]
fn a_middle_line_of_an_unknown_kind_is_refused() {
    let (_dir, state) = state();
    let mut bytes = lines_of(&[e("a")]);
    bytes.extend(future_line(&e("b")));
    bytes.push(b'\n');
    bytes.extend(lines_of(&[e("c")]));
    std::fs::write(state.path().join("journal.jsonl"), &bytes).unwrap();
    let err = load(&state).unwrap_err();
    assert!(err.to_string().contains("line 2"), "{err}");
    assert!(err.to_string().contains("newer Rezzer"), "{err}");
    assert_eq!(journal_bytes(&state), bytes);
}

#[test]
fn a_bad_middle_line_names_its_line() {
    let (_dir, state) = state();
    let mut bytes = lines_of(&[e("a")]);
    bytes.extend_from_slice(b"{not json\n");
    bytes.extend(lines_of(&[e("c")]));
    std::fs::write(state.path().join("journal.jsonl"), bytes).unwrap();
    let err = load(&state).unwrap_err();
    assert!(matches!(err, ConvertError::State(_)));
    assert!(err.to_string().contains("line 2"), "{err}");
    assert!(err.to_string().contains("journal.jsonl"), "{err}");
    assert!(
        err.to_string().contains("convert everything again"),
        "{err}"
    );
}

#[test]
fn the_last_line_for_an_address_wins() {
    let (_dir, state) = state();
    let mut j = Journal::open(&state, Clock::steps(Duration::from_millis(1))).unwrap();
    let mut again = e("a");
    again.size = 99;
    j.append(&e("a")).unwrap();
    j.append(&e("b")).unwrap();
    j.append(&again).unwrap();
    j.finish().unwrap();
    let loaded = load(&state).unwrap();
    assert_eq!(loaded.entries.len(), 2);
    assert_eq!(loaded.entries["a"], again);
}

#[test]
fn optional_fields_are_skipped_and_the_line_has_no_time() {
    let (_dir, state) = state();
    let mut j = Journal::open(&state, Clock::steps(Duration::from_millis(1))).unwrap();
    j.append(&e("a")).unwrap();
    let text = String::from_utf8(journal_bytes(&state)).unwrap();
    assert!(
        text.starts_with("{\"v\":1,\"kind\":\"unit\",\"address\":\"a\""),
        "{text}"
    );
    assert!(!text.contains("null"), "{text}");
}

#[test]
fn compaction_is_byte_stable() {
    let (_d1, one) = state();
    let (_d2, two) = state();
    let all = [e("c"), e("a"), e("b")];
    for (state, order) in [(&one, [0usize, 1, 2]), (&two, [2, 0, 1])] {
        let mut j = Journal::open(state, Clock::steps(Duration::from_millis(1))).unwrap();
        for i in order {
            j.append(&all[i]).unwrap();
        }
        j.finish().unwrap();
        let loaded = load(state).unwrap();
        rewrite(state, &loaded.entries).unwrap();
        // A second compaction of the loaded result changes nothing.
        let again = load(state).unwrap();
        let first = journal_bytes(state);
        rewrite(state, &again.entries).unwrap();
        assert_eq!(first, journal_bytes(state));
    }
    assert_eq!(journal_bytes(&one), journal_bytes(&two));
    let text = String::from_utf8(journal_bytes(&one)).unwrap();
    let addresses: Vec<&str> = text
        .lines()
        .map(|l| {
            l.split("\"address\":\"")
                .nth(1)
                .unwrap()
                .split('"')
                .next()
                .unwrap()
        })
        .collect();
    assert_eq!(addresses, ["a", "b", "c"]);
}

#[test]
fn a_compacted_torn_journal_takes_a_new_line_cleanly() {
    let (_dir, state) = state();
    let mut bytes = lines_of(&[e("a")]);
    bytes.extend_from_slice(b"{\"v\":1,\"ki");
    std::fs::write(state.path().join("journal.jsonl"), bytes).unwrap();
    let loaded = load(&state).unwrap();
    assert!(loaded.torn);
    rewrite(&state, &loaded.entries).unwrap();
    let mut j = Journal::open(&state, Clock::steps(Duration::from_millis(1))).unwrap();
    j.append(&e("b")).unwrap();
    j.finish().unwrap();
    let again = load(&state).unwrap();
    assert!(!again.torn);
    assert_eq!(again.entries.len(), 2);
}

#[test]
fn a_shared_output_is_removed_only_when_no_entry_names_it() {
    let u1 = with_outputs("u1", &["attachment/ab.md"]);
    let u2 = with_outputs("u2", &["attachment/ab.md", "mail/k1.md"]);
    let before: BTreeMap<String, Entry> = [u1, u2.clone()]
        .into_iter()
        .map(|x| (x.address.clone(), x))
        .collect();
    let after: BTreeMap<String, Entry> = [(u2.address.clone(), u2)].into_iter().collect();
    assert!(removals(&before, &after).is_empty());
    assert_eq!(
        removals(&before, &BTreeMap::new()),
        ["attachment/ab.md", "mail/k1.md"]
    );
}

#[test]
fn journal_syncs_every_64_lines() {
    let (_dir, state) = state();
    let mut j = Journal::open(&state, Clock::steps(Duration::from_millis(1))).unwrap();
    for _ in 0..63 {
        j.append(&e("a")).unwrap();
    }
    assert_eq!(j.syncs(), 0);
    j.append(&e("a")).unwrap();
    assert_eq!(j.syncs(), 1);
    j.finish().unwrap();
    assert_eq!(j.syncs(), 2);
}

#[test]
fn journal_syncs_after_one_second() {
    let (_dir, state) = state();
    let mut j = Journal::open(&state, Clock::steps(Duration::from_millis(600))).unwrap();
    j.append(&e("a")).unwrap(); // reading 1: 600 ms
    assert_eq!(j.syncs(), 0);
    j.append(&e("a")).unwrap(); // reading 2: 1200 ms
    assert_eq!(j.syncs(), 1);
}

#[test]
fn the_clock_is_read_once_per_append() {
    let (_dir, state) = state();
    let clock = Clock::steps(Duration::from_millis(1));
    let mut j = Journal::open(&state, clock.clone()).unwrap();
    for _ in 0..5 {
        j.append(&e("a")).unwrap();
    }
    assert_eq!(clock.reads(), 5);
}

#[test]
fn a_hand_appended_line_through_open_append_loads() {
    let (_dir, state) = state();
    let mut f = state.open_append("journal.jsonl").unwrap();
    f.write_all(&lines_of(&[e("x")])).unwrap();
    assert_eq!(load(&state).unwrap().entries.len(), 1);
}

#[test]
fn a_name_with_newline_quote_and_control_stays_one_line_and_loads_back() {
    let (_dir, state) = state();
    let mut entry = e("run/a\nb\"c\u{1}d\r\u{7f}");
    entry.source = "x\ny\"z\u{0}\u{1b}[31m".to_string();
    entry.title = Some("t\u{2028}\n".to_string());
    let mut j = Journal::open(&state, Clock::steps(Duration::from_millis(1))).unwrap();
    j.append(&entry).unwrap();
    j.append(&e("b")).unwrap();
    j.finish().unwrap();
    let bytes = journal_bytes(&state);
    assert_eq!(bytes.iter().filter(|b| **b == b'\n').count(), 2);
    assert!(bytes.iter().all(|b| *b == b'\n' || *b >= 0x20));
    let loaded = load(&state).unwrap();
    assert_eq!(loaded.entries[&entry.address], entry);
    assert!(!loaded.torn);
}

#[test]
fn opening_a_journal_syncs_the_state_folder() {
    let (_dir, state) = state();
    let j = Journal::open(&state, Clock::steps(Duration::from_millis(1))).unwrap();
    assert_eq!(j.folder_syncs(), 1);
    assert_eq!(j.syncs(), 0);
}

#[test]
fn compacting_gives_a_new_handle_that_appends_to_the_new_file() {
    let (_dir, state) = state();
    let mut j = Journal::open(&state, Clock::steps(Duration::from_millis(1))).unwrap();
    j.append(&e("b")).unwrap();
    j.append(&e("a")).unwrap();
    let loaded = load(&state).unwrap();
    let mut j = compact(&state, &loaded.entries, j).unwrap();
    j.append(&e("c")).unwrap();
    j.finish().unwrap();
    assert_eq!(load(&state).unwrap().entries.len(), 3);
    assert_eq!(j.folder_syncs(), 2);
}

#[test]
fn a_leftover_compaction_temp_file_lands_in_tmp() {
    let (_dir, state) = state();
    rewrite(&state, &BTreeMap::new()).unwrap();
    // Nothing is left beside the journal in the state folder, only tmp/ was made.
    let mut names: Vec<String> = std::fs::read_dir(state.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["journal.jsonl", "tmp"]);
}

#[test]
fn a_bounded_load_counts_what_it_leaves_out() {
    let (_dir, state) = state();
    let mut bytes = lines_of(&[e("run/a"), e("run/b")]);
    // A line longer than the bound, then a good one.
    bytes.extend_from_slice(&vec![b'x'; 5000]);
    bytes.push(b'\n');
    bytes.extend_from_slice(&lines_of(&[e("run/c"), e("run/d")]));
    state
        .write_atomic(
            "journal.jsonl",
            &bytes,
            rezzer_pipeline::WriteMode::Replace,
            None,
        )
        .unwrap();
    let b = load_bounded(&state, 3, 4096).unwrap();
    assert_eq!(b.lines_read, 2);
    assert_eq!(b.lines_too_long, 1);
    assert!(b.cut);
    assert_eq!(b.loaded.entries.len(), 2);
    assert!(!b.loaded.torn);
    // A bound on lines reached before the long line: only the cut is said.
    let b = load_bounded(&state, 2, 4096).unwrap();
    assert_eq!((b.lines_read, b.lines_too_long, b.cut), (2, 0, true));
    assert!(load_bounded(&state, u64::MAX, 1 << 20).is_err());
    // The unbounded load reads the same file, and fails on the long line as before.
    assert!(load(&state).is_err());
}

// Mail lines (Task 16-1): a mail unit journals its outputs under the output root, with a
// mail line; there are no attachment or forward lines.

fn mail_line() -> MailLine {
    MailLine {
        key: "k1".to_string(),
        same_as: Some("src/inbox/k0".to_string()),
        group: Some("g".repeat(64)),
        thread: Some("t1".to_string()),
        from: vec!["anne@example.org".to_string()],
        to: vec![
            "bert@example.org".to_string(),
            "carl@example.org".to_string(),
        ],
        date: Some("2024-01-01T10:00:00+02:00".to_string()),
        utc_seconds: Some(1_704_096_000),
        in_sent: true,
        account: Some("0A1B2C3D-0000-4000-8000-00000000000A".to_string()),
        direction: Some("received".to_string()),
        replies_to: Some("k0".to_string()),
        attachments: vec![LineAttachment {
            key: "a1".to_string(),
            name: Some("notes.txt".to_string()),
            mime: "text/plain".to_string(),
        }],
        forwards: vec!["k2".to_string()],
        parts: vec![LinePart {
            id: "attachment/a1".to_string(),
            names: vec!["notes.txt".to_string()],
            rank: PartRank {
                depth: 1,
                sha256: "5".repeat(64),
                mime: "text/plain".to_string(),
                chain: vec!["k1".to_string()],
                ..PartRank::default()
            },
        }],
        forward_keys: vec!["k2".to_string()],
    }
}

#[test]
fn mail_line_round_trips_and_old_lines_read() {
    let mut entry = with_outputs("src/k1", &["mail/k1.md", "attachment/a1.md"]);
    entry.mail = Some(mail_line());
    let line = serde_json::to_string(&entry).unwrap();
    let back: Entry = serde_json::from_str(&line).unwrap();
    assert_eq!(back, entry);
    // A line without a mail (every line written before mail lines) reads, and a line of a
    // file that is no mail does not name one.
    let plain = serde_json::to_string(&e("a")).unwrap();
    assert!(!plain.contains("\"mail\""), "{plain}");
    let back: Entry = serde_json::from_str(&plain).unwrap();
    assert_eq!(back.mail, None);
    // A mail line names only what it has: empty fields are left out, and such a line reads.
    let mut bare = e("src/k3");
    bare.mail = Some(MailLine {
        key: "k3".to_string(),
        ..MailLine::default()
    });
    let line = serde_json::to_string(&bare).unwrap();
    assert!(line.ends_with(",\"mail\":{\"key\":\"k3\"}}"), "{line}");
    let back: Entry = serde_json::from_str(&line).unwrap();
    assert_eq!(back, bare);
    // Through the journal file too.
    let (_dir, state) = state();
    let mut j = Journal::open(&state, Clock::steps(Duration::from_millis(1))).unwrap();
    j.append(&entry).unwrap();
    j.append(&e("a")).unwrap();
    j.finish().unwrap();
    let loaded = load(&state).unwrap();
    assert_eq!(loaded.entries["src/k1"], entry);
    assert_eq!(loaded.entries["a"].mail, None);
}

fn out(path: &str) -> (String, String, Option<u64>) {
    (path.to_string(), "0".repeat(64), Some(7))
}

#[test]
fn outputs_elsewhere_are_still_refused() {
    // A mail unit: exactly `mail/` and `attachment/` under the output root, plain paths only.
    let (outputs, refused) = unit_outputs(
        "src/inbox",
        true,
        &[
            out("mail/k1.md"),
            out("mail/k1.parts/k1-002.md"),
            out("attachment/a1.md"),
            out("attachment/a1.assets/p.png"),
            out("x/y.md"),
            out("mailx/k1.md"),
            out("Mail/k1.md"),
            out("mail/../x.md"),
            out("mail"),
            out("k1.md"),
            out("attachment//a1.md"),
        ],
    );
    let paths: Vec<&str> = outputs.iter().map(|o| o.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "mail/k1.md",
            "mail/k1.parts/k1-002.md",
            "attachment/a1.md",
            "attachment/a1.assets/p.png"
        ]
    );
    assert_eq!(
        refused,
        [
            "x/y.md",
            "mailx/k1.md",
            "Mail/k1.md",
            "mail/../x.md",
            "mail",
            "k1.md",
            "attachment//a1.md"
        ]
    );
    // Any other unit: inside its level folder, which a `mail/` path of its own is too.
    let (outputs, refused) = unit_outputs(
        "src",
        false,
        &[out("a.txt.md"), out("mail/k1.md"), out("../x.md")],
    );
    let paths: Vec<&str> = outputs.iter().map(|o| o.path.as_str()).collect();
    assert_eq!(paths, ["src/a.txt.md", "src/mail/k1.md"]);
    assert_eq!(refused, ["../x.md"]);
}
