// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The copy choice of a run (built with the `mail` feature): copies of one mail across
//! mailboxes and folders give one document, read from one copy; the other copies get a line
//! that names it (`same_as`). The folders of every copy, the account's addresses from the Sent
//! mailboxes and the direction fixed at the first read. The stores are built here; no real
//! mail is read.

#![cfg(feature = "mail")]

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use rezzer_collection::{
    ConvertOptions, ConvertSource, Entry, JournalKind, ProgressCell, RunReport, RunStatus,
    TestHooks, convert, derived_reads, header_blocks_read, mails_read_again, mbox_bytes_split,
    members_unpacked, messages_hashed,
};
use rezzer_model::Registry;
use rezzer_pipeline::{Config, Pipeline, Request};
use rezzer_read_mail::SourceFormat;

/// A mail with the Message-ID `id`, from `from`, delivered at `received` (no `Received` field
/// when empty), with `extra` header lines and the body `body`.
fn msg(id: &str, from: &str, received: &str, extra: &str, body: &str) -> String {
    let received = if received.is_empty() {
        String::new()
    } else {
        format!("Received: from mx.example.org by mail.example.org; {received}\r\n")
    };
    format!(
        "{received}From: Someone <{from}>\r\n\
         To: bert@example.org\r\n\
         {extra}\
         Subject: The plan\r\n\
         Date: Mon, 1 Jan 2024 10:00:00 +0200\r\n\
         Message-ID: <{id}>\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\r\n{body}\r\n"
    )
}

/// The three copies of the Review Focus case: the received copy (delivered first), the sent
/// copy with a Bcc field and no `Received`, and a mailing list copy with a footer (delivered
/// later).
fn review_copies(id: &str) -> (String, String, String) {
    let from = "anne@example.org";
    let inbox = msg(id, from, "Tue, 2 Jan 2024 08:00:00 +0000", "", "The plan.");
    let sent = msg(id, from, "", "Bcc: carl@example.org\r\n", "The plan.");
    let list = msg(
        id,
        from,
        "Tue, 2 Jan 2024 09:00:00 +0000",
        "List-Id: <plans.example.org>\r\n",
        "The plan.\r\n-- \r\nLIST FOOTER: unsubscribe here",
    );
    (inbox, sent, list)
}

fn put(root: &Path, rel: &str, bytes: &[u8]) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn maildir(root: &Path, rel: &str) {
    for sub in ["cur", "new", "tmp"] {
        std::fs::create_dir_all(root.join(rel).join(sub)).unwrap();
    }
}

/// An `.emlx` file: the count line, the message and a property list.
fn emlx(message: &str) -> Vec<u8> {
    let mut file = format!("{}\n", message.len()).into_bytes();
    file.extend_from_slice(message.as_bytes());
    file.extend_from_slice(
        b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\
          <key>flags</key><integer>1</integer></dict></plist>\n",
    );
    file
}

fn key_of(bytes: &str) -> String {
    rezzer_read_mail::message_key(bytes.as_bytes(), "m", SourceFormat::Eml)
        .unwrap()
        .key
}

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

fn opts(src: &Path, out: &Path, workers: usize) -> ConvertOptions {
    ConvertOptions {
        source: ConvertSource::Path(src.to_path_buf()),
        output: out.to_path_buf(),
        request: Request {
            generated_at: Some("2026-12-07T10:00:00Z".to_string()),
            ..Request::default()
        },
        workers,
        include_hidden: false,
        progress: Arc::new(ProgressCell::new()),
        hooks: TestHooks::default(),
    }
}

fn final_lines(run_dir: &Path) -> BTreeMap<String, Entry> {
    std::fs::read_to_string(run_dir.join(".rezzer/journal.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str::<Entry>(l).unwrap())
        .map(|e| (e.address.clone(), e))
        .collect()
}

/// The mail unit lines of the journal's final state: (address, line).
fn mail_lines(run_dir: &Path) -> Vec<(String, Entry)> {
    final_lines(run_dir)
        .into_iter()
        .filter(|(_, e)| e.kind == JournalKind::Unit && e.mail.is_some())
        .collect()
}

/// No output path is named by two lines of the journal's final state (in `outputs` or
/// `pending`), every output a line names is on disk, and every file under `mail/` and
/// `attachment/` is named by a line: no unnamed file is left behind.
fn one_owner(r: &RunReport, out: &Path) {
    let mut owner: BTreeMap<String, String> = BTreeMap::new();
    for (address, e) in final_lines(&r.run_dir) {
        for o in &e.outputs {
            if let Some(other) = owner.insert(o.path.clone(), address.clone()) {
                panic!("{} is named by {other} and {address}", o.path);
            }
            if o.path.starts_with("mail/") || o.path.starts_with("attachment/") {
                assert!(out.join(&o.path).is_file(), "{} is not there", o.path);
            }
        }
        for o in &e.pending {
            if let Some(other) = owner.insert(o.path.clone(), address.clone()) {
                panic!("{} is named by {other} and {address} (pending)", o.path);
            }
        }
    }
    for top in ["mail", "attachment"] {
        for file in files_under(&out.join(top)) {
            let rel = file
                .strip_prefix(out)
                .unwrap()
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            assert!(owner.contains_key(&rel), "{rel} is named by no line");
        }
    }
}

/// Every file under `dir`, at any depth.
fn files_under(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return files;
    };
    for entry in entries {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(files_under(&path));
        } else {
            files.push(path);
        }
    }
    files
}

fn mail_names(out: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(out.join("mail"))
        .map(|d| {
            d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .filter(|n| n.ends_with(".md"))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

fn doc_of(out: &Path, key: &str) -> String {
    std::fs::read_to_string(out.join(format!("mail/{key}.md")))
        .unwrap_or_else(|e| panic!("no document of {key}: {e}"))
}

fn tags_of(doc: &str) -> &str {
    doc.lines().find(|l| l.starts_with("tags:")).unwrap_or("")
}

fn line_of<'d>(doc: &'d str, key: &str) -> &'d str {
    doc.lines()
        .find(|l| l.starts_with(&format!("{key}:")))
        .unwrap_or("")
}

/// The delta of a thread counter over `f`; `None` in a release build.
fn counted<T>(counter: fn() -> Option<u64>, f: impl FnOnce() -> T) -> (T, Option<u64>) {
    let before = counter();
    let got = f();
    (got, before.zip(counter()).map(|(b, a)| a - b))
}

/// The Review Focus store: a Maildir with the received copy in INBOX, the sent copy in `.Sent`
/// and the list copy in `.Lists`, under the unique names `names`.
fn review_store(src: &Path, id: &str, names: [&str; 3]) -> String {
    let (inbox, sent, list) = review_copies(id);
    maildir(src, "Mail");
    maildir(src, "Mail/.Sent");
    maildir(src, "Mail/.Lists");
    put(src, &format!("Mail/cur/{}:2,S", names[0]), inbox.as_bytes());
    put(
        src,
        &format!("Mail/.Sent/cur/{}:2,S", names[1]),
        sent.as_bytes(),
    );
    put(
        src,
        &format!("Mail/.Lists/cur/{}:2,S", names[2]),
        list.as_bytes(),
    );
    inbox
}

/// Review Focus: the received copy, the sent copy with Bcc and the list copy with a footer give
/// one document, read from the received copy, whatever the names and the worker count.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn copies_give_one_document_whatever_the_order() {
    let mut docs = Vec::new();
    for names in [
        ["1.host", "2.host", "3.host"],
        ["3.host", "1.host", "2.host"],
    ] {
        for workers in [1, 4] {
            let dir = tempfile::tempdir().unwrap();
            let (src, out) = (dir.path().join("src"), dir.path().join("out"));
            let inbox = review_store(&src, "plan@example.org", names);
            let r = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
            assert_eq!(r.summary.read, 1, "{names:?} {workers}: {r:?}");
            assert_eq!(mail_names(&out).len(), 1, "{:?}", mail_names(&out));
            let doc = doc_of(&out, &key_of(&inbox));
            assert!(doc.contains("mail_copies: 3\n"), "{doc}");
            assert!(doc.contains("mail_copies_differ: true\n"), "{doc}");
            assert!(!doc.contains("LIST FOOTER"), "{doc}");
            assert!(!doc.contains("carl@example.org"), "{doc}");
            assert_eq!(
                line_of(&doc, "mail_folders"),
                "mail_folders: [\"INBOX\", \"Lists\", \"Sent\"]",
                "{doc}"
            );
            // A copy lies in Sent: the mail is the account's own, sent (ruling of the
            // whole-branch review, I-1), though the received copy is read.
            assert!(tags_of(&doc).contains("\"sent\""), "{doc}");
            assert!(!tags_of(&doc).contains("\"received\""), "{doc}");
            one_owner(&r, &out);
            docs.push(doc);
        }
    }
    assert!(docs.windows(2).all(|w| w[0] == w[1]), "{docs:#?}");
}

#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn identical_copies_do_not_differ() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let m = msg(
        "twin@example.org",
        "anne@example.org",
        "Tue, 2 Jan 2024 08:00:00 +0000",
        "",
        "Same.",
    );
    maildir(&src, "Mail");
    maildir(&src, "Mail/.Archive");
    put(&src, "Mail/cur/1.host:2,S", m.as_bytes());
    put(&src, "Mail/.Archive/cur/2.host:2,S", m.as_bytes());
    let r = convert(&mail_pipeline(), &opts(&src, &out, 1)).unwrap();
    assert_eq!(r.summary.read, 1, "{r:?}");
    let doc = doc_of(&out, &key_of(&m));
    assert!(doc.contains("mail_copies: 2\n"), "{doc}");
    assert!(doc.contains("mail_copies_differ: false\n"), "{doc}");
    one_owner(&r, &out);
}

/// The From addresses of the mails in a Sent mailbox of a known layout are the account's: an
/// INBOX mail from one of them gets no `received` tag, a foreign one does. A plain folder named
/// Sent is no known layout and gives no address.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn sent_mailbox_froms_become_account_addresses() {
    let own = msg(
        "own@example.org",
        "me@example.org",
        "Tue, 2 Jan 2024 08:00:00 +0000",
        "",
        "To myself.",
    );
    let foreign = msg(
        "foreign@example.org",
        "anne@example.org",
        "Tue, 2 Jan 2024 08:00:00 +0000",
        "",
        "From Anne.",
    );
    let sent = msg("sent@example.org", "Me@Example.org", "", "", "Sent by me.");
    for plain in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (src, out) = (dir.path().join("src"), dir.path().join("out"));
        maildir(&src, "Mail");
        put(&src, "Mail/cur/1.host:2,S", own.as_bytes());
        put(&src, "Mail/cur/2.host:2,S", foreign.as_bytes());
        if plain {
            put(&src, "Sent/sent.eml", sent.as_bytes());
        } else {
            maildir(&src, "Mail/.Sent");
            put(&src, "Mail/.Sent/cur/3.host:2,S", sent.as_bytes());
        }
        let r = convert(&mail_pipeline(), &opts(&src, &out, 2)).unwrap();
        assert_eq!(r.summary.read, 3, "{r:?}");
        let own_doc = doc_of(&out, &key_of(&own));
        assert_eq!(
            tags_of(&own_doc).contains("\"received\""),
            plain,
            "plain Sent folder {plain}: {own_doc}"
        );
        let foreign_doc = doc_of(&out, &key_of(&foreign));
        assert!(
            tags_of(&foreign_doc).contains("\"received\""),
            "{foreign_doc}"
        );
    }
}

/// A Sent mail with a new From address in a later run makes that address the account's, but
/// the INBOX mails read before keep their documents byte for byte: only the new mail is read.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn new_sent_mail_does_not_rewrite_old_inbox_mails() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let inbox = msg(
        "old@example.org",
        "new-me@example.org",
        "Tue, 2 Jan 2024 08:00:00 +0000",
        "",
        "An old mail.",
    );
    let first_sent = msg("s1@example.org", "me@example.org", "", "", "Sent one.");
    maildir(&src, "Mail");
    maildir(&src, "Mail/.Sent");
    put(&src, "Mail/cur/1.host:2,S", inbox.as_bytes());
    put(&src, "Mail/.Sent/cur/2.host:2,S", first_sent.as_bytes());
    let o = opts(&src, &out, 1);
    convert(&mail_pipeline(), &o).unwrap();
    let before = doc_of(&out, &key_of(&inbox));
    assert!(tags_of(&before).contains("\"received\""), "{before}");
    let new_sent = msg("s2@example.org", "new-me@example.org", "", "", "Sent two.");
    put(&src, "Mail/.Sent/cur/3.host:2,S", new_sent.as_bytes());
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.summary.read, 1, "{r:?}");
    assert_eq!(doc_of(&out, &key_of(&inbox)), before);
    one_owner(&r, &out);
}

/// A changed `--account-address` changes the settings: the mails are read again and an INBOX
/// mail from that address loses its `received` tag.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn changed_account_setting_updates_direction() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let m = msg(
        "mine@example.org",
        "bert@example.org",
        "Tue, 2 Jan 2024 08:00:00 +0000",
        "",
        "From Bert.",
    );
    let other = msg(
        "theirs@example.org",
        "anne@example.org",
        "Tue, 2 Jan 2024 08:00:00 +0000",
        "",
        "From Anne.",
    );
    maildir(&src, "Mail");
    put(&src, "Mail/cur/1.host:2,S", m.as_bytes());
    put(&src, "Mail/cur/2.host:2,S", other.as_bytes());
    let mut o = opts(&src, &out, 1);
    convert(&mail_pipeline(), &o).unwrap();
    assert!(tags_of(&doc_of(&out, &key_of(&m))).contains("\"received\""));
    o.request.account_addresses = Some(vec!["Bert@Example.org".to_string()]);
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.summary.read, 2, "{r:?}");
    let doc = doc_of(&out, &key_of(&m));
    assert!(!tags_of(&doc).contains("\"received\""), "{doc}");
    assert!(tags_of(&doc_of(&out, &key_of(&other))).contains("\"received\""));
    // The same setting again: nothing is read.
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.summary.read, 0, "{r:?}");
}

/// Every copy that is not read has a line that names the copy that was read and no outputs;
/// the read copy's line has the group's signature.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn copy_lines_carry_same_as() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let inbox = review_store(&src, "lines@example.org", ["1.host", "2.host", "3.host"]);
    let r = convert(&mail_pipeline(), &opts(&src, &out, 2)).unwrap();
    let key = key_of(&inbox);
    let lines = mail_lines(&r.run_dir);
    assert_eq!(lines.len(), 3, "{lines:#?}");
    let primary = format!("src/Mail/{key}");
    for (address, e) in &lines {
        let m = e.mail.as_ref().unwrap();
        assert_eq!(m.key, key);
        if *address == primary {
            assert_eq!(m.same_as, None);
            assert!(m.group.is_some(), "{e:?}");
            assert_eq!(e.outputs[0].path, format!("mail/{key}.md"));
        } else {
            assert_eq!(m.same_as.as_deref(), Some(primary.as_str()), "{e:?}");
            assert!(e.outputs.is_empty(), "{e:?}");
            assert_eq!(m.group, None);
        }
    }
    one_owner(&r, &out);
}

/// A copy that comes in another mailbox reads the primary again (its mailbox unchanged): its
/// folders gain the new one.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn new_copy_in_another_folder_rereads_the_primary() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let (inbox, _, list) = review_copies("grow@example.org");
    maildir(&src, "Mail");
    maildir(&src, "Mail/.Lists");
    put(&src, "Mail/cur/1.host:2,S", inbox.as_bytes());
    let o = opts(&src, &out, 1);
    convert(&mail_pipeline(), &o).unwrap();
    let key = key_of(&inbox);
    assert_eq!(
        line_of(&doc_of(&out, &key), "mail_folders"),
        "mail_folders: [\"INBOX\"]"
    );
    put(&src, "Mail/.Lists/cur/2.host:2,S", list.as_bytes());
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.summary.read, 1, "{r:?}");
    let doc = doc_of(&out, &key);
    assert_eq!(
        line_of(&doc, "mail_folders"),
        "mail_folders: [\"INBOX\", \"Lists\"]",
        "{doc}"
    );
    assert!(doc.contains("mail_copies: 2\n"), "{doc}");
    assert!(!doc.contains("LIST FOOTER"), "{doc}");
    one_owner(&r, &out);
    // Unchanged now: nothing read, no header block, no hash.
    let ((r, heads), hashed) = counted(messages_hashed, || {
        counted(header_blocks_read, || {
            convert(&mail_pipeline(), &o).unwrap()
        })
    });
    assert_eq!(r.summary.read, 0, "{r:?}");
    assert_eq!(heads.unwrap_or(0), 0);
    assert_eq!(hashed.unwrap_or(0), 0);
}

/// A copy that goes reads the primary again, although its own mailbox did not change.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn copy_gone_rereads_the_primary() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let (inbox, _, list) = review_copies("shrink@example.org");
    maildir(&src, "Mail");
    maildir(&src, "Mail/.Lists");
    put(&src, "Mail/cur/1.host:2,S", inbox.as_bytes());
    put(&src, "Mail/.Lists/cur/2.host:2,S", list.as_bytes());
    let o = opts(&src, &out, 1);
    convert(&mail_pipeline(), &o).unwrap();
    let key = key_of(&inbox);
    assert!(doc_of(&out, &key).contains("mail_copies: 2\n"));
    std::fs::remove_file(src.join("Mail/.Lists/cur/2.host:2,S")).unwrap();
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.summary.read, 1, "{r:?}");
    let doc = doc_of(&out, &key);
    assert!(!doc.contains("mail_copies"), "{doc}");
    assert_eq!(line_of(&doc, "mail_folders"), "mail_folders: [\"INBOX\"]");
    assert_eq!(mail_lines(&r.run_dir).len(), 1);
    one_owner(&r, &out);
}

/// A new copy that comes first by the copy order becomes the primary: the outputs move to its
/// line, the old primary's line becomes a copy line, and one line owns the document.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn primary_change_moves_the_outputs() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let (inbox, _, list) = review_copies("move@example.org");
    maildir(&src, "Mail");
    maildir(&src, "Mail/.Lists");
    put(&src, "Mail/.Lists/cur/2.host:2,S", list.as_bytes());
    let o = opts(&src, &out, 2);
    let r = convert(&mail_pipeline(), &o).unwrap();
    let key = key_of(&inbox);
    assert!(doc_of(&out, &key).contains("LIST FOOTER"));
    let old = format!("src/Mail/Lists/{key}");
    assert_eq!(
        final_lines(&r.run_dir)[&old].outputs[0].path,
        format!("mail/{key}.md")
    );
    put(&src, "Mail/cur/1.host:2,S", inbox.as_bytes());
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.summary.read, 1, "{r:?}");
    let doc = doc_of(&out, &key);
    assert!(!doc.contains("LIST FOOTER"), "{doc}");
    let lines = final_lines(&r.run_dir);
    let new = format!("src/Mail/{key}");
    assert_eq!(lines[&new].outputs[0].path, format!("mail/{key}.md"));
    let old_line = lines[&old].mail.as_ref().unwrap();
    assert_eq!(old_line.same_as.as_deref(), Some(new.as_str()));
    assert!(lines[&old].outputs.is_empty());
    one_owner(&r, &out);
    // Unchanged: nothing read.
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.summary.read, 0, "{r:?}");
    one_owner(&r, &out);
}

// Carries from earlier tasks.

/// Copies across two plain folders: one document, the same bytes whatever the names and the
/// worker count, one line that owns it.
#[test]
fn copies_in_two_plain_folders_are_order_free() {
    let (inbox, _, list) = review_copies("plain-two@example.org");
    let mut docs = Vec::new();
    for (a, b) in [("A", "B"), ("B", "A")] {
        for workers in [1, 4] {
            let dir = tempfile::tempdir().unwrap();
            let (src, out) = (dir.path().join("src"), dir.path().join("out"));
            put(&src, &format!("{a}/m.eml"), inbox.as_bytes());
            put(&src, &format!("{b}/m.eml"), list.as_bytes());
            let r = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
            assert_eq!(r.summary.read, 1, "{r:?}");
            let doc = doc_of(&out, &key_of(&inbox));
            assert!(!doc.contains("LIST FOOTER"), "{doc}");
            assert!(doc.contains("mail_copies: 2\n"), "{doc}");
            one_owner(&r, &out);
            docs.push(doc);
        }
    }
    // The folder names are swapped, so only the folder list may differ.
    let strip = |d: &str| {
        d.lines()
            .filter(|l| !l.starts_with("mail_folders") && !l.starts_with("tags:"))
            .filter(|l| !l.starts_with("resource:"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert!(docs.windows(2).all(|w| strip(&w[0]) == strip(&w[1])));
    assert!(docs[0..2].windows(2).all(|w| w[0] == w[1]));
    assert!(docs[2..4].windows(2).all(|w| w[0] == w[1]));
}

/// A loose copy in a plain folder next to an mbox file of the same mailbox path: one document,
/// the same whatever the worker count.
#[test]
fn a_loose_copy_next_to_an_mbox_of_its_mailbox_is_order_free() {
    let (inbox, _, list) = review_copies("loose-mbox@example.org");
    let mut docs = Vec::new();
    for (loose, boxed) in [(&inbox, &list), (&list, &inbox)] {
        for workers in [1, 4] {
            let dir = tempfile::tempdir().unwrap();
            let (src, out) = (dir.path().join("src"), dir.path().join("out"));
            put(&src, "Lists/m.eml", loose.as_bytes());
            let mbox = format!(
                "From anne@example.org Mon Jan  1 10:00:00 2024\n{}\n",
                boxed.replace("\r\n", "\n")
            );
            put(&src, "Lists.mbox", mbox.as_bytes());
            let r = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
            assert_eq!(r.summary.read, 1, "{r:?}");
            assert_eq!(mail_names(&out).len(), 1, "{:?}", mail_names(&out));
            let doc = doc_of(&out, &key_of(&inbox));
            assert!(doc.contains("mail_copies: 2\n"), "{doc}");
            assert!(!doc.contains("LIST FOOTER"), "{doc}");
            one_owner(&r, &out);
            docs.push(doc);
        }
    }
    assert!(docs[0..2].windows(2).all(|w| w[0] == w[1]), "{docs:#?}");
    assert!(docs[2..4].windows(2).all(|w| w[0] == w[1]), "{docs:#?}");
}

/// A mail with an attachment.
fn with_attachment(id: &str, name: &str, received: &str) -> String {
    format!(
        "Received: from mx.example.org by mail.example.org; {received}\r\n\
         From: Anne <anne@example.org>\r\n\
         To: bert@example.org\r\n\
         Subject: Notes {id}\r\n\
         Date: Mon, 1 Jan 2024 10:00:00 +0200\r\n\
         Message-ID: <{id}>\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"b\"\r\n\r\n\
         --b\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\r\n\
         See the notes.\r\n\
         --b\r\n\
         Content-Type: text/plain; name=\"{name}\"\r\n\
         Content-Disposition: attachment; filename=\"{name}\"\r\n\r\n\
         The shared notes.\r\n\
         --b--\r\n"
    )
}

/// One attachment named by two mails (under two names): its document is the same whatever the
/// worker count and the names of the files. The derived phase reads it once, after every mail,
/// with every name of the run (carry 1 of Task 18b).
#[test]
fn a_shared_attachment_is_order_free() {
    let mut docs = Vec::new();
    for (a, b) in [("a.eml", "z.eml"), ("z.eml", "a.eml")] {
        for workers in [1, 4] {
            let dir = tempfile::tempdir().unwrap();
            let (src, out) = (dir.path().join("src"), dir.path().join("out"));
            let one = with_attachment(
                "one@example.org",
                "one.txt",
                "Tue, 2 Jan 2024 08:00:00 +0000",
            );
            let two = with_attachment(
                "two@example.org",
                "two.txt",
                "Tue, 2 Jan 2024 09:00:00 +0000",
            );
            put(&src, &format!("Box/{a}"), one.as_bytes());
            put(&src, &format!("Box/{b}"), two.as_bytes());
            let r = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
            assert_eq!(r.summary.read, 2, "{r:?}");
            let mut attachments: Vec<String> = std::fs::read_dir(out.join("attachment"))
                .unwrap()
                .map(|e| e.unwrap().path())
                .filter(|p| p.extension().is_some_and(|e| e == "md"))
                .map(|p| std::fs::read_to_string(p).unwrap())
                .collect();
            attachments.sort();
            assert_eq!(attachments.len(), 1);
            docs.push(attachments.remove(0));
        }
    }
    assert!(docs.windows(2).all(|w| w[0] == w[1]), "{docs:#?}");
    assert!(
        docs[0].contains("one.txt") && docs[0].contains("two.txt"),
        "{}",
        docs[0]
    );
}

/// Copies never remove each other's parts: the attachment the primary names stays when the
/// primary changes to a copy without it, and every output a line names is on disk.
#[test]
fn copies_never_remove_each_others_parts() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let later = with_attachment(
        "parts@example.org",
        "notes.txt",
        "Tue, 2 Jan 2024 09:00:00 +0000",
    );
    let earlier = msg(
        "parts@example.org",
        "anne@example.org",
        "Tue, 2 Jan 2024 08:00:00 +0000",
        "",
        "No attachment here.",
    );
    put(&src, "B/m.eml", later.as_bytes());
    let o = opts(&src, &out, 4);
    let r = convert(&mail_pipeline(), &o).unwrap();
    one_owner(&r, &out);
    let named: Vec<String> = final_lines(&r.run_dir)
        .into_values()
        .flat_map(|e| e.outputs.into_iter().map(|o| o.path))
        .filter(|p| p.starts_with("attachment/"))
        .collect();
    assert!(!named.is_empty());
    // The earlier copy comes and is the primary: it names no attachment.
    put(&src, "A/m.eml", earlier.as_bytes());
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.summary.read, 1, "{r:?}");
    one_owner(&r, &out);
    let doc = doc_of(&out, &key_of(&earlier));
    assert!(doc.contains("No attachment here."), "{doc}");
    // And back: the later copy goes, the earlier stays. Nothing a line names is missing.
    std::fs::remove_file(src.join("A/m.eml")).unwrap();
    let r = convert(&mail_pipeline(), &o).unwrap();
    one_owner(&r, &out);
    for p in &named {
        assert!(out.join(p).is_file(), "{p}");
    }
}

/// An unchanged group of three copies (two loose files in plain folders and a Maildir copy)
/// reads no header block, hashes nothing and reads nothing on the next run.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn an_unchanged_group_reads_and_hashes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let (inbox, sent, list) = review_copies("three@example.org");
    maildir(&src, "Mail");
    put(&src, "Mail/cur/1.host:2,S", inbox.as_bytes());
    put(&src, "Plain/a.eml", list.as_bytes());
    put(&src, "Other/b.emlx", &emlx(&sent));
    let o = opts(&src, &out, 2);
    let ((r, heads), hashed) = counted(messages_hashed, || {
        counted(header_blocks_read, || {
            convert(&mail_pipeline(), &o).unwrap()
        })
    });
    assert_eq!(r.summary.read, 1, "{r:?}");
    if let (Some(heads), Some(hashed)) = (heads, hashed) {
        assert!(heads >= 3, "{heads}");
        // The Maildir copy and the `.eml` are hashed; the `.emlx` too (its frame).
        assert!(hashed >= 2, "{hashed}");
    }
    let doc = doc_of(&out, &key_of(&inbox));
    assert!(doc.contains("mail_copies: 3\n"), "{doc}");
    let ((r, heads), hashed) = counted(messages_hashed, || {
        counted(header_blocks_read, || {
            convert(&mail_pipeline(), &o).unwrap()
        })
    });
    assert_eq!(r.summary.read, 0, "{r:?}");
    assert_eq!(heads.unwrap_or(0), 0, "header blocks read again");
    assert_eq!(hashed.unwrap_or(0), 0, "messages hashed again");
    one_owner(&r, &out);
}

/// A single message `.eml` that starts with a `From ` line is not split again while it stays.
#[test]
fn an_unchanged_one_message_file_with_a_from_line_is_not_split_again() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let m = msg(
        "fromline-again@example.org",
        "anne@example.org",
        "Tue, 2 Jan 2024 08:00:00 +0000",
        "",
        "One.",
    );
    let file = format!(
        "From anne@example.org Mon Jan  1 10:00:00 2024\n{}\n",
        m.replace("\r\n", "\n")
    );
    put(&src, "Plain/one.eml", file.as_bytes());
    let o = opts(&src, &out, 1);
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.summary.read, 1, "{r:?}");
    let first = mail_names(&out);
    let before = std::fs::read(out.join("mail").join(&first[0])).unwrap();
    let (r, split) = counted(mbox_bytes_split, || convert(&mail_pipeline(), &o).unwrap());
    assert_eq!(r.summary.read, 0, "{r:?}");
    assert_eq!(split.unwrap_or(0), 0, "split again");
    // Its document deleted: read again, the same bytes.
    std::fs::remove_file(out.join("mail").join(&first[0])).unwrap();
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.summary.read, 1, "{r:?}");
    assert_eq!(
        std::fs::read(out.join("mail").join(&first[0])).unwrap(),
        before
    );
}

/// A single new mail is never hashed: only groups of two or more are.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn a_single_copy_is_not_hashed() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let m = msg(
        "alone@example.org",
        "anne@example.org",
        "Tue, 2 Jan 2024 08:00:00 +0000",
        "",
        "Alone.",
    );
    maildir(&src, "Mail");
    put(&src, "Mail/cur/1.host:2,S", m.as_bytes());
    put(
        &src,
        "Plain/a.eml",
        msg("other@example.org", "anne@example.org", "", "", "x").as_bytes(),
    );
    let (r, hashed) = counted(messages_hashed, || {
        convert(&mail_pipeline(), &opts(&src, &out, 1)).unwrap()
    });
    assert_eq!(r.summary.read, 2, "{r:?}");
    assert_eq!(hashed.unwrap_or(0), 0);
}

/// The resource names the mailbox of the copy that was read, not the first of the sorted
/// folders.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn resource_names_the_primary_copys_mailbox() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let (inbox, _, list) = review_copies("resource@example.org");
    maildir(&src, "Mail");
    maildir(&src, "Mail/.Archive");
    put(&src, "Mail/cur/1.host:2,S", inbox.as_bytes());
    put(&src, "Mail/.Archive/cur/2.host:2,S", list.as_bytes());
    convert(&mail_pipeline(), &opts(&src, &out, 1)).unwrap();
    let doc = doc_of(&out, &key_of(&inbox));
    assert!(
        line_of(&doc, "resource").starts_with("resource: \"INBOX#mid:"),
        "{doc}"
    );
    assert_eq!(
        line_of(&doc, "mail_folders"),
        "mail_folders: [\"Archive\", \"INBOX\"]"
    );
}

/// Copies in an mbox file and a Maildir: the Maildir mailbox unchanged, the mbox gains a copy;
/// the primary in the carried Maildir is read again, and one line owns the document.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn a_copy_in_an_mbox_rereads_a_carried_primary() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let (inbox, _, list) = review_copies("mbox-carry@example.org");
    let other = msg("else@example.org", "anne@example.org", "", "", "Else.");
    maildir(&src, "Mail");
    put(&src, "Mail/cur/1.host:2,S", inbox.as_bytes());
    let mbox = |ms: &[&str]| -> String {
        ms.iter()
            .map(|m| {
                format!(
                    "From anne@example.org Mon Jan  1 10:00:00 2024\n{}\n",
                    m.replace("\r\n", "\n")
                )
            })
            .collect()
    };
    put(&src, "Lists.mbox", mbox(&[&other]).as_bytes());
    let o = opts(&src, &out, 2);
    convert(&mail_pipeline(), &o).unwrap();
    put(&src, "Lists.mbox", mbox(&[&other, &list]).as_bytes());
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.summary.read, 1, "{r:?}");
    let doc = doc_of(&out, &key_of(&inbox));
    assert!(doc.contains("mail_copies: 2\n"), "{doc}");
    assert!(!doc.contains("LIST FOOTER"), "{doc}");
    one_owner(&r, &out);
    // The mbox copy goes again: the carried primary is read again.
    put(&src, "Lists.mbox", mbox(&[&other]).as_bytes());
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.summary.read, 1, "{r:?}");
    assert!(!doc_of(&out, &key_of(&inbox)).contains("mail_copies"));
    one_owner(&r, &out);
}

/// The direction is fixed at the first read: a mail read again because a copy came keeps it,
/// although a new Sent mail made its From the account's (the settings stayed).
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn a_reread_keeps_the_direction_of_the_first_read() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let first = msg(
        "kept@example.org",
        "x@example.org",
        "Tue, 2 Jan 2024 08:00:00 +0000",
        "",
        "Kept.",
    );
    let copy = msg(
        "kept@example.org",
        "x@example.org",
        "Tue, 2 Jan 2024 09:00:00 +0000",
        "",
        "Kept, later.",
    );
    maildir(&src, "Mail");
    maildir(&src, "Mail/.Sent");
    maildir(&src, "Mail/.Lists");
    put(&src, "Mail/cur/1.host:2,S", first.as_bytes());
    let o = opts(&src, &out, 1);
    convert(&mail_pipeline(), &o).unwrap();
    assert!(tags_of(&doc_of(&out, &key_of(&first))).contains("\"received\""));
    let sent = msg("by-x@example.org", "x@example.org", "", "", "Sent by x.");
    put(&src, "Mail/.Sent/cur/2.host:2,S", sent.as_bytes());
    put(&src, "Mail/.Lists/cur/3.host:2,S", copy.as_bytes());
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.summary.read, 2, "{r:?}");
    let doc = doc_of(&out, &key_of(&first));
    assert!(doc.contains("mail_copies: 2\n"), "{doc}");
    assert!(tags_of(&doc).contains("\"received\""), "{doc}");
    one_owner(&r, &out);
}

