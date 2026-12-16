// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Mail units in folder runs (built with the `mail` feature): a mail is written under the
//! output root and its line names every file its read made.

#![cfg(feature = "mail")]

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use rezzer_collection::{
    ConvertError, ConvertOptions, ConvertSource, Entry, JournalKind, Output, ProgressCell,
    RESERVED_AT_OUTPUT_ROOT, RunStatus, TestHooks, convert,
};
use rezzer_model::Registry;
use rezzer_pipeline::{Config, Pipeline, Request};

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
    // A mail at the run root links one folder up from the root overview.
    let overview = std::fs::read_to_string(r.run_dir.join("_overview.md")).unwrap();
    assert!(
        overview.contains(&format!("(../mail/{}.md)", line.key)),
        "{overview}"
    );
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
/// none of the mail's own files.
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
    // mail's own document is gone again, and so is its attachment, which no line names (one
    // that another line names stays; review 18b Minor 9).
    let output = dir.path().join("out2");
    let mut opts = mail_opts(&src, &output, None);
    opts.hooks.journal_error = Some(Arc::new(|key: &str| {
        (key == "src/note.eml").then(|| "the disk is full".to_string())
    }));
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_ne!(r.status, RunStatus::Done);
    assert!(files_under(&output, "mail").is_empty());
    assert!(files_under(&output, "attachment").is_empty());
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
        size: None,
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

/// The SHA-256 of `bytes`, lowercase hex.
fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Waits until `flag` is set, at most ten seconds.
fn wait_for(flag: &AtomicBool) {
    let start = Instant::now();
    while !flag.load(Ordering::SeqCst) && start.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Review finding M2: a panic in a mail unit's read gives a failed line, as for any unit; the
/// mail's own document is removed and the run goes on.
#[test]
fn a_panic_in_a_mail_read_gives_a_failed_line() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let output = dir.path().join("out");
    std::fs::write(src.join("bad.eml"), plain_mail("bad@example.org", "")).unwrap();
    std::fs::write(src.join("good.eml"), plain_mail("good@example.org", "")).unwrap();
    let mut opts = mail_opts(&src, &output, None);
    opts.hooks.after_run_into = Some(Arc::new(|address: &str| {
        if address == "src/bad.eml" {
            panic!("a test makes the mail read stop");
        }
    }));
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(r.status, RunStatus::Done, "{:?}", r.message);
    let lines = run_lines(&r.run_dir);
    let bad = &lines["src/bad.eml"];
    assert_eq!(bad.completeness.as_deref(), Some("failed"), "{bad:?}");
    assert_eq!(
        bad.why.as_deref(),
        Some("the read stopped with an internal error")
    );
    assert!(bad.outputs.is_empty(), "{bad:?}");
    assert!(lines["src/good.eml"].mail.is_some());
    // Only the good mail's document is left.
    assert_eq!(files_under(&output, "mail").len(), 1);
}

/// Review findings M3 and M5: a mail unit whose read wrote a path outside mail/ and
/// attachment/ fails with the reason, and the refused file is removed, never left in no line.
#[test]
fn a_mail_unit_writing_elsewhere_fails_and_leaves_no_file() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let output = dir.path().join("out");
    std::fs::write(src.join("note.eml"), plain_mail("else@example.org", "")).unwrap();
    let mut opts = mail_opts(&src, &output, None);
    opts.hooks.mail_written = Some(Arc::new(|_: &str, root: &Path, written: &mut Vec<_>| {
        std::fs::create_dir_all(root.join("x")).unwrap();
        std::fs::write(root.join("x/y.md"), "elsewhere\n").unwrap();
        written.push(rezzer_pipeline::WrittenFile {
            path: "x/y.md".to_string(),
            sha256: sha256_hex(b"elsewhere\n"),
            size: 10,
            written: rezzer_pipeline::Written::Created,
        });
    }));
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(r.status, RunStatus::Done, "{:?}", r.message);
    let line = &run_lines(&r.run_dir)["src/note.eml"];
    assert_eq!(line.completeness.as_deref(), Some("failed"), "{line:?}");
    assert!(
        line.why
            .as_deref()
            .is_some_and(|w| w.contains("is not inside mail/ or attachment/")),
        "{line:?}"
    );
    assert!(line.outputs.iter().all(|o| o.path != "x/y.md"), "{line:?}");
    assert!(!output.join("x/y.md").exists());
    assert!(!output.join("x").exists());
}

