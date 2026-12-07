// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use rezzer_collection::{
    ConvertError, ConvertOptions, ConvertSource, Entry, Journal, JournalKind, LineAttachment,
    MailLine, Output, ProgressCell, RESERVED_AT_OUTPUT_ROOT, RunStatus, TestHooks, compact,
    convert, load, load_bounded, removals, rewrite, unit_outputs,
};
use rezzer_model::Registry;
use rezzer_pipeline::{Clock, Config, Folder, Pipeline, Request};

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
    }
}

fn with_outputs(address: &str, paths: &[&str]) -> Entry {
    let mut entry = e(address);
    entry.outputs = paths
        .iter()
        .map(|p| Output {
            path: p.to_string(),
            sha256: "00".to_string(),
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
        direction: Some("received".to_string()),
        replies_to: Some("k0".to_string()),
        attachments: vec![LineAttachment {
            key: "a1".to_string(),
            name: Some("notes.txt".to_string()),
            mime: "text/plain".to_string(),
        }],
        forwards: vec!["k2".to_string()],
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

fn out(path: &str) -> (String, String) {
    (path.to_string(), "0".repeat(64))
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

#[test]
fn refused_output_names_come_from_rezzer_mail() {
    for name in [rezzer_mail::MAIL_DIR, rezzer_mail::ATTACHMENT_DIR] {
        assert!(RESERVED_AT_OUTPUT_ROOT.contains(&name), "{name}");
    }
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.txt"), "a\n").unwrap();
    for name in ["Mail", "attachment"] {
        let output = dir.path().join(name);
        let err = match convert(&mail_pipeline(), &mail_opts(&src, &output, None)) {
            Err(err) => err,
            Ok(r) => panic!("{name} was not refused: {:?}", r.status),
        };
        let ConvertError::OutputName(message) = err else {
            panic!("{name}: {err}");
        };
        assert_eq!(
            message,
            rezzer_mail::refused_output_message(&output.display().to_string())
        );
    }
}

/// A pipeline that reads text and mail, without a cache.
fn mail_pipeline() -> Pipeline {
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

fn mail_opts(src: &Path, out: &Path, password: Option<&str>) -> ConvertOptions {
    ConvertOptions {
        source: ConvertSource::Path(src.to_path_buf()),
        output: out.to_path_buf(),
        request: Request {
            generated_at: Some("2026-12-07T10:00:00Z".to_string()),
            password: password.map(str::to_string),
            ..Request::default()
        },
        workers: 1,
        include_hidden: false,
        progress: Arc::new(ProgressCell::new()),
        hooks: TestHooks::default(),
    }
}

/// The header of a mail `id` with `extra` header lines (each ending in CRLF).
fn mail_head(id: &str, subject: &str, extra: &str) -> String {
    format!(
        "From: Anne <Anne@Example.ORG>\r\n\
         To: Bert <Bert@Example.org>, carl@example.org\r\n\
         Cc: Dora <DORA@example.org>\r\n\
         Subject: {subject}\r\n\
         Date: Mon, 1 Jan 2024 10:00:00 +0200\r\n\
         Message-ID: <{id}>\r\n\
         {extra}\
         MIME-Version: 1.0\r\n"
    )
}

/// A plain mail `id` with `extra` header lines.
fn plain_mail(id: &str, extra: &str) -> String {
    format!(
        "{}Content-Type: text/plain; charset=utf-8\r\n\r\nA short note.\r\n",
        mail_head(id, "Note", extra)
    )
}

/// A mail `id` with text attachments (name, text) and the mails `forwards` attached as
/// `message/rfc822`.
fn mail_with(id: &str, extra: &str, attachments: &[(&str, &str)], forwards: &[&str]) -> String {
    let mut text = mail_head(id, "Plans", extra);
    text.push_str(
        "Content-Type: multipart/mixed; boundary=\"b1\"\r\n\r\n--b1\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\r\nThe plans are attached.\r\n",
    );
    for (name, body) in attachments {
        text.push_str(&format!(
            "--b1\r\nContent-Type: text/plain; charset=utf-8; name=\"{name}\"\r\n\
             Content-Disposition: attachment; filename=\"{name}\"\r\n\r\n{body}\r\n"
        ));
    }
    for inner in forwards {
        text.push_str(&format!(
            "--b1\r\nContent-Type: message/rfc822\r\n\r\n{inner}\r\n"
        ));
    }
    text.push_str("--b1--\r\n");
    text
}

fn run_lines(run_dir: &Path) -> BTreeMap<String, Entry> {
    let text = std::fs::read_to_string(run_dir.join(".rezzer/journal.jsonl")).unwrap();
    text.lines()
        .map(|l| serde_json::from_str::<Entry>(l).unwrap())
        .map(|e| (e.address.clone(), e))
        .collect()
}

/// Every file under `dir`, relative to `base`, with `/` between the parts.
fn files_under(base: &Path, dir: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut stack = vec![base.join(dir)];
    while let Some(at) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&at) else {
            continue;
        };
        for entry in entries {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let rel = path.strip_prefix(base).unwrap();
                let parts: Vec<String> = rel
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect();
                found.insert(parts.join("/"));
            }
        }
    }
    found
}

fn sha256_of(path: &Path) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(std::fs::read(path).unwrap())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[test]
fn mail_outputs_are_journalled_root_relative() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(src.join("inbox")).unwrap();
    let output = dir.path().join("out");
    let inner = plain_mail("inner@example.org", "");
    std::fs::write(
        src.join("inbox/note.eml"),
        mail_with(
            "reply@example.org",
            "In-Reply-To: <parent@example.org>\r\n\
             References: <root@example.org> <parent@example.org>\r\n",
            &[("notes.txt", "Q4 went well.")],
            &[&inner],
        ),
    )
    .unwrap();
    std::fs::write(
        src.join("inbox/parent.eml"),
        plain_mail("parent@example.org", ""),
    )
    .unwrap();
    std::fs::write(src.join("readme.txt"), "Read me.\n").unwrap();
    let r = convert(&mail_pipeline(), &mail_opts(&src, &output, None)).unwrap();
    assert_eq!(r.status, RunStatus::Done, "{:?}", r.message);
    assert_eq!(r.summary.read, 3, "{:?}", r.summary);
    let lines = run_lines(&r.run_dir);
    let units: Vec<&Entry> = lines
        .values()
        .filter(|e| e.kind == JournalKind::Unit)
        .collect();
    // One line per file: no line for the attachment or the forward.
    assert_eq!(units.len(), 3, "{units:#?}");
    let note = &lines["src/inbox/note.eml"];
    let parent = &lines["src/inbox/parent.eml"];
    let readme = &lines["src/readme.txt"];
    // Any other file stays in its level folder; a mail writes nothing there.
    assert_eq!(
        readme
            .outputs
            .iter()
            .map(|o| o.path.as_str())
            .collect::<Vec<_>>(),
        ["src/readme.txt.md"]
    );
    assert_eq!(readme.mail, None);
    assert!(!r.run_dir.join("inbox").join("note.eml.md").exists());
    let line = note.mail.as_ref().expect("a mail line");
    let key = &line.key;
    assert_eq!(note.outputs[0].path, format!("mail/{key}.md"));
    for o in &note.outputs {
        assert!(
            o.path.starts_with("mail/") || o.path.starts_with("attachment/"),
            "{}",
            o.path
        );
        assert_eq!(o.sha256, sha256_of(&output.join(&o.path)), "{}", o.path);
    }
    assert!(
        std::fs::read_to_string(output.join(format!("mail/{key}.md")))
            .unwrap()
            .contains(key.as_str())
    );
    // Every file a mail produced is an output of that mail's line (S3), and nothing else is
    // under mail/ and attachment/.
    let named: BTreeSet<String> = note
        .outputs
        .iter()
        .chain(&parent.outputs)
        .map(|o| o.path.clone())
        .collect();
    let mut on_disk = files_under(&output, "mail");
    on_disk.extend(files_under(&output, "attachment"));
    assert_eq!(named, on_disk);
    // The line holds the mail's own facts: addresses only, lowercased, To and Cc together.
    let parent_key = &parent.mail.as_ref().expect("a mail line").key;
    assert_eq!(line.from, ["anne@example.org"]);
    assert_eq!(
        line.to,
        ["bert@example.org", "carl@example.org", "dora@example.org"]
    );
    assert_eq!(line.date.as_deref(), Some("2024-01-01T10:00:00+02:00"));
    assert_eq!(line.utc_seconds, Some(1_704_096_000));
    assert_eq!(line.replies_to.as_ref(), Some(parent_key));
    assert!(
        line.thread
            .as_ref()
            .is_some_and(|t| t != key && t != parent_key)
    );
    assert_eq!(line.direction, None);
    assert_eq!((line.same_as.as_ref(), line.group.as_ref()), (None, None));
    assert_eq!(line.attachments.len(), 1, "{:?}", line.attachments);
    let a = &line.attachments[0];
    assert_eq!(
        (a.name.as_deref(), a.mime.as_str()),
        (Some("notes.txt"), "text/plain")
    );
    assert!(named.contains(&format!("attachment/{}.md", a.key)));
    assert_eq!(line.forwards.len(), 1, "{:?}", line.forwards);
    assert!(named.contains(&format!("mail/{}.md", line.forwards[0])));
    assert_eq!(note.format, Some(rezzer_model::FormatId::Eml));
    // The level's overview points into mail/ from its folder.
    let overview = std::fs::read_to_string(r.run_dir.join("inbox/_overview.md")).unwrap();
    assert!(
        overview.contains(&format!("(../../mail/{key}.md)")),
        "{overview}"
    );
    // A second run reads nothing again and keeps the lines.
    let again = convert(&mail_pipeline(), &mail_opts(&src, &output, None)).unwrap();
    assert_eq!(
        (again.summary.read, again.summary.unchanged),
        (0, 3),
        "{:?}",
        again.summary
    );
    assert_eq!(run_lines(&again.run_dir)["src/inbox/note.eml"], *note);
}

/// Carry 2: a second name for the same bytes in one mail is only in the mail's facts. The line
/// lists the attachment once, by key, with its first name in mail order; the attachment's
/// document keeps both names.
#[test]
fn same_bytes_under_two_names_are_one_line_attachment_with_every_name_kept() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let output = dir.path().join("out");
    std::fs::write(
        src.join("twice.eml"),
        mail_with(
            "twice@example.org",
            "",
            &[("zeta.txt", "Same text."), ("alpha.txt", "Same text.")],
            &[],
        ),
    )
    .unwrap();
    let r = convert(&mail_pipeline(), &mail_opts(&src, &output, None)).unwrap();
    assert_eq!(r.status, RunStatus::Done, "{:?}", r.message);
    let lines = run_lines(&r.run_dir);
    let line = lines["src/twice.eml"].mail.clone().expect("a mail line");
    assert_eq!(line.attachments.len(), 1, "{:?}", line.attachments);
    let a = &line.attachments[0];
    assert_eq!(a.name.as_deref(), Some("zeta.txt"));
    let doc = std::fs::read_to_string(output.join(format!("attachment/{}.md", a.key))).unwrap();
    let names = doc
        .lines()
        .find(|l| l.starts_with("attachment_names:"))
        .unwrap_or_else(|| panic!("{doc}"));
    assert_eq!(names, "attachment_names: [\"alpha.txt\", \"zeta.txt\"]");
}