/// Two copies in one Maildir, the one read later by name: when a new mail comes to the
/// mailbox, the walk meets the copies again and the unit keeps the copy its line read; only the
/// new mail is read, nothing is hashed.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn a_mailbox_walked_again_keeps_its_chosen_copy() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let (inbox, _, list) = review_copies("twice-here@example.org");
    maildir(&src, "Mail");
    put(&src, "Mail/cur/1.host:2,S", list.as_bytes());
    put(&src, "Mail/cur/2.host:2,S", inbox.as_bytes());
    let o = opts(&src, &out, 1);
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.summary.read, 1, "{r:?}");
    let key = key_of(&inbox);
    let doc = doc_of(&out, &key);
    assert!(!doc.contains("LIST FOOTER"), "{doc}");
    assert!(doc.contains("mail_copies: 2\n"), "{doc}");
    let line = final_lines(&r.run_dir)[&format!("src/Mail/{key}")].clone();
    assert_eq!(line.source, "Mail/2.host");
    let new = msg("new-here@example.org", "anne@example.org", "", "", "New.");
    put(&src, "Mail/cur/3.host:2,S", new.as_bytes());
    let (r, hashed) = counted(messages_hashed, || convert(&mail_pipeline(), &o).unwrap());
    assert_eq!(r.summary.read, 1, "{r:?}");
    assert_eq!(hashed.unwrap_or(0), 0);
    assert_eq!(doc_of(&out, &key), doc);
    assert_eq!(final_lines(&r.run_dir)[&format!("src/Mail/{key}")], line);
    one_owner(&r, &out);
}

/// Carry 6: the run root is itself a Maildir (its kind goes to mailstore). Its carried primary
/// is walked again when a copy comes to a child, and the folders keep the names the root's kind
/// gives (`INBOX`, `Lists`).
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn a_carried_maildir_run_root_keeps_its_folder_names() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let (inbox, _, list) = review_copies("root-box@example.org");
    maildir(&src, "");
    maildir(&src, ".Lists");
    put(&src, "cur/1.host:2,S", inbox.as_bytes());
    let o = opts(&src, &out, 1);
    convert(&mail_pipeline(), &o).unwrap();
    let key = key_of(&inbox);
    assert_eq!(
        line_of(&doc_of(&out, &key), "mail_folders"),
        "mail_folders: [\"INBOX\"]"
    );
    put(&src, ".Lists/cur/2.host:2,S", list.as_bytes());
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.summary.read, 1, "{r:?}");
    let doc = doc_of(&out, &key);
    assert_eq!(
        line_of(&doc, "mail_folders"),
        "mail_folders: [\"INBOX\", \"Lists\"]",
        "{doc}"
    );
    assert!(doc.contains("resource: \"INBOX#mid:"), "{doc}");
    one_owner(&r, &out);
}

/// A copy whose bytes cannot be read to hash them is named in the read copy's document: no
/// silent gap in `mail_copies_differ`. The loose copy stands from its line (chmod keeps its
/// stamp), then a new copy comes and the group is chosen again.
#[cfg(unix)]
#[test]
fn a_copy_that_cannot_be_hashed_is_named() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let late = msg(
        "locked@example.org",
        "anne@example.org",
        "Tue, 2 Jan 2024 09:00:00 +0000",
        "",
        "Locked.",
    );
    let early = msg(
        "locked@example.org",
        "anne@example.org",
        "Tue, 2 Jan 2024 08:00:00 +0000",
        "",
        "Locked.",
    );
    put(&src, "Plain/a.eml", late.as_bytes());
    let o = opts(&src, &out, 1);
    convert(&mail_pipeline(), &o).unwrap();
    let locked = src.join("Plain/a.eml");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::File::open(&locked).is_ok() {
        // Running as a user that reads every file: nothing to pin here.
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o644)).unwrap();
        return;
    }
    put(&src, "Other/b.eml", early.as_bytes());
    let r = convert(&mail_pipeline(), &o);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o644)).unwrap();
    let r = r.unwrap();
    let doc = doc_of(&out, &key_of(&early));
    assert!(doc.contains("mail_copies: 2\n"), "{r:?}\n{doc}");
    assert!(
        doc.contains("the copy Plain/a.eml could not be read to compare its bytes"),
        "{doc}"
    );
    one_owner(&r, &out);
}

/// A mail with an attachment `notes.txt`, delivered at `received`, with `footer` after its
/// text: copies of one mail that both name one part.
fn att_mail(id: &str, received: &str, footer: &str) -> String {
    format!(
        "Received: from mx.example.org by mail.example.org; {received}\r\n\
         From: Anne <anne@example.org>\r\n\
         To: bert@example.org\r\n\
         Subject: Notes\r\n\
         Date: Mon, 1 Jan 2024 10:00:00 +0200\r\n\
         Message-ID: <{id}>\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"b\"\r\n\r\n\
         --b\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\r\n\
         See the notes.{footer}\r\n\
         --b\r\n\
         Content-Type: text/plain; name=\"notes.txt\"\r\n\
         Content-Disposition: attachment; filename=\"notes.txt\"\r\n\r\n\
         The shared notes.\r\n\
         --b--\r\n"
    )
}

/// The attachment outputs the lines of the journal's final state name.
fn attachment_outputs(r: &RunReport) -> Vec<String> {
    let mut paths: Vec<String> = final_lines(&r.run_dir)
        .into_values()
        .flat_map(|e| e.outputs.into_iter().map(|o| o.path))
        .filter(|p| p.starts_with("attachment/"))
        .collect();
    paths.sort();
    paths
}

/// The files moved aside by removals, under `.rezzer/removed/`.
fn removed_files(out: &Path) -> Vec<String> {
    files_under(&out.join(".rezzer").join("removed"))
        .into_iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect()
}

/// I2: a carried Sent mailbox still gives its From addresses: a new INBOX mail from that
/// address in a later run gets no `received` tag.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn a_carried_sent_mailbox_keeps_its_account_addresses() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    maildir(&src, "Mail");
    maildir(&src, "Mail/.Sent");
    let sent = msg("s@example.org", "me@example.org", "", "", "Sent.");
    let inbox = msg(
        "i@example.org",
        "anne@example.org",
        "Tue, 2 Jan 2024 08:00:00 +0000",
        "",
        "In.",
    );
    put(&src, "Mail/.Sent/cur/1.host:2,S", sent.as_bytes());
    put(&src, "Mail/cur/2.host:2,S", inbox.as_bytes());
    let o = opts(&src, &out, 2);
    convert(&mail_pipeline(), &o).unwrap();
    let mine = msg(
        "mine@example.org",
        "me@example.org",
        "Tue, 2 Jan 2024 09:00:00 +0000",
        "",
        "To self.",
    );
    put(&src, "Mail/cur/3.host:2,S", mine.as_bytes());
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.summary.read, 1, "{r:?}");
    let doc = doc_of(&out, &key_of(&mine));
    assert!(!tags_of(&doc).contains("\"received\""), "{doc}");
    one_owner(&r, &out);
}

/// I2: the Sent copy of a mail read from INBOX is a copy line, and it still gives its From
/// address: a new INBOX mail from that address in a later run gets no `received` tag.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn a_sent_copy_line_keeps_its_account_address() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    maildir(&src, "Mail");
    maildir(&src, "Mail/.Sent");
    let (inbox, sent, _) = review_copies("both-ways@example.org");
    put(&src, "Mail/cur/1.host:2,S", inbox.as_bytes());
    put(&src, "Mail/.Sent/cur/2.host:2,S", sent.as_bytes());
    let o = opts(&src, &out, 2);
    let r = convert(&mail_pipeline(), &o).unwrap();
    let key = key_of(&inbox);
    let lines = final_lines(&r.run_dir);
    let copy = &lines[&format!("src/Mail/Sent/{key}")];
    assert_eq!(
        copy.mail.as_ref().unwrap().same_as.as_deref(),
        Some(format!("src/Mail/{key}").as_str())
    );
    let mine = msg(
        "anne-again@example.org",
        "anne@example.org",
        "Tue, 2 Jan 2024 09:00:00 +0000",
        "",
        "Again.",
    );
    put(&src, "Mail/cur/3.host:2,S", mine.as_bytes());
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.summary.read, 1, "{r:?}");
    let doc = doc_of(&out, &key_of(&mine));
    assert!(!tags_of(&doc).contains("\"received\""), "{doc}");
    one_owner(&r, &out);
}

/// I3: an earlier copy comes and would be the primary, but its read fails: the old primary's
/// line keeps the document and its attachment, byte-equal, and no file is left unnamed. The
/// next run moves them.
#[test]
fn primary_change_whose_new_read_fails_keeps_the_document() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let id = "change-fail@example.org";
    let later = att_mail(id, "Tue, 2 Jan 2024 09:00:00 +0000", " LIST FOOTER");
    let earlier = att_mail(id, "Tue, 2 Jan 2024 08:00:00 +0000", "");
    put(&src, "B/m.eml", later.as_bytes());
    let mut o = opts(&src, &out, 2);
    let r = convert(&mail_pipeline(), &o).unwrap();
    let key = key_of(&later);
    let before = doc_of(&out, &key);
    let atts = attachment_outputs(&r);
    assert_eq!(atts.len(), 1, "{atts:?}");
    put(&src, "A/m.eml", earlier.as_bytes());
    o.hooks.open_error = Some(Arc::new(|a: &str| {
        a.ends_with("A/m.eml").then(|| "bad sector".to_string())
    }));
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(doc_of(&out, &key), before);
    assert!(out.join(&atts[0]).is_file());
    let lines = final_lines(&r.run_dir);
    let old = &lines["src/B/m.eml"];
    assert!(old.mail.as_ref().unwrap().same_as.is_none(), "{old:?}");
    assert!(
        old.outputs
            .iter()
            .any(|o| o.path == format!("mail/{key}.md")),
        "{old:?}"
    );
    one_owner(&r, &out);
    o.hooks.open_error = None;
    let r = convert(&mail_pipeline(), &o).unwrap();
    let doc = doc_of(&out, &key);
    assert!(!doc.contains("LIST FOOTER"), "{doc}");
    one_owner(&r, &out);
}

/// I3: a copy that changes so that it comes first becomes the primary; the old primary's line
/// becomes a copy line.
#[test]
fn a_changed_copy_that_comes_first_becomes_the_primary() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let (inbox, _, list) = review_copies("copy-first@example.org");
    put(&src, "A/m.eml", inbox.as_bytes());
    put(&src, "B/m.eml", list.as_bytes());
    let o = opts(&src, &out, 2);
    convert(&mail_pipeline(), &o).unwrap();
    let key = key_of(&inbox);
    assert!(!doc_of(&out, &key).contains("LIST FOOTER"));
    let earlier = list.replace("Tue, 2 Jan 2024 09:00:00", "Mon, 1 Jan 2024 07:00:00");
    put(&src, "B/m.eml", format!("{earlier}x").as_bytes());
    let r = convert(&mail_pipeline(), &o).unwrap();
    let doc = doc_of(&out, &key);
    assert!(doc.contains("LIST FOOTER"), "{doc}");
    let lines = final_lines(&r.run_dir);
    assert!(
        lines["src/B/m.eml"]
            .mail
            .as_ref()
            .unwrap()
            .same_as
            .is_none()
    );
    assert_eq!(
        lines["src/A/m.eml"]
            .mail
            .as_ref()
            .unwrap()
            .same_as
            .as_deref(),
        Some("src/B/m.eml")
    );
    one_owner(&r, &out);
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.summary.read, 0, "{r:?}");
}

/// Carry 3: two copies that both name one attachment. A primary change and a primary
/// deletion keep the attachment on disk, named by one line, never moved aside.
#[test]
fn copies_keep_the_part_they_both_name() {
    for workers in [1, 4] {
        for delete in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let (src, out) = (dir.path().join("src"), dir.path().join("out"));
            let id = "both@example.org";
            let later = att_mail(id, "Tue, 2 Jan 2024 09:00:00 +0000", " LIST FOOTER");
            let earlier = att_mail(id, "Tue, 2 Jan 2024 08:00:00 +0000", "");
            put(&src, "B/m.eml", later.as_bytes());
            let o = opts(&src, &out, workers);
            let r = convert(&mail_pipeline(), &o).unwrap();
            let atts = attachment_outputs(&r);
            assert_eq!(atts.len(), 1, "{atts:?}");
            put(&src, "A/m.eml", earlier.as_bytes());
            let mut r = convert(&mail_pipeline(), &o).unwrap();
            assert_eq!(r.summary.read, 1, "{r:?}");
            assert!(!doc_of(&out, &key_of(&later)).contains("LIST FOOTER"));
            if delete {
                std::fs::remove_file(src.join("A/m.eml")).unwrap();
                r = convert(&mail_pipeline(), &o).unwrap();
                assert!(doc_of(&out, &key_of(&later)).contains("LIST FOOTER"));
            }
            let case = format!("workers {workers} delete {delete}");
            assert_eq!(attachment_outputs(&r), atts, "{case}");
            assert!(out.join(&atts[0]).is_file(), "{case}");
            assert_eq!(removed_files(&out), Vec::<String>::new(), "{case}");
            one_owner(&r, &out);
        }
    }
}

/// The property list of an Apple Mail mailbox.
fn plist() -> &'static [u8] {
    b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict></dict></plist>\n"
}

/// Carry 7: a mail with copies in two Apple Mail accounts takes the read copy's account. The
/// read copy's account sorts after the other's, so a first-by-address choice would differ.
#[test]
fn a_group_over_two_accounts_takes_the_primary_copys_account() {
    let (first, second) = (
        "0A1B2C3D-0000-4000-8000-00000000000A",
        "0A1B2C3D-0000-4000-8000-00000000000B",
    );
    let (inbox, _, list) = review_copies("two-accounts@example.org");
    for workers in [1, 4] {
        let dir = tempfile::tempdir().unwrap();
        let (src, out) = (dir.path().join("src"), dir.path().join("out"));
        for (account, m) in [(first, &list), (second, &inbox)] {
            put(
                &src,
                &format!("V10/{account}/INBOX.mbox/Info.plist"),
                plist(),
            );
            put(
                &src,
                &format!("V10/{account}/INBOX.mbox/Messages/1.emlx"),
                &emlx(m),
            );
        }
        let r = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
        assert_eq!(r.summary.read, 1, "{r:?}");
        let doc = doc_of(&out, &key_of(&inbox));
        assert!(!doc.contains("LIST FOOTER"), "{doc}");
        assert_eq!(
            line_of(&doc, "mail_account"),
            format!("mail_account: \"{second}\""),
            "{doc}"
        );
        one_owner(&r, &out);
    }
}

/// The document of `key` from a fresh run of `src` into a new output folder.
fn fresh_doc(src: &Path, key: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("fresh");
    convert(&mail_pipeline(), &opts(src, &out, 1)).unwrap();
    doc_of(&out, key)
}

/// Ruling: a Sent copy that joins an old group is evidence about that mail: its direction is
/// computed again from its own group, so the incremental run gives what a fresh run gives.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn a_sent_copy_joining_an_old_group_gives_the_fresh_direction() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    maildir(&src, "Mail");
    maildir(&src, "Mail/.Sent");
    let (inbox, sent, _) = review_copies("joins@example.org");
    put(&src, "Mail/cur/1.host:2,S", inbox.as_bytes());
    let o = opts(&src, &out, 2);
    convert(&mail_pipeline(), &o).unwrap();
    let key = key_of(&inbox);
    assert!(tags_of(&doc_of(&out, &key)).contains("\"received\""));
    put(&src, "Mail/.Sent/cur/2.host:2,S", sent.as_bytes());
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.summary.read, 1, "{r:?}");
    let doc = doc_of(&out, &key);
    assert!(!tags_of(&doc).contains("\"received\""), "{doc}");
    assert!(tags_of(&doc).contains("\"sent\""), "{doc}");
    assert_eq!(doc, fresh_doc(&src, &key));
    one_owner(&r, &out);
}

/// Ruling: a Sent copy that leaves a group: the direction is computed again, as a fresh run
/// gives it.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn a_sent_copy_leaving_a_group_gives_the_fresh_direction() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    maildir(&src, "Mail");
    maildir(&src, "Mail/.Sent");
    let (inbox, sent, _) = review_copies("leaves@example.org");
    put(&src, "Mail/cur/1.host:2,S", inbox.as_bytes());
    put(&src, "Mail/.Sent/cur/2.host:2,S", sent.as_bytes());
    let o = opts(&src, &out, 2);
    convert(&mail_pipeline(), &o).unwrap();
    let key = key_of(&inbox);
    assert!(!tags_of(&doc_of(&out, &key)).contains("\"received\""));
    assert!(tags_of(&doc_of(&out, &key)).contains("\"sent\""));
    std::fs::remove_file(src.join("Mail/.Sent/cur/2.host:2,S")).unwrap();
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.summary.read, 1, "{r:?}");
    let doc = doc_of(&out, &key);
    assert!(tags_of(&doc).contains("\"received\""), "{doc}");
    assert!(!tags_of(&doc).contains("\"sent\""), "{doc}");
    assert_eq!(doc, fresh_doc(&src, &key));
    one_owner(&r, &out);
}

/// A sent mail of a Gmail IMAP store (mbsync, offlineimap): from the account, To Alice.
fn gmail_sent(n: u32) -> String {
    msg(
        &format!("s{n}@gmail.example"),
        "me@gmail.example",
        "",
        "",
        &format!("Sent text {n}."),
    )
}

/// A received mail of a Gmail IMAP store: from Alice, delivered.
fn gmail_received(n: u32) -> String {
    msg(
        &format!("r{n}@example.com"),
        "alice@example.com",
        "Tue, 2 Jan 2024 08:00:00 +0000",
        "",
        &format!("Received text {n}."),
    )
}

/// The Maildir++ store Gmail gives over IMAP: every mail in `[Gmail]/All Mail`, the sent ones
/// also in `[Gmail]/Sent Mail`, the received ones also in INBOX.
fn gmail_store(src: &Path) {
    maildir(src, "Mail");
    maildir(src, "Mail/.[Gmail].All Mail");
    maildir(src, "Mail/.[Gmail].Sent Mail");
    for n in 1..=3 {
        let (sent, received) = (gmail_sent(n), gmail_received(n));
        put(
            src,
            &format!("Mail/.[Gmail].All Mail/cur/1{n}.h:2,S"),
            sent.as_bytes(),
        );
        put(
            src,
            &format!("Mail/.[Gmail].Sent Mail/cur/2{n}.h:2,S"),
            sent.as_bytes(),
        );
        put(
            src,
            &format!("Mail/.[Gmail].All Mail/cur/4{n}.h:2,S"),
            received.as_bytes(),
        );
        put(src, &format!("Mail/cur/3{n}.h:2,S"), received.as_bytes());
    }
}

/// Whole-branch review I-1: in a Gmail IMAP store the primary copy of every sent mail lies in
/// All Mail, outside Sent. A mail is sent when any of its copies lies in a Sent mailbox, so
/// every sent mail gets `sent` and every received one `received`, at 1 and 4 workers.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn a_gmail_imap_store_tags_its_sent_mails() {
    let mut runs = Vec::new();
    for workers in [1, 4] {
        let dir = tempfile::tempdir().unwrap();
        let (src, out) = (dir.path().join("src"), dir.path().join("out"));
        gmail_store(&src);
        let r = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
        assert_eq!(mail_names(&out).len(), 6, "{:?}", mail_names(&out));
        let mut docs = Vec::new();
        for n in 1..=3 {
            let doc = doc_of(&out, &key_of(&gmail_sent(n)));
            assert!(tags_of(&doc).contains("\"sent\""), "{doc}");
            assert!(!tags_of(&doc).contains("\"received\""), "{doc}");
            // The copy outside Sent is still the one read.
            assert!(doc.contains("[Gmail]/All Mail"), "{doc}");
            docs.push(doc);
            let doc = doc_of(&out, &key_of(&gmail_received(n)));
            assert!(tags_of(&doc).contains("\"received\""), "{doc}");
            assert!(!tags_of(&doc).contains("\"sent\""), "{doc}");
            docs.push(doc);
        }
        one_owner(&r, &out);
        runs.push(docs);
    }
    assert_eq!(runs[0], runs[1]);
}

/// I-1 with incremental runs: the Sent Mail copy of a Gmail mail leaves, then comes back. Each
/// run reads that mail again and gives what a fresh run gives.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn a_gmail_sent_copy_leaving_and_coming_gives_the_fresh_direction() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    gmail_store(&src);
    let o = opts(&src, &out, 2);
    convert(&mail_pipeline(), &o).unwrap();
    let key = key_of(&gmail_sent(1));
    assert!(tags_of(&doc_of(&out, &key)).contains("\"sent\""));
    let sent_copy = src.join("Mail/.[Gmail].Sent Mail/cur/21.h:2,S");
    std::fs::remove_file(&sent_copy).unwrap();
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.summary.read, 1, "{r:?}");
    let doc = doc_of(&out, &key);
    assert!(!tags_of(&doc).contains("\"sent\""), "{doc}");
    assert_eq!(doc, fresh_doc(&src, &key));
    one_owner(&r, &out);
    put(
        &src,
        "Mail/.[Gmail].Sent Mail/cur/21.h:2,S",
        gmail_sent(1).as_bytes(),
    );
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.summary.read, 1, "{r:?}");
    let doc = doc_of(&out, &key);
    assert!(tags_of(&doc).contains("\"sent\""), "{doc}");
    assert_eq!(doc, fresh_doc(&src, &key));
    one_owner(&r, &out);
}

/// Ruling: an unrelated new Sent mail, even from the sender of an old INBOX mail, leaves the
/// old mail's document byte-equal (its direction holds).
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn an_unrelated_sent_mail_leaves_old_documents_byte_equal() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    maildir(&src, "Mail");
    maildir(&src, "Mail/.Sent");
    let old = msg(
        "old-in@example.org",
        "anne@example.org",
        "Tue, 2 Jan 2024 08:00:00 +0000",
        "",
        "Old.",
    );
    put(&src, "Mail/cur/1.host:2,S", old.as_bytes());
    let o = opts(&src, &out, 2);
    convert(&mail_pipeline(), &o).unwrap();
    let key = key_of(&old);
    let before = doc_of(&out, &key);
    assert!(tags_of(&before).contains("\"received\""));
    let sent = msg("new-out@example.org", "anne@example.org", "", "", "New.");
    put(&src, "Mail/.Sent/cur/2.host:2,S", sent.as_bytes());
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.summary.read, 1, "{r:?}");
    assert_eq!(doc_of(&out, &key), before);
    one_owner(&r, &out);
}

/// A ZIP archive holding one member `name` with `bytes`.
fn zip_with(name: &str, bytes: &[u8]) -> Vec<u8> {
    use std::io::Write as _;
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    w.start_file(name, zip::write::SimpleFileOptions::default())
        .unwrap();
    w.write_all(bytes).unwrap();
    w.finish().unwrap().into_inner()
}

/// I1: a mail in a ZIP archive and a copy of it in a folder are one group of the copy choice:
/// one read, from the received copy, whichever copy the archive holds and whatever the names
/// and the worker count; one owner of every output; a run after it reads and hashes nothing.
#[test]
fn a_zip_member_and_a_folder_copy_are_one_group() {
    let (inbox, _, list) = review_copies("zip@example.org");
    let key = key_of(&inbox);
    for (in_zip, loose) in [(&list, &inbox), (&inbox, &list)] {
        for (zip_name, folder) in [("a.zip", "Z"), ("z.zip", "A")] {
            // The folder copy's name is in the document (`mail_folders`, the resource): the
            // documents are byte-equal across worker counts for one naming.
            let mut docs = Vec::new();
            for workers in [1, 4] {
                let dir = tempfile::tempdir().unwrap();
                let (src, out) = (dir.path().join("src"), dir.path().join("out"));
                put(&src, &format!("{folder}/m.eml"), loose.as_bytes());
                put(&src, zip_name, &zip_with("m.eml", in_zip.as_bytes()));
                let o = opts(&src, &out, workers);
                let r = convert(&mail_pipeline(), &o).unwrap();
                let case = format!("{zip_name} {folder} {workers}");
                assert_eq!(r.summary.read, 1, "{case}: {r:?}");
                let doc = doc_of(&out, &key);
                assert!(!doc.contains("LIST FOOTER"), "{case}: {doc}");
                assert!(doc.contains("mail_copies: 2\n"), "{case}: {doc}");
                one_owner(&r, &out);
                let ((r, blocks), hashed) = counted(messages_hashed, || {
                    counted(header_blocks_read, || {
                        convert(&mail_pipeline(), &o).unwrap()
                    })
                });
                assert_eq!(r.summary.read, 0, "{case}: {r:?}");
                assert_eq!(blocks.unwrap_or(0), 0, "{case}");
                assert_eq!(hashed.unwrap_or(0), 0, "{case}");
                assert_eq!(doc_of(&out, &key), doc, "{case}");
                one_owner(&r, &out);
                assert_eq!(
                    line_of(&doc, "mail_folders"),
                    format!("mail_folders: [\"{folder}\"]"),
                    "{case}"
                );
                docs.push(doc);
            }
            assert!(docs.windows(2).all(|w| w[0] == w[1]), "{docs:#?}");
        }
    }
}

/// A mail in a ZIP archive with no copy: its document as before the copy choice knew archive
/// members (folders, resource, tags), and a run after it reads nothing.
#[test]
fn a_zip_mail_alone_keeps_its_document() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let (inbox, _, _) = review_copies("zip-alone@example.org");
    put(&src, "Box/a.zip", &zip_with("in/m.eml", inbox.as_bytes()));
    let o = opts(&src, &out, 1);
    convert(&mail_pipeline(), &o).unwrap();
    let doc = doc_of(&out, &key_of(&inbox));
    // As before (86a9abcc): no folders, the resource is the Message-ID alone.
    assert_eq!(
        line_of(&doc, "resource"),
        "resource: \"mid:zip-alone@example.org\""
    );
    assert_eq!(tags_of(&doc), "tags: [\"rezzer\", \"mail\", \"eml\"]");
    assert!(!doc.contains("mail_folders"), "{doc}");
    assert!(!doc.contains("mail_copies"), "{doc}");
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.summary.read, 0, "{r:?}");
    one_owner(&r, &out);
}

/// I1 on a re-run: a mail read from a ZIP member (in an archive nested in another one, too),
/// then a copy delivered earlier comes to a folder: the folder copy becomes the primary, the
/// member's line names it, one owner; the run after it reads nothing.
#[test]
fn a_folder_copy_that_comes_first_takes_over_from_a_zip_member() {
    let (inbox, _, list) = review_copies("zip-later@example.org");
    let key = key_of(&inbox);
    for nested in [false, true] {
        for workers in [1, 4] {
            let dir = tempfile::tempdir().unwrap();
            let (src, out) = (dir.path().join("src"), dir.path().join("out"));
            let inner = zip_with("m.eml", list.as_bytes());
            let (archive, member) = if nested {
                (zip_with("inner.zip", &inner), "src/a.zip/inner.zip/m.eml")
            } else {
                (inner, "src/a.zip/m.eml")
            };
            put(&src, "a.zip", &archive);
            let o = opts(&src, &out, workers);
            let r = convert(&mail_pipeline(), &o).unwrap();
            let case = format!("nested {nested} workers {workers}");
            assert_eq!(r.summary.read, 1, "{case}: {r:?}");
            assert!(doc_of(&out, &key).contains("LIST FOOTER"), "{case}");
            put(&src, "B/m.eml", inbox.as_bytes());
            let r = convert(&mail_pipeline(), &o).unwrap();
            assert_eq!(r.summary.read, 1, "{case}: {r:?}");
            let doc = doc_of(&out, &key);
            assert!(!doc.contains("LIST FOOTER"), "{case}: {doc}");
            assert!(doc.contains("mail_copies: 2\n"), "{case}: {doc}");
            // The member was hashed from its archive, opened again after the walk.
            assert!(doc.contains("mail_copies_differ: true\n"), "{case}: {doc}");
            assert!(!doc.contains("could not be read"), "{case}: {doc}");
            let lines = final_lines(&r.run_dir);
            assert_eq!(
                lines[member].mail.as_ref().unwrap().same_as.as_deref(),
                Some("src/B/m.eml"),
                "{case}: {lines:#?}"
            );
            one_owner(&r, &out);
            let r = convert(&mail_pipeline(), &o).unwrap();
            assert_eq!(r.summary.read, 0, "{case}: {r:?}");
            one_owner(&r, &out);
        }
    }
}

/// I1 on a re-run: a mail read from a ZIP member (nested too) stays the primary when a later
/// copy comes to a folder: the member's header is read again from its archive (its line has no
/// delivery time), and the member is read again with the new count.
#[test]
fn a_zip_member_stays_the_primary_when_a_later_copy_comes() {
    let (inbox, _, list) = review_copies("zip-first@example.org");
    let key = key_of(&inbox);
    for nested in [false, true] {
        for workers in [1, 4] {
            let dir = tempfile::tempdir().unwrap();
            let (src, out) = (dir.path().join("src"), dir.path().join("out"));
            let inner = zip_with("m.eml", inbox.as_bytes());
            let (archive, member) = if nested {
                (zip_with("inner.zip", &inner), "src/a.zip/inner.zip/m.eml")
            } else {
                (inner, "src/a.zip/m.eml")
            };
            put(&src, "a.zip", &archive);
            let o = opts(&src, &out, workers);
            convert(&mail_pipeline(), &o).unwrap();
            put(&src, "B/m.eml", list.as_bytes());
            let r = convert(&mail_pipeline(), &o).unwrap();
            let case = format!("nested {nested} workers {workers}");
            assert_eq!(r.summary.read, 1, "{case}: {r:?}");
            let doc = doc_of(&out, &key);
            assert!(!doc.contains("LIST FOOTER"), "{case}: {doc}");
            assert!(doc.contains("mail_copies: 2\n"), "{case}: {doc}");
            let lines = final_lines(&r.run_dir);
            assert!(lines[member].mail.as_ref().unwrap().same_as.is_none());
            assert_eq!(
                lines["src/B/m.eml"]
                    .mail
                    .as_ref()
                    .unwrap()
                    .same_as
                    .as_deref(),
                Some(member),
                "{case}"
            );
            one_owner(&r, &out);
            let r = convert(&mail_pipeline(), &o).unwrap();
            assert_eq!(r.summary.read, 0, "{case}: {r:?}");
        }
    }
}

/// Concern 5: the read copy's file is gone and the copy that takes over cannot be read yet:
/// the mail's document stays, named by the copy's not-read line, never moved aside; the read
/// that finally works writes it.
#[cfg(unix)]
#[test]
fn a_gone_primary_keeps_its_document_until_the_copy_reads() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let (inbox, _, list) = review_copies("gone-fail@example.org");
    put(&src, "A/m.eml", inbox.as_bytes());
    put(&src, "B/m.eml", list.as_bytes());
    let o = opts(&src, &out, 1);
    convert(&mail_pipeline(), &o).unwrap();
    let key = key_of(&inbox);
    let before = doc_of(&out, &key);
    std::fs::remove_file(src.join("A/m.eml")).unwrap();
    let b = src.join("B/m.eml");
    std::fs::set_permissions(&b, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::File::open(&b).is_ok() {
        // Running as a user that reads every file: nothing to pin here.
        std::fs::set_permissions(&b, std::fs::Permissions::from_mode(0o644)).unwrap();
        return;
    }
    let r = convert(&mail_pipeline(), &o);
    std::fs::set_permissions(&b, std::fs::Permissions::from_mode(0o644)).unwrap();
    let r = r.unwrap();
    assert_eq!(r.summary.not_read, 1, "{r:?}");
    assert_eq!(doc_of(&out, &key), before);
    assert_eq!(removed_files(&out), Vec::<String>::new());
    let line = &final_lines(&r.run_dir)["src/B/m.eml"];
    assert_eq!(line.kind, JournalKind::NotRead, "{line:?}");
    assert!(
        line.outputs
            .iter()
            .any(|o| o.path == format!("mail/{key}.md")),
        "{line:?}"
    );
    one_owner(&r, &out);
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.summary.read, 1, "{r:?}");
    assert!(doc_of(&out, &key).contains("LIST FOOTER"));
    one_owner(&r, &out);
}

/// A ZIP archive holding `members`, stored without compression, so cutting it in half breaks
/// its central directory.
fn zip_stored(members: &[(&str, &[u8])]) -> Vec<u8> {
    use std::io::Write as _;
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, bytes) in members {
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        w.start_file(*name, options).unwrap();
        w.write_all(bytes).unwrap();
    }
    w.finish().unwrap().into_inner()
}