/// Review finding M5: files nested in a bundle (an attachment split into parts) are outputs
/// of the mail's line too, and nothing under mail/ or attachment/ is left out.
#[test]
fn nested_files_of_an_attachment_are_outputs_of_the_mail() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let output = dir.path().join("out");
    let long: String = (0..1500)
        .map(|i| format!("Line {i} of the long notes about the quarter.\r\n\r\n"))
        .collect();
    std::fs::write(
        src.join("long.eml"),
        mail_with("long@example.org", "", &[("long.txt", &long)], &[]),
    )
    .unwrap();
    let mut opts = mail_opts(&src, &output, None);
    opts.request.part_size = Some(2500);
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(r.status, RunStatus::Done, "{:?}", r.message);
    let line = &run_lines(&r.run_dir)["src/long.eml"];
    assert!(
        line.outputs
            .iter()
            .any(|o| o.path.starts_with("attachment/") && o.path.contains(".parts/")),
        "{line:?}"
    );
    let named: BTreeSet<String> = line.outputs.iter().map(|o| o.path.clone()).collect();
    let mut on_disk = files_under(&output, "mail");
    on_disk.extend(files_under(&output, "attachment"));
    assert_eq!(named, on_disk);
}

/// Carry 3 and review finding M5: an attachment that is not read (no reader for its format in
/// this build) still has its document at its key, and that file is an output of the line. (A
/// failed stub needs a part over the file limit inside a mail under it, which one mail cannot
/// give; stubs reach the line through the same list.)
#[test]
fn an_unread_attachment_document_is_an_output_of_the_mail() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let output = dir.path().join("out");
    let pdf = b"%PDF-1.4\n1 0 obj << /Type /Catalog >> endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n";
    let encoded = base64_of(pdf);
    let mut text = mail_head("pdf@example.org", "A file", "");
    text.push_str(&format!(
        "Content-Type: multipart/mixed; boundary=\"b\"\r\n\r\n--b\r\n\
         Content-Type: text/plain\r\n\r\nThe file.\r\n--b\r\n\
         Content-Type: application/pdf; name=\"x.pdf\"\r\n\
         Content-Disposition: attachment; filename=\"x.pdf\"\r\n\
         Content-Transfer-Encoding: base64\r\n\r\n{encoded}\r\n--b--\r\n"
    ));
    std::fs::write(src.join("pdf.eml"), text).unwrap();
    let r = convert(&mail_pipeline(), &mail_opts(&src, &output, None)).unwrap();
    assert_eq!(r.status, RunStatus::Done, "{:?}", r.message);
    let line = &run_lines(&r.run_dir)["src/pdf.eml"];
    let mail = line.mail.as_ref().unwrap();
    assert_eq!(mail.attachments.len(), 1, "{mail:?}");
    let path = format!("attachment/{}.md", mail.attachments[0].key);
    assert!(line.outputs.iter().any(|o| o.path == path), "{line:?}");
    let doc = std::fs::read_to_string(output.join(&path)).unwrap();
    assert!(doc.contains("Rezzer can't read this format yet."), "{doc}");
    assert_eq!(line.completeness.as_deref(), Some("partial"), "{line:?}");
}