/// An encrypted mail (PGP/MIME) as the reader sees it.
fn encrypted_mail() -> String {
    format!(
        "{}Content-Type: multipart/encrypted; protocol=\"application/pgp-encrypted\"; \
         boundary=\"e\"\r\n\r\n--e\r\nContent-Type: application/pgp-encrypted\r\n\r\n\
         Version: 1\r\n--e\r\nContent-Type: application/octet-stream\r\n\r\n\
         -----BEGIN PGP MESSAGE-----\r\nhQEMA1234\r\n-----END PGP MESSAGE-----\r\n--e--\r\n",
        mail_head("secret@example.org", "Secret", "")
    )
}

#[test]
fn encrypted_mail_is_not_read_again_for_a_password() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let output = dir.path().join("out");
    std::fs::write(src.join("secret.eml"), encrypted_mail()).unwrap();
    let reads = Arc::new(AtomicUsize::new(0));
    let counted = |password: &str| {
        let mut opts = mail_opts(&src, &output, Some(password));
        let reads = reads.clone();
        opts.hooks.before_read = Some(Arc::new(move |_: &str| {
            reads.fetch_add(1, Ordering::SeqCst);
        }));
        opts
    };
    let p = mail_pipeline();
    let first = convert(&p, &counted("pw-one-731")).unwrap();
    assert_eq!(first.status, RunStatus::Done, "{:?}", first.message);
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    let lines = run_lines(&first.run_dir);
    let line = &lines["src/secret.eml"];
    assert!(line.mail.is_some(), "{line:?}");
    assert_ne!(line.completeness.as_deref(), Some("complete"), "{line:?}");
    assert!(line.losses > 0, "{line:?}");
    assert!(!line.encrypted, "{line:?}");
    reads.store(0, Ordering::SeqCst);
    let second = convert(&p, &counted("pw-two-731")).unwrap();
    assert_eq!(reads.load(Ordering::SeqCst), 0);
    assert_eq!(second.summary.unchanged, 1, "{:?}", second.summary);
}