/// The mail pipeline with an entry limit of `max` per archive.
fn pipeline_with_entries(max: u64) -> Pipeline {
    let mut registry = Registry::new();
    registry.register(Box::new(rezzer_read_text::TextReader));
    registry.register(Box::new(rezzer_read_mail::MailReader));
    let mut config = Config {
        cache: false,
        ..Config::default()
    };
    config.limits.max_container_entries = max;
    Pipeline::new(config, registry)
}

/// The document of `key` from a fresh run of `src` with `pipeline`, if it has one.
fn fresh_with(pipeline: &Pipeline, src: &Path, key: &str) -> Option<String> {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("fresh");
    convert(pipeline, &opts(src, &out, 1)).unwrap();
    std::fs::read_to_string(out.join(format!("mail/{key}.md"))).ok()
}

/// N1: the read copy of a mail lies in a level the next run cannot list (`spoil` makes it so):
/// its kept line joins the copy choice. The folder copy is read, the kept line names it and
/// owns nothing, and the document is what a fresh run gives; once the folder copy is gone too,
/// one owner still, and again what a fresh run gives.
fn kept_line_case(
    pipeline: &Pipeline,
    setup: impl Fn(&Path, &str),
    spoil: impl Fn(&Path),
    kept: &str,
    folder: &str,
    workers: usize,
) {
    let (inbox, _, list) = review_copies("kept@example.org");
    let key = key_of(&inbox);
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    setup(&src, &inbox);
    put(&src, &format!("{folder}/m.eml"), list.as_bytes());
    let o = opts(&src, &out, workers);
    let r = convert(pipeline, &o).unwrap();
    let case = format!("{kept} {folder} workers {workers}");
    assert!(!doc_of(&out, &key).contains("LIST FOOTER"), "{case}");
    assert!(
        final_lines(&r.run_dir)[kept]
            .mail
            .as_ref()
            .unwrap()
            .same_as
            .is_none()
    );
    spoil(&src);
    let r = convert(pipeline, &o).unwrap();
    one_owner(&r, &out);
    let doc = doc_of(&out, &key);
    assert!(doc.contains("LIST FOOTER"), "{case}: {doc}");
    let lines = final_lines(&r.run_dir);
    let copy = format!("src/{folder}/m.eml");
    assert_eq!(
        lines[kept].mail.as_ref().unwrap().same_as.as_deref(),
        Some(copy.as_str()),
        "{case}"
    );
    assert!(lines[kept].outputs.is_empty(), "{case}");
    assert_eq!(Some(doc), fresh_with(pipeline, &src, &key), "{case}");
    // A run after it with nothing changed reads nothing.
    let r = convert(pipeline, &o).unwrap();
    assert_eq!(r.summary.read, 0, "{case}: {r:?}");
    one_owner(&r, &out);
    std::fs::remove_file(src.join(&copy["src/".len()..])).unwrap();
    let r = convert(pipeline, &o).unwrap();
    one_owner(&r, &out);
    let doc = std::fs::read_to_string(out.join(format!("mail/{key}.md"))).ok();
    assert_eq!(doc, fresh_with(pipeline, &src, &key), "{case}");
}

/// Final wave B: the settings change in the run in which an archive that holds a copy of a mail
/// is cut in half. The copy in the archive is the read copy or a copy line. The folder copy is
/// read once with the new settings; the kept line names it and owns nothing, so the next run
/// with the same settings reads nothing (a kept copy line keeps the settings of the run that
/// wrote it, and it is not read while its level stays unreadable).
#[test]
fn a_kept_copy_line_does_not_read_its_group_again_after_a_settings_change() {
    let (inbox, _, list) = review_copies("kept-settings@example.org");
    let key = key_of(&inbox);
    for (zipped, loose) in [(&inbox, &list), (&list, &inbox)] {
        let good = zip_stored(&[("m.eml", zipped.as_bytes()), ("t.txt", b"text\n")]);
        for (zip_name, folder) in [("z.zip", "A"), ("a.zip", "Z")] {
            for workers in [1, 4] {
                let footer = zipped.contains("LIST FOOTER");
                let case = format!("list zipped {footer} {zip_name} {folder} workers {workers}");
                let dir = tempfile::tempdir().unwrap();
                let (src, out) = (dir.path().join("src"), dir.path().join("out"));
                put(&src, zip_name, &good);
                put(&src, &format!("{folder}/m.eml"), loose.as_bytes());
                let mut o = opts(&src, &out, workers);
                convert(&mail_pipeline(), &o).unwrap();
                put(&src, zip_name, &good[..good.len() / 2]);
                o.request.part_size = Some(123_456);
                let r = convert(&mail_pipeline(), &o).unwrap();
                assert_eq!(r.summary.read, 1, "{case}: {r:?}");
                one_owner(&r, &out);
                let r = convert(&mail_pipeline(), &o).unwrap();
                assert_eq!(r.summary.read, 0, "{case}: {r:?}");
                one_owner(&r, &out);
                let lines = final_lines(&r.run_dir);
                let kept = &lines[&format!("src/{zip_name}/m.eml")];
                let copy = format!("src/{folder}/m.eml");
                assert_eq!(
                    kept.mail.as_ref().unwrap().same_as.as_deref(),
                    Some(copy.as_str()),
                    "{case}"
                );
                let fresh = dir.path().join("fresh");
                let mut f = opts(&src, &fresh, 1);
                f.request.part_size = o.request.part_size;
                convert(&mail_pipeline(), &f).unwrap();
                let doc =
                    |root: &Path| std::fs::read_to_string(root.join(format!("mail/{key}.md")));
                assert_eq!(doc(&out).unwrap(), doc(&fresh).unwrap(), "{case}");
            }
        }
    }
}

/// N1: the archive of the read copy is cut in half (no longer a ZIP archive).
#[test]
fn a_mail_kept_in_a_truncated_zip_joins_the_copy_choice() {
    let (inbox, _, _) = review_copies("kept@example.org");
    let good = zip_stored(&[("m.eml", inbox.as_bytes()), ("t.txt", b"text\n")]);
    for (zip_name, folder) in [("z.zip", "A"), ("a.zip", "Z")] {
        for workers in [1, 4] {
            let good = good.clone();
            kept_line_case(
                &mail_pipeline(),
                |src, _| put(src, zip_name, &good),
                |src| put(src, zip_name, &good[..good.len() / 2]),
                &format!("src/{zip_name}/m.eml"),
                folder,
                workers,
            );
        }
    }
}

/// N1: the archive of the read copy grows past the entry limit.
#[test]
fn a_mail_kept_in_a_zip_past_the_entry_limit_joins_the_copy_choice() {
    let (inbox, _, _) = review_copies("kept@example.org");
    let small = zip_with("m.eml", inbox.as_bytes());
    let mut members: Vec<(String, Vec<u8>)> = (0..4)
        .map(|i| (format!("a{i}.txt"), format!("t{i}\n").into_bytes()))
        .collect();
    members.push(("m.eml".to_string(), inbox.as_bytes().to_vec()));
    let refs: Vec<(&str, &[u8])> = members
        .iter()
        .map(|(n, b)| (n.as_str(), b.as_slice()))
        .collect();
    let big = zip_stored(&refs);
    for (zip_name, folder) in [("z.zip", "A"), ("a.zip", "Z")] {
        for workers in [1, 4] {
            kept_line_case(
                &pipeline_with_entries(3),
                |src, _| put(src, zip_name, &small),
                |src| put(src, zip_name, &big),
                &format!("src/{zip_name}/m.eml"),
                folder,
                workers,
            );
        }
    }
}

/// N1: the Maildir of the read copy can no longer be listed (its `cur` is not readable).
#[cfg(unix)]
#[test]
fn a_mail_kept_in_an_unreadable_maildir_joins_the_copy_choice() {
    use std::os::unix::fs::PermissionsExt;
    let probe = tempfile::tempdir().unwrap();
    let locked = probe.path().join("locked");
    std::fs::create_dir(&locked).unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let reads_all = std::fs::read_dir(&locked).is_ok();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    if reads_all {
        // Running as a user that reads every folder: nothing to pin here.
        return;
    }
    let (inbox, _, _) = review_copies("kept@example.org");
    let key = key_of(&inbox);
    for (box_name, folder) in [("Mail", "A"), ("Mail", "Z")] {
        for workers in [1, 4] {
            let holder = tempfile::tempdir().unwrap();
            let cur = std::cell::RefCell::new(None);
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                kept_line_case(
                    &mail_pipeline(),
                    |src, m| {
                        maildir(src, box_name);
                        put(src, &format!("{box_name}/cur/1.host:2,S"), m.as_bytes());
                    },
                    |src| {
                        let c = src.join(box_name).join("cur");
                        std::fs::set_permissions(&c, std::fs::Permissions::from_mode(0o000))
                            .unwrap();
                        *cur.borrow_mut() = Some(c);
                    },
                    &format!("src/{box_name}/{key}"),
                    folder,
                    workers,
                );
            }));
            if let Some(c) = cur.borrow().as_ref() {
                std::fs::set_permissions(c, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            drop(holder);
            if let Err(panic) = result {
                std::panic::resume_unwind(panic);
            }
        }
    }
}

/// N2: a member whose read was settled as not read (it passes the ratio limit) is not
/// unpacked again on the next run, and the detection unpacks are counted.
#[test]
fn a_settled_member_is_not_unpacked_again() {
    let body = "A long line of the body to pass the ratio limit of the archive.\r\n".repeat(20_000);
    let big = msg(
        "settled@example.org",
        "anne@example.org",
        "Tue, 2 Jan 2024 08:00:00 +0000",
        "",
        &body,
    );
    let (inbox, _, _) = review_copies("plain-member@example.org");
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, bytes) in [("big.eml", big.as_bytes()), ("m.eml", inbox.as_bytes())] {
        use std::io::Write as _;
        w.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        w.write_all(bytes).unwrap();
    }
    put(&src, "a.zip", &w.finish().unwrap().into_inner());
    let o = opts(&src, &out, 1);
    let (r, unpacked) = counted(members_unpacked, || convert(&mail_pipeline(), &o).unwrap());
    assert_eq!(r.summary.not_read, 1, "{r:?}");
    assert!(unpacked.unwrap_or(1) > 0);
    let line = &final_lines(&r.run_dir)["src/a.zip/big.eml"];
    assert!(line.settled, "{line:?}");
    let (r, unpacked) = counted(members_unpacked, || convert(&mail_pipeline(), &o).unwrap());
    assert_eq!(r.summary.read, 0, "{r:?}");
    assert_eq!(unpacked.unwrap_or(0), 0);
}

/// N1: the damaged archive is whole again: its member is walked, and as the received copy it
/// is read again as the primary, as a fresh run reads it; one owner.
#[test]
fn a_mail_kept_in_a_restored_zip_is_read_again() {
    let (inbox, _, list) = review_copies("restored@example.org");
    let key = key_of(&inbox);
    let good = zip_stored(&[("m.eml", inbox.as_bytes()), ("t.txt", b"text\n")]);
    for (zip_name, folder) in [("z.zip", "A"), ("a.zip", "Z")] {
        for workers in [1, 4] {
            let case = format!("{zip_name} {folder} workers {workers}");
            let dir = tempfile::tempdir().unwrap();
            let (src, out) = (dir.path().join("src"), dir.path().join("out"));
            put(&src, zip_name, &good);
            put(&src, &format!("{folder}/m.eml"), list.as_bytes());
            let o = opts(&src, &out, workers);
            convert(&mail_pipeline(), &o).unwrap();
            put(&src, zip_name, &good[..good.len() / 2]);
            convert(&mail_pipeline(), &o).unwrap();
            assert!(doc_of(&out, &key).contains("LIST FOOTER"), "{case}");
            put(&src, zip_name, &good);
            let r = convert(&mail_pipeline(), &o).unwrap();
            one_owner(&r, &out);
            let doc = doc_of(&out, &key);
            assert!(!doc.contains("LIST FOOTER"), "{case}: {doc}");
            assert_eq!(
                Some(doc),
                fresh_with(&mail_pipeline(), &src, &key),
                "{case}"
            );
            let r = convert(&mail_pipeline(), &o).unwrap();
            assert_eq!(r.summary.read, 0, "{case}: {r:?}");
        }
    }
}

// Task 18b: the derived phase. Attachments and forwards are read once per run, after every mail
// of the run, with every name the run gives them; a mail's line waits for them.

/// A mail with the Message-ID `id`, the text `text`, the text attachments `attachments` (name
/// and text) and the forwarded mails `forwards`.
fn parts_mail(id: &str, text: &str, attachments: &[(&str, &str)], forwards: &[&str]) -> String {
    let mut m = format!(
        "Received: from mx.example.org by mail.example.org; Tue, 2 Jan 2024 08:00:00 +0000\r\n\
         From: Anne <anne@example.org>\r\n\
         To: bert@example.org\r\n\
         Subject: Parts {id}\r\n\
         Date: Mon, 1 Jan 2024 10:00:00 +0200\r\n\
         Message-ID: <{id}>\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"b1\"\r\n\r\n\
         --b1\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\r\n{text}\r\n"
    );
    for (name, body) in attachments {
        m.push_str(&format!(
            "--b1\r\nContent-Type: text/plain; charset=utf-8; name=\"{name}\"\r\n\
             Content-Disposition: attachment; filename=\"{name}\"\r\n\r\n{body}\r\n"
        ));
    }
    for inner in forwards {
        m.push_str(&format!(
            "--b1\r\nContent-Type: message/rfc822\r\n\r\n{inner}\r\n"
        ));
    }
    m.push_str("--b1--\r\n");
    m
}

/// The attachment keys the mail line of `address` names, in its order.
fn attachment_keys(r: &RunReport, address: &str) -> Vec<String> {
    final_lines(&r.run_dir)[address]
        .mail
        .as_ref()
        .unwrap()
        .attachments
        .iter()
        .map(|a| a.key.clone())
        .collect()
}

/// Whether the line of `address` names the output `path`.
fn names_output(r: &RunReport, address: &str, path: &str) -> bool {
    final_lines(&r.run_dir)[address]
        .outputs
        .iter()
        .any(|o| o.path == path)
}

/// Waits until `flag` is set, at most ten seconds.
fn wait_for(flag: &std::sync::atomic::AtomicBool) {
    let start = std::time::Instant::now();
    while !flag.load(std::sync::atomic::Ordering::SeqCst)
        && start.elapsed() < std::time::Duration::from_secs(10)
    {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// A stop between the mail phase and the derived phase leaves the mail without a line; the
/// resumed run reads it again, writes its attachment, and its line names the attachment.
#[test]
fn stop_before_the_derived_phase_resumes_the_attachments() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let m = parts_mail(
        "stop@example.org",
        "See the file.",
        &[("plan.txt", "The plan in a file.")],
        &[],
    );
    put(&src, "Box/m.eml", m.as_bytes());
    let mut o = opts(&src, &out, 2);
    let cancel = o.request.cancel.clone();
    let saw = Arc::new(AtomicBool::new(false));
    {
        let saw = saw.clone();
        o.hooks.events = Some(Arc::new(move |what: &str| {
            if what == "derived phase" {
                saw.store(true, Ordering::SeqCst);
                cancel.cancel();
            }
        }));
    }
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert!(saw.load(Ordering::SeqCst), "no derived phase: {r:?}");
    assert_eq!(r.status, RunStatus::Stopped, "{r:?}");
    assert!(
        mail_lines(&r.run_dir).is_empty(),
        "{:#?}",
        mail_lines(&r.run_dir)
    );
    assert!(
        files_under(&out.join("attachment")).is_empty(),
        "{:?}",
        files_under(&out.join("attachment"))
    );
    let r = convert(&mail_pipeline(), &opts(&src, &out, 2)).unwrap();
    assert_eq!(r.status, RunStatus::Done, "{r:?}");
    assert_eq!(r.summary.read, 1, "{r:?}");
    let keys = attachment_keys(&r, "src/Box/m.eml");
    assert_eq!(keys.len(), 1);
    let path = format!("attachment/{}.md", keys[0]);
    assert!(names_output(&r, "src/Box/m.eml", &path), "{path}");
    assert!(out.join(&path).is_file(), "{path}");
}

/// One attachment in ten mails is read once, after the mails; each mail links it and each
/// mail line names its document, which lists the ten names.
#[test]
fn one_attachment_in_ten_mails_is_read_once() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    for n in 0..10 {
        let m = parts_mail(
            &format!("ten{n}@example.org"),
            "The notes.",
            &[(&format!("notes-{n}.txt"), "The same notes for all ten.")],
            &[],
        );
        put(&src, &format!("Box/m{n}.eml"), m.as_bytes());
    }
    let o = opts(&src, &out, 4);
    let (r, reads) = counted(derived_reads, || convert(&mail_pipeline(), &o).unwrap());
    assert_eq!(r.summary.read, 10, "{r:?}");
    assert_eq!(reads.unwrap_or(1), 1, "derived reads");
    let key = attachment_keys(&r, "src/Box/m0.eml").remove(0);
    let path = format!("attachment/{key}.md");
    let lines = mail_lines(&r.run_dir);
    assert_eq!(lines.len(), 10);
    let mut links = 0;
    for (address, e) in &lines {
        assert!(e.outputs.iter().any(|o| o.path == path), "{address}: {e:?}");
        let doc = doc_of(&out, &e.mail.as_ref().unwrap().key);
        links += doc
            .matches(&format!("has_attachment [[attachment/{key}"))
            .count();
    }
    assert_eq!(links, 10);
    let doc = std::fs::read_to_string(out.join(&path)).unwrap();
    for n in 0..10 {
        assert!(doc.contains(&format!("notes-{n}.txt")), "{doc}");
    }
}

/// One of two mails that name one attachment changes: it alone is read again, and the
/// attachment's document keeps the name the unchanged mail gives it, as a fresh run writes it.
#[test]
fn attachment_names_survive_a_partial_rerun() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let a = |text: &str| parts_mail("a@example.org", text, &[("a.txt", "Shared bytes.")], &[]);
    let b = parts_mail(
        "b@example.org",
        "Second.",
        &[("b.txt", "Shared bytes.")],
        &[],
    );
    put(&src, "Box/a.eml", a("First.").as_bytes());
    put(&src, "Box/b.eml", b.as_bytes());
    let o = opts(&src, &out, 2);
    let r = convert(&mail_pipeline(), &o).unwrap();
    let path = format!("attachment/{}.md", attachment_keys(&r, "src/Box/b.eml")[0]);
    let first = std::fs::read_to_string(out.join(&path)).unwrap();
    assert!(
        first.contains("a.txt") && first.contains("b.txt"),
        "{first}"
    );
    put(&src, "Box/a.eml", a("First, changed.").as_bytes());
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.summary.read, 1, "{r:?}");
    let doc = std::fs::read_to_string(out.join(&path)).unwrap();
    assert!(doc.contains("a.txt") && doc.contains("b.txt"), "{doc}");
    assert_eq!(doc, first);
    let fresh = tempfile::tempdir().unwrap();
    convert(&mail_pipeline(), &opts(&src, fresh.path(), 1)).unwrap();
    assert_eq!(
        std::fs::read_to_string(fresh.path().join(&path)).unwrap(),
        doc
    );
    assert!(names_output(&r, "src/Box/a.eml", &path));
    assert!(names_output(&r, "src/Box/b.eml", &path));
}

/// A forward whose mail is also a unit of the run (a file in a folder, a member of a ZIP
/// archive) is not read from the forward: the unit writes the document, its line alone names
/// it, whatever the names and the worker count (carry 5).
#[test]
fn forward_that_is_also_a_unit_is_not_written_twice() {
    let inner = msg(
        "inner@example.org",
        "carl@example.org",
        "Tue, 2 Jan 2024 07:00:00 +0000",
        "",
        "The inner mail.",
    );
    let wrapper = parts_mail("wrap@example.org", "Forwarded.", &[], &[&inner]);
    let key = key_of(&inner);
    let path = format!("mail/{key}.md");
    let mut docs = Vec::new();
    for (a, b) in [("a.eml", "z.eml"), ("z.eml", "a.eml")] {
        for workers in [1, 4] {
            let case = format!("{a} {b} workers {workers}");
            let dir = tempfile::tempdir().unwrap();
            let (src, out) = (dir.path().join("src"), dir.path().join("out"));
            put(&src, &format!("Box/{a}"), wrapper.as_bytes());
            put(&src, &format!("Inbox/{b}"), inner.as_bytes());
            let o = opts(&src, &out, workers);
            let (r, reads) = counted(derived_reads, || convert(&mail_pipeline(), &o).unwrap());
            assert_eq!(r.summary.read, 2, "{case}: {r:?}");
            assert_eq!(reads.unwrap_or(0), 0, "{case}");
            assert!(names_output(&r, &format!("src/Inbox/{b}"), &path), "{case}");
            assert!(!names_output(&r, &format!("src/Box/{a}"), &path), "{case}");
            one_owner(&r, &out);
            let doc = doc_of(&out, &key);
            assert!(doc.contains("Inbox"), "{case}: {doc}");
            docs.push(doc);
        }
    }
    assert!(docs.windows(2).all(|w| w[0] == w[1]), "{docs:#?}");
    // The unit is a member of a ZIP archive.
    for workers in [1, 4] {
        let dir = tempfile::tempdir().unwrap();
        let (src, out) = (dir.path().join("src"), dir.path().join("out"));
        put(&src, "Box/a.eml", wrapper.as_bytes());
        put(&src, "inner.zip", &zip_with("inner.eml", inner.as_bytes()));
        let o = opts(&src, &out, workers);
        let (r, reads) = counted(derived_reads, || convert(&mail_pipeline(), &o).unwrap());
        assert_eq!(r.summary.read, 2, "{r:?}");
        assert_eq!(reads.unwrap_or(0), 0);
        assert!(names_output(&r, "src/inner.zip/inner.eml", &path));
        assert!(!names_output(&r, "src/Box/a.eml", &path));
        one_owner(&r, &out);
    }
}

/// The derived parts are spilled to `.rezzer/tmp/derived/` for the derived phase, and that
/// folder is gone when the run ends; a crashed run's leftovers there go at the next run, and
/// nothing else changes (carry 4).
#[test]
fn derived_spills_are_removed_at_the_end() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let m = parts_mail(
        "spill@example.org",
        "A file.",
        &[("spill.txt", "Spilled.")],
        &[],
    );
    put(&src, "Box/m.eml", m.as_bytes());
    let spills = out.join("src/.rezzer/tmp/derived");
    let seen: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
    let mut o = opts(&src, &out, 2);
    {
        let (seen, spills) = (seen.clone(), spills.clone());
        o.hooks.events = Some(Arc::new(move |what: &str| {
            if what == "derived phase" {
                let names = std::fs::read_dir(&spills)
                    .map(|d| {
                        d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                seen.lock().unwrap().extend(names);
            }
        }));
    }
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.status, RunStatus::Done, "{r:?}");
    let spilled = seen.lock().unwrap().clone();
    assert_eq!(spilled.len(), 1, "{spilled:?}");
    assert!(!spills.exists(), "{:?}", files_under(&spills));
    // A crashed run left a spill; a file of the state folder is not the spill folder's.
    let attachment = files_under(&out.join("attachment"));
    let before: Vec<Vec<u8>> = attachment
        .iter()
        .map(|p| std::fs::read(p).unwrap())
        .collect();
    put(&spills, "leftover", b"from a crashed run");
    put(&out.join("src/.rezzer"), "keep.txt", b"not a spill");
    let r = convert(&mail_pipeline(), &opts(&src, &out, 2)).unwrap();
    assert_eq!(r.status, RunStatus::Done, "{r:?}");
    assert!(!spills.exists(), "{:?}", files_under(&spills));
    assert_eq!(
        std::fs::read(out.join("src/.rezzer/keep.txt")).unwrap(),
        b"not a spill"
    );
    let after: Vec<Vec<u8>> = attachment
        .iter()
        .map(|p| std::fs::read(p).unwrap())
        .collect();
    assert_eq!(before, after);
}

/// Carry 2 (Task 16-1 concern 1): one unit's clean-up runs while another mail that names the
/// same attachment is in flight. The attachment is there at the end, named by every line that
/// derived it, and its document lists their names (the failed mail's name is not one).
#[test]
fn a_mail_in_flight_keeps_its_attachment_through_another_units_cleanup() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    for (name, id) in [
        ("b", "b@example.org"),
        ("c", "c@example.org"),
        ("x", "x@example.org"),
    ] {
        let m = parts_mail(
            id,
            "Shared.",
            &[(&format!("{name}.txt"), "The same notes.")],
            &[],
        );
        put(&src, &format!("Box/{name}.eml"), m.as_bytes());
    }
    let mut o = opts(&src, &out, 2);
    let b_started = Arc::new(AtomicBool::new(false));
    let x_journalled = Arc::new(AtomicBool::new(false));
    {
        let (b_started, x_journalled) = (b_started.clone(), x_journalled.clone());
        o.hooks.before_read = Some(Arc::new(move |address: &str| {
            if address == "src/Box/b.eml" {
                b_started.store(true, Ordering::SeqCst);
                wait_for(&x_journalled);
            }
        }));
    }
    {
        let b_started = b_started.clone();
        o.hooks.after_run_into = Some(Arc::new(move |address: &str| {
            if address == "src/Box/x.eml" {
                wait_for(&b_started);
                panic!("a test makes the read of x stop");
            }
        }));
    }
    {
        let x_journalled = x_journalled.clone();
        o.hooks.events = Some(Arc::new(move |what: &str| {
            if what == "append src/Box/x.eml" {
                x_journalled.store(true, Ordering::SeqCst);
            }
        }));
    }
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.status, RunStatus::Done, "{r:?}");
    assert!(b_started.load(Ordering::SeqCst) && x_journalled.load(Ordering::SeqCst));
    let lines = final_lines(&r.run_dir);
    let x = &lines["src/Box/x.eml"];
    assert_eq!(x.completeness.as_deref(), Some("failed"), "{x:?}");
    assert!(x.outputs.is_empty(), "{x:?}");
    let path = format!("attachment/{}.md", attachment_keys(&r, "src/Box/b.eml")[0]);
    assert!(out.join(&path).is_file(), "{path}");
    assert!(names_output(&r, "src/Box/b.eml", &path));
    assert!(names_output(&r, "src/Box/c.eml", &path));
    let doc = std::fs::read_to_string(out.join(&path)).unwrap();
    assert!(doc.contains("b.txt") && doc.contains("c.txt"), "{doc}");
    assert!(!doc.contains("x.txt"), "{doc}");
}

/// Carry 3: a mail's own read writes no attachment; the derived phase is the only writer of
/// `attachment/` and reads its parts in key order, whatever the worker count.
#[test]
fn the_derived_phase_alone_writes_attachments_in_key_order() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    for n in 0..6 {
        let m = parts_mail(
            &format!("order{n}@example.org"),
            "Files.",
            &[
                (&format!("own-{n}.txt"), &format!("Own notes {n}.")),
                ("shared.txt", "Shared notes."),
            ],
            &[],
        );
        put(&src, &format!("Box/m{n}.eml"), m.as_bytes());
    }
    let mut o = opts(&src, &out, 4);
    let own: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
    let events: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
    // The attachment files on disk when the derived phase starts: the mail phase wrote none.
    let before: Arc<std::sync::Mutex<Option<usize>>> = Arc::default();
    {
        let own = own.clone();
        o.hooks.mail_written = Some(Arc::new(
            move |_: &str, _: &Path, written: &mut Vec<rezzer_pipeline::WrittenFile>| {
                own.lock()
                    .unwrap()
                    .extend(written.iter().map(|w| w.path.clone()));
            },
        ));
    }
    {
        let events = events.clone();
        let before = before.clone();
        let attachments = out.join("attachment");
        o.hooks.events = Some(Arc::new(move |what: &str| {
            if what == "derived phase" {
                *before.lock().unwrap() = Some(files_under(&attachments).len());
            }
            if what.starts_with("derived ") {
                events.lock().unwrap().push(what.to_string());
            }
        }));
    }
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.status, RunStatus::Done, "{r:?}");
    let before = *before.lock().unwrap();
    assert_eq!(before, Some(0));
    let own = own.lock().unwrap().clone();
    assert!(!own.is_empty());
    assert!(own.iter().all(|p| p.starts_with("mail/")), "{own:?}");
    let events = events.lock().unwrap().clone();
    assert_eq!(events.first().map(String::as_str), Some("derived phase"));
    let reads: Vec<&String> = events[1..].iter().collect();
    assert_eq!(reads.len(), 7, "{events:?}");
    let mut sorted = reads.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(reads, sorted, "{events:?}");
}

/// Carry 4: a shared attachment stays while any line names it and moves with its last mail.
#[test]
fn a_shared_attachment_moves_only_with_its_last_mail() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    for (name, id) in [("a", "move-a@example.org"), ("b", "move-b@example.org")] {
        let m = parts_mail(
            id,
            "Shared.",
            &[(&format!("{name}.txt"), "Moving notes.")],
            &[],
        );
        put(&src, &format!("Box/{name}.eml"), m.as_bytes());
    }
    let o = opts(&src, &out, 2);
    let r = convert(&mail_pipeline(), &o).unwrap();
    let path = format!("attachment/{}.md", attachment_keys(&r, "src/Box/a.eml")[0]);
    std::fs::remove_file(src.join("Box/a.eml")).unwrap();
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.status, RunStatus::Done, "{r:?}");
    assert!(out.join(&path).is_file(), "{path}");
    assert!(names_output(&r, "src/Box/b.eml", &path));
    std::fs::remove_file(src.join("Box/b.eml")).unwrap();
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.status, RunStatus::Done, "{r:?}");
    assert!(!out.join(&path).exists(), "{path}");
}

/// Every counted step of a run, before and after it: mail and derived reads aside, header
/// blocks, hashes, member unpacks and mbox bytes split.
fn steps() -> [Option<u64>; 6] {
    [
        derived_reads(),
        mails_read_again(),
        header_blocks_read(),
        messages_hashed(),
        members_unpacked(),
        mbox_bytes_split(),
    ]
}

/// Every file under `root` with its bytes and modification time, by relative path, without the
/// run file (which records when a run ran).
fn snapshot(root: &Path) -> BTreeMap<String, (Vec<u8>, std::time::SystemTime)> {
    files_under(root)
        .into_iter()
        .map(|p| {
            let rel = p.strip_prefix(root).unwrap().to_string_lossy().into_owned();
            let meta = std::fs::symlink_metadata(&p).unwrap();
            (rel, (std::fs::read(&p).unwrap(), meta.modified().unwrap()))
        })
        .filter(|(rel, _)| !rel.ends_with(".rezzer/run.json"))
        .collect()
}

/// The paths whose bytes or modification time differ between two snapshots, or that only one
/// has.
fn changed(
    a: &BTreeMap<String, (Vec<u8>, std::time::SystemTime)>,
    b: &BTreeMap<String, (Vec<u8>, std::time::SystemTime)>,
) -> Vec<String> {
    let mut paths: Vec<String> = a.keys().chain(b.keys()).cloned().collect();
    paths.sort();
    paths.dedup();
    paths
        .into_iter()
        .filter(|p| a.get(p) != b.get(p))
        .map(|p| {
            let bytes = |m: &BTreeMap<String, (Vec<u8>, std::time::SystemTime)>| {
                m.get(&p).map(|(b, _)| b.clone())
            };
            let how = if bytes(a) == bytes(b) {
                "time"
            } else {
                "bytes"
            };
            format!("{p} ({how})")
        })
        .collect()
}

/// The mbox file of the messages `ms`.
fn mbox_of(ms: &[&str]) -> String {
    ms.iter()
        .map(|m| {
            format!(
                "From anne@example.org Mon Jan  1 10:00:00 2024\n{}\n",
                m.replace("\r\n", "\n")
            )
        })
        .collect()
}

/// The same store twice (a Maildir, an Apple Mail mailbox, an mbox file and a ZIP archive with
/// mail, with a shared attachment and a forward): no file changes, the journal is byte-equal
/// after compaction, and nothing is read, hashed, unpacked or split (carries 6 and 7).
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn second_run_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let shared = |n: &str| (format!("{n}.txt"), "Notes every store has.".to_string());
    let with = |id: &str, n: &str| {
        let (name, body) = shared(n);
        parts_mail(id, "Shared notes.", &[(&name, &body)], &[])
    };
    let inner = msg(
        "forwarded@example.org",
        "carl@example.org",
        "Tue, 2 Jan 2024 07:00:00 +0000",
        "",
        "The forwarded mail.",
    );
    maildir(&src, "Mail");
    put(
        &src,
        "Mail/cur/1.host:2,S",
        with("md1@example.org", "maildir").as_bytes(),
    );
    put(
        &src,
        "Mail/cur/2.host:2,S",
        parts_mail("md2@example.org", "Forwarding.", &[], &[&inner]).as_bytes(),
    );
    put(&src, "Apple.mbox/Info.plist", plist());
    put(
        &src,
        "Apple.mbox/Messages/1.emlx",
        &emlx(&with("apple1@example.org", "apple")),
    );
    let plain = msg("mbox1@example.org", "anne@example.org", "", "", "Plain.");
    put(
        &src,
        "Lists.mbox",
        mbox_of(&[&with("mbox2@example.org", "mbox"), &plain]).as_bytes(),
    );
    put(
        &src,
        "old.zip",
        &zip_with("z.eml", with("zip1@example.org", "zip").as_bytes()),
    );
    let o = opts(&src, &out, 4);
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.status, RunStatus::Done, "{r:?}");
    assert_eq!(r.summary.read, 6, "{r:?}");
    let journal = std::fs::read(r.run_dir.join(".rezzer/journal.jsonl")).unwrap();
    let before = snapshot(&out);
    let mut again = opts(&src, &out, 4);
    again.request.generated_at = Some("2026-12-08T10:00:00Z".to_string());
    let appended: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
    {
        let appended = appended.clone();
        again.hooks.journal_error = Some(Arc::new(move |key: &str| {
            appended.lock().unwrap().push(key.to_string());
            None
        }));
    }
    let start = steps();
    let r = convert(&mail_pipeline(), &again).unwrap();
    let end = steps();
    let appended = appended.lock().unwrap().clone();
    assert!(appended.is_empty(), "lines appended: {appended:?}");
    assert_eq!(r.status, RunStatus::Done, "{r:?}");
    assert_eq!(r.summary.read, 0, "{r:?}");
    assert_eq!(r.summary.removed, 0, "{r:?}");
    for (n, (a, b)) in start.iter().zip(&end).enumerate() {
        if let (Some(a), Some(b)) = (a, b) {
            assert_eq!(b - a, 0, "counted step {n}");
        }
    }
    assert_eq!(
        std::fs::read(r.run_dir.join(".rezzer/journal.jsonl")).unwrap(),
        journal
    );
    let after = snapshot(&out);
    assert_eq!(changed(&before, &after), Vec::<String>::new());
}