/// Standard base64 with padding, in lines of 76.
fn base64_of(bytes: &[u8]) -> String {
    const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ABC[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out.as_bytes()
        .chunks(76)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join("\r\n")
}

/// Reads `a.eml` and `b.eml` with two workers: `a.eml` waits until `b.eml` has written its
/// files, `b.eml` waits until `a.eml`'s line is appended and then cancels, so `b.eml`'s read is
/// cut after `a.eml` was journalled with what it found.
fn cut_b_after_a_is_journalled(
    a: &str,
    b: &str,
) -> (
    tempfile::TempDir,
    std::path::PathBuf,
    rezzer_collection::RunReport,
) {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let output = dir.path().join("out");
    std::fs::write(src.join("a.eml"), a).unwrap();
    std::fs::write(src.join("b.eml"), b).unwrap();
    let mut opts = mail_opts(&src, &output, None);
    opts.workers = 2;
    let cancel = opts.request.cancel.clone();
    let b_written = Arc::new(AtomicBool::new(false));
    let a_appended = Arc::new(AtomicBool::new(false));
    {
        let b_written = b_written.clone();
        opts.hooks.before_read = Some(Arc::new(move |address: &str| {
            if address == "src/a.eml" {
                wait_for(&b_written);
            }
        }));
    }
    {
        let b_written = b_written.clone();
        let a_appended = a_appended.clone();
        opts.hooks.after_run_into = Some(Arc::new(move |address: &str| {
            if address == "src/b.eml" {
                b_written.store(true, Ordering::SeqCst);
                wait_for(&a_appended);
                cancel.cancel();
            }
        }));
    }
    {
        let a_appended = a_appended.clone();
        opts.hooks.events = Some(Arc::new(move |what: &str| {
            if what == "append src/a.eml" {
                a_appended.store(true, Ordering::SeqCst);
            }
        }));
    }
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert!(a_appended.load(Ordering::SeqCst));
    assert_ne!(r.status, RunStatus::Done, "{:?}", r.message);
    (dir, output, r)
}

/// Re-review finding N1, under the derived phase (Task 18b): `b.eml` is also forwarded inside
/// `a.eml`. The unit wins: `a.eml` does not read the forward, so its line never names `b.eml`'s
/// document. When `b.eml`'s read is cut after `a.eml` was journalled, `b.eml`'s document goes
/// with it (no line names it), and the resumed run reads `b.eml` and names it.
#[test]
fn a_cut_mail_that_another_mail_forwards_is_read_on_resume() {
    let inner = plain_mail("inner@example.org", "");
    let wrapper = mail_with("wrap@example.org", "", &[], &[&inner]);
    let (dir, output, r) = cut_b_after_a_is_journalled(&wrapper, &inner);
    let lines = run_lines(&r.run_dir);
    let a = &lines["src/a.eml"];
    assert!(!lines.contains_key("src/b.eml"), "{lines:#?}");
    let forward = a.mail.as_ref().unwrap().forwards[0].clone();
    let path = format!("mail/{forward}.md");
    assert!(a.outputs.iter().all(|o| o.path != path), "{a:?}");
    for e in lines.values() {
        for o in &e.outputs {
            assert!(output.join(&o.path).is_file(), "{} is gone", o.path);
        }
    }
    let src = dir.path().join("src");
    let r = convert(&mail_pipeline(), &mail_opts(&src, &output, None)).unwrap();
    assert_eq!(r.status, RunStatus::Done, "{:?}", r.message);
    let lines = run_lines(&r.run_dir);
    assert!(
        lines["src/b.eml"].outputs.iter().any(|o| o.path == path),
        "{lines:#?}"
    );
    assert!(lines["src/a.eml"].outputs.iter().all(|o| o.path != path));
    assert!(output.join(&path).is_file());
}

/// Re-review finding N2: a mail unit's clean-up never removes the shared mail/ folder, even
/// when it is empty after it.
#[test]
fn a_cut_mail_leaves_the_mail_folder() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let output = dir.path().join("out");
    std::fs::write(src.join("a.eml"), plain_mail("alone@example.org", "")).unwrap();
    let mut opts = mail_opts(&src, &output, None);
    let cancel = opts.request.cancel.clone();
    opts.hooks.after_run_into = Some(Arc::new(move |_: &str| cancel.cancel()));
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_ne!(r.status, RunStatus::Done);
    assert!(files_under(&output, "mail").is_empty());
    assert!(output.join("mail").is_dir());
}