/// A build without the mail reader reads no mail units: the `.eml` is a unit like any other,
/// in its level folder, and nothing is written under mail/.
#[test]
fn without_the_mail_reader_a_mail_file_is_no_mail_unit() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let output = dir.path().join("out");
    std::fs::write(src.join("note.eml"), plain_mail("solo@example.org", "")).unwrap();
    let mut registry = Registry::new();
    registry.register(Box::new(rezzer_read_text::TextReader));
    let p = Pipeline::new(
        Config {
            cache: false,
            ..Config::default()
        },
        registry,
    );
    let r = convert(&p, &mail_opts(&src, &output, None)).unwrap();
    let lines = run_lines(&r.run_dir);
    let line = &lines["src/note.eml"];
    assert_eq!(line.mail, None, "{line:?}");
    assert!(
        line.outputs.iter().all(|o| o.path.starts_with("src/")),
        "{line:?}"
    );
    assert!(!output.join("mail").exists());
}

/// A mail unit's files are durable before its line: the folders under mail/ and attachment/
/// and the output root are synced before the append. A line that cannot be journalled leaves
/// none of the files its read made.
#[test]
fn mail_files_are_synced_before_the_line_and_removed_when_it_fails() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let output = dir.path().join("out");
    std::fs::write(
        src.join("note.eml"),
        mail_with(
            "sync@example.org",
            "",
            &[("notes.txt", "Q4 went well.")],
            &[],
        ),
    )
    .unwrap();
    let events = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let mut opts = mail_opts(&src, &output, None);
    let seen = events.clone();
    opts.hooks.events = Some(Arc::new(move |what: &str| {
        seen.lock().unwrap().push(what.to_string());
    }));
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(r.status, RunStatus::Done, "{:?}", r.message);
    let events = events.lock().unwrap().clone();
    let at = |what: &str| {
        events
            .iter()
            .position(|e| e == what)
            .unwrap_or_else(|| panic!("no {what} in {events:#?}"))
    };
    let root = output.clone();
    let append = at("append src/note.eml");
    for folder in [root.join("mail"), root.join("attachment"), root.clone()] {
        assert!(
            at(&format!("sync {}", folder.display())) < append,
            "{events:#?}"
        );
    }

    // The same mail into a fresh output whose journal append fails: the run stops and the
    // files the read made are gone again.
    let output = dir.path().join("out2");
    let mut opts = mail_opts(&src, &output, None);
    opts.hooks.journal_error = Some(Arc::new(|key: &str| {
        (key == "src/note.eml").then(|| "the disk is full".to_string())
    }));
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_ne!(r.status, RunStatus::Done);
    let mut left = files_under(&output, "mail");
    left.extend(files_under(&output, "attachment"));
    assert!(left.is_empty(), "{left:?}");
}