/// Review Focus 2: a Maildir message whose flags change, and one that moves from `new/` to
/// `cur/`, keep their units: nothing is read, removed or rewritten, and no line is added.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn flag_change_and_new_to_cur_keep_the_unit() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    maildir(&src, "Mail");
    let fresh = parts_mail("new@example.org", "New.", &[("new.txt", "New notes.")], &[]);
    let seen = msg("seen@example.org", "anne@example.org", "", "", "Seen.");
    put(&src, "Mail/new/1.host", fresh.as_bytes());
    put(&src, "Mail/cur/2.host:2,S", seen.as_bytes());
    let o = opts(&src, &out, 2);
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.summary.read, 2, "{r:?}");
    let journal = std::fs::read(r.run_dir.join(".rezzer/journal.jsonl")).unwrap();
    let before = snapshot(&out);
    std::fs::rename(src.join("Mail/new/1.host"), src.join("Mail/cur/1.host:2,S")).unwrap();
    std::fs::rename(
        src.join("Mail/cur/2.host:2,S"),
        src.join("Mail/cur/2.host:2,RS"),
    )
    .unwrap();
    let appended: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
    let mut o = o;
    {
        let appended = appended.clone();
        o.hooks.journal_error = Some(Arc::new(move |key: &str| {
            appended.lock().unwrap().push(key.to_string());
            None
        }));
    }
    let (r, reads) = counted(derived_reads, || convert(&mail_pipeline(), &o).unwrap());
    assert_eq!(r.status, RunStatus::Done, "{r:?}");
    let appended = appended.lock().unwrap().clone();
    assert!(appended.is_empty(), "lines appended: {appended:?}");
    assert_eq!((r.summary.read, r.summary.removed), (0, 0), "{r:?}");
    assert_eq!(reads.unwrap_or(0), 0);
    assert_eq!(
        std::fs::read(r.run_dir.join(".rezzer/journal.jsonl")).unwrap(),
        journal
    );
    let after = snapshot(&out);
    assert_eq!(changed(&before, &after), Vec::<String>::new());
}

/// The same with the `;2,` info part mbsync writes on Windows (its FieldDelimiter default) and
/// mail-parser's Maildir test files have: a flag change and a move from `new/` keep the unit.
#[test]
fn semicolon_info_parts_keep_the_unit() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    maildir(&src, "Mail");
    let fresh = msg("new@example.org", "anne@example.org", "", "", "New.");
    let seen = msg("seen@example.org", "anne@example.org", "", "", "Seen.");
    put(&src, "Mail/new/1.host,S=10", fresh.as_bytes());
    put(&src, "Mail/cur/2.host,S=11;2,S", seen.as_bytes());
    let o = opts(&src, &out, 2);
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.summary.read, 2, "{r:?}");
    let journal = std::fs::read(r.run_dir.join(".rezzer/journal.jsonl")).unwrap();
    let before = snapshot(&out);
    std::fs::rename(
        src.join("Mail/new/1.host,S=10"),
        src.join("Mail/cur/1.host,S=10;2,S"),
    )
    .unwrap();
    std::fs::rename(
        src.join("Mail/cur/2.host,S=11;2,S"),
        src.join("Mail/cur/2.host,S=11;2,RS"),
    )
    .unwrap();
    let r = convert(&mail_pipeline(), &o).unwrap();
    assert_eq!(r.status, RunStatus::Done, "{r:?}");
    assert_eq!((r.summary.read, r.summary.removed), (0, 0), "{r:?}");
    assert_eq!(
        std::fs::read(r.run_dir.join(".rezzer/journal.jsonl")).unwrap(),
        journal
    );
    assert_eq!(changed(&before, &snapshot(&out)), Vec::<String>::new());
}

/// A new mail in a mailbox is the only mail read; its attachment is the only part read, and
/// no file of the other mails changes.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn new_mail_in_a_mailbox_reads_only_it() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    maildir(&src, "Mail");
    for n in 1..=3 {
        let m = parts_mail(
            &format!("old{n}@example.org"),
            "Old.",
            &[("old.txt", "Old shared notes.")],
            &[],
        );
        put(&src, &format!("Mail/cur/{n}.host:2,S"), m.as_bytes());
    }
    let o = opts(&src, &out, 2);
    convert(&mail_pipeline(), &o).unwrap();
    let parts = |out: &Path| -> BTreeMap<String, (Vec<u8>, std::time::SystemTime)> {
        snapshot(out)
            .into_iter()
            .filter(|(rel, _)| rel.starts_with("mail") || rel.starts_with("attachment"))
            .collect()
    };
    let before = parts(&out);
    let m = parts_mail(
        "new4@example.org",
        "New.",
        &[("new.txt", "New notes only.")],
        &[],
    );
    put(&src, "Mail/cur/4.host:2,S", m.as_bytes());
    let (r, reads) = counted(derived_reads, || convert(&mail_pipeline(), &o).unwrap());
    assert_eq!(r.status, RunStatus::Done, "{r:?}");
    assert_eq!((r.summary.read, r.summary.unchanged), (1, 3), "{r:?}");
    assert_eq!(reads.unwrap_or(1), 1);
    let after = parts(&out);
    for (rel, file) in &before {
        assert_eq!(after.get(rel), Some(file), "{rel}");
    }
    assert_eq!(after.len(), before.len() + 2, "{:?}", after.keys());
}

/// A mail `id` with the MIME boundary `bnd`, the text `text`, text attachments `atts` (name,
/// body) and the forwarded mails `fwds`.
fn fw_mail(id: &str, bnd: &str, text: &str, atts: &[(&str, &str)], fwds: &[&str]) -> String {
    let mut m = format!(
        "From: Anne <anne@example.org>\r\n\
         To: bert@example.org\r\n\
         Subject: Probe {id}\r\n\
         Date: Mon, 1 Jan 2024 10:00:00 +0200\r\n\
         Message-ID: <{id}>\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"{bnd}\"\r\n\r\n\
         --{bnd}\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\r\n{text}\r\n"
    );
    for (name, body) in atts {
        m.push_str(&format!(
            "--{bnd}\r\nContent-Type: text/plain; charset=utf-8; name=\"{name}\"\r\n\
             Content-Disposition: attachment; filename=\"{name}\"\r\n\r\n{body}\r\n"
        ));
    }
    for inner in fwds {
        m.push_str(&format!(
            "--{bnd}\r\nContent-Type: message/rfc822\r\n\r\n{inner}\r\n"
        ));
    }
    m.push_str(&format!("--{bnd}--\r\n"));
    m
}

/// The files under `mail/` and `attachment/` of `out` with their bytes, by relative path.
fn shared_tree(out: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut t = BTreeMap::new();
    for top in ["mail", "attachment"] {
        for f in files_under(&out.join(top)) {
            let rel = f.strip_prefix(out).unwrap().to_string_lossy().into_owned();
            t.insert(rel, std::fs::read(&f).unwrap());
        }
    }
    t
}

/// The shared files of a fresh run of `src` with one worker.
fn fresh_tree(src: &Path) -> BTreeMap<String, Vec<u8>> {
    let fresh = tempfile::tempdir().unwrap();
    let r = convert(&mail_pipeline(), &opts(src, fresh.path(), 1)).unwrap();
    assert_eq!(r.status, RunStatus::Done, "{r:?}");
    shared_tree(fresh.path())
}

/// The paths in which `a` and `b` differ, with both texts.
fn tree_diff(a: &BTreeMap<String, Vec<u8>>, b: &BTreeMap<String, Vec<u8>>) -> Vec<String> {
    let mut keys: Vec<&String> = a.keys().chain(b.keys()).collect();
    keys.sort();
    keys.dedup();
    let text = |m: &BTreeMap<String, Vec<u8>>, k: &str| {
        m.get(k)
            .map(|v| String::from_utf8_lossy(v).into_owned())
            .unwrap_or_default()
    };
    keys.into_iter()
        .filter(|k| a.get(*k) != b.get(*k))
        .map(|k| format!("{k}:\n--- run\n{}\n--- fresh\n{}", text(a, k), text(b, k)))
        .collect()
}

/// Three mails: a and b share bytes under two names and both forward F1, which holds an
/// attachment whose bytes are also a top-level attachment of c.
fn parts_store(src: &Path) {
    let nested = fw_mail(
        "f1@example.org",
        "f1b",
        "Forwarded one.",
        &[("n.txt", "Nested notes.")],
        &[],
    );
    let a = fw_mail(
        "a@example.org",
        "ab",
        "Mail a.",
        &[("s.txt", "Shared notes."), ("own-a.txt", "Own a.")],
        &[&nested],
    );
    let b = fw_mail(
        "b@example.org",
        "bb",
        "Mail b.",
        &[("s2.txt", "Shared notes.")],
        &[&nested],
    );
    let c = fw_mail(
        "c@example.org",
        "cb",
        "Mail c.",
        &[("n2.txt", "Nested notes.")],
        &[],
    );
    put(src, "Box/a.eml", a.as_bytes());
    put(src, "Box/b.eml", b.as_bytes());
    put(src, "Box/c.eml", c.as_bytes());
}

/// A main document `mail/<key>.md` is named only by the line of its mail, every output a line
/// names is on disk, and every file under `mail/` and `attachment/` is named by a line
/// (outputs or pending). Attachments may be named by many lines.
fn owned_and_named(r: &RunReport, out: &Path) {
    let mut named = std::collections::BTreeSet::new();
    let lines = final_lines(&r.run_dir);
    let mains: BTreeMap<String, String> = lines
        .iter()
        .filter(|(_, e)| e.kind == JournalKind::Unit && !e.outputs.is_empty())
        .filter_map(|(a, e)| {
            e.mail
                .as_ref()
                .filter(|m| m.same_as.is_none())
                .map(|m| (format!("mail/{}.md", m.key), a.clone()))
        })
        .collect();
    for (address, e) in lines {
        for o in &e.outputs {
            if let Some(main) = mains.get(&o.path) {
                assert_eq!(
                    *main, address,
                    "{} is the document of {main} and named by {address}",
                    o.path
                );
            }
            if o.path.starts_with("mail/") || o.path.starts_with("attachment/") {
                assert!(
                    out.join(&o.path).is_file(),
                    "{} named by {address} is not there",
                    o.path
                );
            }
            named.insert(o.path.clone());
        }
        for o in &e.pending {
            named.insert(o.path.clone());
        }
    }
    for top in ["mail", "attachment"] {
        for file in files_under(&out.join(top)) {
            let rel = file
                .strip_prefix(out)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            assert!(named.contains(&rel), "{rel} is named by no line");
        }
    }
}

/// S3 at every point: a stop at each event of a full run (every sync, `derived phase`, each
/// `derived <id>` of both rounds, each append) leaves every named output on disk and every file
/// named; the resumed run ends done and equals a fresh run; a third run reads nothing and
/// appends nothing. At 1 and 4 workers.
#[test]
fn a_stop_at_every_event_resumes_to_a_fresh_run() {
    use std::sync::Mutex;
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    parts_store(&src);
    let fresh = fresh_tree(&src);
    let all: Arc<Mutex<Vec<String>>> = Arc::default();
    {
        let out = dir.path().join("probe");
        let mut o = opts(&src, &out, 1);
        let all = all.clone();
        o.hooks.events = Some(Arc::new(move |w: &str| {
            all.lock().unwrap().push(w.to_string())
        }));
        convert(&mail_pipeline(), &o).unwrap();
    }
    let all = all.lock().unwrap().clone();
    assert!(
        all.iter().filter(|e| e.starts_with("derived ")).count() > 4,
        "{all:?}"
    );
    let mut failures = Vec::new();
    for workers in [1, 4] {
        for (i, event) in all.iter().enumerate() {
            let d = tempfile::tempdir().unwrap();
            let out = d.path().join("out");
            let mut o = opts(&src, &out, workers);
            let cancel = o.request.cancel.clone();
            let n = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            o.hooks.events = Some(Arc::new(move |_: &str| {
                if n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == i {
                    cancel.cancel();
                }
            }));
            let r = convert(&mail_pipeline(), &o).unwrap();
            if std::panic::catch_unwind(|| owned_and_named(&r, &out)).is_err() {
                failures.push(format!("w{workers} stop at {i} ({event}): after the stop"));
            }
            let r2 = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
            if r2.status != RunStatus::Done {
                failures.push(format!("w{workers} {i}: resume not done {r2:?}"));
                continue;
            }
            if std::panic::catch_unwind(|| owned_and_named(&r2, &out)).is_err() {
                failures.push(format!(
                    "w{workers} stop at {i} ({event}): after the resume"
                ));
            }
            let diff = tree_diff(&shared_tree(&out), &fresh);
            if !diff.is_empty() {
                failures.push(format!("w{workers} stop at {i} ({event}): {diff:?}"));
            }
            let j = std::fs::read(r2.run_dir.join(".rezzer/journal.jsonl")).unwrap();
            let r3 = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
            let j3 = std::fs::read(r3.run_dir.join(".rezzer/journal.jsonl")).unwrap();
            if r3.summary.read != 0 || j != j3 {
                failures.push(format!(
                    "w{workers} stop at {i} ({event}): third run read {}, journal same {}",
                    r3.summary.read,
                    j == j3
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// The probe store at 1 and 4 workers and with names swapped gives one tree.
#[test]
fn nested_parts_are_order_free() {
    let mut trees = Vec::new();
    for swap in [false, true] {
        for workers in [1, 4] {
            let dir = tempfile::tempdir().unwrap();
            let src = dir.path().join("src");
            parts_store(&src);
            if swap {
                std::fs::rename(src.join("Box/a.eml"), src.join("Box/z.eml")).unwrap();
                std::fs::rename(src.join("Box/c.eml"), src.join("Box/0.eml")).unwrap();
            }
            let out = dir.path().join("out");
            let r = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
            owned_and_named(&r, &out);
            trees.push(shared_tree(&out));
        }
    }
    for t in &trees[1..] {
        assert!(
            tree_diff(t, &trees[0]).is_empty(),
            "{:#?}",
            tree_diff(t, &trees[0])
        );
    }
}

/// A mail's line names the files of its parts at any depth: the attachment inside a forward.
#[test]
fn a_line_names_the_attachment_inside_its_forward() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let inner = fw_mail(
        "in@example.org",
        "ib",
        "Inner.",
        &[("deep.txt", "Deep notes.")],
        &[],
    );
    put(
        &src,
        "Box/w.eml",
        fw_mail("w@example.org", "wb", "W.", &[], &[&inner]).as_bytes(),
    );
    let r = convert(&mail_pipeline(), &opts(&src, &out, 2)).unwrap();
    assert_eq!(r.status, RunStatus::Done, "{r:?}");
    let attachments = files_under(&out.join("attachment"));
    assert_eq!(attachments.len(), 1, "{attachments:?}");
    let path = attachments[0]
        .strip_prefix(&out)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert!(names_output(&r, "src/Box/w.eml", &path), "{path}");
    owned_and_named(&r, &out);
}

/// The same bytes as a top-level attachment of one mail and an attachment in a forward of
/// another, under two names: the document lists both names (the second round reads it again).
#[test]
fn nested_and_top_level_names_are_both_kept() {
    for workers in [1, 4] {
        let dir = tempfile::tempdir().unwrap();
        let (src, out) = (dir.path().join("src"), dir.path().join("out"));
        let inner = fw_mail(
            "f@example.org",
            "fb",
            "Fwd.",
            &[("deep.txt", "Same bytes.")],
            &[],
        );
        put(
            &src,
            "Box/a.eml",
            fw_mail(
                "a@example.org",
                "ab",
                "A.",
                &[("top.txt", "Same bytes.")],
                &[],
            )
            .as_bytes(),
        );
        put(
            &src,
            "Box/b.eml",
            fw_mail("b@example.org", "bb", "B.", &[], &[&inner]).as_bytes(),
        );
        let r = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
        assert_eq!(r.status, RunStatus::Done);
        let docs: Vec<String> = files_under(&out.join("attachment"))
            .iter()
            .map(|p| std::fs::read_to_string(p).unwrap())
            .collect();
        assert_eq!(docs.len(), 1);
        assert!(
            docs[0].contains("attachment_names: [\"deep.txt\", \"top.txt\"]"),
            "{}",
            docs[0]
        );
    }
}

/// A forwarder that changes while the forwarded mail is in a mailbox carried whole (an mbox,
/// an Apple mailbox): the forward is the unit's, not read, and the unit keeps its document.
#[test]
fn a_forward_of_a_mail_in_a_carried_mailbox_is_not_read() {
    for apple in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (src, out) = (dir.path().join("src"), dir.path().join("out"));
        let inner = fw_mail("inner@example.org", "ib", "Inner.", &[], &[]);
        if apple {
            put(&src, "Apple.mbox/Info.plist", plist());
            put(&src, "Apple.mbox/Messages/1.emlx", &emlx(&inner));
        } else {
            put(&src, "Lists.mbox", mbox_of(&[&inner]).as_bytes());
        }
        let wrap = |text: &str| fw_mail("wrap@example.org", "wb", text, &[], &[&inner]);
        put(&src, "Box/w.eml", wrap("Wrap.").as_bytes());
        convert(&mail_pipeline(), &opts(&src, &out, 2)).unwrap();
        put(&src, "Box/w.eml", wrap("Wrap changed.").as_bytes());
        let (r, reads) = counted(derived_reads, || {
            convert(&mail_pipeline(), &opts(&src, &out, 2)).unwrap()
        });
        assert_eq!(r.summary.read, 1, "{r:?}");
        assert_eq!(reads.unwrap_or(0), 0);
        owned_and_named(&r, &out);
        assert!(tree_diff(&shared_tree(&out), &fresh_tree(&src)).is_empty());
    }
}

/// Ruled concern 1: the names of a part nested in carried mails' forwards stay when a mail
/// that shares its bytes is read again (they come from the carried lines' records).
#[test]
fn nested_names_survive_a_partial_rerun() {
    for workers in [1, 4] {
        let dir = tempfile::tempdir().unwrap();
        let (src, out) = (dir.path().join("src"), dir.path().join("out"));
        parts_store(&src);
        convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
        let c = fw_mail(
            "c@example.org",
            "cb",
            "Mail c changed.",
            &[("n2.txt", "Nested notes.")],
            &[],
        );
        put(&src, "Box/c.eml", c.as_bytes());
        let r = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
        assert_eq!(r.summary.read, 1, "{r:?}");
        let d = tree_diff(&shared_tree(&out), &fresh_tree(&src));
        assert!(d.is_empty(), "{d:#?}");
    }
}

/// Ruled concern 2: the name of a mail that is gone leaves the shared attachment; one mail
/// that still names it is read again for it.
#[test]
fn a_gone_mails_name_leaves_the_shared_attachment() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let one = |id: &str, b: &str, name: &str| fw_mail(id, b, "Text.", &[(name, "Same.")], &[]);
    put(
        &src,
        "Box/a.eml",
        one("a@example.org", "ab", "a.txt").as_bytes(),
    );
    put(
        &src,
        "Box/b.eml",
        one("b@example.org", "bb", "b.txt").as_bytes(),
    );
    convert(&mail_pipeline(), &opts(&src, &out, 2)).unwrap();
    std::fs::remove_file(src.join("Box/a.eml")).unwrap();
    let (r, again) = counted(mails_read_again, || {
        convert(&mail_pipeline(), &opts(&src, &out, 2)).unwrap()
    });
    assert_eq!(r.status, RunStatus::Done, "{r:?}");
    assert_eq!(again.unwrap_or(1), 1);
    let d = tree_diff(&shared_tree(&out), &fresh_tree(&src));
    assert!(d.is_empty(), "{d:#?}");
    // The donor's line is not appended again, and the next run reads nothing.
    let j = std::fs::read(r.run_dir.join(".rezzer/journal.jsonl")).unwrap();
    let (r, again) = counted(mails_read_again, || {
        convert(&mail_pipeline(), &opts(&src, &out, 2)).unwrap()
    });
    assert_eq!((r.summary.read, again.unwrap_or(0)), (0, 0));
    assert_eq!(
        std::fs::read(r.run_dir.join(".rezzer/journal.jsonl")).unwrap(),
        j
    );
}

/// The donor's own document stays byte-equal, and its line changes only in the hash of the
/// shared attachment the derived phase wrote anew (the removal moves a shared file only while
/// it has the hash its record gives).
#[test]
fn a_donor_keeps_its_document_and_its_line() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let one = |id: &str, b: &str, name: &str| fw_mail(id, b, "Text.", &[(name, "Same.")], &[]);
    put(
        &src,
        "Box/a.eml",
        one("a@example.org", "ab", "a.txt").as_bytes(),
    );
    put(
        &src,
        "Box/b.eml",
        one("b@example.org", "bb", "b.txt").as_bytes(),
    );
    let r = convert(&mail_pipeline(), &opts(&src, &out, 2)).unwrap();
    let before = final_lines(&r.run_dir)["src/Box/b.eml"].clone();
    let key = before.mail.as_ref().unwrap().key.clone();
    let path = out.join(format!("mail/{key}.md"));
    let doc = std::fs::read(&path).unwrap();
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    std::fs::remove_file(src.join("Box/a.eml")).unwrap();
    let (r, again) = counted(mails_read_again, || {
        convert(&mail_pipeline(), &opts(&src, &out, 2)).unwrap()
    });
    assert_eq!(again.unwrap_or(1), 1);
    assert_eq!(std::fs::read(&path).unwrap(), doc);
    assert_eq!(
        std::fs::metadata(&path).unwrap().modified().unwrap(),
        modified
    );
    let after = final_lines(&r.run_dir)["src/Box/b.eml"].clone();
    let attachment = attachment_keys(&r, "src/Box/b.eml")[0].clone();
    let shared = format!("attachment/{attachment}.md");
    let mut expected = before.clone();
    for o in &mut expected.outputs {
        if o.path == shared {
            // The record names the file as it is now: its hash and its size.
            let now = after.outputs.iter().find(|x| x.path == shared).unwrap();
            o.sha256.clone_from(&now.sha256);
            o.size = now.size;
        }
    }
    assert_eq!(after, expected);
    assert_ne!(after, before, "the shared attachment was written anew");
}

/// A mail read again that no longer has the shared attachment: its name leaves it.
#[test]
fn a_mail_that_drops_a_shared_attachment_takes_its_name_along() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let one = |id: &str, b: &str, name: &str| fw_mail(id, b, "Text.", &[(name, "Same.")], &[]);
    put(
        &src,
        "Box/a.eml",
        one("a@example.org", "ab", "a.txt").as_bytes(),
    );
    put(
        &src,
        "Box/b.eml",
        one("b@example.org", "bb", "b.txt").as_bytes(),
    );
    convert(&mail_pipeline(), &opts(&src, &out, 2)).unwrap();
    put(
        &src,
        "Box/a.eml",
        fw_mail("a@example.org", "ab", "A now without.", &[], &[]).as_bytes(),
    );
    convert(&mail_pipeline(), &opts(&src, &out, 2)).unwrap();
    let d = tree_diff(&shared_tree(&out), &fresh_tree(&src));
    assert!(d.is_empty(), "{d:#?}");
}

/// A gone mail held a part at a shallower depth than the forward that still holds it (the
/// same name): the best holder changed, so the remaining holder is read again for it.
#[test]
fn a_gone_shallow_holder_reads_the_deeper_one_again() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let inner = fw_mail(
        "f@example.org",
        "fb",
        "Fwd.",
        &[("n.txt", "Same bytes.")],
        &[],
    );
    put(
        &src,
        "Box/a.eml",
        fw_mail(
            "a@example.org",
            "ab",
            "A.",
            &[("n.txt", "Same bytes.")],
            &[],
        )
        .as_bytes(),
    );
    put(
        &src,
        "Box/b.eml",
        fw_mail("b@example.org", "bb", "B.", &[], &[&inner]).as_bytes(),
    );
    convert(&mail_pipeline(), &opts(&src, &out, 2)).unwrap();
    std::fs::remove_file(src.join("Box/a.eml")).unwrap();
    let (r, again) = counted(mails_read_again, || {
        convert(&mail_pipeline(), &opts(&src, &out, 2)).unwrap()
    });
    assert_eq!(r.status, RunStatus::Done, "{r:?}");
    assert_eq!(again.unwrap_or(1), 1);
    owned_and_named(&r, &out);
    let d = tree_diff(&shared_tree(&out), &fresh_tree(&src));
    assert!(d.is_empty(), "{d:#?}");
}

/// A mail with an attachment and a forwarder of it.
fn forward_pair() -> (String, String) {
    let inner = fw_mail(
        "inner@example.org",
        "ib",
        "Inner.",
        &[("in.txt", "In notes.")],
        &[],
    );
    let wrap = fw_mail("wrap@example.org", "wb", "Wrap.", &[], &[&inner]);
    (inner, wrap)
}

/// Puts the unit `inner` at `at` (a folder file, or a member of `<at>.zip`).
fn put_unit(src: &Path, at: &str, inner: &str, zip: bool) {
    if zip {
        put(
            src,
            &format!("{at}.zip"),
            &zip_with("i.eml", inner.as_bytes()),
        );
    } else {
        put(src, &format!("{at}.eml"), inner.as_bytes());
    }
}

fn remove_unit(src: &Path, at: &str, zip: bool) {
    let ext = if zip { "zip" } else { "eml" };
    std::fs::remove_file(src.join(format!("{at}.{ext}"))).unwrap();
}

/// Finding 4: a forward read first, then the same mail appears as a unit: the forwarder is read
/// again and drops the forward, so the main document has one owner; deleting the unit again
/// gives the forward back to the forwarder. Each state equals a fresh run, then a run reads 0.
#[test]
fn a_forward_then_its_unit_gives_one_owner() {
    for zip in [false, true] {
        for (wname, iname) in [("Box/w.eml", "Inbox/i"), ("A/w.eml", "Z/i")] {
            for workers in [1, 4] {
                let dir = tempfile::tempdir().unwrap();
                let (src, out) = (dir.path().join("src"), dir.path().join("out"));
                let (inner, wrap) = forward_pair();
                put(&src, wname, wrap.as_bytes());
                let r = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
                owned_and_named(&r, &out);
                put_unit(&src, iname, &inner, zip);
                let (r, again) = counted(mails_read_again, || {
                    convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap()
                });
                let case = format!("zip {zip} {wname} {iname} w{workers}");
                assert_eq!(r.status, RunStatus::Done, "{case} {r:?}");
                assert_eq!(again.unwrap_or(1), 1, "{case}");
                owned_and_named(&r, &out);
                let d = tree_diff(&shared_tree(&out), &fresh_tree(&src));
                assert!(d.is_empty(), "{case} {d:#?}");
                remove_unit(&src, iname, zip);
                let r = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
                assert_eq!(r.status, RunStatus::Done, "{case} {r:?}");
                owned_and_named(&r, &out);
                let d = tree_diff(&shared_tree(&out), &fresh_tree(&src));
                assert!(d.is_empty(), "{case} after the unit went {d:#?}");
                let r = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
                assert_eq!(r.summary.read, 0, "{case} {r:?}");
            }
        }
    }
}

/// Ruled concern 3: a forwarded unit that disappears gives its forward back to the forwarder,
/// which is read again: the document is there and named, as in a fresh run.
#[test]
fn a_forwarded_unit_that_goes_gives_the_forward_back() {
    for zip in [false, true] {
        for (wname, iname) in [("Box/w.eml", "Inbox/i"), ("A/w.eml", "Z/i")] {
            for workers in [1, 4] {
                let dir = tempfile::tempdir().unwrap();
                let (src, out) = (dir.path().join("src"), dir.path().join("out"));
                let (inner, wrap) = forward_pair();
                put(&src, wname, wrap.as_bytes());
                put_unit(&src, iname, &inner, zip);
                convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
                remove_unit(&src, iname, zip);
                let (r, again) = counted(mails_read_again, || {
                    convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap()
                });
                let case = format!("zip {zip} {wname} {iname} w{workers}");
                assert_eq!(r.status, RunStatus::Done, "{case} {r:?}");
                assert_eq!(again.unwrap_or(1), 1, "{case}");
                owned_and_named(&r, &out);
                let d = tree_diff(&shared_tree(&out), &fresh_tree(&src));
                assert!(d.is_empty(), "{case} {d:#?}");
                let r = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
                assert_eq!(r.summary.read, 0, "{case} {r:?}");
            }
        }
    }
}

/// A forwarder that changes while the forwarded unit is carried: the forward is not read.
#[test]
fn a_changed_forwarder_leaves_a_carried_unit_alone() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let inner = fw_mail("inner@example.org", "ib", "Inner.", &[], &[]);
    put(&src, "Inbox/i.eml", inner.as_bytes());
    let wrap = |text: &str| fw_mail("wrap@example.org", "wb", text, &[], &[&inner]);
    put(&src, "Box/w.eml", wrap("Wrap.").as_bytes());
    convert(&mail_pipeline(), &opts(&src, &out, 2)).unwrap();
    put(&src, "Box/w.eml", wrap("Wrap changed.").as_bytes());
    let (r, reads) = counted(derived_reads, || {
        convert(&mail_pipeline(), &opts(&src, &out, 2)).unwrap()
    });
    assert_eq!(reads.unwrap_or(0), 0);
    owned_and_named(&r, &out);
    let d = tree_diff(&shared_tree(&out), &fresh_tree(&src));
    assert!(d.is_empty(), "{d:#?}");
}

/// A chain of 20 nested forwards and a loop by key (x forwards y, y forwards another x) end
/// and equal a fresh run.
#[test]
fn deep_and_looping_forwards_end() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let mut m = fw_mail("d0@example.org", "d0", "Deepest.", &[], &[]);
    for n in 1..20 {
        m = fw_mail(
            &format!("d{n}@example.org"),
            &format!("d{n}"),
            "Level.",
            &[],
            &[&m],
        );
    }
    put(&src, "Box/deep.eml", m.as_bytes());
    let x2 = fw_mail("x@example.org", "x2", "X again.", &[], &[]);
    let y = fw_mail("y@example.org", "yb", "Y.", &[], &[&x2]);
    let x = fw_mail("x@example.org", "xb", "X.", &[], &[&y]);
    let w = fw_mail("w@example.org", "wb", "W.", &[], &[&x]);
    put(&src, "Box/w.eml", w.as_bytes());
    let r = convert(&mail_pipeline(), &opts(&src, &out, 4)).unwrap();
    assert_eq!(r.status, RunStatus::Done, "{r:?}");
    owned_and_named(&r, &out);
    let d = tree_diff(&shared_tree(&out), &fresh_tree(&src));
    assert!(d.is_empty(), "{d:#?}");
}

/// Plain files, a ZIP and a ZIP in a ZIP twice: the second run appends nothing.
#[test]
fn a_plain_rerun_keeps_the_journal() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    put(&src, "a.txt", b"alpha\n");
    put(&src, "sub/b.txt", b"beta\n");
    put(&src, "arc.zip", &zip_with("c.txt", b"gamma\n"));
    put(
        &src,
        "nest.zip",
        &zip_with("inner.zip", &zip_with("d.txt", b"delta\n")),
    );
    for workers in [1, 4] {
        let r = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
        assert_eq!(r.status, RunStatus::Done);
        let j = std::fs::read(r.run_dir.join(".rezzer/journal.jsonl")).unwrap();
        let mut o = opts(&src, &out, workers);
        let appended: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
        let a2 = appended.clone();
        o.hooks.journal_error = Some(Arc::new(move |k: &str| {
            a2.lock().unwrap().push(k.to_string());
            None
        }));
        let r = convert(&mail_pipeline(), &o).unwrap();
        assert_eq!(r.summary.read, 0);
        assert!(
            appended.lock().unwrap().is_empty(),
            "{:?}",
            appended.lock().unwrap()
        );
        assert_eq!(
            std::fs::read(r.run_dir.join(".rezzer/journal.jsonl")).unwrap(),
            j
        );
    }
}