/// Mails read from files with dates in other offsets list in the order of their instants
/// (`mimeparts` turns each date into UTC seconds), a mail without a date last.
#[test]
fn a_mailbox_lists_its_mails_by_instant() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let output = dir.path().join("out");
    let dated = |id: &str, date: Option<&str>| {
        let date = date.map_or_else(String::new, |d| format!("Date: {d}\r\n"));
        format!(
            "From: anne@example.org\r\nTo: bert@example.org\r\nSubject: Note\r\n{date}\
             Message-ID: <{id}>\r\nMIME-Version: 1.0\r\n\
             Content-Type: text/plain; charset=utf-8\r\n\r\nA note.\r\n"
        )
    };
    // 09:00 UTC, 08:30 UTC, no date, 08:00 UTC.
    for (name, id, date) in [
        (
            "a.eml",
            "a@example.org",
            Some("Mon, 1 Jan 2024 09:00:00 +0000"),
        ),
        (
            "b.eml",
            "b@example.org",
            Some("Mon, 1 Jan 2024 07:30:00 -0100"),
        ),
        ("c.eml", "c@example.org", None),
        (
            "d.eml",
            "d@example.org",
            Some("Mon, 1 Jan 2024 10:00:00 +0200"),
        ),
    ] {
        std::fs::write(src.join(name), dated(id, date)).unwrap();
    }
    let r = convert(&mail_pipeline(), &mail_opts(&src, &output, None)).unwrap();
    assert_eq!(r.status, RunStatus::Done, "{:?}", r.message);
    let nav = rezzer_collection::Nav::open(&output, &rezzer_limits::Limits::default()).unwrap();
    let page = nav.list(Some("src"), 1).unwrap();
    let order: Vec<&str> = page.items.iter().map(|i| i.address.as_str()).collect();
    assert_eq!(order, ["src/d.eml", "src/b.eml", "src/a.eml", "src/c.eml"]);
}

/// Final wave B (carry of Task 16-1): a derived part that is not read leaves its failed
/// document at its key, and that stub is an output of the mail's line like any other part
/// (named, on disk, nothing unnamed). No config limit makes a part of a mail fail its read
/// (every part is bounded by the same file limit as its mail), so the part's spilled bytes are
/// changed while the run waits to read it.
#[test]
fn a_stub_of_a_part_not_read_is_an_output_of_the_mail() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let output = dir.path().join("out");
    std::fs::write(
        src.join("a.eml"),
        mail_with(
            "stub-line@example.org",
            "",
            &[("notes.txt", "Q4 went well.")],
            &[],
        ),
    )
    .unwrap();
    let mut opts = mail_opts(&src, &output, None);
    let spills = output.join("src/.rezzer/tmp/derived");
    let changed = Arc::new(AtomicBool::new(false));
    let flag = changed.clone();
    opts.hooks.events = Some(Arc::new(move |event: &str| {
        if !event.starts_with("derived attachment/") {
            return;
        }
        for e in std::fs::read_dir(&spills).unwrap() {
            std::fs::write(e.unwrap().path(), b"Other bytes.").unwrap();
            flag.store(true, Ordering::SeqCst);
        }
    }));
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert!(changed.load(Ordering::SeqCst), "no spill was met");
    let line = &run_lines(&r.run_dir)["src/a.eml"];
    let mail = line.mail.as_ref().unwrap();
    let path = format!("attachment/{}.md", mail.attachments[0].key);
    assert!(line.outputs.iter().any(|o| o.path == path), "{line:?}");
    let stub = std::fs::read_to_string(output.join(&path)).unwrap();
    assert!(stub.contains("changed since its mail was read"), "{stub}");
    let named: BTreeSet<String> = line.outputs.iter().map(|o| o.path.clone()).collect();
    let mut on_disk = files_under(&output, "mail");
    on_disk.extend(files_under(&output, "attachment"));
    assert_eq!(named, on_disk);
}