/// Carry 5: the account's addresses never reach the journal. The line keeps the mail's own
/// header addresses; `direction` is the only trace of the setting.
#[test]
fn account_addresses_are_not_journalled() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let output = dir.path().join("out");
    std::fs::write(src.join("note.eml"), plain_mail("acct@example.org", "")).unwrap();
    let mut opts = mail_opts(&src, &output, None);
    opts.request.account_addresses = Some(vec!["Owner@Example.NET".to_string()]);
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(r.status, RunStatus::Done, "{:?}", r.message);
    let journal = std::fs::read_to_string(r.run_dir.join(".rezzer/journal.jsonl")).unwrap();
    assert!(
        !journal.to_lowercase().contains("owner@example.net"),
        "{journal}"
    );
    let line = run_lines(&r.run_dir)["src/note.eml"].mail.clone().unwrap();
    assert_eq!(line.direction.as_deref(), Some("received"));
    assert_eq!(line.from, ["anne@example.org"]);
}

/// An `.eml` member of a ZIP archive is a mail unit too: its files go under the output root.
#[test]
fn a_mail_member_of_an_archive_is_a_mail_unit() {
    use std::io::Write as _;
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let output = dir.path().join("out");
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    w.start_file("note.eml", zip::write::SimpleFileOptions::default())
        .unwrap();
    w.write_all(plain_mail("member@example.org", "").as_bytes())
        .unwrap();
    std::fs::write(src.join("a.zip"), w.finish().unwrap().into_inner()).unwrap();
    let r = convert(&mail_pipeline(), &mail_opts(&src, &output, None)).unwrap();
    assert_eq!(r.status, RunStatus::Done, "{:?}", r.message);
    let lines = run_lines(&r.run_dir);
    let mails: Vec<&Entry> = lines.values().filter(|e| e.mail.is_some()).collect();
    assert_eq!(mails.len(), 1, "{lines:#?}");
    let key = &mails[0].mail.as_ref().unwrap().key;
    assert_eq!(
        mails[0]
            .outputs
            .iter()
            .map(|o| o.path.as_str())
            .collect::<Vec<_>>(),
        [format!("mail/{key}.md")]
    );
    assert!(output.join(format!("mail/{key}.md")).is_file());
    assert!(
        files_under(&r.run_dir, "")
            .iter()
            .all(|p| !p.contains("note.eml"))
    );
}