/// A ZIP mail changed, then a stable run: it reads nothing and keeps the journal.
#[test]
fn a_changed_zip_mail_then_a_stable_run() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let z = |text: &str| fw_mail("z@example.org", "zb", text, &[("z.txt", "Zed.")], &[]);
    put(&src, "m.zip", &zip_with("m.eml", z("Z.").as_bytes()));
    convert(&mail_pipeline(), &opts(&src, &out, 2)).unwrap();
    put(
        &src,
        "m.zip",
        &zip_with("m.eml", z("Z changed.").as_bytes()),
    );
    let r = convert(&mail_pipeline(), &opts(&src, &out, 2)).unwrap();
    assert_eq!(r.summary.read, 1, "{r:?}");
    let j = std::fs::read(r.run_dir.join(".rezzer/journal.jsonl")).unwrap();
    let r = convert(&mail_pipeline(), &opts(&src, &out, 2)).unwrap();
    assert_eq!(r.summary.read, 0, "{r:?}");
    assert_eq!(
        std::fs::read(r.run_dir.join(".rezzer/journal.jsonl")).unwrap(),
        j
    );
    assert!(tree_diff(&shared_tree(&out), &fresh_tree(&src)).is_empty());
}

/// A journal error while the held mails are journalled: the derived files no line names are
/// removed with the mails' own files (none is left unnamed).
#[test]
fn a_journal_error_after_the_derived_phase_leaves_no_unnamed_file() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    for name in ["a", "b"] {
        let m = fw_mail(
            &format!("{name}@example.org"),
            "bb",
            "Text.",
            &[(&format!("{name}.txt"), &format!("Notes of {name}."))],
            &[],
        );
        put(&src, &format!("Box/{name}.eml"), m.as_bytes());
    }
    let mut o = opts(&src, &out, 2);
    o.hooks.journal_error = Some(Arc::new(|k: &str| {
        (k == "src/Box/a.eml").then(|| "the disk is full".to_string())
    }));
    let r = convert(&mail_pipeline(), &o);
    assert!(
        r.as_ref().map_or(true, |r| r.status != RunStatus::Done),
        "{r:?}"
    );
    let left = files_under(&out.join("attachment"));
    assert!(left.is_empty(), "{left:?}");
}

// ------------------------------------------------- partial re-runs against a fresh run

/// A change of a source store in a test.
type Step = Box<dyn Fn(&Path, bool)>;

/// `rel` with the order of names swapped (`swap`): the first letter of the first path
/// component, and of the last one when it is an `.eml` file, is mirrored (a and z), so the
/// address order of the units flips.
fn swapped(swap: bool, rel: &str) -> String {
    if !swap {
        return rel.to_string();
    }
    let flip = |s: &str| -> String {
        let mut cs: Vec<char> = s.chars().collect();
        if let Some(c) = cs.first_mut() {
            if c.is_ascii_lowercase() {
                *c = (b'a' + b'z' - *c as u8) as char;
            } else if c.is_ascii_uppercase() {
                *c = (b'A' + b'Z' - *c as u8) as char;
            }
        }
        cs.into_iter().collect()
    };
    let mut parts: Vec<String> = rel.split('/').map(str::to_string).collect();
    let n = parts.len();
    parts[0] = flip(&parts[0]);
    if n > 1 && parts[n - 1].ends_with(".eml") {
        parts[n - 1] = flip(&parts[n - 1]);
    }
    parts.join("/")
}

fn sw_put(src: &Path, swap: bool, rel: &str, bytes: &[u8]) {
    put(src, &swapped(swap, rel), bytes);
}

fn sw_rm(src: &Path, swap: bool, rel: &str) {
    std::fs::remove_file(src.join(swapped(swap, rel))).unwrap();
}

/// [`owned_and_named`] as a result.
fn owned_check(r: &RunReport, out: &Path) -> Result<(), String> {
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| owned_and_named(r, out)));
    res.map_err(|e| {
        e.downcast_ref::<String>()
            .cloned()
            .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default()
    })
}

fn short(d: &[String]) -> String {
    d.iter()
        .map(|s| s.chars().take(1500).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n====\n")
}

/// A stable run: it reads nothing, appends no line, counts 0 in every step and leaves the
/// journal and the shared files byte-equal.
fn stable_run(src: &Path, out: &Path, run_dir: &Path, workers: usize, tag: &str) -> Vec<String> {
    let journal = || std::fs::read(run_dir.join(".rezzer/journal.jsonl")).unwrap();
    let j = journal();
    let t = shared_tree(out);
    let mut o = opts(src, out, workers);
    let appended: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
    {
        let appended = appended.clone();
        o.hooks.journal_error = Some(Arc::new(move |k: &str| {
            appended.lock().unwrap().push(k.to_string());
            None
        }));
    }
    let start = steps();
    let r = convert(&mail_pipeline(), &o).unwrap();
    let deltas: Vec<u64> = start
        .iter()
        .zip(steps().iter())
        .map(|(a, b)| b.unwrap_or(0) - a.unwrap_or(0))
        .collect();
    let appended = appended.lock().unwrap().clone();
    if r.summary.read != 0
        || deltas.iter().any(|d| *d != 0)
        || !appended.is_empty()
        || journal() != j
        || shared_tree(out) != t
    {
        return vec![format!(
            "{tag}: stable run read {} steps {deltas:?} appended {appended:?} journal same {} \
             tree same {}",
            r.summary.read,
            journal() == j,
            shared_tree(out) == t
        )];
    }
    Vec::new()
}

/// Every source gone: a run moves every shared file (a stale hash in a line keeps one).
fn all_gone(src: &Path, out: &Path, workers: usize, tag: &str) -> Vec<String> {
    std::fs::remove_dir_all(src).unwrap();
    std::fs::create_dir_all(src).unwrap();
    let r = convert(&mail_pipeline(), &opts(src, out, workers)).unwrap();
    let left: Vec<String> = shared_tree(out).keys().cloned().collect();
    if r.status != RunStatus::Done || !left.is_empty() {
        return vec![format!(
            "{tag}: all sources gone, left {left:?} status {:?}",
            r.status
        )];
    }
    Vec::new()
}

/// The setup, a first run, then each change and a run, at 1 and 4 workers and with the names
/// swapped: after each change the shared files equal a fresh run's, each main document has one
/// owner, and a stable run follows; at the end all sources go.
fn rerun_case(setup: &dyn Fn(&Path, bool), changes: &[Step]) {
    let mut fails = Vec::new();
    for swap in [false, true] {
        for workers in [1, 4] {
            let tag = format!("w{workers} swap {swap}");
            let dir = tempfile::tempdir().unwrap();
            let (src, out) = (dir.path().join("src"), dir.path().join("out"));
            setup(&src, swap);
            let r = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
            if let Err(e) = owned_check(&r, &out) {
                fails.push(format!("{tag} run 1: {e}"));
            }
            for (n, ch) in changes.iter().enumerate() {
                ch(&src, swap);
                let r = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
                if r.status != RunStatus::Done {
                    fails.push(format!("{tag} change {n}: status {:?}", r.status));
                }
                if let Err(e) = owned_check(&r, &out) {
                    fails.push(format!("{tag} change {n}: {e}"));
                }
                let d = tree_diff(&shared_tree(&out), &fresh_tree(&src));
                if !d.is_empty() {
                    fails.push(format!(
                        "{tag} change {n}: differs from fresh:\n{}",
                        short(&d)
                    ));
                }
                let tag = format!("{tag} after change {n}");
                fails.extend(stable_run(&src, &out, &r.run_dir, workers, &tag));
            }
            fails.extend(all_gone(&src, &out, workers, &tag));
        }
    }
    assert!(
        fails.is_empty(),
        "{} failures:\n{}",
        fails.len(),
        fails.join("\n\n")
    );
}

/// The maker of the event handler of one run: a change of the source made at an event.
type AtEvent = dyn Fn(&Path, bool) -> Box<dyn Fn(&str) + Send + Sync>;

/// As [`rerun_case`], with a stop at every event of the last change's run from `derived
/// phase` on (each sync included), then a resume: the resumed run equals a fresh run, a stable
/// run follows, and all sources gone move every file. Two variants cover both axes: one worker
/// with the names in order, four workers with the names swapped. The source after the last
/// change is the same for every stop, so the fresh run is made once per variant.
fn stop_case(setup: &dyn Fn(&Path, bool), changes: &[Step]) {
    stop_case_with(setup, changes, None);
}

/// [`stop_case`], with `at_event` changing the source during the last change's run.
fn stop_case_with(setup: &dyn Fn(&Path, bool), changes: &[Step], at_event: Option<&AtEvent>) {
    use std::sync::Mutex;
    let (last, before) = changes.split_last().unwrap();
    let prepare = |src: &Path, out: &Path, swap: bool, workers: usize| {
        setup(src, swap);
        convert(&mail_pipeline(), &opts(src, out, workers)).unwrap();
        for ch in before {
            ch(src, swap);
            convert(&mail_pipeline(), &opts(src, out, workers)).unwrap();
        }
        last(src, swap);
    };
    let handler = |src: &Path, swap: bool| at_event.map(|f| f(src, swap));
    let mut fails = Vec::new();
    for (workers, swap) in [(1, false), (4, true)] {
        let events: Arc<Mutex<Vec<String>>> = Arc::default();
        let fresh = {
            let dir = tempfile::tempdir().unwrap();
            let (src, out) = (dir.path().join("src"), dir.path().join("out"));
            prepare(&src, &out, swap, workers);
            let mut o = opts(&src, &out, workers);
            let ev = events.clone();
            let h = handler(&src, swap);
            o.hooks.events = Some(Arc::new(move |w: &str| {
                if let Some(h) = &h {
                    h(w);
                }
                ev.lock().unwrap().push(w.to_string());
            }));
            convert(&mail_pipeline(), &o).unwrap();
            fresh_tree(&src)
        };
        let events = events.lock().unwrap().clone();
        let from = events
            .iter()
            .position(|e| e == "derived phase")
            .unwrap_or_else(|| panic!("no derived phase in {events:?}"));
        for (i, event) in events.iter().enumerate().skip(from) {
            let tag = format!("w{workers} swap {swap} stop at {i} ({event})");
            let dir = tempfile::tempdir().unwrap();
            let (src, out) = (dir.path().join("src"), dir.path().join("out"));
            prepare(&src, &out, swap, workers);
            let mut o = opts(&src, &out, workers);
            let cancel = o.request.cancel.clone();
            let n = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let h = handler(&src, swap);
            o.hooks.events = Some(Arc::new(move |w: &str| {
                if let Some(h) = &h {
                    h(w);
                }
                if n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == i {
                    cancel.cancel();
                }
            }));
            let r = convert(&mail_pipeline(), &o).unwrap();
            if let Err(e) = owned_check(&r, &out) {
                fails.push(format!("{tag}: after the stop: {e}"));
            }
            let r2 = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
            if r2.status != RunStatus::Done {
                fails.push(format!("{tag}: resume {:?}", r2.status));
                continue;
            }
            if let Err(e) = owned_check(&r2, &out) {
                fails.push(format!("{tag}: after the resume: {e}"));
            }
            let d = tree_diff(&shared_tree(&out), &fresh);
            if !d.is_empty() {
                fails.push(format!("{tag}: differs from fresh:\n{}", short(&d)));
            }
            fails.extend(stable_run(&src, &out, &r2.run_dir, workers, &tag));
            fails.extend(all_gone(&src, &out, workers, &tag));
        }
    }
    let n = fails.len();
    fails.truncate(20);
    assert!(fails.is_empty(), "{n} failures:\n{}", fails.join("\n\n"));
}

/// a.eml and b.eml hold the same bytes as `a.txt` and `b.txt`.
fn two_sharing(src: &Path, swap: bool) {
    let a = fw_mail("a@example.org", "ab", "A.", &[("a.txt", "Same.")], &[]);
    let b = fw_mail("b@example.org", "bb", "B.", &[("b.txt", "Same.")], &[]);
    sw_put(src, swap, "Box/a.eml", a.as_bytes());
    sw_put(src, swap, "Box/b.eml", b.as_bytes());
}

/// a.eml changes and holds no attachment any more.
fn a_drops_its_attachment(src: &Path, swap: bool) {
    let a = fw_mail("a@example.org", "ab", "A now without.", &[], &[]);
    sw_put(src, swap, "Box/a.eml", a.as_bytes());
}

fn inner_mail() -> String {
    fw_mail(
        "inner@example.org",
        "ib",
        "Inner.",
        &[("in.txt", "Inner notes.")],
        &[],
    )
}

fn wrap_mail() -> String {
    fw_mail("wrap@example.org", "wb", "Wrap.", &[], &[&inner_mail()])
}

/// N1: a mail drops a shared attachment, with a stop at every event of that run. Its new line
/// waits for the derived phase, so a stop leaves the old line and the resume sees the change.
#[test]
fn a_stop_while_a_mail_drops_a_shared_attachment_resumes_to_a_fresh_run() {
    stop_case(&Box::new(two_sharing), &[Box::new(a_drops_its_attachment)]);
}

/// N1 with a forward: the forwarder changes and holds no forward any more.
#[test]
fn a_stop_while_a_forwarder_drops_its_forward_resumes_to_a_fresh_run() {
    stop_case(
        &Box::new(|src: &Path, swap: bool| {
            sw_put(src, swap, "Box/w.eml", wrap_mail().as_bytes());
            let v = fw_mail("vrap@example.org", "vb", "Vrap.", &[], &[&inner_mail()]);
            sw_put(src, swap, "Box/v.eml", v.as_bytes());
        }),
        &[Box::new(|src: &Path, swap: bool| {
            let w = fw_mail("wrap@example.org", "wb", "Wrap without.", &[], &[]);
            sw_put(src, swap, "Box/w.eml", w.as_bytes());
        })],
    );
}

/// N1 for a mail that is no mail any more (read as text), with a stop at every event: its old
/// line named the part.
#[test]
fn a_stop_while_a_mail_becomes_text_resumes_to_a_fresh_run() {
    stop_case(
        &Box::new(two_sharing),
        &[Box::new(|src: &Path, swap: bool| {
            sw_put(src, swap, "Box/a.eml", b"just some text, no mail\n");
        })],
    );
}

/// N2: the forwarded unit turns into a file that is no mail; the forward gets its document
/// back in the same run.
#[test]
fn a_forwarded_unit_that_becomes_text_gives_the_forward_back() {
    rerun_case(
        &Box::new(|src: &Path, swap: bool| {
            sw_put(src, swap, "Box/w.eml", wrap_mail().as_bytes());
            sw_put(src, swap, "Inbox/i.eml", inner_mail().as_bytes());
        }),
        &[Box::new(|src: &Path, swap: bool| {
            sw_put(src, swap, "Inbox/i.eml", b"just some text, no mail\n");
        })],
    );
}

/// N2 with a forwarded unit rewritten as another mail.
#[test]
fn a_forwarded_unit_that_becomes_another_mail_gives_the_forward_back() {
    rerun_case(
        &Box::new(|src: &Path, swap: bool| {
            sw_put(src, swap, "Box/w.eml", wrap_mail().as_bytes());
            sw_put(src, swap, "Inbox/i.eml", inner_mail().as_bytes());
        }),
        &[Box::new(|src: &Path, swap: bool| {
            let other = fw_mail("other@example.org", "ob", "Other.", &[], &[]);
            sw_put(src, swap, "Inbox/i.eml", other.as_bytes());
        })],
    );
}

/// N3: a cut walk keeps the lines it did not reach, and they stand: an unchanged store with
/// a cut walk does no work.
#[test]
fn a_cut_walk_reads_no_donor_on_an_unchanged_store() {
    for limit in 2..7u64 {
        let p = pipeline_with_entries(limit);
        let dir = tempfile::tempdir().unwrap();
        let (src, out) = (dir.path().join("src"), dir.path().join("out"));
        two_sharing(&src, false);
        convert(&p, &opts(&src, &out, 2)).unwrap();
        let zero = fw_mail("zero@example.org", "zb", "Zero.", &[], &[]);
        put(&src, "Box/0.eml", zero.as_bytes());
        convert(&p, &opts(&src, &out, 2)).unwrap();
        for run in 0..2 {
            let start = steps();
            let r = convert(&p, &opts(&src, &out, 2)).unwrap();
            let d: Vec<u64> = start
                .iter()
                .zip(steps().iter())
                .map(|(a, b)| b.unwrap_or(0) - a.unwrap_or(0))
                .collect();
            assert_eq!(r.summary.read, 0, "limit {limit} run {run}");
            assert!(d.iter().all(|n| *n == 0), "limit {limit} run {run}: {d:?}");
        }
    }
}

fn mail_ab(id: &str, name: &str) -> String {
    let bnd = format!("{}b", &id[..1]);
    let text = format!("{}.", id[..1].to_uppercase());
    fw_mail(id, &bnd, &text, &[(name, "Same.")], &[])
}

/// Concern 2: a.eml goes; the only holder left is b in an mbox carried whole.
#[test]
fn a_gone_holder_leaves_a_holder_in_a_carried_mbox_alone() {
    rerun_case(
        &Box::new(|src: &Path, swap: bool| {
            sw_put(
                src,
                swap,
                "Box/a.eml",
                mail_ab("a@example.org", "a.txt").as_bytes(),
            );
            let b = mail_ab("b@example.org", "b.txt");
            sw_put(src, swap, "Lists.mbox", mbox_of(&[&b]).as_bytes());
        }),
        &[Box::new(|src: &Path, swap: bool| {
            sw_rm(src, swap, "Box/a.eml")
        })],
    );
}

/// Concern 2: a.eml drops the attachment; the other holder sits in an mbox carried whole.
#[test]
fn a_dropped_name_with_the_holder_in_a_carried_mbox() {
    rerun_case(
        &Box::new(|src: &Path, swap: bool| {
            sw_put(
                src,
                swap,
                "Box/a.eml",
                mail_ab("a@example.org", "a.txt").as_bytes(),
            );
            let b = mail_ab("b@example.org", "b.txt");
            sw_put(src, swap, "Lists.mbox", mbox_of(&[&b]).as_bytes());
        }),
        &[Box::new(a_drops_its_attachment)],
    );
}

/// Concern 2: the other holder sits in an Apple Mail mailbox carried whole.
#[test]
fn a_gone_holder_leaves_a_holder_in_a_carried_apple_mailbox_alone() {
    rerun_case(
        &Box::new(|src: &Path, swap: bool| {
            sw_put(
                src,
                swap,
                "Box/a.eml",
                mail_ab("a@example.org", "a.txt").as_bytes(),
            );
            sw_put(src, swap, "Apple.mbox/Info.plist", plist());
            let b = mail_ab("b@example.org", "b.txt");
            sw_put(src, swap, "Apple.mbox/Messages/1.emlx", &emlx(&b));
        }),
        &[Box::new(|src: &Path, swap: bool| {
            sw_rm(src, swap, "Box/a.eml")
        })],
    );
}

/// Concern 2: a holder comes and goes next to one in an mbox carried whole.
#[test]
fn a_holder_that_comes_and_goes_next_to_a_carried_mbox() {
    rerun_case(
        &Box::new(|src: &Path, swap: bool| {
            let b = mail_ab("b@example.org", "b.txt");
            sw_put(src, swap, "Lists.mbox", mbox_of(&[&b]).as_bytes());
        }),
        &[
            Box::new(|src: &Path, swap: bool| {
                sw_put(
                    src,
                    swap,
                    "Box/a.eml",
                    mail_ab("a@example.org", "a.txt").as_bytes(),
                );
            }),
            Box::new(|src: &Path, swap: bool| sw_rm(src, swap, "Box/a.eml")),
        ],
    );
}

/// Concern 2: the shallow holder goes, the deeper one sits in an mbox carried whole.
#[test]
fn a_gone_shallow_holder_reads_the_deeper_one_in_a_carried_mbox() {
    rerun_case(
        &Box::new(|src: &Path, swap: bool| {
            let f = fw_mail(
                "f@example.org",
                "fb",
                "Fwd.",
                &[("deep.txt", "Same bytes.")],
                &[],
            );
            let a = fw_mail(
                "a@example.org",
                "ab",
                "A.",
                &[("top.txt", "Same bytes.")],
                &[],
            );
            sw_put(src, swap, "Box/a.eml", a.as_bytes());
            let b = fw_mail("b@example.org", "bb", "B.", &[], &[&f]);
            sw_put(src, swap, "Lists.mbox", mbox_of(&[&b]).as_bytes());
        }),
        &[Box::new(|src: &Path, swap: bool| {
            sw_rm(src, swap, "Box/a.eml")
        })],
    );
}

/// Concern 2: a donor rewrites the file a line in a carried mbox names, then the last loose
/// holder goes.
#[test]
fn a_line_in_a_carried_mbox_gets_the_new_hash() {
    rerun_case(
        &Box::new(|src: &Path, swap: bool| {
            sw_put(
                src,
                swap,
                "Box/a.eml",
                mail_ab("a@example.org", "a.txt").as_bytes(),
            );
            sw_put(
                src,
                swap,
                "Box/c.eml",
                mail_ab("c@example.org", "c.txt").as_bytes(),
            );
            let b = mail_ab("b@example.org", "b.txt");
            sw_put(src, swap, "Lists.mbox", mbox_of(&[&b]).as_bytes());
        }),
        &[
            Box::new(|src: &Path, swap: bool| sw_rm(src, swap, "Box/a.eml")),
            Box::new(|src: &Path, swap: bool| sw_rm(src, swap, "Box/c.eml")),
        ],
    );
}

/// Concern 2 with a stop at every event: the side walk and the donor read resume right.
#[test]
fn a_stop_while_a_carried_mbox_gives_a_donor_resumes_to_a_fresh_run() {
    stop_case(
        &Box::new(|src: &Path, swap: bool| {
            sw_put(
                src,
                swap,
                "Box/a.eml",
                mail_ab("a@example.org", "a.txt").as_bytes(),
            );
            let b = mail_ab("b@example.org", "b.txt");
            sw_put(src, swap, "Lists.mbox", mbox_of(&[&b]).as_bytes());
        }),
        &[Box::new(|src: &Path, swap: bool| {
            sw_rm(src, swap, "Box/a.eml")
        })],
    );
}

fn forward_x() -> String {
    fw_mail("f@example.org", "fb", "Body X.", &[], &[])
}

fn forward_y() -> String {
    fw_mail("f@example.org", "fb", "Body Y is another text.", &[], &[])
}

/// Concern 4: one forward with other bytes held by w1 in an mbox carried whole and by the
/// loose w2, which changes; both byte orders.
#[test]
fn a_forward_with_other_bytes_in_a_carried_mbox_keeps_the_fresh_copy() {
    for (one, two) in [
        (forward_x as fn() -> String, forward_y as fn() -> String),
        (forward_y, forward_x),
    ] {
        rerun_case(
            &Box::new(move |src: &Path, swap: bool| {
                let w1 = fw_mail("w1@example.org", "w1b", "W1.", &[], &[&one()]);
                sw_put(src, swap, "Lists.mbox", mbox_of(&[&w1]).as_bytes());
                let w2 = fw_mail("w2@example.org", "w2b", "W2.", &[], &[&two()]);
                sw_put(src, swap, "Box/w2.eml", w2.as_bytes());
            }),
            &[Box::new(move |src: &Path, swap: bool| {
                let w2 = fw_mail("w2@example.org", "w2b", "W2 changed.", &[], &[&two()]);
                sw_put(src, swap, "Box/w2.eml", w2.as_bytes());
            })],
        );
    }
}

/// Concern 4 in an Apple Mail mailbox carried whole.
#[test]
fn a_forward_with_other_bytes_in_a_carried_apple_mailbox_keeps_the_fresh_copy() {
    for (one, two) in [
        (forward_x as fn() -> String, forward_y as fn() -> String),
        (forward_y, forward_x),
    ] {
        rerun_case(
            &Box::new(move |src: &Path, swap: bool| {
                let w1 = fw_mail("w1@example.org", "w1b", "W1.", &[], &[&one()]);
                sw_put(src, swap, "Apple.mbox/Info.plist", plist());
                sw_put(src, swap, "Apple.mbox/Messages/1.emlx", &emlx(&w1));
                let w2 = fw_mail("w2@example.org", "w2b", "W2.", &[], &[&two()]);
                sw_put(src, swap, "Box/w2.eml", w2.as_bytes());
            }),
            &[Box::new(move |src: &Path, swap: bool| {
                let w2 = fw_mail("w2@example.org", "w2b", "W2 changed.", &[], &[&two()]);
                sw_put(src, swap, "Box/w2.eml", w2.as_bytes());
            })],
        );
    }
}

fn forward_f() -> String {
    fw_mail(
        "f@example.org",
        "fb",
        "Body X.",
        &[("fa.txt", "F notes.")],
        &[],
    )
}

fn forward_g() -> String {
    fw_mail("g@example.org", "gb", "G.", &[], &[&forward_f()])
}

/// Concern 4 at other depths: w1 in an mbox carried whole forwards F at depth 1, the loose w2
/// forwards G holding F, and w2 changes.
#[test]
fn a_forward_at_another_depth_in_a_carried_mbox_keeps_the_fresh_copy() {
    rerun_case(
        &Box::new(|src: &Path, swap: bool| {
            let w1 = fw_mail("w1@example.org", "w1b", "W1.", &[], &[&forward_f()]);
            sw_put(src, swap, "Lists.mbox", mbox_of(&[&w1]).as_bytes());
            let w2 = fw_mail("w2@example.org", "w2b", "W2.", &[], &[&forward_g()]);
            sw_put(src, swap, "Box/w2.eml", w2.as_bytes());
        }),
        &[Box::new(|src: &Path, swap: bool| {
            let w2 = fw_mail("w2@example.org", "w2b", "W2 changed.", &[], &[&forward_g()]);
            sw_put(src, swap, "Box/w2.eml", w2.as_bytes());
        })],
    );
}

/// Concern 4 at other depths: the shallow loose holder goes, the deeper one sits in an mbox
/// carried whole.
#[test]
fn a_gone_shallow_forward_holder_reads_the_deeper_one_in_a_carried_mbox() {
    rerun_case(
        &Box::new(|src: &Path, swap: bool| {
            let w1 = fw_mail("w1@example.org", "w1b", "W1.", &[], &[&forward_f()]);
            sw_put(src, swap, "Box/w1.eml", w1.as_bytes());
            let w2 = fw_mail("w2@example.org", "w2b", "W2.", &[], &[&forward_g()]);
            sw_put(src, swap, "Lists.mbox", mbox_of(&[&w2]).as_bytes());
        }),
        &[Box::new(|src: &Path, swap: bool| {
            sw_rm(src, swap, "Box/w1.eml")
        })],
    );
}

/// Concern 4 with both holders loose files (the walked donor path), both byte orders.
#[test]
fn a_forward_with_other_bytes_in_loose_files_keeps_the_fresh_copy() {
    for (one, two) in [
        (forward_x as fn() -> String, forward_y as fn() -> String),
        (forward_y, forward_x),
    ] {
        rerun_case(
            &Box::new(move |src: &Path, swap: bool| {
                let w1 = fw_mail("w1@example.org", "w1b", "W1.", &[], &[&one()]);
                sw_put(src, swap, "Box/w1.eml", w1.as_bytes());
                let w2 = fw_mail("w2@example.org", "w2b", "W2.", &[], &[&two()]);
                sw_put(src, swap, "Box/w2.eml", w2.as_bytes());
            }),
            &[Box::new(move |src: &Path, swap: bool| {
                let w2 = fw_mail("w2@example.org", "w2b", "W2 changed.", &[], &[&two()]);
                sw_put(src, swap, "Box/w2.eml", w2.as_bytes());
            })],
        );
    }
}

/// The review's partial re-run cases that pass already, kept as a net: a deleted holder and
/// then the last one, a rank change, and forwards that change hands with the forwarder in a
/// folder, an mbox, an Apple Mail mailbox and a ZIP archive.
#[test]
fn partial_reruns_equal_a_fresh_run() {
    rerun_case(
        &Box::new(two_sharing),
        &[
            Box::new(|src: &Path, swap: bool| sw_rm(src, swap, "Box/a.eml")),
            Box::new(|src: &Path, swap: bool| sw_rm(src, swap, "Box/b.eml")),
        ],
    );
    let inner_goes_and_comes: Vec<Step> = vec![
        Box::new(|src: &Path, swap: bool| sw_rm(src, swap, "Inbox/i.eml")),
        Box::new(|src: &Path, swap: bool| {
            sw_put(src, swap, "Inbox/i.eml", inner_mail().as_bytes())
        }),
    ];
    rerun_case(
        &Box::new(|src: &Path, swap: bool| {
            sw_put(src, swap, "Lists.mbox", mbox_of(&[&wrap_mail()]).as_bytes());
            sw_put(src, swap, "Inbox/i.eml", inner_mail().as_bytes());
        }),
        &inner_goes_and_comes,
    );
    rerun_case(
        &Box::new(|src: &Path, swap: bool| {
            sw_put(src, swap, "Apple.mbox/Info.plist", plist());
            sw_put(src, swap, "Apple.mbox/Messages/1.emlx", &emlx(&wrap_mail()));
            sw_put(src, swap, "Inbox/i.eml", inner_mail().as_bytes());
        }),
        &inner_goes_and_comes,
    );
    rerun_case(
        &Box::new(|src: &Path, swap: bool| {
            sw_put(
                src,
                swap,
                "m.zip",
                &zip_with("w.eml", wrap_mail().as_bytes()),
            );
            sw_put(src, swap, "Inbox/i.eml", inner_mail().as_bytes());
        }),
        &inner_goes_and_comes,
    );
}

// ------------------------------------------------- a donor or holder that cannot be read

/// At the first `open mbox` event of a run, the mbox file `rel` changes under the run: `how`
/// is `touch` (a new modification time, the bytes stay) or `append` (a plain message is
/// added). The Feeder's identity check then fails for its messages.
fn mbox_changes_at_open(rel: &'static str, how: &'static str) -> Box<AtEvent> {
    Box::new(move |src: &Path, swap: bool| {
        let path = src.join(swapped(swap, rel));
        let done = std::sync::atomic::AtomicBool::new(false);
        Box::new(move |event: &str| {
            if !event.starts_with("open mbox")
                || done.swap(true, std::sync::atomic::Ordering::SeqCst)
            {
                return;
            }
            if how == "touch" {
                let f = std::fs::File::options().write(true).open(&path).unwrap();
                let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
                f.set_modified(t).unwrap();
            } else {
                let extra = fw_mail("x@example.org", "xb", "Appended.", &[], &[]);
                let mut f = std::fs::File::options().append(true).open(&path).unwrap();
                std::io::Write::write_all(&mut f, mbox_of(&[&extra]).as_bytes()).unwrap();
            }
        })
    })
}

/// a.eml and b in Lists.mbox hold the same bytes as `a.txt` and `b.txt`.
fn a_loose_b_in_an_mbox(src: &Path, swap: bool) {
    sw_put(
        src,
        swap,
        "Box/a.eml",
        mail_ab("a@example.org", "a.txt").as_bytes(),
    );
    let b = mail_ab("b@example.org", "b.txt");
    sw_put(src, swap, "Lists.mbox", mbox_of(&[&b]).as_bytes());
}

/// F1: a.eml goes, and the donor b's mbox (carried whole, or walked because it changed too)
/// changes between its split and the donor's read. The donor gets a not-read line, so the next
/// run reads it in full: that run equals a fresh run, a stable run follows, and all sources
/// gone move every file. At 1 and 4 workers and with the names swapped.
#[test]
fn a_donor_whose_mbox_changes_at_open_is_read_in_full_next_run() {
    let mut fails = Vec::new();
    for walked in [false, true] {
        for how in ["touch", "append"] {
            for swap in [false, true] {
                for workers in [1, 4] {
                    let tag = format!("walked {walked} {how} w{workers} swap {swap}");
                    let dir = tempfile::tempdir().unwrap();
                    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
                    a_loose_b_in_an_mbox(&src, swap);
                    convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
                    sw_rm(&src, swap, "Box/a.eml");
                    if walked {
                        let b = mail_ab("b@example.org", "b.txt");
                        let c = fw_mail("c@example.org", "cb", "C.", &[], &[]);
                        sw_put(&src, swap, "Lists.mbox", mbox_of(&[&b, &c]).as_bytes());
                    }
                    let mut o = opts(&src, &out, workers);
                    let h = mbox_changes_at_open("Lists.mbox", how)(&src, swap);
                    o.hooks.events = Some(Arc::new(move |w: &str| h(w)));
                    let r = convert(&mail_pipeline(), &o).unwrap();
                    if let Err(e) = owned_check(&r, &out) {
                        fails.push(format!("{tag}: the run: {e}"));
                    }
                    let r = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
                    if r.status != RunStatus::Done {
                        fails.push(format!("{tag}: next run {:?}", r.status));
                    }
                    if let Err(e) = owned_check(&r, &out) {
                        fails.push(format!("{tag}: next run: {e}"));
                    }
                    let d = tree_diff(&shared_tree(&out), &fresh_tree(&src));
                    if !d.is_empty() {
                        fails.push(format!("{tag}: differs from fresh:\n{}", short(&d)));
                    }
                    fails.extend(stable_run(&src, &out, &r.run_dir, workers, &tag));
                    fails.extend(all_gone(&src, &out, workers, &tag));
                }
            }
        }
    }
    assert!(
        fails.is_empty(),
        "{} failures:\n{}",
        fails.len(),
        fails.join("\n\n")
    );
}

/// F2: a holder of a shared part becomes not read (its mbox changes at open, after b dropped
/// its attachment), while a.eml renames the attachment, so the derived phase writes it anew
/// with b's last name kept (G1). b's not-read line keeps its last parts and waits for the end
/// of the derived phase like a held read, so a stop at any event from `derived phase` on
/// leaves a line that makes the resume read b again, and the resume equals a fresh run.
#[test]
fn a_stop_after_a_holder_is_not_read_resumes_to_a_fresh_run() {
    stop_case_with(
        &a_loose_b_in_an_mbox,
        &[Box::new(|src: &Path, swap: bool| {
            sw_put(
                src,
                swap,
                "Box/a.eml",
                mail_ab("a@example.org", "a2.txt").as_bytes(),
            );
            let b = fw_mail("b@example.org", "bb", "B without.", &[], &[]);
            sw_put(src, swap, "Lists.mbox", mbox_of(&[&b]).as_bytes());
        })],
        Some(&*mbox_changes_at_open("Lists.mbox", "touch")),
    );
}

// ------------------------------------------------- hashes of not-read lines after a rewrite

/// Fails with every collected failure.
fn assert_no_failures(fails: Vec<String>) {
    let n = fails.len();
    assert!(fails.is_empty(), "{n} failures:\n{}", fails.join("\n\n"));
}

/// G2: b in Lists.mbox changes (with or without its attachment), and its mbox gets a new
/// modification time at open, so b gets a held not-read line that keeps b's last name. When a.eml
/// renames the attachment as well, the derived phase rewrites the shared attachment. The
/// not-read line names that file and must carry its new hash: when all sources go right after
/// that run, every file moves.
#[test]
fn a_held_not_read_line_names_the_new_hash_of_a_rewritten_attachment() {
    let mut fails = Vec::new();
    let mut cases = Vec::new();
    for rename in [true, false] {
        for keep in [true, false] {
            for swap in [false, true] {
                for workers in [1, 4] {
                    cases.push((rename, keep, swap, workers));
                }
            }
        }
    }
    for (rename, keep, swap, workers) in cases {
        let tag = format!("rename {rename} keep {keep} w{workers} swap {swap}");
        let dir = tempfile::tempdir().unwrap();
        let (src, out) = (dir.path().join("src"), dir.path().join("out"));
        a_loose_b_in_an_mbox(&src, swap);
        convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
        if rename {
            let a = mail_ab("a@example.org", "a2.txt");
            sw_put(&src, swap, "Box/a.eml", a.as_bytes());
        }
        let atts: &[(&str, &str)] = if keep { &[("b.txt", "Same.")] } else { &[] };
        let b = fw_mail("b@example.org", "bb", "B changed.", atts, &[]);
        sw_put(&src, swap, "Lists.mbox", mbox_of(&[&b]).as_bytes());
        let mut o = opts(&src, &out, workers);
        let h = mbox_changes_at_open("Lists.mbox", "touch")(&src, swap);
        o.hooks.events = Some(Arc::new(move |w: &str| h(w)));
        let r = convert(&mail_pipeline(), &o).unwrap();
        if let Err(e) = owned_check(&r, &out) {
            fails.push(format!("{tag}: the run: {e}"));
        }
        fails.extend(all_gone(&src, &out, workers, &tag));
    }
    assert_no_failures(fails);
}

/// G2 for a donor: a.eml, b in Lists.mbox and c in Mists.mbox share the attachment. a.eml goes
/// and Mists.mbox gets a new modification time at open, so the better-ranked donor c cannot be
/// read and donor b rewrites the attachment. c's not-read line must wait for that rewrite and
/// carry the new hash: when all sources go right after that run, every file moves.
#[test]
fn a_failed_donor_line_names_the_new_hash_of_a_rewritten_attachment() {
    let mut fails = Vec::new();
    for swap in [false, true] {
        for workers in [1, 4] {
            let tag = format!("w{workers} swap {swap}");
            let dir = tempfile::tempdir().unwrap();
            let (src, out) = (dir.path().join("src"), dir.path().join("out"));
            a_loose_b_in_an_mbox(&src, swap);
            sw_put(
                &src,
                swap,
                "Mists.mbox",
                mbox_of(&[&mail_ab("c@example.org", "c.txt")]).as_bytes(),
            );
            convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
            sw_rm(&src, swap, "Box/a.eml");
            let mut o = opts(&src, &out, workers);
            let h = mbox_changes_at_open("Mists.mbox", "touch")(&src, swap);
            o.hooks.events = Some(Arc::new(move |w: &str| h(w)));
            let r = convert(&mail_pipeline(), &o).unwrap();
            if let Err(e) = owned_check(&r, &out) {
                fails.push(format!("{tag}: the run: {e}"));
            }
            fails.extend(all_gone(&src, &out, workers, &tag));
        }
    }
    assert_no_failures(fails);
}

// ------------------------------------------------- a donor that changes in the worker

/// Runs `change`, then a run with `at` changing the source during it, then `after`; then a
/// plain next run that must equal a fresh run, a stable run, and all sources gone. The trees
/// after the changing run must be the same at 1 and 4 workers. Names in order and swapped.
fn changing_run_case(
    tag0: &str,
    setup: &dyn Fn(&Path, bool),
    change: &dyn Fn(&Path, bool),
    at: &AtEvent,
    after: &dyn Fn(&Path, bool),
) -> Vec<String> {
    let mut fails = Vec::new();
    for swap in [false, true] {
        let mut per_workers: Vec<BTreeMap<String, Vec<u8>>> = Vec::new();
        for workers in [1, 4] {
            let tag = format!("{tag0} w{workers} swap {swap}");
            let dir = tempfile::tempdir().unwrap();
            let (src, out) = (dir.path().join("src"), dir.path().join("out"));
            setup(&src, swap);
            convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
            change(&src, swap);
            let mut o = opts(&src, &out, workers);
            let h = at(&src, swap);
            o.hooks.events = Some(Arc::new(move |w: &str| h(w)));
            let r = convert(&mail_pipeline(), &o).unwrap();
            after(&src, swap);
            if let Err(e) = owned_check(&r, &out) {
                fails.push(format!("{tag}: the changing run: {e}"));
            }
            per_workers.push(shared_tree(&out));
            let r = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
            if r.status != RunStatus::Done {
                fails.push(format!("{tag}: next run {:?}", r.status));
            }
            if let Err(e) = owned_check(&r, &out) {
                fails.push(format!("{tag}: next run: {e}"));
            }
            let d = tree_diff(&shared_tree(&out), &fresh_tree(&src));
            if !d.is_empty() {
                fails.push(format!(
                    "{tag}: next run differs from fresh:\n{}",
                    short(&d)
                ));
            }
            fails.extend(stable_run(&src, &out, &r.run_dir, workers, &tag));
            fails.extend(all_gone(&src, &out, workers, &tag));
        }
        let d = tree_diff(&per_workers[0], &per_workers[1]);
        if !d.is_empty() {
            fails.push(format!(
                "{tag0} swap {swap}: changing run at 1 and 4 workers:\n{}",
                short(&d)
            ));
        }
    }
    fails
}

/// G3: a donor read in the worker that cannot be read. Box/a.eml and Other/b.emlx share the
/// attachment; a.eml goes. At `derived phase` b.emlx gets another message, so the donor's read
/// finds that the message changed. After the run the old bytes and modification time come
/// back, so b's stamp is the one its line records. The donor's not-read line makes the next
/// run read b in full, and that run equals a fresh run.
#[test]
fn an_emlx_donor_that_changes_during_its_read_is_read_in_full_next_run() {
    use std::sync::Mutex;
    use std::time::SystemTime;
    let b_bytes = || emlx(&mail_ab("b@example.org", "b.txt"));
    let setup = move |src: &Path, swap: bool| {
        sw_put(
            src,
            swap,
            "Box/a.eml",
            mail_ab("a@example.org", "a.txt").as_bytes(),
        );
        sw_put(src, swap, "Other/b.emlx", &b_bytes());
    };
    // The modification time of b.emlx before the change, given back after the run.
    let mtime: Arc<Mutex<Option<SystemTime>>> = Arc::default();
    let kept = mtime.clone();
    let at: Box<AtEvent> = Box::new(move |src: &Path, swap: bool| {
        let path = src.join(swapped(swap, "Other/b.emlx"));
        let kept = kept.clone();
        let done = std::sync::atomic::AtomicBool::new(false);
        Box::new(move |event: &str| {
            if event != "derived phase" || done.swap(true, std::sync::atomic::Ordering::SeqCst) {
                return;
            }
            let t = std::fs::metadata(&path).unwrap().modified().unwrap();
            *kept.lock().unwrap() = Some(t);
            let other = fw_mail("b@example.org", "bb", "B changed.", &[], &[]);
            std::fs::write(&path, emlx(&other)).unwrap();
        })
    });
    let after = move |src: &Path, swap: bool| {
        let t = mtime.lock().unwrap().take().expect("b.emlx was changed");
        sw_put(src, swap, "Other/b.emlx", &b_bytes());
        let path = src.join(swapped(swap, "Other/b.emlx"));
        let f = std::fs::File::options().write(true).open(&path).unwrap();
        f.set_modified(t).unwrap();
    };
    assert_no_failures(changing_run_case(
        "emlx",
        &setup,
        &|src: &Path, swap: bool| sw_rm(src, swap, "Box/a.eml"),
        &*at,
        &after,
    ));
}

// ------------------------------------------------- a holder that is not read keeps its name

/// The attachment documents of the output, by path.
fn attachment_docs(out: &Path) -> BTreeMap<String, Vec<u8>> {
    shared_tree(out)
        .into_iter()
        .filter(|(k, _)| k.starts_with("attachment/"))
        .collect()
}

/// G1: a.eml and b in Lists.mbox share an attachment as `a.txt` and `b.txt`. b's text changes
/// but it keeps the attachment, and the mbox gets a new modification time at open, so b is not
/// read. b still holds the attachment, so the attachment keeps both names in that run (its
/// document does not change). With a.eml gone as well, b is not tried as a donor (it was just
/// found not readable): it has one not-read line, and a's name stays for that run. The next
/// run reads b in full and equals a fresh run; a stable run and all sources gone follow.
#[test]
fn a_holder_that_is_not_read_keeps_its_name_on_the_attachment() {
    let mut fails = Vec::new();
    let mut cases = Vec::new();
    for a_goes in [false, true] {
        for swap in [false, true] {
            for workers in [1, 4] {
                cases.push((a_goes, swap, workers));
            }
        }
    }
    for (a_goes, swap, workers) in cases {
        let tag = format!("a goes {a_goes} w{workers} swap {swap}");
        let dir = tempfile::tempdir().unwrap();
        let (src, out) = (dir.path().join("src"), dir.path().join("out"));
        a_loose_b_in_an_mbox(&src, swap);
        convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
        let before = attachment_docs(&out);
        if a_goes {
            sw_rm(&src, swap, "Box/a.eml");
        }
        let b = fw_mail(
            "b@example.org",
            "bb",
            "B changed.",
            &[("b.txt", "Same.")],
            &[],
        );
        sw_put(&src, swap, "Lists.mbox", mbox_of(&[&b]).as_bytes());
        let mut o = opts(&src, &out, workers);
        let h = mbox_changes_at_open("Lists.mbox", "touch")(&src, swap);
        o.hooks.events = Some(Arc::new(move |w: &str| h(w)));
        let r = convert(&mail_pipeline(), &o).unwrap();
        if r.summary.not_read != 1 {
            fails.push(format!("{tag}: the run: summary {:?}", r.summary));
        }
        if let Err(e) = owned_check(&r, &out) {
            fails.push(format!("{tag}: the run: {e}"));
        }
        let d = tree_diff(&attachment_docs(&out), &before);
        if !d.is_empty() {
            fails.push(format!(
                "{tag}: the run changed the attachment:\n{}",
                short(&d)
            ));
        }
        let r = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
        if r.status != RunStatus::Done {
            fails.push(format!("{tag}: next run {:?}", r.status));
        }
        if let Err(e) = owned_check(&r, &out) {
            fails.push(format!("{tag}: next run: {e}"));
        }
        let d = tree_diff(&shared_tree(&out), &fresh_tree(&src));
        if !d.is_empty() {
            fails.push(format!(
                "{tag}: next run differs from fresh:\n{}",
                short(&d)
            ));
        }
        fails.extend(stable_run(&src, &out, &r.run_dir, workers, &tag));
        fails.extend(all_gone(&src, &out, workers, &tag));
    }
    assert_no_failures(fails);
}

// ------------------------------------------------- a holder or forwarder not read in a row

/// A run in which Lists.mbox gets the modification time `secs` at its first `open mbox` event,
/// so the Feeder's identity check fails for its messages. A different `secs` in each run makes
/// the check fail again in the next run.
fn run_with_lists_touched_at(
    src: &Path,
    out: &Path,
    swap: bool,
    workers: usize,
    secs: u64,
) -> RunReport {
    let mut o = opts(src, out, workers);
    let path = src.join(swapped(swap, "Lists.mbox"));
    let done = std::sync::atomic::AtomicBool::new(false);
    o.hooks.events = Some(Arc::new(move |event: &str| {
        if !event.starts_with("open mbox") || done.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let f = std::fs::File::options().write(true).open(&path).unwrap();
        f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs))
            .unwrap();
    }));
    convert(&mail_pipeline(), &o).unwrap()
}

/// The run after a not-read run reads everything in full: it ends done with one owner per
/// document and equals a fresh run; a stable run and all sources gone follow.
fn next_run_equals_fresh(src: &Path, out: &Path, workers: usize, tag: &str) -> Vec<String> {
    let mut fails = Vec::new();
    let r = convert(&mail_pipeline(), &opts(src, out, workers)).unwrap();
    if r.status != RunStatus::Done {
        fails.push(format!("{tag}: next run {:?}", r.status));
    }
    if let Err(e) = owned_check(&r, out) {
        fails.push(format!("{tag}: next run: {e}"));
    }
    let d = tree_diff(&shared_tree(out), &fresh_tree(src));
    if !d.is_empty() {
        fails.push(format!(
            "{tag}: next run differs from fresh:\n{}",
            short(&d)
        ));
    }
    fails.extend(stable_run(src, out, &r.run_dir, workers, tag));
    fails.extend(all_gone(src, out, workers, tag));
    fails
}

/// H1: b in Lists.mbox, a holder of the attachment it shares with a.eml, is not read in two
/// runs in a row (its mbox gets a new modification time at open each time). Its first not-read
/// line keeps its parts (G1), and that line still holds them, so the second not-read line keeps
/// them too: the second run changes no shared file and counts one not-read line. b keeps or
/// drops its part, and a.eml renames its attachment or not. The run after that reads b in full
/// and equals a fresh run; a stable run and all sources gone follow.
#[test]
fn a_holder_not_read_in_two_runs_in_a_row_keeps_its_name() {
    let mut fails = Vec::new();
    for keep in [true, false] {
        for rename in [false, true] {
            for (workers, swap) in [(1, false), (4, true)] {
                let tag = format!("keep {keep} rename {rename} w{workers} swap {swap}");
                let dir = tempfile::tempdir().unwrap();
                let (src, out) = (dir.path().join("src"), dir.path().join("out"));
                a_loose_b_in_an_mbox(&src, swap);
                convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
                if rename {
                    let a = mail_ab("a@example.org", "a2.txt");
                    sw_put(&src, swap, "Box/a.eml", a.as_bytes());
                }
                let atts: &[(&str, &str)] = if keep { &[("b.txt", "Same.")] } else { &[] };
                let b = fw_mail("b@example.org", "bb", "B changed.", atts, &[]);
                sw_put(&src, swap, "Lists.mbox", mbox_of(&[&b]).as_bytes());
                let r = run_with_lists_touched_at(&src, &out, swap, workers, 1_000_000_000);
                if r.summary.not_read != 1 {
                    fails.push(format!("{tag}: run 2 summary {:?}", r.summary));
                }
                if let Err(e) = owned_check(&r, &out) {
                    fails.push(format!("{tag}: run 2: {e}"));
                }
                let after2 = shared_tree(&out);
                let r = run_with_lists_touched_at(&src, &out, swap, workers, 1_100_000_000);
                if r.summary.not_read != 1 || r.summary.read != 0 {
                    fails.push(format!("{tag}: run 3 summary {:?}", r.summary));
                }
                if let Err(e) = owned_check(&r, &out) {
                    fails.push(format!("{tag}: run 3: {e}"));
                }
                let d = tree_diff(&shared_tree(&out), &after2);
                if !d.is_empty() {
                    fails.push(format!("{tag}: run 3 changed files:\n{}", short(&d)));
                }
                fails.extend(next_run_equals_fresh(&src, &out, workers, &tag));
            }
        }
    }
    assert_no_failures(fails);
}

/// H1: b is not read in run 2 (its not-read line keeps its parts), then in run 3 b drops its
/// attachment and is read (a.eml renames its attachment or not). The read that replaces the
/// not-read line waits for the derived phase, so a stop at any event of run 3 from `derived
/// phase` on leaves a line that makes the resume read b again: the resume equals a fresh run,
/// a stable run follows, and all sources gone move every file.
#[test]
fn a_stop_after_a_not_read_holder_drops_its_part_resumes_to_a_fresh_run() {
    use std::sync::Mutex;
    let mut fails = Vec::new();
    for rename in [false, true] {
        for (workers, swap) in [(1, false), (4, true)] {
            let prepare = |src: &Path, out: &Path| {
                a_loose_b_in_an_mbox(src, swap);
                convert(&mail_pipeline(), &opts(src, out, workers)).unwrap();
                let b = fw_mail(
                    "b@example.org",
                    "bb",
                    "B changed.",
                    &[("b.txt", "Same.")],
                    &[],
                );
                sw_put(src, swap, "Lists.mbox", mbox_of(&[&b]).as_bytes());
                let r = run_with_lists_touched_at(src, out, swap, workers, 1_000_000_000);
                assert_eq!(r.summary.not_read, 1, "run 2 summary {:?}", r.summary);
                let b = fw_mail("b@example.org", "bb", "B without.", &[], &[]);
                sw_put(src, swap, "Lists.mbox", mbox_of(&[&b]).as_bytes());
                if rename {
                    let a = mail_ab("a@example.org", "a2.txt");
                    sw_put(src, swap, "Box/a.eml", a.as_bytes());
                }
            };
            let events: Arc<Mutex<Vec<String>>> = Arc::default();
            let fresh = {
                let dir = tempfile::tempdir().unwrap();
                let (src, out) = (dir.path().join("src"), dir.path().join("out"));
                prepare(&src, &out);
                let mut o = opts(&src, &out, workers);
                let ev = events.clone();
                o.hooks.events = Some(Arc::new(move |w: &str| {
                    ev.lock().unwrap().push(w.to_string());
                }));
                convert(&mail_pipeline(), &o).unwrap();
                fresh_tree(&src)
            };
            let events = events.lock().unwrap().clone();
            let from = events
                .iter()
                .position(|e| e == "derived phase")
                .unwrap_or_else(|| panic!("no derived phase in {events:?}"));
            for (i, event) in events.iter().enumerate().skip(from) {
                let tag = format!("rename {rename} w{workers} swap {swap} stop at {i} ({event})");
                let dir = tempfile::tempdir().unwrap();
                let (src, out) = (dir.path().join("src"), dir.path().join("out"));
                prepare(&src, &out);
                let mut o = opts(&src, &out, workers);
                let cancel = o.request.cancel.clone();
                let n = Arc::new(std::sync::atomic::AtomicUsize::new(0));
                o.hooks.events = Some(Arc::new(move |_w: &str| {
                    if n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == i {
                        cancel.cancel();
                    }
                }));
                let r = convert(&mail_pipeline(), &o).unwrap();
                if let Err(e) = owned_check(&r, &out) {
                    fails.push(format!("{tag}: after the stop: {e}"));
                }
                let r2 = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
                if r2.status != RunStatus::Done {
                    fails.push(format!("{tag}: resume {:?}", r2.status));
                    continue;
                }
                if let Err(e) = owned_check(&r2, &out) {
                    fails.push(format!("{tag}: after the resume: {e}"));
                }
                let d = tree_diff(&shared_tree(&out), &fresh);
                if !d.is_empty() {
                    fails.push(format!("{tag}: differs from fresh:\n{}", short(&d)));
                }
                fails.extend(stable_run(&src, &out, &r2.run_dir, workers, &tag));
                fails.extend(all_gone(&src, &out, workers, &tag));
            }
        }
    }
    let n = fails.len();
    fails.truncate(20);
    assert!(fails.is_empty(), "{n} failures:\n{}", fails.join("\n\n"));
}

/// H2: v.eml and w in Lists.mbox both forward the inner mail. w changes (keeps or drops the
/// forward) and its mbox gets a new modification time at open, so w is not read; in the same
/// run the inner mail appears as its own unit Inbox/i.eml. The unit owns `mail/<K>.md`, so w's
/// not-read line no longer names it: one owner at the end of that run. The next run reads w in
/// full and equals a fresh run; a stable run and all sources gone follow.
#[test]
fn a_forwarder_that_is_not_read_leaves_the_document_to_a_new_unit() {
    let mut fails = Vec::new();
    for keep in [true, false] {
        for swap in [false, true] {
            for workers in [1, 4] {
                let tag = format!("keep {keep} w{workers} swap {swap}");
                let dir = tempfile::tempdir().unwrap();
                let (src, out) = (dir.path().join("src"), dir.path().join("out"));
                let v = fw_mail("vrap@example.org", "vb", "Vrap.", &[], &[&inner_mail()]);
                sw_put(&src, swap, "Box/v.eml", v.as_bytes());
                sw_put(
                    &src,
                    swap,
                    "Lists.mbox",
                    mbox_of(&[&wrap_mail()]).as_bytes(),
                );
                convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
                let inner = inner_mail();
                let fw: Vec<&str> = if keep { vec![inner.as_str()] } else { vec![] };
                let w = fw_mail("wrap@example.org", "wb", "Wrap changed.", &[], &fw);
                sw_put(&src, swap, "Lists.mbox", mbox_of(&[&w]).as_bytes());
                sw_put(&src, swap, "Inbox/i.eml", inner_mail().as_bytes());
                let r = run_with_lists_touched_at(&src, &out, swap, workers, 1_000_000_000);
                if r.status != RunStatus::Done || r.summary.not_read != 1 {
                    fails.push(format!("{tag}: run 2 {:?} {:?}", r.status, r.summary));
                }
                if let Err(e) = owned_check(&r, &out) {
                    fails.push(format!("{tag}: run 2: {e}"));
                }
                fails.extend(next_run_equals_fresh(&src, &out, workers, &tag));
            }
        }
    }
    assert_no_failures(fails);
}

/// H2, the other side: w in Lists.mbox is the only mail that forwards the inner mail, and no
/// unit has its key. w changes (keeps or drops the forward) and is not read: its not-read line
/// still names the forward's document, so the run changes no shared file. The next run reads w
/// in full and equals a fresh run; a stable run and all sources gone follow.
#[test]
fn a_forwarder_that_is_not_read_keeps_the_document_no_unit_has() {
    let mut fails = Vec::new();
    for keep in [true, false] {
        for swap in [false, true] {
            for workers in [1, 4] {
                let tag = format!("keep {keep} w{workers} swap {swap}");
                let dir = tempfile::tempdir().unwrap();
                let (src, out) = (dir.path().join("src"), dir.path().join("out"));
                sw_put(
                    &src,
                    swap,
                    "Lists.mbox",
                    mbox_of(&[&wrap_mail()]).as_bytes(),
                );
                convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
                let before = shared_tree(&out);
                let inner = inner_mail();
                let fw: Vec<&str> = if keep { vec![inner.as_str()] } else { vec![] };
                let w = fw_mail("wrap@example.org", "wb", "Wrap changed.", &[], &fw);
                sw_put(&src, swap, "Lists.mbox", mbox_of(&[&w]).as_bytes());
                let r = run_with_lists_touched_at(&src, &out, swap, workers, 1_000_000_000);
                if r.status != RunStatus::Done || r.summary.not_read != 1 {
                    fails.push(format!("{tag}: run 2 {:?} {:?}", r.status, r.summary));
                }
                if let Err(e) = owned_check(&r, &out) {
                    fails.push(format!("{tag}: run 2: {e}"));
                }
                let d = tree_diff(&shared_tree(&out), &before);
                if !d.is_empty() {
                    fails.push(format!("{tag}: run 2 changed files:\n{}", short(&d)));
                }
                fails.extend(next_run_equals_fresh(&src, &out, workers, &tag));
            }
        }
    }
    assert_no_failures(fails);
}

/// J1: w in Lists.mbox is the only mail that forwards the inner mail. w changes (keeps or
/// drops the forward) and the inner mail becomes a second message of the same Lists.mbox,
/// which gets a new modification time at open: neither is read. The unit with the inner
/// mail's key is not read either, so w's not-read line hands `mail/<K>.md` to the removal
/// step instead of dropping it: no file stays on disk with no line naming it. The next run
/// reads both and equals a fresh run; a stable run and all sources gone follow.
#[test]
fn a_forwarder_and_its_unit_both_not_read_leave_no_unnamed_document() {
    let mut fails = Vec::new();
    for keep in [true, false] {
        for (workers, swap) in [(1, false), (4, true)] {
            let tag = format!("keep {keep} w{workers} swap {swap}");
            let dir = tempfile::tempdir().unwrap();
            let (src, out) = (dir.path().join("src"), dir.path().join("out"));
            sw_put(
                &src,
                swap,
                "Lists.mbox",
                mbox_of(&[&wrap_mail()]).as_bytes(),
            );
            convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
            let inner = inner_mail();
            let fw: Vec<&str> = if keep { vec![inner.as_str()] } else { vec![] };
            let w = fw_mail("wrap@example.org", "wb", "Wrap changed.", &[], &fw);
            sw_put(&src, swap, "Lists.mbox", mbox_of(&[&w, &inner]).as_bytes());
            let r = run_with_lists_touched_at(&src, &out, swap, workers, 1_000_000_000);
            if r.status != RunStatus::Done || r.summary.not_read != 2 {
                fails.push(format!("{tag}: run 2 {:?} {:?}", r.status, r.summary));
            }
            if let Err(e) = owned_check(&r, &out) {
                fails.push(format!("{tag}: run 2: {e}"));
            }
            fails.extend(next_run_equals_fresh(&src, &out, workers, &tag));
        }
    }
    assert_no_failures(fails);
}

/// J1, for good: as above, run 2 reads neither w nor the inner mail. In run 3 the inner mail
/// is gone from Lists.mbox and w is read in full (it keeps or drops the forward). The document
/// the not-read line handed on must not outlive its sources: run 3 names every file and equals
/// a fresh run, a stable run reads nothing, and with all sources gone nothing is left.
#[test]
fn a_document_left_by_a_not_read_forwarder_does_not_outlive_its_sources() {
    let mut fails = Vec::new();
    for keep3 in [false, true] {
        for (workers, swap) in [(1, false), (4, true)] {
            let tag = format!("keep3 {keep3} w{workers} swap {swap}");
            let dir = tempfile::tempdir().unwrap();
            let (src, out) = (dir.path().join("src"), dir.path().join("out"));
            sw_put(
                &src,
                swap,
                "Lists.mbox",
                mbox_of(&[&wrap_mail()]).as_bytes(),
            );
            convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
            let inner = inner_mail();
            let w = fw_mail("wrap@example.org", "wb", "Wrap changed.", &[], &[]);
            sw_put(&src, swap, "Lists.mbox", mbox_of(&[&w, &inner]).as_bytes());
            let r = run_with_lists_touched_at(&src, &out, swap, workers, 1_000_000_000);
            if let Err(e) = owned_check(&r, &out) {
                fails.push(format!("{tag}: run 2: {e}"));
            }
            let fw: Vec<&str> = if keep3 { vec![inner.as_str()] } else { vec![] };
            let w3 = fw_mail("wrap@example.org", "wb", "Wrap again.", &[], &fw);
            sw_put(&src, swap, "Lists.mbox", mbox_of(&[&w3]).as_bytes());
            let r = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
            if r.status != RunStatus::Done {
                fails.push(format!("{tag}: run 3 {:?}", r.status));
            }
            if let Err(e) = owned_check(&r, &out) {
                fails.push(format!("{tag}: run 3: {e}"));
            }
            let d = tree_diff(&shared_tree(&out), &fresh_tree(&src));
            if !d.is_empty() {
                fails.push(format!("{tag}: run 3 differs from fresh:\n{}", short(&d)));
            }
            fails.extend(stable_run(&src, &out, &r.run_dir, workers, &tag));
            fails.extend(all_gone(&src, &out, workers, &tag));
        }
    }
    assert_no_failures(fails);
}

// ------------------------------------------------- labels, Takeout and the store as one source

/// The tags of `doc`, as written in its `tags:` line, without quotes.
fn tag_list(doc: &str) -> Vec<String> {
    tags_of(doc)
        .trim_start_matches("tags:")
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split(',')
        .map(|t| t.trim().trim_matches('"').to_string())
        .filter(|t| !t.is_empty())
        .collect()
}

/// The `label-` tags of `doc`.
fn label_tags(doc: &str) -> Vec<String> {
    tag_list(doc)
        .into_iter()
        .filter(|t| t.starts_with("label-"))
        .collect()
}

/// The path of a Google Takeout mbox below a run root.
const TAKEOUT: &str = "Takeout/Mail/All mail Including Spam and Trash.mbox";

/// Plan's call 4: the user's labels and the system labels that file a mail become `label-`
/// tags; labels that change after the read (`Opened`, `Important`) and Gmail's own guesses
/// (`Category ...`) give none. A user label that only starts with a skipped name is the
/// user's (both ways of the whole-name match).
#[test]
fn takeout_labels_become_label_tags() {
    let labelled = msg(
        "labelled@example.org",
        "anne@example.org",
        "Tue, 2 Jan 2024 08:00:00 +0000",
        "X-Gmail-Labels: Inbox,Work/2020,Opened,Category Updates,Important\r\n",
        "Filed.",
    );
    let near = msg(
        "near@example.org",
        "anne@example.org",
        "Tue, 2 Jan 2024 08:00:00 +0000",
        "X-Gmail-Labels: \"Important stuff\",Opened stuff,IMAP_Junk\r\n",
        "Near misses.",
    );
    for workers in [1, 4] {
        let dir = tempfile::tempdir().unwrap();
        let (src, out) = (dir.path().join("src"), dir.path().join("out"));
        put(&src, TAKEOUT, mbox_of(&[&labelled, &near]).as_bytes());
        let r = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
        assert_eq!(r.summary.read, 2, "{r:?}");
        let doc = doc_of(&out, &key_of(&labelled));
        assert_eq!(
            label_tags(&doc),
            ["label-inbox", "label-work-2020"],
            "{doc}"
        );
        let doc = doc_of(&out, &key_of(&near));
        assert_eq!(
            label_tags(&doc),
            ["label-important-stuff", "label-opened-stuff"],
            "{doc}"
        );
        one_owner(&r, &out);
    }
}

/// Plan's call 4: the Gmail `Sent` label gives the copy the Sent role: `label-sent`, a line
/// in Sent, and its From address is the account's, so another mail from it is not
/// `received`. A user label `Sent, old` is no Sent label.
#[test]
fn takeout_sent_label_marks_sent() {
    let sent = msg(
        "sent@example.org",
        "me@example.org",
        "",
        "X-Gmail-Labels: Sent,Work\r\n",
        "Sent by me.",
    );
    let note = msg(
        "note@example.org",
        "Me@Example.org",
        "Tue, 2 Jan 2024 08:00:00 +0000",
        "X-Gmail-Labels: Inbox\r\n",
        "A note to myself.",
    );
    let other = msg(
        "other@example.org",
        "anne@example.org",
        "Tue, 2 Jan 2024 08:00:00 +0000",
        "X-Gmail-Labels: Inbox,\"Sent, old\"\r\n",
        "From Anne.",
    );
    for workers in [1, 4] {
        let dir = tempfile::tempdir().unwrap();
        let (src, out) = (dir.path().join("src"), dir.path().join("out"));
        put(&src, TAKEOUT, mbox_of(&[&sent, &note, &other]).as_bytes());
        let r = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
        assert_eq!(r.summary.read, 3, "{r:?}");
        let doc = doc_of(&out, &key_of(&sent));
        let tags = tag_list(&doc);
        assert!(tags.contains(&"sent".to_string()), "{doc}");
        assert_eq!(label_tags(&doc), ["label-sent", "label-work"], "{doc}");
        let in_sent = |key: &str| {
            mail_lines(&r.run_dir)
                .into_iter()
                .find(|(_, e)| e.mail.as_ref().is_some_and(|m| m.key == key))
                .map(|(_, e)| e.mail.unwrap().in_sent)
        };
        assert_eq!(in_sent(&key_of(&sent)), Some(true));
        assert_eq!(in_sent(&key_of(&note)), Some(false));
        assert_eq!(in_sent(&key_of(&other)), Some(false));
        let doc = doc_of(&out, &key_of(&note));
        let tags = tag_list(&doc);
        assert!(!tags.contains(&"received".to_string()), "{doc}");
        assert!(!tags.contains(&"sent".to_string()), "{doc}");
        let doc = doc_of(&out, &key_of(&other));
        let tags = tag_list(&doc);
        assert!(tags.contains(&"received".to_string()), "{doc}");
        assert_eq!(label_tags(&doc), ["label-inbox", "label-sent-old"], "{doc}");
        one_owner(&r, &out);
    }
}