/// A line written before mail units (the `.eml` read into its level folder) is read again, so
/// the mail moves to mail/ and its old file is removed; it never stays in the old layout.
#[test]
fn an_old_level_line_of_a_mail_is_read_again() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let output = dir.path().join("out");
    std::fs::write(src.join("note.eml"), plain_mail("old@example.org", "")).unwrap();
    let p = mail_pipeline();
    let r = convert(&p, &mail_opts(&src, &output, None)).unwrap();
    // Make the line look like one of an older Rezzer.
    let journal = r.run_dir.join(".rezzer/journal.jsonl");
    let mut lines = run_lines(&r.run_dir);
    let line = lines.get_mut("src/note.eml").unwrap();
    line.mail = None;
    line.outputs = vec![Output {
        path: "src/note.eml.md".to_string(),
        sha256: "0".repeat(64),
    }];
    std::fs::write(r.run_dir.join("note.eml.md"), "an old read\n").unwrap();
    let text: String = lines
        .values()
        .map(|e| format!("{}\n", serde_json::to_string(e).unwrap()))
        .collect();
    std::fs::write(&journal, text).unwrap();
    let reads = Arc::new(AtomicUsize::new(0));
    let mut opts = mail_opts(&src, &output, None);
    let counter = reads.clone();
    opts.hooks.before_read = Some(Arc::new(move |_: &str| {
        counter.fetch_add(1, Ordering::SeqCst);
    }));
    let again = convert(&p, &opts).unwrap();
    assert_eq!(again.status, RunStatus::Done, "{:?}", again.message);
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    let line = &run_lines(&again.run_dir)["src/note.eml"];
    assert!(line.mail.is_some(), "{line:?}");
    assert!(!again.run_dir.join("note.eml.md").exists());
}