/// An Apple Mail store: the folder tag is the mailbox path below the account
/// (`Archive/2019`); neither the account's UUID folder nor the UUID folder of the mailbox's
/// storage ever appears in a tag.
#[test]
fn apple_store_folder_tags_skip_the_account() {
    let account = "0A1B2C3D-0000-4000-8000-00000000000C";
    let storage = "7E6F5D4C-0000-4000-8000-00000000000D";
    let m = msg(
        "archived@example.org",
        "anne@example.org",
        "Tue, 2 Jan 2024 08:00:00 +0000",
        "",
        "Old news.",
    );
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let base = format!("V10/{account}/Archive.mbox");
    put(&src, &format!("{base}/Info.plist"), plist());
    put(&src, &format!("{base}/2019.mbox/Info.plist"), plist());
    put(
        &src,
        &format!("{base}/2019.mbox/{storage}/Data/Messages/1.emlx"),
        &emlx(&m),
    );
    let r = convert(&mail_pipeline(), &opts(&src, &out, 2)).unwrap();
    assert_eq!(r.summary.read, 1, "{r:?}");
    let doc = doc_of(&out, &key_of(&m));
    let tags = tag_list(&doc);
    let folders: Vec<&String> = tags.iter().filter(|t| t.starts_with("folder-")).collect();
    assert_eq!(folders, ["folder-archive-2019"], "{doc}");
    for uuid in [account, storage] {
        let part = uuid.split('-').next().unwrap().to_lowercase();
        assert!(
            tags.iter().all(|t| !t.contains(&part)),
            "{uuid} in a tag: {doc}"
        );
    }
    one_owner(&r, &out);
}

/// Spec: a store is one source, so a reply in Sent and its original in the Inbox meet in one
/// run: the reply's line and document name the original's key, and both documents exist.
#[test]
fn reply_in_sent_meets_its_original_in_inbox() {
    let account = "0A1B2C3D-0000-4000-8000-00000000000E";
    let original = msg(
        "question@example.org",
        "anne@example.org",
        "Tue, 2 Jan 2024 08:00:00 +0000",
        "",
        "A question.",
    );
    let reply = msg(
        "answer@example.org",
        "me@example.org",
        "",
        "In-Reply-To: <question@example.org>\r\nReferences: <question@example.org>\r\n",
        "An answer.",
    );
    for workers in [1, 4] {
        let dir = tempfile::tempdir().unwrap();
        let (src, out) = (dir.path().join("src"), dir.path().join("out"));
        for (mailbox, m) in [("INBOX", &original), ("Sent Messages", &reply)] {
            let base = format!("V10/{account}/{mailbox}.mbox");
            put(&src, &format!("{base}/Info.plist"), plist());
            put(&src, &format!("{base}/Messages/1.emlx"), &emlx(m));
        }
        let r = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
        assert_eq!(r.summary.read, 2, "{r:?}");
        let (orig_key, reply_key) = (key_of(&original), key_of(&reply));
        let orig_doc = doc_of(&out, &orig_key);
        let reply_doc = doc_of(&out, &reply_key);
        assert!(
            reply_doc.contains(&format!("- replies_to [[mail/{orig_key}]]")),
            "{reply_doc}"
        );
        let line = mail_lines(&r.run_dir)
            .into_iter()
            .find_map(|(_, e)| e.mail.filter(|m| m.key == reply_key))
            .unwrap();
        assert_eq!(line.replies_to.as_deref(), Some(orig_key.as_str()));
        assert!(line.in_sent);
        let tags = tag_list(&reply_doc);
        assert!(tags.contains(&"sent".to_string()), "{reply_doc}");
        assert!(tags.contains(&"folder-sent-messages".to_string()));
        let tags = tag_list(&orig_doc);
        assert!(tags.contains(&"received".to_string()), "{orig_doc}");
        assert!(tags.contains(&"folder-inbox".to_string()));
        one_owner(&r, &out);
    }
}

/// One mail in two Takeout mboxes: `A.mbox` holds the copy that is read (delivered first),
/// `B.mbox` a later copy with other labels.
fn labelled_copies(a_labels: &str, b_labels: &str) -> (String, String) {
    let copy = |received: &str, labels: &str| {
        msg(
            "copied@example.org",
            "anne@example.org",
            received,
            &format!("X-Gmail-Labels: {labels}\r\n"),
            "The plan.",
        )
    };
    (
        copy("Tue, 2 Jan 2024 08:00:00 +0000", a_labels),
        copy("Tue, 2 Jan 2024 09:00:00 +0000", b_labels),
    )
}

/// Another labelled mail of a Takeout mbox, so each file holds two labelled messages (a
/// Takeout export by support, see `takeout_needs_support_in_the_file`).
fn takeout_filler(n: &str) -> String {
    msg(
        &format!("filler-{n}@example.org"),
        "carl@example.org",
        "Tue, 2 Jan 2024 07:00:00 +0000",
        "X-Gmail-Labels: Inbox\r\n",
        "Filler.",
    )
}

fn put_labelled(src: &Path, swap: bool, a_labels: &str, b_labels: &str) {
    let (a, b) = labelled_copies(a_labels, b_labels);
    let (fa, fb) = (takeout_filler("a"), takeout_filler("b"));
    sw_put(src, swap, "a/A.mbox", mbox_of(&[&a, &fa]).as_bytes());
    sw_put(src, swap, "b/B.mbox", mbox_of(&[&b, &fb]).as_bytes());
}

/// The labels of every copy reach the one document, and a label change of a copy that is not
/// read (a new label, the Sent label coming and going) or of the read copy gives what a fresh
/// run gives, at 1 and 4 workers and in both name orders.
#[test]
fn a_label_change_of_a_copy_gives_the_fresh_document() {
    let (a, _) = labelled_copies("Inbox", "Work");
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    put_labelled(&src, false, "Inbox", "Work");
    convert(&mail_pipeline(), &opts(&src, &out, 1)).unwrap();
    let doc = doc_of(&out, &key_of(&a));
    assert_eq!(label_tags(&doc), ["label-inbox", "label-work"], "{doc}");
    let steps: Vec<Step> = vec![
        Box::new(|src, swap| put_labelled(src, swap, "Inbox", "Work,Sent")),
        Box::new(|src, swap| put_labelled(src, swap, "Inbox", "Work,Projects")),
        Box::new(|src, swap| put_labelled(src, swap, "Inbox,Later", "Work,Projects")),
        Box::new(|src, swap| put_labelled(src, swap, "Inbox", "Work")),
    ];
    rerun_case(
        &|src, swap| put_labelled(src, swap, "Inbox", "Work"),
        &steps,
    );
}

/// Spec line 108: labels come from a Takeout mbox only. A loose `.eml` and a loose
/// one-message file with a `From ` line carry `X-Gmail-Labels: Sent,Work`, a header any sender
/// can write: no label tag, no Sent role, no account address. The Maildir note from the same
/// address stays `received`, also when it changes while the loose lines stand.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn a_loose_file_takes_no_labels() {
    let sent = |id: &str| {
        msg(
            id,
            "me@example.org",
            "",
            "X-Gmail-Labels: Sent,Work\r\n",
            "Sent by me.",
        )
    };
    let note = |body: &str| {
        msg(
            "note@example.org",
            "me@example.org",
            "Tue, 2 Jan 2024 08:00:00 +0000",
            "",
            body,
        )
    };
    let setup = move |src: &Path, swap: bool| {
        maildir(src, &swapped(swap, "inbox"));
        sw_put(src, swap, "inbox/cur/1.host:2,S", note("First.").as_bytes());
        sw_put(
            src,
            swap,
            "loose/sent.eml",
            sent("one@example.org").as_bytes(),
        );
        let two = sent("two@example.org");
        sw_put(
            src,
            swap,
            "loose/from-line.eml",
            mbox_of(&[&two]).as_bytes(),
        );
    };
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    setup(&src, false);
    let r = convert(&mail_pipeline(), &opts(&src, &out, 1)).unwrap();
    assert_eq!(r.summary.read, 3, "{r:?}");
    let doc = doc_of(&out, &key_of(&note("First.")));
    assert!(tag_list(&doc).contains(&"received".to_string()), "{doc}");
    for id in ["one@example.org", "two@example.org"] {
        let doc = doc_of(&out, &key_of(&sent(id)));
        assert!(label_tags(&doc).is_empty(), "{doc}");
        assert!(!tag_list(&doc).contains(&"sent".to_string()), "{doc}");
    }
    for (_, e) in mail_lines(&r.run_dir) {
        assert!(!e.mail.as_ref().unwrap().in_sent, "{e:?}");
    }
    let steps: Vec<Step> = vec![Box::new(move |src, swap| {
        sw_put(
            src,
            swap,
            "inbox/cur/1.host:2,S",
            note("Second.").as_bytes(),
        )
    })];
    rerun_case(&setup, &steps);
}

/// The two mails of the planted-label cases: both from one sender, the first with a planted
/// `X-Gmail-Labels: Sent,Trusted`.
fn planted_pair() -> (String, String) {
    let planted = msg(
        "planted@example.org",
        "evil@example.net",
        "Tue, 2 Jan 2024 08:00:00 +0000",
        "X-Gmail-Labels: Sent,Trusted\r\n",
        "Hi.",
    );
    let plain = msg(
        "plain@example.org",
        "evil@example.net",
        "Tue, 2 Jan 2024 08:00:00 +0000",
        "",
        "Hi again.",
    );
    (planted, plain)
}

/// In a mailbox of a known layout the planted label is ignored: no label tag, the planted
/// mail is not `sent` and not in Sent, and its sender is no account address (the other mail
/// stays `received`).
fn planted_is_ignored(r: &RunReport, out: &Path, planted: &str, plain: &str) {
    let doc = doc_of(out, &key_of(planted));
    assert!(label_tags(&doc).is_empty(), "{doc}");
    assert!(!tag_list(&doc).contains(&"sent".to_string()), "{doc}");
    assert!(tag_list(&doc).contains(&"received".to_string()), "{doc}");
    let doc = doc_of(out, &key_of(plain));
    assert!(tag_list(&doc).contains(&"received".to_string()), "{doc}");
    for (_, e) in mail_lines(&r.run_dir) {
        assert!(!e.mail.as_ref().unwrap().in_sent, "{e:?}");
    }
}

/// Review I-1: a sender-planted `X-Gmail-Labels: Sent` in a Maildir INBOX.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn a_planted_sent_label_in_a_maildir_inbox_is_ignored() {
    let (planted, plain) = planted_pair();
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    maildir(&src, "INBOX");
    put(&src, "INBOX/cur/1.host:2,S", planted.as_bytes());
    put(&src, "INBOX/cur/2.host:2,S", plain.as_bytes());
    let r = convert(&mail_pipeline(), &opts(&src, &out, 1)).unwrap();
    assert_eq!(r.summary.read, 2, "{r:?}");
    planted_is_ignored(&r, &out, &planted, &plain);
}

/// Review I-1: the same in an Apple Mail INBOX.
#[test]
fn a_planted_sent_label_in_an_apple_inbox_is_ignored() {
    let (planted, plain) = planted_pair();
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let base = "V10/0A1B2C3D-0000-4000-8000-00000000000F/INBOX.mbox";
    put(&src, &format!("{base}/Info.plist"), plist());
    put(&src, &format!("{base}/Messages/1.emlx"), &emlx(&planted));
    put(&src, &format!("{base}/Messages/2.emlx"), &emlx(&plain));
    let r = convert(&mail_pipeline(), &opts(&src, &out, 1)).unwrap();
    assert_eq!(r.summary.read, 2, "{r:?}");
    planted_is_ignored(&r, &out, &planted, &plain);
}

/// Review I-1: the same in the Inbox mbox of a Thunderbird profile, a known layout whose mbox
/// files are no Takeout export.
#[test]
fn a_planted_sent_label_in_a_thunderbird_inbox_is_ignored() {
    let (planted, plain) = planted_pair();
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    put(
        &src,
        "Mail/Local Folders/Inbox",
        mbox_of(&[&planted, &plain]).as_bytes(),
    );
    put(&src, "Mail/Local Folders/Inbox.msf", b"placeholder\n");
    let r = convert(&mail_pipeline(), &opts(&src, &out, 1)).unwrap();
    assert_eq!(r.summary.read, 2, "{r:?}");
    planted_is_ignored(&r, &out, &planted, &plain);
}

/// Review M-1: a standing loose one-message file with a `From ` line and a planted
/// `X-Gmail-Labels: Sent,Work` is a copy of a Maildir mail. When the Maildir copy changes, the
/// group is chosen again and the loose copy's header block is read again from its line
/// (`loose_item_of`): it still gives no label and no Sent role, as in a fresh run.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn a_standing_loose_from_line_copy_takes_no_labels_when_read_again() {
    let copy = |received: &str, extra: &str, body: &str| {
        msg(
            "shared@example.org",
            "me@example.org",
            received,
            extra,
            body,
        )
    };
    let loose = copy(
        "Tue, 2 Jan 2024 09:00:00 +0000",
        "X-Gmail-Labels: Sent,Work\r\n",
        "The plan.",
    );
    let put_box = move |src: &Path, swap: bool, name: &str, body: &str| {
        let m = copy("Tue, 2 Jan 2024 08:00:00 +0000", "", body);
        sw_put(src, swap, &format!("inbox/cur/{name}:2,S"), m.as_bytes());
    };
    let loose_file = mbox_of(&[&loose]);
    let setup = move |src: &Path, swap: bool| {
        maildir(src, &swapped(swap, "inbox"));
        put_box(src, swap, "1.host", "The plan.");
        sw_put(src, swap, "loose/from-line.eml", loose_file.as_bytes());
    };
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    setup(&src, false);
    let o = opts(&src, &out, 1);
    convert(&mail_pipeline(), &o).unwrap();
    std::fs::remove_file(src.join("inbox/cur/1.host:2,S")).unwrap();
    put_box(&src, false, "2.host", "The plan, changed.");
    let (r, split) = counted(mbox_bytes_split, || convert(&mail_pipeline(), &o).unwrap());
    assert_eq!(r.summary.read, 1, "{r:?}");
    // The loose copy was split again from its file (its line alone gives no labels).
    assert!(split.is_none_or(|n| n > 0), "{split:?}");
    let doc = doc_of(&out, &key_of(&loose));
    assert!(label_tags(&doc).is_empty(), "{doc}");
    assert!(!tag_list(&doc).contains(&"sent".to_string()), "{doc}");
    for (_, e) in mail_lines(&r.run_dir) {
        assert!(!e.mail.as_ref().unwrap().in_sent, "{e:?}");
    }
    let steps: Vec<Step> = vec![Box::new(move |src, swap| {
        std::fs::remove_file(src.join(swapped(swap, "inbox/cur/1.host:2,S"))).unwrap();
        put_box(src, swap, "2.host", "The plan, changed.");
    })];
    rerun_case(&setup, &steps);
}

/// Ruling on fix round 1: an mbox is a Takeout export only by support in the file: at least
/// two messages, and every one carries `X-Gmail-Labels`. A plain mbox with one planted
/// `Sent,Trusted` among mail without the field gives no label, no Sent role and no account
/// address; a file of one labelled message gives none either.
#[test]
fn takeout_needs_support_in_the_file() {
    let (planted, plain) = planted_pair();
    let lone = msg(
        "lone@example.org",
        "me@example.org",
        "",
        "X-Gmail-Labels: Sent,Work\r\n",
        "Alone.",
    );
    for workers in [1, 4] {
        let dir = tempfile::tempdir().unwrap();
        let (src, out) = (dir.path().join("src"), dir.path().join("out"));
        put(
            &src,
            "mail/plain.mbox",
            mbox_of(&[&planted, &plain]).as_bytes(),
        );
        put(&src, "Takeout/One.mbox", mbox_of(&[&lone]).as_bytes());
        let r = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
        assert_eq!(r.summary.read, 3, "{r:?}");
        planted_is_ignored(&r, &out, &planted, &plain);
        let doc = doc_of(&out, &key_of(&lone));
        assert!(label_tags(&doc).is_empty(), "{doc}");
        assert!(!tag_list(&doc).contains(&"sent".to_string()), "{doc}");
        one_owner(&r, &out);
    }
}

/// A Takeout mbox of a Sent mail from me and an Inbox mail from Anne, with `extra` messages
/// after them. (No mail of another mailbox: the account's addresses do not read old mails
/// again, plan's call on account addresses, so such a mail would differ from a fresh run by
/// design.)
fn takeout_file(src: &Path, swap: bool, extra: Option<&str>) {
    let sent = msg(
        "t-sent@example.org",
        "me@example.org",
        "",
        "X-Gmail-Labels: Sent,Work\r\n",
        "Sent by me.",
    );
    let inbox = msg(
        "t-inbox@example.org",
        "anne@example.org",
        "Tue, 2 Jan 2024 08:00:00 +0000",
        "X-Gmail-Labels: Inbox\r\n",
        "From Anne.",
    );
    let mut all: Vec<&str> = vec![&sent, &inbox];
    if let Some(x) = extra {
        all.push(x);
    }
    sw_put(src, swap, "takeout/All.mbox", mbox_of(&all).as_bytes());
}

/// A message without the field appended to a Takeout mbox turns its labels off for every
/// message of the file (the Sent role and the account address too); taking it out turns
/// them on again. Each run equals a fresh run, at 1 and 4 workers, in both name orders.
#[test]
fn a_message_without_labels_turns_the_files_labels_off() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    takeout_file(&src, false, None);
    let r = convert(&mail_pipeline(), &opts(&src, &out, 1)).unwrap();
    assert_eq!(r.summary.read, 2, "{r:?}");
    let sent_key = key_of(&msg(
        "t-sent@example.org",
        "me@example.org",
        "",
        "X-Gmail-Labels: Sent,Work\r\n",
        "Sent by me.",
    ));
    let doc = doc_of(&out, &sent_key);
    assert_eq!(label_tags(&doc), ["label-sent", "label-work"], "{doc}");
    let extra = msg(
        "t-extra@example.org",
        "bert@example.org",
        "Tue, 2 Jan 2024 09:00:00 +0000",
        "",
        "No labels here.",
    );
    takeout_file(&src, false, Some(&extra));
    let r = convert(&mail_pipeline(), &opts(&src, &out, 1)).unwrap();
    let doc = doc_of(&out, &sent_key);
    assert!(label_tags(&doc).is_empty(), "{doc}");
    assert!(!tag_list(&doc).contains(&"sent".to_string()), "{doc}");
    for (_, e) in mail_lines(&r.run_dir) {
        assert!(!e.mail.as_ref().unwrap().in_sent, "{e:?}");
    }
    let extra2 = extra.clone();
    let steps: Vec<Step> = vec![
        Box::new(move |src, swap| takeout_file(src, swap, Some(&extra2))),
        Box::new(|src, swap| takeout_file(src, swap, None)),
    ];
    rerun_case(&|src, swap| takeout_file(src, swap, None), &steps);
}

/// Re-review N1: a Thunderbird Inbox where every message carries the field is still no Takeout
/// export (the account rule, not the support, keeps the labels out). No note either: a
/// Thunderbird mbox never has Gmail's filing.
#[test]
fn thunderbird_all_labelled_is_no_takeout() {
    let (planted, _) = planted_pair();
    let plain = msg(
        "plain@example.org",
        "evil@example.net",
        "Tue, 2 Jan 2024 08:00:00 +0000",
        "X-Gmail-Labels: Inbox\r\n",
        "Hi again.",
    );
    for workers in [1, 4] {
        let dir = tempfile::tempdir().unwrap();
        let (src, out) = (dir.path().join("src"), dir.path().join("out"));
        put(
            &src,
            "Mail/Local Folders/Inbox",
            mbox_of(&[&planted, &plain]).as_bytes(),
        );
        put(&src, "Mail/Local Folders/Inbox.msf", b"placeholder\n");
        let r = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
        assert_eq!(r.summary.read, 2, "{r:?}");
        planted_is_ignored(&r, &out, &planted, &plain);
        let doc = doc_of(&out, &key_of(&plain));
        assert!(label_tags(&doc).is_empty(), "{doc}");
        assert!(!doc.contains(mailstore::LABELS_UNKNOWN), "{doc}");
    }
}

/// Re-review N2: a walk cut by the entry limit sees part of the file: no support, even when
/// every walked message is labelled. The documents say why their labels are not used.
#[test]
fn a_cut_walk_has_no_support_and_says_so() {
    let sent = msg(
        "c-sent@example.org",
        "me@example.org",
        "",
        "X-Gmail-Labels: Sent,Work\r\n",
        "Sent by me.",
    );
    let inbox = msg(
        "c-inbox@example.org",
        "anne@example.org",
        "Tue, 2 Jan 2024 08:00:00 +0000",
        "X-Gmail-Labels: Inbox\r\n",
        "From Anne.",
    );
    let bare = msg(
        "c-bare@example.org",
        "bert@example.org",
        "Tue, 2 Jan 2024 08:00:00 +0000",
        "",
        "Bare.",
    );
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    // At the run root: under `Takeout/Mail/` the folder levels reach the limit first.
    put(
        &src,
        "All.mbox",
        mbox_of(&[&sent, &inbox, &bare]).as_bytes(),
    );
    convert(&pipeline_with_entries(2), &opts(&src, &out, 1)).unwrap();
    let d = doc_of(&out, &key_of(&sent));
    assert!(label_tags(&d).is_empty(), "{d}");
    assert!(!tag_list(&d).contains(&"sent".to_string()), "{d}");
    assert!(d.contains(mailstore::LABELS_UNKNOWN), "{d}");
    // The whole file walked: the unlabelled message takes the support away plainly, no note.
    let out = dir.path().join("whole");
    convert(&mail_pipeline(), &opts(&src, &out, 1)).unwrap();
    let d = doc_of(&out, &key_of(&sent));
    assert!(label_tags(&d).is_empty(), "{d}");
    assert!(!d.contains(mailstore::LABELS_UNKNOWN), "{d}");
}

/// A message the walk cannot read takes the support away from its labelled file: the others
/// say why, and a re-run where the file is whole and labelled reads them again with their
/// labels (the note is part of the stamp), as a fresh run does.
#[test]
fn an_unread_message_takes_the_labels_with_a_note_and_a_rerun_follows() {
    let m = |id: &str, extra: &str| {
        msg(
            id,
            "anne@example.org",
            "Tue, 2 Jan 2024 08:00:00 +0000",
            extra,
            "Body.",
        )
    };
    let a = m("u-a@example.org", "X-Gmail-Labels: Inbox\r\n");
    let b = m("u-b@example.org", "X-Gmail-Labels: Work\r\n");
    let mut big = m("u-big@example.org", "X-Gmail-Labels: Inbox\r\n");
    big.push_str(&"x".repeat(5_000));
    big.push_str("\r\n");
    let small = m("u-big@example.org", "X-Gmail-Labels: Inbox\r\n");
    let p = pipeline_with_file_bytes(2_000);
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    put(&src, TAKEOUT, mbox_of(&[&a, &b, &big]).as_bytes());
    convert(&p, &opts(&src, &out, 1)).unwrap();
    let d = doc_of(&out, &key_of(&b));
    assert!(label_tags(&d).is_empty(), "{d}");
    assert!(d.contains(mailstore::LABELS_UNKNOWN), "{d}");
    // The large message is now small: the file is whole and labelled.
    put(&src, TAKEOUT, mbox_of(&[&a, &b, &small]).as_bytes());
    convert(&p, &opts(&src, &out, 1)).unwrap();
    let again = doc_of(&out, &key_of(&b));
    assert_eq!(label_tags(&again), ["label-work"], "{again}");
    assert!(!again.contains(mailstore::LABELS_UNKNOWN), "{again}");
    let fresh = dir.path().join("fresh");
    convert(&p, &opts(&src, &fresh, 4)).unwrap();
    assert_eq!(doc_of(&fresh, &key_of(&b)), again);
}

fn pipeline_with_file_bytes(max: u64) -> Pipeline {
    let mut registry = Registry::new();
    registry.register(Box::new(rezzer_read_text::TextReader));
    registry.register(Box::new(rezzer_read_mail::MailReader));
    let mut config = Config {
        cache: false,
        ..Config::default()
    };
    config.limits.max_file_bytes = max;
    Pipeline::new(config, registry)
}

// Final wave B: an archive that holds mail is carried whole while it is unchanged.

/// An outer archive with a mail, a text file and an inner archive with another mail.
fn archive_with_mail(inner_holder: &str) -> Vec<u8> {
    let (inbox, _, _) = review_copies("zipped@example.org");
    let inner = zip_stored(&[("in.eml", inner_holder.as_bytes())]);
    zip_stored(&[
        ("m.eml", inbox.as_bytes()),
        ("t.txt", b"text\n"),
        ("inner.zip", &inner),
    ])
}

/// An unchanged archive that holds mail, also in an archive nested in it, is carried whole:
/// the next run lists none of its members and unpacks none (also not the nested archive), and
/// the output equals a fresh run's.
#[test]
fn an_unchanged_archive_with_mail_is_carried_whole() {
    use std::sync::Mutex;
    let mut fails = Vec::new();
    for (workers, swap) in [(1, false), (4, true), (1, true), (4, false)] {
        let tag = format!("w{workers} swap {swap}");
        let dir = tempfile::tempdir().unwrap();
        let (src, out) = (dir.path().join("src"), dir.path().join("out"));
        sw_put(&src, swap, "Arch.zip", &archive_with_mail(&inner_mail()));
        sw_put(
            &src,
            swap,
            "Box/a.eml",
            mail_ab("a@example.org", "a.txt").as_bytes(),
        );
        convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
        // Something else changes, so the run is no run with nothing to do.
        sw_put(&src, swap, "Box/note.txt", b"a note\n");
        let mut o = opts(&src, &out, workers);
        let events: Arc<Mutex<Vec<String>>> = Arc::default();
        {
            let events = events.clone();
            o.hooks.events = Some(Arc::new(move |w: &str| {
                // A member of an archive (the folder walk classifies the archive file itself).
                if w.starts_with("classify ") && w.contains(".zip/") {
                    events.lock().unwrap().push(w.to_string());
                }
            }));
        }
        let (r, unpacked) = counted(members_unpacked, || convert(&mail_pipeline(), &o).unwrap());
        let classified = events.lock().unwrap().clone();
        if r.summary.read != 1 || unpacked.unwrap_or(0) != 0 || !classified.is_empty() {
            fails.push(format!(
                "{tag}: read {} unpacked {unpacked:?} classified {classified:?}",
                r.summary.read
            ));
        }
        if let Err(e) = owned_check(&r, &out) {
            fails.push(format!("{tag}: {e}"));
        }
        let d = tree_diff(&shared_tree(&out), &fresh_tree(&src));
        if !d.is_empty() {
            fails.push(format!("{tag}: differs from fresh:\n{}", short(&d)));
        }
        fails.extend(stable_run(&src, &out, &r.run_dir, workers, &tag));
        fails.extend(all_gone(&src, &out, workers, &tag));
    }
    assert_no_failures(fails);
}

/// A copy of a mail in a carried archive comes and goes outside it: the copy choice walks the
/// archive after all, and each run equals a fresh run.
#[test]
fn a_copy_next_to_a_carried_archive_comes_and_goes() {
    let (inbox, sent, list) = review_copies("zipped@example.org");
    let _ = inbox;
    rerun_case(
        &Box::new(|src: &Path, swap: bool| {
            sw_put(src, swap, "Arch.zip", &archive_with_mail(&inner_mail()));
        }),
        &[
            // A later copy: the archive's copy stays the one read.
            Box::new(move |src: &Path, swap: bool| {
                sw_put(src, swap, "Lists/l.eml", list.as_bytes());
            }),
            // The sent copy: it is read in the archive copy's place.
            Box::new(move |src: &Path, swap: bool| {
                sw_put(src, swap, "Sent/s.eml", sent.as_bytes());
            }),
            Box::new(|src: &Path, swap: bool| {
                sw_rm(src, swap, "Sent/s.eml");
                sw_rm(src, swap, "Lists/l.eml");
            }),
        ],
    );
}

/// A copy of the mail of the nested archive comes and goes outside it.
#[test]
fn a_copy_of_a_nested_archive_mail_comes_and_goes() {
    rerun_case(
        &Box::new(|src: &Path, swap: bool| {
            sw_put(src, swap, "Arch.zip", &archive_with_mail(&inner_mail()));
        }),
        &[
            Box::new(|src: &Path, swap: bool| {
                sw_put(src, swap, "Box/in.eml", inner_mail().as_bytes());
            }),
            Box::new(|src: &Path, swap: bool| sw_rm(src, swap, "Box/in.eml")),
        ],
    );
}

/// a.eml drops the attachment; the other holder sits in an archive carried whole.
#[test]
fn a_dropped_name_with_the_holder_in_a_carried_archive() {
    rerun_case(
        &Box::new(|src: &Path, swap: bool| {
            sw_put(
                src,
                swap,
                "Box/a.eml",
                mail_ab("a@example.org", "a.txt").as_bytes(),
            );
            let b = mail_ab("b@example.org", "b.txt");
            sw_put(
                src,
                swap,
                "Arch.zip",
                &zip_stored(&[("b.eml", b.as_bytes())]),
            );
        }),
        &[Box::new(a_drops_its_attachment)],
    );
}

/// The same with the other holder in an archive nested in the carried one.
#[test]
fn a_dropped_name_with_the_holder_in_a_nested_carried_archive() {
    rerun_case(
        &Box::new(|src: &Path, swap: bool| {
            sw_put(
                src,
                swap,
                "Box/a.eml",
                mail_ab("a@example.org", "a.txt").as_bytes(),
            );
            let b = mail_ab("b@example.org", "b.txt");
            sw_put(src, swap, "Arch.zip", &archive_with_mail(&b));
        }),
        &[
            Box::new(a_drops_its_attachment),
            Box::new(|src: &Path, swap: bool| sw_rm(src, swap, "Box/a.eml")),
        ],
    );
}

/// A forwarder in a carried archive: the forwarded mail comes as a unit of its own (the
/// forwarder is read again and drops the forward), then goes (the forward comes back).
#[test]
fn a_forward_changes_hands_with_its_forwarder_in_a_carried_archive() {
    let (inner, wrap) = forward_pair();
    rerun_case(
        &Box::new(move |src: &Path, swap: bool| {
            sw_put(
                src,
                swap,
                "Arch.zip",
                &zip_stored(&[("w.eml", wrap.as_bytes())]),
            );
        }),
        &[
            Box::new(move |src: &Path, swap: bool| {
                sw_put(src, swap, "Inbox/i.eml", inner.as_bytes());
            }),
            Box::new(|src: &Path, swap: bool| sw_rm(src, swap, "Inbox/i.eml")),
        ],
    );
}

/// Concern 4 with w1 in an archive carried whole, both byte orders.
#[test]
fn a_forward_with_other_bytes_in_a_carried_archive_keeps_the_fresh_copy() {
    for (one, two) in [
        (forward_x as fn() -> String, forward_y as fn() -> String),
        (forward_y, forward_x),
    ] {
        rerun_case(
            &Box::new(move |src: &Path, swap: bool| {
                let w1 = fw_mail("w1@example.org", "w1b", "W1.", &[], &[&one()]);
                let inner = zip_stored(&[("w1.eml", w1.as_bytes())]);
                sw_put(src, swap, "Arch.zip", &zip_stored(&[("inner.zip", &inner)]));
                let w2 = fw_mail("w2@example.org", "w2b", "W2.", &[], &[&two()]);
                sw_put(src, swap, "Box/w2.eml", w2.as_bytes());
            }),
            &[Box::new(move |src: &Path, swap: bool| {
                let w2 = fw_mail("w2@example.org", "w2b", "W2 changed.", &[], &[&two()]);
                sw_put(src, swap, "Box/w2.eml", w2.as_bytes());
            })],
        );
    }
}

/// Concern 4 at other depths: the shallow loose holder goes, the deeper one sits in an
/// archive carried whole.
#[test]
fn a_gone_shallow_forward_holder_reads_the_deeper_one_in_a_carried_archive() {
    rerun_case(
        &Box::new(|src: &Path, swap: bool| {
            let w1 = fw_mail("w1@example.org", "w1b", "W1.", &[], &[&forward_f()]);
            sw_put(src, swap, "Box/w1.eml", w1.as_bytes());
            let w2 = fw_mail("w2@example.org", "w2b", "W2.", &[], &[&forward_g()]);
            sw_put(
                src,
                swap,
                "Arch.zip",
                &zip_stored(&[("w2.eml", w2.as_bytes())]),
            );
        }),
        &[Box::new(|src: &Path, swap: bool| {
            sw_rm(src, swap, "Box/w1.eml")
        })],
    );
}

/// A stop at every event of the derived phase while the donor sits in a carried archive
/// resumes to a fresh run.
#[test]
fn a_stop_with_the_holder_in_a_carried_archive_resumes_to_a_fresh_run() {
    stop_case(
        &|src: &Path, swap: bool| {
            sw_put(
                src,
                swap,
                "Box/a.eml",
                mail_ab("a@example.org", "a.txt").as_bytes(),
            );
            let b = mail_ab("b@example.org", "b.txt");
            sw_put(src, swap, "Arch.zip", &archive_with_mail(&b));
        },
        &[Box::new(a_drops_its_attachment)],
    );
}

// Final wave B fix round 1: a fault in the run's own spill is a run fault.

/// A fault in the spill files of run 1 (their bytes changed, or they are gone) at the first
/// derived read: the part is never written as a stub, the mail's line is not committed, and
/// run 2 (without the fault) equals a fresh run, then a stable run and all gone follow. The
/// mail holds an attachment and a forward, so both kinds of part meet the fault.
#[test]
fn a_spill_fault_is_a_run_fault_and_the_next_run_equals_fresh() {
    let mut fails = Vec::new();
    for gone in [false, true] {
        for (workers, swap) in [(1, false), (4, true)] {
            let tag = format!("gone {gone} w{workers} swap {swap}");
            let dir = tempfile::tempdir().unwrap();
            let (src, out) = (dir.path().join("src"), dir.path().join("out"));
            let inner = fw_mail("spill-in@example.org", "sib", "Inner.", &[], &[]);
            let m = fw_mail(
                "spill@example.org",
                "sb",
                "Spill.",
                &[("notes.txt", "Spill notes.")],
                &[&inner],
            );
            sw_put(&src, swap, "Box/a.eml", m.as_bytes());
            let mut o = opts(&src, &out, workers);
            let spills = out.join("src/.rezzer/tmp/derived");
            let met = Arc::new(std::sync::atomic::AtomicBool::new(false));
            {
                let met = met.clone();
                o.hooks.events = Some(Arc::new(move |w: &str| {
                    if !w.starts_with("derived ") {
                        return;
                    }
                    for e in std::fs::read_dir(&spills).into_iter().flatten() {
                        let path = e.unwrap().path();
                        if gone {
                            let _ = std::fs::remove_file(&path);
                        } else {
                            std::fs::write(&path, b"Other bytes.").unwrap();
                        }
                        met.store(true, std::sync::atomic::Ordering::SeqCst);
                    }
                }));
            }
            let r = convert(&mail_pipeline(), &o).unwrap();
            if !met.load(std::sync::atomic::Ordering::SeqCst) {
                fails.push(format!("{tag}: no spill was met"));
                continue;
            }
            if r.status == RunStatus::Done {
                fails.push(format!("{tag}: run 1 ended done: {r:?}"));
            }
            let stubs: Vec<String> = files_under(&out)
                .into_iter()
                .filter(|p| p.extension().is_some_and(|x| x == "md"))
                .filter(|p| {
                    std::fs::read_to_string(p).is_ok_and(|t| t.contains("since its mail was read"))
                })
                .map(|p| p.display().to_string())
                .collect();
            if !stubs.is_empty() {
                fails.push(format!("{tag}: run 1 wrote stubs {stubs:?}"));
            }
            let r = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
            if r.status != RunStatus::Done {
                fails.push(format!("{tag}: run 2 {:?}", r.status));
            }
            if let Err(e) = owned_check(&r, &out) {
                fails.push(format!("{tag}: run 2: {e}"));
            }
            let d = tree_diff(&shared_tree(&out), &fresh_tree(&src));
            if !d.is_empty() {
                fails.push(format!("{tag}: run 2 differs from fresh:\n{}", short(&d)));
            }
            fails.extend(stable_run(&src, &out, &r.run_dir, workers, &tag));
            fails.extend(all_gone(&src, &out, workers, &tag));
        }
    }
    assert_no_failures(fails);
}

/// A mail with one attachment `name` of the type `mime` holding `bytes` (base64).
fn mail_with_binary(id: &str, name: &str, mime: &str, bytes: &[u8]) -> String {
    const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut b64 = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk.len();
        let v = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= n {
                b64.push(ABC[((v >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                b64.push('=');
            }
        }
    }
    format!(
        "From: Anne <anne@example.org>\r\nTo: bert@example.org\r\nSubject: Probe {id}\r\n\
         Date: Mon, 1 Jan 2024 10:00:00 +0200\r\nMessage-ID: <{id}>\r\nMIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"bb\"\r\n\r\n--bb\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\r\nSee the file.\r\n--bb\r\n\
         Content-Type: {mime}; name=\"{name}\"\r\n\
         Content-Disposition: attachment; filename=\"{name}\"\r\n\
         Content-Transfer-Encoding: base64\r\n\r\n{b64}\r\n--bb--\r\n"
    )
}

/// Real damage in the mail itself (an attachment that is a broken ZIP archive) still gives the
/// attachment's failed document that names the damage, and it stays: a stable run reads
/// nothing, and the output equals a fresh run. The failed document is an output of the mail's
/// line like any other part (named, on disk, nothing unnamed). (A changed spill file no longer
/// gives a failed document: it is a fault of the run, see the test above.)
#[test]
fn a_broken_attachment_in_the_mail_keeps_its_damaged_document() {
    let mut fails = Vec::new();
    for (workers, swap) in [(1, false), (4, true)] {
        let tag = format!("w{workers} swap {swap}");
        let dir = tempfile::tempdir().unwrap();
        let (src, out) = (dir.path().join("src"), dir.path().join("out"));
        let broken = b"PK\x03\x04\x14\x00\x00\x00junk junk junk";
        let m = mail_with_binary("damaged@example.org", "x.zip", "application/zip", broken);
        sw_put(&src, swap, "Box/a.eml", m.as_bytes());
        let r = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
        if r.status != RunStatus::Done {
            fails.push(format!("{tag}: run 1 {:?}", r.status));
        }
        let docs: Vec<String> = files_under(&out.join("attachment"))
            .iter()
            .map(|p| std::fs::read_to_string(p).unwrap_or_default())
            .collect();
        if docs.len() != 1 || !docs[0].contains("not a ZIP archive | damaged") {
            fails.push(format!("{tag}: attachment documents {docs:?}"));
        }
        let line = &final_lines(&r.run_dir)[&format!("src/{}", swapped(swap, "Box/a.eml"))];
        let named: BTreeSet<String> = line.outputs.iter().map(|o| o.path.clone()).collect();
        let on_disk: BTreeSet<String> = files_under(&out.join("attachment"))
            .into_iter()
            .chain(files_under(&out.join("mail")))
            .map(|p| p.strip_prefix(&out).unwrap().to_string_lossy().into_owned())
            .collect();
        if named != on_disk || !named.iter().any(|n| n.starts_with("attachment/")) {
            fails.push(format!("{tag}: named {named:?} on disk {on_disk:?}"));
        }
        if let Err(e) = owned_check(&r, &out) {
            fails.push(format!("{tag}: {e}"));
        }
        let d = tree_diff(&shared_tree(&out), &fresh_tree(&src));
        if !d.is_empty() {
            fails.push(format!("{tag}: differs from fresh:\n{}", short(&d)));
        }
        fails.extend(stable_run(&src, &out, &r.run_dir, workers, &tag));
        fails.extend(all_gone(&src, &out, workers, &tag));
    }
    assert_no_failures(fails);
}

/// Final wave B fix round 2: a spill file that grows past the file limit while its part is
/// within it is a fault of the run, as a changed spill is: run 1 does not end done and writes
/// no failed document for it, and run 2 equals a fresh run with the same limit, then a run with
/// nothing changed reads nothing.
#[test]
fn a_spill_grown_past_the_limit_is_a_run_fault() {
    const MAX: u64 = 64 << 10;
    let pipeline = || {
        let mut registry = Registry::new();
        registry.register(Box::new(rezzer_read_text::TextReader));
        registry.register(Box::new(rezzer_read_mail::MailReader));
        let mut config = Config {
            cache: false,
            ..Config::default()
        };
        config.limits.max_file_bytes = MAX;
        Pipeline::new(config, registry)
    };
    let mut fails = Vec::new();
    for (workers, swap) in [(1, false), (4, true)] {
        let tag = format!("w{workers} swap {swap}");
        let dir = tempfile::tempdir().unwrap();
        let (src, out) = (dir.path().join("src"), dir.path().join("out"));
        let inner = fw_mail("grow-in@example.org", "gib", "Inner.", &[], &[]);
        let m = fw_mail(
            "grow@example.org",
            "gb",
            "Grow.",
            &[("notes.txt", "Grow notes.")],
            &[&inner],
        );
        sw_put(&src, swap, "Box/a.eml", m.as_bytes());
        let mut o = opts(&src, &out, workers);
        let spills = out.join("src/.rezzer/tmp/derived");
        let met = Arc::new(std::sync::atomic::AtomicBool::new(false));
        {
            let met = met.clone();
            o.hooks.events = Some(Arc::new(move |w: &str| {
                if !w.starts_with("derived ") {
                    return;
                }
                for e in std::fs::read_dir(&spills).into_iter().flatten() {
                    let path = e.unwrap().path();
                    std::fs::write(&path, vec![b'x'; MAX as usize + 1]).unwrap();
                    met.store(true, std::sync::atomic::Ordering::SeqCst);
                }
            }));
        }
        let r = convert(&pipeline(), &o).unwrap();
        if !met.load(std::sync::atomic::Ordering::SeqCst) {
            fails.push(format!("{tag}: no spill was met"));
            continue;
        }
        if r.status == RunStatus::Done {
            fails.push(format!("{tag}: run 1 ended done: {:?}", r.summary));
        }
        let limit_docs: Vec<String> = files_under(&out)
            .into_iter()
            .filter(|p| p.extension().is_some_and(|x| x == "md"))
            .filter(|p| std::fs::read_to_string(p).is_ok_and(|t| t.contains("file limit")))
            .map(|p| p.display().to_string())
            .collect();
        if !limit_docs.is_empty() {
            fails.push(format!("{tag}: run 1 wrote limit documents {limit_docs:?}"));
        }
        let r = convert(&pipeline(), &opts(&src, &out, workers)).unwrap();
        if r.status != RunStatus::Done {
            fails.push(format!("{tag}: run 2 {:?}", r.status));
        }
        if let Err(e) = owned_check(&r, &out) {
            fails.push(format!("{tag}: run 2: {e}"));
        }
        let fresh = tempfile::tempdir().unwrap();
        let f = convert(&pipeline(), &opts(&src, fresh.path(), 1)).unwrap();
        if f.status != RunStatus::Done {
            fails.push(format!("{tag}: fresh {:?}", f.status));
        }
        let d = tree_diff(&shared_tree(&out), &shared_tree(fresh.path()));
        if !d.is_empty() {
            fails.push(format!("{tag}: run 2 differs from fresh:\n{}", short(&d)));
        }
        let r = convert(&pipeline(), &opts(&src, &out, workers)).unwrap();
        if r.summary.read != 0 {
            fails.push(format!("{tag}: run 3 read {:?}", r.summary));
        }
    }
    assert_no_failures(fails);
}

// Final wave C: counts of the summary and the overviews against the journal and the disk.

/// The value of the frontmatter key `key` in the run's root overview.
fn root_overview_count(r: &RunReport, key: &str) -> Option<u64> {
    overview_count(&r.run_dir.join("_overview.md"), key)
}

/// The value of the frontmatter key `key` in the overview at `path`.
fn overview_count(path: &Path, key: &str) -> Option<u64> {
    let md = std::fs::read_to_string(path).unwrap();
    let head = md.split("\n---\n").next().unwrap_or_default();
    head.lines()
        .find_map(|l| l.strip_prefix(&format!("{key}: ")))
        .map(|v| v.parse().unwrap())
}

/// The read mail lines (mail facts, no `same_as`) of the run's journal, by their key.
fn read_line_keys(r: &RunReport) -> Vec<String> {
    mail_lines(&r.run_dir)
        .into_iter()
        .filter_map(|(_, e)| e.mail.filter(|m| m.same_as.is_none()))
        .map(|m| m.key)
        .collect()
}

/// Final wave C (Task 21a re-review): a mail key has one read line per run, so the overview's
/// distinct keys and the summary's read lines agree. Copies across Maildir mailboxes, two copies
/// folded in one mbox, a Takeout duplicate next to a Gmail mailbox, a loose copy and a copy in
/// a ZIP archive; fresh, unchanged and changed runs, at 1 and 4 workers. Pins present behaviour.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn a_mail_key_has_one_read_line_per_run() {
    let (inbox, sent, list) = review_copies("one-line@example.org");
    let other = msg(
        "other@example.org",
        "bert@example.org",
        "Tue, 2 Jan 2024 10:00:00 +0000",
        "X-Gmail-Labels: Inbox\r\n",
        "Other.",
    );
    let third = msg(
        "third@example.org",
        "carl@example.org",
        "Tue, 2 Jan 2024 11:00:00 +0000",
        "",
        "Third.",
    );
    let build = |src: &Path, more: bool| {
        maildir(src, "Mail");
        maildir(src, "Mail/.Sent");
        put(src, "Mail/cur/1.host:2,S", inbox.as_bytes());
        put(src, "Mail/.Sent/cur/2.host:2,S", sent.as_bytes());
        put(
            src,
            "Folded.mbox",
            mbox_of(&[&list, &inbox, &third]).as_bytes(),
        );
        put(src, TAKEOUT, mbox_of(&[&other, &other]).as_bytes());
        put(
            src,
            "Takeout/Mail/Inbox.mbox",
            mbox_of(&[&other]).as_bytes(),
        );
        put(src, "loose/copy.eml", list.as_bytes());
        put(
            src,
            "Arch.zip",
            &zip_stored(&[("in.eml", third.as_bytes())]),
        );
        if more {
            put(src, "Mail/cur/3.host:2,S", third.as_bytes());
        }
    };
    let check = |r: &RunReport, tag: &str| {
        let keys = read_line_keys(r);
        let distinct: BTreeSet<&String> = keys.iter().collect();
        assert_eq!(distinct.len(), keys.len(), "{tag}: {keys:?}");
        assert_eq!(keys.len(), 3, "{tag}: {keys:?}");
        assert_eq!(r.summary.mails, keys.len() as u64, "{tag}: {:?}", r.summary);
        assert_eq!(
            root_overview_count(r, "mails"),
            Some(r.summary.mails),
            "{tag}"
        );
    };
    for workers in [1, 4] {
        let dir = tempfile::tempdir().unwrap();
        let (src, out) = (dir.path().join("src"), dir.path().join("out"));
        build(&src, false);
        check(
            &convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap(),
            "fresh",
        );
        let again = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
        assert_eq!(again.summary.read, 0, "{workers}: {again:?}");
        check(&again, "unchanged");
        build(&src, true);
        check(
            &convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap(),
            "changed",
        );
    }
}

/// A 1x1 GIF, a picture sent as an attachment: shown in its mail, never an attachment
/// document.
const DOT_GIF_BASE64: &str = "R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAICRAEAOw==";

/// Final wave C (ledger 388): the attachment documents on disk, the summary's attachments and
/// the root overview's attachments agree in every store: Maildir, mbox, loose `.emlx`, Apple
/// Mail, loose `.eml` and a ZIP archive, at 1 and 4 workers. The mails hold one attachment
/// under two names, a picture (no attachment document) and a forward with an attachment of its
/// own: two attachment documents.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn attachment_counts_agree_in_every_store() {
    let first = parts_mail(
        "att-1@example.org",
        "See the notes.",
        &[("notes.txt", "Shared notes.")],
        &[],
    )
    .replace(
        "--b1--\r\n",
        &format!(
            "--b1\r\nContent-Type: image/gif; name=\"dot.gif\"\r\n\
                 Content-Disposition: attachment; filename=\"dot.gif\"\r\n\
                 Content-Transfer-Encoding: base64\r\n\r\n{DOT_GIF_BASE64}\r\n--b1--\r\n"
        ),
    );
    let second = parts_mail(
        "att-2@example.org",
        "Again.",
        &[("other.txt", "Shared notes.")],
        &[],
    );
    let inner = parts_mail(
        "att-in@example.org",
        "Inner.",
        &[("inner.txt", "Inner notes.")],
        &[],
    );
    let third = parts_mail("att-3@example.org", "Forward.", &[], &[&inner]);
    let mails = [first.as_str(), second.as_str(), third.as_str()];
    type Build<'a> = Box<dyn Fn(&Path) + 'a>;
    let stores: Vec<(&str, Build<'_>)> = vec![
        (
            "maildir",
            Box::new(move |src: &Path| {
                maildir(src, "Mail");
                for (i, m) in mails.iter().enumerate() {
                    put(src, &format!("Mail/cur/{i}.host:2,S"), m.as_bytes());
                }
            }),
        ),
        (
            "mbox",
            Box::new(move |src: &Path| put(src, "Box.mbox", mbox_of(&mails).as_bytes())),
        ),
        (
            "emlx",
            Box::new(move |src: &Path| {
                for (i, m) in mails.iter().enumerate() {
                    put(src, &format!("loose/{i}.emlx"), &emlx(m));
                }
            }),
        ),
        (
            "apple",
            Box::new(move |src: &Path| {
                let base = "V10/0A1B2C3D-0000-4000-8000-00000000000F/INBOX.mbox";
                put(src, &format!("{base}/Info.plist"), plist());
                for (i, m) in mails.iter().enumerate() {
                    put(src, &format!("{base}/Messages/{i}.emlx"), &emlx(m));
                }
            }),
        ),
        (
            "eml",
            Box::new(move |src: &Path| {
                for (i, m) in mails.iter().enumerate() {
                    put(src, &format!("loose/{i}.eml"), m.as_bytes());
                }
            }),
        ),
        (
            "zip",
            Box::new(move |src: &Path| {
                let members: Vec<(String, &[u8])> = mails
                    .iter()
                    .enumerate()
                    .map(|(i, m)| (format!("{i}.eml"), m.as_bytes()))
                    .collect();
                let refs: Vec<(&str, &[u8])> =
                    members.iter().map(|(n, b)| (n.as_str(), *b)).collect();
                put(src, "Mail.zip", &zip_stored(&refs));
            }),
        ),
    ];
    let mut fails = Vec::new();
    for (name, build) in &stores {
        for workers in [1, 4] {
            let tag = format!("{name} w{workers}");
            let dir = tempfile::tempdir().unwrap();
            let (src, out) = (dir.path().join("src"), dir.path().join("out"));
            build(&src);
            let r = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
            let on_disk = std::fs::read_dir(out.join("attachment"))
                .map(|d| {
                    d.filter(|e| {
                        e.as_ref()
                            .unwrap()
                            .path()
                            .extension()
                            .is_some_and(|x| x == "md")
                    })
                    .count() as u64
                })
                .unwrap_or(0);
            let got = (
                on_disk,
                r.summary.attachments,
                root_overview_count(&r, "attachments"),
                r.summary.mails,
            );
            // The picture is a file of its mail, not an attachment document.
            let gifs = files_under(&out.join("mail"))
                .iter()
                .filter(|p| p.extension().is_some_and(|x| x == "gif"))
                .count();
            if gifs != 1 {
                fails.push(format!("{tag}: {gifs} pictures under mail/"));
            }
            // Three mails: a forwarded mail is part of its mail, not counted on its own.
            if got != (2, 2, Some(2), 3) {
                fails.push(format!("{tag}: (disk, summary, overview, mails) {got:?}"));
            }
            // Each mailbox level below the root holds all three mails: its own overview counts
            // the same attachments (review minor 2).
            let below: Vec<_> = files_under(&r.run_dir)
                .into_iter()
                .filter(|p| p.file_name().is_some_and(|n| n == "_overview.md"))
                .filter(|p| *p != r.run_dir.join("_overview.md"))
                .filter(|p| overview_count(p, "mails").is_some())
                .collect();
            if below.is_empty() {
                fails.push(format!("{tag}: no mailbox overview below the root"));
            }
            for p in below {
                let level = (
                    overview_count(&p, "attachments"),
                    overview_count(&p, "mails"),
                );
                if level != (Some(2), Some(3)) {
                    fails.push(format!(
                        "{tag}: {} (attachments, mails) {level:?}",
                        p.display()
                    ));
                }
            }
        }
    }
    assert_no_failures(fails);
}

/// Final wave C fix 1 (review I1): a copy line whose read line holds no mail document (here a
/// file Rezzer did not write is in the way at `mail/<key>.md`) gets no link into `mail/` in any
/// overview, neither relative nor wikilink: it links the not-read page that holds its read
/// line, at 1 and 4 workers.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn a_copy_of_a_mail_not_written_links_the_not_read_page() {
    let (inbox, sent, _) = review_copies("held-copy@example.org");
    let key = key_of(&inbox);
    for workers in [1, 4] {
        let dir = tempfile::tempdir().unwrap();
        let (src, out) = (dir.path().join("src"), dir.path().join("out"));
        maildir(&src, "Mail");
        maildir(&src, "Mail/.Sent");
        put(&src, "Mail/cur/1.host:2,S", inbox.as_bytes());
        put(&src, "Mail/.Sent/cur/2.host:2,S", sent.as_bytes());
        put(&out, &format!("mail/{key}.md"), b"my own notes\n");
        let r = convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
        assert_eq!(
            std::fs::read(out.join(format!("mail/{key}.md"))).unwrap(),
            b"my own notes\n"
        );
        let mut copy_links = 0;
        for f in files_under(&r.run_dir) {
            let name = f.file_name().unwrap().to_string_lossy().to_string();
            if !(name.starts_with('_') && name.ends_with(".md")) {
                continue;
            }
            let md = std::fs::read_to_string(&f).unwrap();
            let tag = format!("w{workers} {}", f.display());
            // No link into mail/ (the not-read page names the path in its reason, as text).
            assert!(!md.contains("[[mail/"), "{tag}\n{md}");
            assert!(!md.contains(&format!("mail/{key}.md)")), "{tag}\n{md}");
            assert!(!md.contains("../mail/"), "{tag}\n{md}");
            // Every row that names the copy links a not-read page that exists and lists the
            // read line.
            for row in md
                .lines()
                .filter(|l| l.starts_with("| [") && l.contains(&key))
            {
                let href = &row[row.find("](").unwrap() + 2..];
                let href = &href[..href.find(')').unwrap()];
                assert!(href.ends_with("_not-read.md"), "{tag}: {row}");
                let page = std::fs::read_to_string(f.parent().unwrap().join(href))
                    .unwrap_or_else(|e| panic!("{tag}: {href}: {e}"));
                assert!(page.contains(&key), "{tag}: {page}");
                copy_links += 1;
            }
        }
        assert!(copy_links > 0, "w{workers}: the copy is listed somewhere");
    }
}

/// Whole-branch review I-2: 30 mails of one thread with 60 KB subjects and 60 KB display names
/// give overviews of bounded size: every subject, address and title in an overview is cut with
/// a mark. The mail documents keep the whole subject.
#[test]
fn long_subjects_give_bounded_overviews() {
    const LONG: usize = 60_000;
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let mut mbox = String::new();
    for i in 0..30 {
        mbox.push_str(&format!(
            "From a@example.com Mon Nov 20 10:00:{i:02} 2023\n"
        ));
        mbox.push_str(&format!(
            "From: \"{}\" <a{i}@example.com>\nTo: b@example.com\nSubject: S{}{i}\n\
             Date: Mon, 20 Nov 2023 10:00:{i:02} +0000\nMessage-ID: <L{i}@example.com>\n",
            "N".repeat(LONG),
            "x".repeat(LONG),
        ));
        if i > 0 {
            mbox.push_str(&format!(
                "In-Reply-To: <L{}@example.com>\nReferences: <L0@example.com>\n",
                i - 1
            ));
        }
        mbox.push_str("\nbody\n\n");
    }
    put(&src, "big.mbox", mbox.as_bytes());
    let r = convert(&mail_pipeline(), &opts(&src, &out, 2)).unwrap();
    assert_eq!(r.summary.read, 30, "{r:?}");
    let overviews: Vec<_> = files_under(&r.run_dir)
        .into_iter()
        .filter(|p| {
            let name = p.file_name().unwrap().to_string_lossy();
            name == "_overview.md" || p.parent().is_some_and(|d| d.ends_with("_threads"))
        })
        .collect();
    assert!(overviews.len() >= 3, "{overviews:?}");
    for p in overviews {
        let md = std::fs::read_to_string(&p).unwrap();
        // 30 rows of a thread, each with a subject and an address of at most 120 characters,
        // plus links, dates and the fixed sections: far below the 2.5 MB of a full subject.
        assert!(md.len() < 40_000, "{}: {} bytes", p.display(), md.len());
        let longest = md.lines().map(|l| l.chars().count()).max().unwrap_or(0);
        assert!(
            longest < 1_000,
            "{}: a line of {longest} chars",
            p.display()
        );
        assert!(!md.contains(&"x".repeat(200)), "{}", p.display());
        assert!(!md.contains(&"N".repeat(200)), "{}", p.display());
        if p.parent().is_some_and(|d| d.ends_with("_threads")) {
            // The thread title and the rows carry the cut mark.
            assert!(md.contains("title: \"Thread Sxxx"), "{}", p.display());
            assert!(md.contains("...\""), "{}", p.display());
            assert!(md.contains("..."), "{}", p.display());
        }
    }
    // The mail document keeps the whole subject.
    let first = msg_key_of_mbox_mail("L0@example.com");
    let doc = doc_of(&out, &first);
    assert!(
        doc.contains(&format!("S{}0", "x".repeat(LONG))),
        "the full subject"
    );
}

/// The key of a mail with the Message-ID `id` (a key depends on the id alone).
fn msg_key_of_mbox_mail(id: &str) -> String {
    key_of(&format!(
        "Message-ID: <{id}>\r\nFrom: a@example.com\r\n\r\nx\r\n"
    ))
}

/// `opts` with the account addresses `addresses` given (`--account-address`).
fn opts_with_account(src: &Path, out: &Path, workers: usize, addresses: &[&str]) -> ConvertOptions {
    let mut o = opts(src, out, workers);
    o.request.account_addresses = Some(addresses.iter().map(|a| (*a).to_string()).collect());
    o
}

/// A Maildir with Alice's mail in INBOX and a copy of it filed into Sent, and the account's
/// own mail in INBOX (cc to self) and in Sent.
fn filed_store(src: &Path) -> (String, String) {
    maildir(src, "Mail");
    maildir(src, "Mail/.Sent");
    let filed = msg(
        "filed@example.org",
        "alice@example.org",
        "Tue, 2 Jan 2024 08:00:00 +0000",
        "",
        "From Alice.",
    );
    let own = msg("own@example.org", "me@example.org", "", "", "From me.");
    put(src, "Mail/cur/1.host:2,S", filed.as_bytes());
    put(src, "Mail/.Sent/cur/2.host:2,S", filed.as_bytes());
    put(src, "Mail/cur/3.host:2,S", own.as_bytes());
    put(src, "Mail/.Sent/cur/4.host:2,S", own.as_bytes());
    (filed, own)
}

/// Re-review N-1: with the account's addresses given, a Sent copy makes a mail sent only when
/// its From is one of them. Alice's mail filed into Sent gets no `sent`; the account's own mail
/// with a Sent copy does. At 1 and 4 workers.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn with_account_addresses_a_sent_copy_counts_only_for_an_own_from() {
    for workers in [1, 4] {
        let dir = tempfile::tempdir().unwrap();
        let (src, out) = (dir.path().join("src"), dir.path().join("out"));
        let (filed, own) = filed_store(&src);
        let o = opts_with_account(&src, &out, workers, &["Me@Example.org"]);
        let r = convert(&mail_pipeline(), &o).unwrap();
        let doc = doc_of(&out, &key_of(&filed));
        assert!(!tags_of(&doc).contains("\"sent\""), "{workers}: {doc}");
        let doc = doc_of(&out, &key_of(&own));
        assert!(tags_of(&doc).contains("\"sent\""), "{workers}: {doc}");
        one_owner(&r, &out);
    }
}

/// N-1 without the flag: the any-Sent-copy rule stays (the Gmail layout needs it), so the
/// filed mail is sent.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn without_account_addresses_any_sent_copy_makes_the_mail_sent() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let (filed, _) = filed_store(&src);
    convert(&mail_pipeline(), &opts(&src, &out, 2)).unwrap();
    assert!(tags_of(&doc_of(&out, &key_of(&filed))).contains("\"sent\""));
}

/// N-1, incremental equals fresh: the flag is added to a store read without it, then Alice's
/// Sent copy leaves and comes back. Each run gives what a fresh run with the flag gives.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn account_addresses_and_sent_copies_changing_give_the_fresh_direction() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let (filed, own) = filed_store(&src);
    convert(&mail_pipeline(), &opts(&src, &out, 2)).unwrap();
    let o = opts_with_account(&src, &out, 2, &["me@example.org"]);
    let fresh = |key: &str| {
        let d = tempfile::tempdir().unwrap();
        let fresh_out = d.path().join("fresh");
        convert(
            &mail_pipeline(),
            &opts_with_account(&src, &fresh_out, 1, &["me@example.org"]),
        )
        .unwrap();
        doc_of(&fresh_out, key)
    };
    for step in 0..3 {
        match step {
            1 => std::fs::remove_file(src.join("Mail/.Sent/cur/2.host:2,S")).unwrap(),
            2 => put(&src, "Mail/.Sent/cur/2.host:2,S", filed.as_bytes()),
            _ => {}
        }
        let r = convert(&mail_pipeline(), &o).unwrap();
        for key in [key_of(&filed), key_of(&own)] {
            assert_eq!(doc_of(&out, &key), fresh(&key), "step {step}");
        }
        assert!(!tags_of(&doc_of(&out, &key_of(&filed))).contains("\"sent\""));
        assert!(tags_of(&doc_of(&out, &key_of(&own))).contains("\"sent\""));
        one_owner(&r, &out);
    }
}

/// A Maildir with Alice's mail only in Sent and the account's own mail only in Sent.
fn lone_sent_store(src: &Path) -> (String, String) {
    maildir(src, "Mail");
    maildir(src, "Mail/.Sent");
    let filed = msg(
        "lone-filed@example.org",
        "alice@example.org",
        "Tue, 2 Jan 2024 08:00:00 +0000",
        "",
        "From Alice, filed into Sent.",
    );
    let own = msg("lone-own@example.org", "me@example.org", "", "", "From me.");
    put(src, "Mail/.Sent/cur/1.host:2,S", filed.as_bytes());
    put(src, "Mail/.Sent/cur/2.host:2,S", own.as_bytes());
    (filed, own)
}

/// N-1 follow-up: with the account's addresses given, a mail whose only copy is in Sent is
/// sent only when its From is one of them; else it is received. At 1 and 4 workers.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn with_account_addresses_a_lone_sent_copy_counts_only_for_an_own_from() {
    for workers in [1, 4] {
        let dir = tempfile::tempdir().unwrap();
        let (src, out) = (dir.path().join("src"), dir.path().join("out"));
        let (filed, own) = lone_sent_store(&src);
        let o = opts_with_account(&src, &out, workers, &["me@example.org"]);
        let r = convert(&mail_pipeline(), &o).unwrap();
        let doc = doc_of(&out, &key_of(&filed));
        let tags = tags_of(&doc);
        assert!(!tags.contains("\"sent\""), "{workers}: {tags}");
        assert!(tags.contains("\"received\""), "{workers}: {tags}");
        let doc = doc_of(&out, &key_of(&own));
        let tags = tags_of(&doc);
        assert!(tags.contains("\"sent\""), "{workers}: {tags}");
        one_owner(&r, &out);
    }
}

/// N-1 follow-up without the flag: a lone Sent copy stays sent, whoever sent it.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn without_account_addresses_a_lone_sent_copy_stays_sent() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    let (filed, own) = lone_sent_store(&src);
    convert(&mail_pipeline(), &opts(&src, &out, 2)).unwrap();
    assert!(tags_of(&doc_of(&out, &key_of(&filed))).contains("\"sent\""));
    assert!(tags_of(&doc_of(&out, &key_of(&own))).contains("\"sent\""));
}

/// N-1 follow-up, incremental equals fresh: the flag is added to a store of lone Sent copies
/// read without it.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn account_addresses_added_to_lone_sent_copies_give_the_fresh_direction() {
    for workers in [1, 4] {
        let dir = tempfile::tempdir().unwrap();
        let (src, out) = (dir.path().join("src"), dir.path().join("out"));
        let (filed, own) = lone_sent_store(&src);
        convert(&mail_pipeline(), &opts(&src, &out, workers)).unwrap();
        let o = opts_with_account(&src, &out, workers, &["me@example.org"]);
        let r = convert(&mail_pipeline(), &o).unwrap();
        let fresh_out = dir.path().join("fresh");
        convert(
            &mail_pipeline(),
            &opts_with_account(&src, &fresh_out, workers, &["me@example.org"]),
        )
        .unwrap();
        for key in [key_of(&filed), key_of(&own)] {
            assert_eq!(doc_of(&out, &key), doc_of(&fresh_out, &key), "{workers}");
        }
        assert!(tags_of(&doc_of(&out, &key_of(&filed))).contains("\"received\""));
        one_owner(&r, &out);
    }
}
