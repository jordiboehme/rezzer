// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Mailbox walks (built with the `mail` feature): a Maildir in a folder walk is a mailbox
//! level, its messages are units named by their mail keys. The mailboxes are built here; no
//! real mail is read.

#![cfg(feature = "mail")]

use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;

use mailstore::{MailboxPath, MailboxRole};
use rezzer_collection::{
    At, ContainerReader, ConvertOptions, ConvertSource, MailboxReader, ProgressCell, TestHooks,
    UnitItem, WalkOptions, Walked, convert, header_blocks_read, mailbox_stamp, walk_folder,
};
use rezzer_limits::Limits;
use rezzer_model::Registry;
use rezzer_pipeline::{Config, Folder, Pipeline, Request};
use rezzer_read_mail::SourceFormat;

/// A plain mail with the Message-ID `id` (none when `None`).
fn mail(id: Option<&str>, subject: &str) -> String {
    let id = id.map_or_else(String::new, |id| format!("Message-ID: <{id}>\r\n"));
    format!(
        "Received: from mx.example.org by mail.example.org; Tue, 2 Jan 2024 08:00:00 +0000\r\n\
         From: Anne <Anne@Example.ORG>\r\n\
         To: bert@example.org\r\n\
         Subject: {subject}\r\n\
         Date: Mon, 1 Jan 2024 10:00:00 +0200\r\n\
         {id}\
         X-Gmail-Labels: Inbox,Work\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\r\nA short note.\r\n"
    )
}

/// Writes `bytes` to `root/rel`, making the folders.
fn put(root: &Path, rel: &str, bytes: &[u8]) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// Makes `root/rel` a Maildir: `cur`, `new` and `tmp`.
fn maildir(root: &Path, rel: &str) {
    for sub in ["cur", "new", "tmp"] {
        std::fs::create_dir_all(root.join(rel).join(sub)).unwrap();
    }
}

fn walk_opts(root: &Path, opts: &WalkOptions) -> Walked {
    let folder = Folder::open(root).unwrap().unwrap();
    walk_folder(&folder, "run", &Limits::default(), opts).unwrap()
}

fn walk(root: &Path) -> Walked {
    walk_opts(root, &WalkOptions::default())
}

/// The key the read gives the message in `bytes`.
fn key_of(bytes: &str) -> String {
    rezzer_read_mail::message_key(bytes.as_bytes(), "m", SourceFormat::Eml)
        .unwrap()
        .key
}

fn unit<'w>(w: &'w Walked, address: &str) -> &'w UnitItem {
    w.units
        .iter()
        .find(|u| u.address == address)
        .unwrap_or_else(|| panic!("no unit {address} in {:#?}", w.units))
}

fn path(segments: &[&str]) -> MailboxPath {
    MailboxPath(segments.iter().map(|s| s.to_string()).collect())
}

fn losses(w: &Walked) -> Vec<(&str, &str)> {
    w.losses
        .iter()
        .map(|l| (l.address.as_str(), l.why.as_str()))
        .collect()
}

#[test]
fn maildir_root_and_maildirpp_children_are_mailboxes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (a, b, c) = (
        mail(Some("a@example.org"), "Inbox mail"),
        mail(Some("b@example.org"), "Sent mail"),
        mail(Some("c@example.org"), "Old mail"),
    );
    maildir(root, "Mail");
    maildir(root, "Mail/.Sent");
    maildir(root, "Mail/.Archive.2019");
    put(root, "Mail/new/1.host", a.as_bytes());
    put(root, "Mail/.Sent/cur/2.host:2,S", b.as_bytes());
    put(root, "Mail/.Archive.2019/cur/3.host:2,", c.as_bytes());
    let w = walk(root);
    assert!(w.complete);
    assert!(w.losses.is_empty(), "{:?}", losses(&w));
    let (ka, kb, kc) = (key_of(&a), key_of(&b), key_of(&c));
    let ua = unit(&w, &format!("run/Mail/{ka}"));
    let ub = unit(&w, &format!("run/Mail/Sent/{kb}"));
    let uc = unit(&w, &format!("run/Mail/Archive.2019/{kc}"));
    assert_eq!(w.units.len(), 3);
    assert_eq!(
        (ua.leaf.as_str(), ua.parent.as_str()),
        (ka.as_str(), "run/Mail")
    );
    assert_eq!(ua.source_rel, "Mail/1.host");
    assert_eq!(ub.source_rel, "Mail/.Sent/2.host");
    assert_eq!(
        ua.at,
        At::MailFile {
            dirs: vec![OsString::from("Mail"), OsString::from("new")],
            name: OsString::from("1.host"),
        }
    );
    let item = |u: &UnitItem| u.mail.clone().expect("a mail item");
    let (ma, mb, mc) = (item(ua), item(ub), item(uc));
    assert_eq!(ma.key, ka);
    assert_eq!(ma.folder, path(&["INBOX"]));
    assert_eq!(mb.folder, path(&["Sent"]));
    assert_eq!(mc.folder, path(&["Archive", "2019"]));
    assert_eq!(
        (ma.role, mb.role, mc.role),
        (MailboxRole::Other, MailboxRole::Sent, MailboxRole::Other)
    );
    assert_eq!(ma.source_format, SourceFormat::Maildir);
    assert_eq!(ma.head_from, ["anne@example.org"]);
    assert_eq!(ma.labels, ["Inbox", "Work"]);
    // The topmost Received date: 2024-01-02T08:00:00Z.
    assert_eq!(ma.delivered_utc, Some(1_704_182_400));
    // Only the header block was read: no hash of the message.
    assert_eq!(ma.sha256, None);
    let levels: Vec<(&str, &str)> = w
        .levels
        .iter()
        .map(|l| (l.address.as_str(), l.title.as_str()))
        .collect();
    assert_eq!(
        levels,
        [
            ("run", root.file_name().unwrap().to_str().unwrap()),
            ("run/Mail", "INBOX"),
            ("run/Mail/Archive.2019", "Archive/2019"),
            ("run/Mail/Sent", "Sent"),
        ]
    );
}

#[test]
fn tmp_is_never_walked() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    maildir(root, "Mail");
    put(
        root,
        "Mail/tmp/1.host",
        mail(Some("t@example.org"), "half").as_bytes(),
    );
    put(root, "Mail/tmp/sub/2.host", b"x");
    let w = walk(root);
    assert!(w.units.is_empty(), "{:#?}", w.units);
    assert!(w.losses.is_empty(), "{:?}", losses(&w));
    assert!(w.levels.iter().all(|l| !l.address.contains("tmp")));
    assert!(w.complete);
}

#[test]
fn unique_name_is_the_unit_not_the_flags() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let m = mail(Some("u@example.org"), "flags");
    maildir(root, "Mail");
    put(root, "Mail/new/1700.host", m.as_bytes());
    let first = walk(root);
    let u1 = first.units[0].clone();
    // Read and flagged: moved to cur/ with flags, then the flags change.
    std::fs::rename(
        root.join("Mail/new/1700.host"),
        root.join("Mail/cur/1700.host:2,S"),
    )
    .unwrap();
    let second = walk(root);
    std::fs::rename(
        root.join("Mail/cur/1700.host:2,S"),
        root.join("Mail/cur/1700.host:2,RS"),
    )
    .unwrap();
    let third = walk(root);
    for w in [&second, &third] {
        assert_eq!(w.units.len(), 1);
        let u = &w.units[0];
        assert_eq!(u.address, u1.address);
        assert_eq!(u.source_rel, "Mail/1700.host");
        assert_eq!(u.stamp, u1.stamp);
        assert_eq!(u.mail, u1.mail);
    }
    assert_eq!(
        third.units[0].at,
        At::MailFile {
            dirs: vec![OsString::from("Mail"), OsString::from("cur")],
            name: OsString::from("1700.host:2,RS"),
        }
    );
}

/// A header block (the closing empty line counted) of exactly `len` bytes with the
/// Message-ID `id`, and a body.
fn sized_head(id: &str, len: usize) -> String {
    let fixed = format!("Message-ID: <{id}>\r\nX-Pad: \r\n\r\n");
    let pad = "p".repeat(len - fixed.len());
    let text = format!("Message-ID: <{id}>\r\nX-Pad: {pad}\r\n\r\n");
    assert_eq!(text.len(), len);
    format!("{text}Body.\r\n")
}

#[test]
fn header_cap_moves_both_ways() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    maildir(root, "box");
    let fits = sized_head("a@x.org", 64);
    let over = sized_head("b@x.org", 65);
    put(root, "box/cur/1.fits", fits.as_bytes());
    put(root, "box/cur/2.over", over.as_bytes());
    let folder = Folder::open(&root.join("box")).unwrap().unwrap();
    let caps = mimeparts::Caps {
        max_header_bytes: 64,
        ..mimeparts::Caps::default()
    };
    let reader = MailboxReader::maildir(&folder, Vec::new(), path(&["box"])).with_caps(caps);
    assert_eq!(reader.id(), "maildir");
    let w = reader
        .walk("run", &Limits::default(), &WalkOptions::default())
        .unwrap();
    assert_eq!(w.units.len(), 1, "{:?}", losses(&w));
    assert_eq!(w.units[0].leaf, key_of(&fits));
    assert_eq!(w.units[0].address, format!("run/{}", key_of(&fits)));
    assert_eq!(w.losses.len(), 1);
    let loss = &w.losses[0];
    assert_eq!(loss.address, "run/2.over");
    assert_eq!(loss.what, "file");
    assert_eq!(
        loss.why,
        "its header block is larger than 64 bytes (max_header_bytes), not read"
    );
    // The walk goes on and says it saw everything.
    assert!(w.complete);
    // A file with no empty line is all header: 64 bytes are a unit, 65 a not-read line.
    let headless = |id: &str, len: usize| {
        let fixed = format!("Message-ID: <{id}>\r\nX-Pad: ");
        let text = format!("{fixed}{}", "p".repeat(len - fixed.len()));
        assert_eq!(text.len(), len);
        text
    };
    let edge = root.join("edge");
    maildir(&edge, "");
    put(&edge, "cur/1.fits", headless("c@x.org", 64).as_bytes());
    put(&edge, "cur/2.over", headless("d@x.org", 65).as_bytes());
    let edge_folder = Folder::open(&edge).unwrap().unwrap();
    let ew = MailboxReader::maildir(&edge_folder, Vec::new(), path(&["edge"]))
        .with_caps(mimeparts::Caps {
            max_header_bytes: 64,
            ..mimeparts::Caps::default()
        })
        .walk("run", &Limits::default(), &WalkOptions::default())
        .unwrap();
    assert_eq!(ew.units.len(), 1, "{:?}", losses(&ew));
    assert_eq!(ew.units[0].leaf, key_of(&headless("c@x.org", 64)));
    assert_eq!(losses(&ew), [("run/2.over", loss.why.as_str())]);
    // With the default cap both are units.
    let all = MailboxReader::maildir(&folder, Vec::new(), path(&["box"]))
        .walk("run", &Limits::default(), &WalkOptions::default())
        .unwrap();
    assert_eq!(all.units.len(), 2, "{:?}", losses(&all));
}

#[test]
fn a_dotted_folder_outside_a_maildir_stays_hidden() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // A Maildir named like a Maildir++ child, but in a plain folder.
    maildir(root, "plain/.Sent");
    put(
        root,
        "plain/.Sent/cur/1.host",
        mail(Some("h@example.org"), "x").as_bytes(),
    );
    // A dotted folder in a Maildir root that is no Maildir.
    maildir(root, "Mail");
    put(root, "Mail/.notes/todo.txt", b"x");
    let w = walk(root);
    assert!(w.units.is_empty(), "{:#?}", w.units);
    let mut got = losses(&w);
    got.sort();
    assert_eq!(
        got,
        [
            ("run/Mail/.notes", "hidden, not read; use --include-hidden"),
            ("run/plain/.Sent", "hidden, not read; use --include-hidden"),
        ]
    );
}

#[test]
fn maildir_root_is_inbox() {
    // The run root itself is a Maildir++ root: its own messages are INBOX.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (a, b) = (
        mail(Some("ra@example.org"), "a"),
        mail(Some("rb@example.org"), "b"),
    );
    maildir(root, "");
    maildir(root, ".Sent");
    put(root, "cur/1.host:2,S", a.as_bytes());
    put(root, ".Sent/new/2.host", b.as_bytes());
    let w = walk(root);
    assert!(w.losses.is_empty(), "{:?}", losses(&w));
    let ua = unit(&w, &format!("run/{}", key_of(&a)));
    let ub = unit(&w, &format!("run/Sent/{}", key_of(&b)));
    assert_eq!(ua.mail.as_ref().unwrap().folder, path(&["INBOX"]));
    assert_eq!(ub.mail.as_ref().unwrap().folder, path(&["Sent"]));
    assert_eq!(ua.source_rel, "1.host");
    assert_eq!(
        ua.at,
        At::MailFile {
            dirs: vec![OsString::from("cur")],
            name: OsString::from("1.host:2,S"),
        }
    );
}

#[test]
fn a_bare_maildir_run_root_is_named_by_its_folder() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Work");
    let a = mail(Some("bare@example.org"), "a");
    maildir(&root, "");
    put(&root, "cur/1.host", a.as_bytes());
    let w = walk(&root);
    let u = unit(&w, &format!("run/{}", key_of(&a)));
    let m = u.mail.as_ref().unwrap();
    assert_eq!(m.folder, path(&["Work"]));
    assert_eq!(m.role, MailboxRole::Other);
}

#[test]
fn sibling_maildirs_keep_their_folder_names() {
    // mbsync and offlineimap: one Maildir per mailbox side by side, no Maildir++ root.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut keys = Vec::new();
    for (n, name) in ["INBOX", "Sent", "Archive"].iter().enumerate() {
        let m = mail(Some(&format!("s{n}@example.org")), name);
        maildir(root, &format!("acct/{name}"));
        put(root, &format!("acct/{name}/cur/{n}.host"), m.as_bytes());
        keys.push((name, key_of(&m)));
    }
    let w = walk(root);
    for (name, key) in keys {
        let u = unit(&w, &format!("run/acct/{name}/{key}"));
        assert_eq!(u.mail.as_ref().unwrap().folder, path(&["acct", name]));
    }
    let sent = unit(
        &w,
        &format!(
            "run/acct/Sent/{}",
            key_of(&mail(Some("s1@example.org"), "Sent"))
        ),
    );
    assert_eq!(sent.mail.as_ref().unwrap().role, MailboxRole::Sent);
}

#[test]
fn zip_and_folder_walks_are_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // A folder with only `cur` (no `new`) is no Maildir: a plain folder of files.
    put(root, "notes/cur/a.txt", b"x");
    put(root, "b.txt", b"x");
    let w = walk(root);
    let addresses: Vec<&str> = w.units.iter().map(|u| u.address.as_str()).collect();
    assert_eq!(addresses, ["run/b.txt", "run/notes/cur/a.txt"]);
    assert!(w.units.iter().all(|u| u.mail.is_none()));
    assert!(w.units.iter().all(|u| matches!(u.at, At::File { .. })));
    // A run without a mail reader walks a Maildir as a plain folder.
    maildir(root, "Mail");
    put(
        root,
        "Mail/cur/1.host",
        mail(Some("p@example.org"), "x").as_bytes(),
    );
    let plain = walk_opts(
        root,
        &WalkOptions {
            mail_as_files: true,
            ..WalkOptions::default()
        },
    );
    let u = unit(&plain, "run/Mail/cur/1.host");
    assert!(u.mail.is_none());
    assert!(matches!(u.at, At::File { .. }));
}

#[test]
fn other_entries_of_a_maildir_are_named() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    maildir(root, "Mail");
    // Enough real messages that the folder is a Maildir (4 of the 7 entries of cur and new;
    // see the support tests).
    let mut keys = Vec::new();
    for n in 0..4 {
        let m = mail(Some(&format!("o{n}@example.org")), "o");
        put(
            root,
            &format!("Mail/cur/170000000{n}.M1.host:2,S"),
            m.as_bytes(),
        );
        keys.push(format!("run/Mail/{}", key_of(&m)));
    }
    put(root, "Mail/dovecot-uidlist", b"3 V1 N1\n");
    // Any other file at the top is no file of a mail program: a plain unit of the level.
    put(root, "Mail/README.txt", b"my notes\n");
    put(root, "Mail/cur/sub/1.host", b"x");
    put(root, "Mail/new/.hidden", b"x");
    put(root, "Mail/cur/2.host", b"not a mail at all");
    // Header fields but none only a mail has: in a Maildir it is a message all the same.
    let titled = "Title: x\nAuthor: y\n\nbody\n";
    put(root, "Mail/cur/3.host", titled.as_bytes());
    keys.push(format!("run/Mail/{}", key_of(titled)));
    let w = walk(root);
    let mut addresses: Vec<String> = w.units.iter().map(|u| u.address.clone()).collect();
    addresses.sort();
    keys.push("run/Mail/README.txt".to_string());
    keys.sort();
    assert_eq!(addresses, keys);
    assert!(matches!(
        unit(&w, "run/Mail/README.txt").at,
        At::File { .. }
    ));
    let mut got = losses(&w);
    got.sort();
    assert_eq!(
        got,
        [
            ("run/Mail/.hidden", "hidden, not read; use --include-hidden"),
            ("run/Mail/2.host", "no mail header found, not read"),
            (
                "run/Mail/dovecot-uidlist",
                "a file of the mail program next to the Maildir's messages, not read"
            ),
            (
                "run/Mail/sub",
                "a folder inside the cur or new folder of a Maildir, not read"
            ),
        ]
    );
}

#[test]
fn one_mail_twice_in_a_mailbox_is_one_unit() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let m = mail(Some("twice@example.org"), "twice");
    maildir(root, "Mail");
    // A copy under another unique name, and the same unique name in new/ and cur/.
    put(root, "Mail/cur/1.host:2,S", m.as_bytes());
    put(root, "Mail/cur/2.host", m.as_bytes());
    put(root, "Mail/new/1.host", m.as_bytes());
    let w = walk(root);
    assert_eq!(w.units.len(), 1);
    let u = &w.units[0];
    assert_eq!(u.address, format!("run/Mail/{}", key_of(&m)));
    assert_eq!(u.source_rel, "Mail/1.host");
    let mut got = losses(&w);
    got.sort();
    let why = format!(
        "another copy of the mail {} in this mailbox, read once",
        key_of(&m)
    );
    assert_eq!(
        got,
        [
            (
                "run/Mail/1.host",
                "the same Maildir message as cur/1.host:2,S, read once"
            ),
            ("run/Mail/2.host", why.as_str()),
        ]
    );
}

#[test]
fn a_mail_without_message_id_gets_the_key_of_its_read() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let m = mail(None, "no id");
    maildir(root, "Mail");
    put(root, "Mail/cur/1.host", m.as_bytes());
    let w = walk(root);
    let key = key_of(&m);
    assert_eq!(w.units.len(), 1, "{:?}", losses(&w));
    assert_eq!(w.units[0].leaf, key);
    assert_eq!(w.units[0].mail.as_ref().unwrap().key, key);
}

#[test]
fn header_blocks_read_are_counted() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    maildir(root, "Mail");
    for n in 0..3 {
        let m = mail(Some(&format!("c{n}@example.org")), "count");
        // Names of the Maildir form: the support check reads no header for them.
        put(
            root,
            &format!("Mail/cur/170000000{n}.M1.host"),
            m.as_bytes(),
        );
    }
    let before = header_blocks_read();
    let w = walk(root);
    let after = header_blocks_read();
    assert_eq!(w.units.len(), 3);
    if let (Some(before), Some(after)) = (before, after) {
        assert_eq!(after - before, 3);
    }
}

#[test]
fn the_entry_limit_counts_messages() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    maildir(root, "Mail");
    for n in 0..4 {
        let m = mail(Some(&format!("l{n}@example.org")), "limit");
        put(root, &format!("Mail/cur/{n}.host"), m.as_bytes());
    }
    let folder = Folder::open(root).unwrap().unwrap();
    // The run root's entry, `Mail`'s three folders and two messages.
    let limits = Limits {
        max_container_entries: 6,
        ..Limits::default()
    };
    let w = walk_folder(&folder, "run", &limits, &WalkOptions::default()).unwrap();
    assert!(!w.complete);
    assert_eq!(w.units.len(), 2);
    assert!(
        w.losses
            .iter()
            .any(|l| l.what == "entries" && l.why.starts_with("2 more entries in Mail/cur")),
        "{:?}",
        losses(&w)
    );
}

#[test]
fn mail_store_folders_lose_their_suffix_in_titles() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    put(root, "Local/Inbox.sbd/Archive", b"x");
    put(root, "Local/Inbox.sbd/Archive.msf", b"x");
    let w = walk(root);
    let title = |address: &str| {
        w.levels
            .iter()
            .find(|l| l.address.ends_with(address))
            .map(|l| l.title.clone())
            .unwrap()
    };
    assert_eq!(title("/Inbox.sbd"), "Inbox");
    assert_eq!(title("/Local"), "Local");
}

#[test]
fn mailbox_stamp_is_order_free_and_moves_with_a_message() {
    let a = ("1.host".to_string(), 10, 5);
    let b = ("2.host".to_string(), 20, 6);
    let one = mailbox_stamp(&[a.clone(), b.clone()]);
    assert!(one.starts_with("b:"), "{one}");
    assert_eq!(one.len(), 2 + 64);
    assert_eq!(one, mailbox_stamp(&[b.clone(), a.clone(), a.clone()]));
    assert_ne!(one, mailbox_stamp(std::slice::from_ref(&a)));
    assert_ne!(
        one,
        mailbox_stamp(&[a.clone(), ("2.host".to_string(), 21, 6)])
    );
    assert_ne!(one, mailbox_stamp(&[a, ("2.host".to_string(), 20, 7)]));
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

#[test]
fn a_maildir_message_is_a_mail_unit() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    let m = mail(Some("sent@example.org"), "Sent one");
    maildir(&src, "Mail");
    maildir(&src, "Mail/.Sent");
    put(&src, "Mail/.Sent/cur/1.host:2,S", m.as_bytes());
    let opts = ConvertOptions {
        source: ConvertSource::Path(src.clone()),
        output: out.clone(),
        request: Request {
            generated_at: Some("2026-12-07T10:00:00Z".to_string()),
            ..Request::default()
        },
        workers: 1,
        include_hidden: false,
        progress: Arc::new(ProgressCell::new()),
        hooks: TestHooks::default(),
    };
    let report = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(report.summary.read, 1, "{report:?}");
    let doc = std::fs::read_to_string(out.join(format!("mail/{}.md", key_of(&m)))).unwrap();
    assert!(doc.contains("maildir"), "{doc}");
    assert!(doc.contains("folder-sent"), "{doc}");
    // The Sent role of the mailbox makes the mail sent.
    let tags = doc.lines().find(|l| l.starts_with("tags:")).unwrap();
    assert!(tags.contains("\"sent\""), "{tags}");
    assert!(!tags.contains("\"received\""), "{tags}");
    // Nothing of the mail is in its level folder: only the level's overview.
    let level: Vec<String> = std::fs::read_dir(out.join("src/Mail/Sent"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(level, ["_overview.md"]);
    // A flag change renames the file: the same unit, not read again.
    std::fs::rename(
        src.join("Mail/.Sent/cur/1.host:2,S"),
        src.join("Mail/.Sent/cur/1.host:2,RS"),
    )
    .unwrap();
    let again = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(
        (
            again.summary.read,
            again.summary.unchanged,
            again.summary.removed
        ),
        (0, 1, 0),
        "{again:?}"
    );
}

#[cfg(unix)]
#[test]
fn an_unreadable_message_leaves_its_mailbox_unknown() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    maildir(root, "Mail");
    // A name of the Maildir form: the folder is a Maildir without reading the file.
    let file = root.join("Mail/cur/1700000000.M1.host");
    put(
        root,
        "Mail/cur/1700000000.M1.host",
        mail(Some("x@example.org"), "x").as_bytes(),
    );
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
    let w = walk(root);
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(w.units.is_empty());
    assert_eq!(
        losses(&w),
        [("run/Mail/1700000000.M1.host", "permission denied")]
    );
    assert_eq!(w.unknown_levels, ["run/Mail"]);
    // A header block over the cap is no I/O error: the mailbox is known.
    let mut big = String::from("X-Big: ");
    big.push_str(&"b".repeat(300 << 10));
    big.push_str("\r\n");
    big.push_str(&mail(Some("y@example.org"), "y"));
    put(root, "Mail/cur/1700000000.M1.host", big.as_bytes());
    let w = walk(root);
    assert!(w.unknown_levels.is_empty(), "{:?}", w.unknown_levels);
    assert_eq!(w.losses.len(), 1);
}

#[test]
fn maildirpp_children_keep_apart_from_siblings_of_their_name() {
    // `.Sent` next to a plain folder `Sent` and a Maildir `Drafts` next to `.Drafts`; `.A&-`
    // and `.A&` both read as the mailbox `A&`. Every folder is a level of its own and every
    // message a unit.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    maildir(root, "Mail");
    let mut want = Vec::new();
    for (n, rel) in [".Sent", ".Drafts", "Drafts", ".A&-", ".A&"]
        .iter()
        .enumerate()
    {
        maildir(root, &format!("Mail/{rel}"));
        let m = mail(Some(&format!("k{n}@example.org")), rel);
        put(root, &format!("Mail/{rel}/cur/{n}.host"), m.as_bytes());
        want.push(key_of(&m));
    }
    put(root, "Mail/Sent/notes.txt", b"x");
    let w = walk(root);
    assert!(w.losses.is_empty(), "{:?}", losses(&w));
    let mut keys: Vec<&str> = w
        .units
        .iter()
        .filter_map(|u| u.mail.as_ref())
        .map(|m| m.key.as_str())
        .collect();
    keys.sort_unstable();
    want.sort();
    assert_eq!(keys, want);
    // Five mails and the text file of the plain `Sent`.
    assert_eq!(w.units.len(), 6, "{:#?}", w.units);
    let mut addresses: Vec<&str> = w.levels.iter().map(|l| l.address.as_str()).collect();
    let n = addresses.len();
    addresses.dedup();
    assert_eq!(addresses.len(), n);
    // The root, Mail and six folders below it.
    assert_eq!(n, 8, "{addresses:?}");
    // The plain `Sent` keeps its name; `.Sent` gives way.
    assert!(addresses.contains(&"run/Mail/Sent"), "{addresses:?}");
    let parents: std::collections::BTreeSet<&str> =
        w.units.iter().map(|u| u.parent.as_str()).collect();
    assert_eq!(parents.len(), 6, "{parents:?}");
    // Both `A&` mailboxes are named `A&`, at their own addresses.
    let a: Vec<&str> = w
        .units
        .iter()
        .filter(|u| u.mail.as_ref().is_some_and(|m| m.folder == path(&["A&"])))
        .map(|u| u.parent.as_str())
        .collect();
    assert_eq!(a.len(), 2);
    assert_ne!(a[0], a[1]);
}

/// A project folder that happens to have `cur` and `new` folders is no Maildir: every file
/// is read as a file, none as a mail (the review's probe).
#[test]
fn a_project_with_cur_and_new_folders_is_plain() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("proj");
    put(&src, "README.md", b"# Project\n");
    put(&src, "cur/notes.txt", b"notes\n");
    put(&src, "new/data.csv", b"a,b\n1,2\n");
    put(&src, "new/meta.txt", b"Title: x\nAuthor: y\n\nbody\n");
    let w = walk(&src);
    let mut got: Vec<&str> = w.units.iter().map(|u| u.address.as_str()).collect();
    got.sort_unstable();
    assert_eq!(
        got,
        [
            "run/README.md",
            "run/cur/notes.txt",
            "run/new/data.csv",
            "run/new/meta.txt"
        ]
    );
    assert!(w.units.iter().all(|u| u.mail.is_none()));
    assert!(w.losses.is_empty(), "{:?}", losses(&w));
    let out = dir.path().join("out");
    let report = convert(&mail_pipeline(), &convert_opts(&src, &out)).unwrap();
    assert_eq!(
        (report.summary.read, report.summary.not_read),
        (4, 0),
        "{report:?}"
    );
    assert!(!out.join("mail").exists());
    // The README is read as a file of the run's root level.
    assert!(out.join("proj/README.md.md").is_file(), "{report:?}");
    assert!(out.join("proj/new/meta.txt.md").is_file());
    // With a `tmp` folder too, the files still do not look like mail: plain.
    std::fs::create_dir_all(src.join("tmp")).unwrap();
    let w = walk(&src);
    assert_eq!(w.units.len(), 4);
    assert!(w.units.iter().all(|u| u.mail.is_none()));
}

/// The files in `cur` and `new` decide: a Maildir when most of them have the Maildir name
/// form or a mail header field, else a plain folder. Both ways.
#[test]
fn most_files_must_look_like_mail() {
    let build = |good: usize, bad: usize| {
        let dir = tempfile::tempdir().unwrap();
        maildir(dir.path(), "Box");
        for n in 0..good {
            // Every other one by its name alone (a name of the Maildir form, no header field).
            let (name, bytes) = if n % 2 == 0 {
                (
                    format!("170000000{n}.M1.host:2,S"),
                    b"no fields here\n".to_vec(),
                )
            } else {
                (
                    format!("m{n}.eml"),
                    mail(Some(&format!("g{n}@example.org")), "g").into_bytes(),
                )
            };
            put(dir.path(), &format!("Box/cur/{name}"), &bytes);
        }
        for n in 0..bad {
            put(
                dir.path(),
                &format!("Box/new/notes{n}.txt"),
                b"Title: x\n\nbody\n",
            );
        }
        dir
    };
    // 3 of 5 support it: a Maildir.
    let yes = build(3, 2);
    let w = walk(yes.path());
    assert!(
        w.levels
            .iter()
            .any(|l| l.address == "run/Box" && l.title == "Box")
    );
    assert!(
        w.units
            .iter()
            .all(|u| u.mail.is_some() || u.address.contains("notes"))
    );
    assert!(
        !w.levels.iter().any(|l| l.address == "run/Box/cur"),
        "{:?}",
        w.levels
    );
    // 2 of 5: a plain folder, every file a file unit.
    let no = build(2, 3);
    let w = walk(no.path());
    assert!(w.levels.iter().any(|l| l.address == "run/Box/cur"));
    assert_eq!(w.units.len(), 5);
    assert!(w.units.iter().all(|u| u.mail.is_none()));
    // An empty Maildir (the three folders, no files) is a mailbox.
    let empty = build(0, 0);
    let w = walk(empty.path());
    assert!(!w.levels.iter().any(|l| l.address == "run/Box/cur"));
}

fn convert_opts(src: &Path, out: &Path) -> ConvertOptions {
    ConvertOptions {
        source: ConvertSource::Path(src.to_path_buf()),
        output: out.to_path_buf(),
        request: Request {
            generated_at: Some("2026-12-07T10:00:00Z".to_string()),
            ..Request::default()
        },
        workers: 1,
        include_hidden: false,
        progress: Arc::new(ProgressCell::new()),
        hooks: TestHooks::default(),
    }
}

/// A Maildir message that starts with a `From ` line (it detects as mbox) is one mail: read
/// into `mail/`, journalled as a message the mail reader read.
#[test]
fn a_maildir_message_starting_with_from_is_one_mail() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    maildir(&src, "Mail");
    let plain = mail(Some("plain@example.org"), "plain");
    let body = mail(Some("from@example.org"), "From line");
    let from = format!("From anne@example.org Mon Jan  1 10:00:00 2024\r\n{body}");
    put(&src, "Mail/cur/1700000001.M1.host:2,S", plain.as_bytes());
    put(&src, "Mail/cur/1700000002.M1.host:2,S", from.as_bytes());
    let report = convert(&mail_pipeline(), &convert_opts(&src, &out)).unwrap();
    assert_eq!(report.summary.read, 2, "{report:?}");
    let key = key_of(&body);
    assert!(out.join(format!("mail/{key}.md")).exists());
    let text = std::fs::read_to_string(report.run_dir.join(".rezzer/journal.jsonl")).unwrap();
    let lines: Vec<rezzer_collection::Entry> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let line = |address: &str| {
        lines
            .iter()
            .rev()
            .find(|e| e.address == address)
            .unwrap_or_else(|| panic!("no line {address}"))
    };
    let a = line(&format!("src/Mail/{}", key_of(&plain)));
    let b = line(&format!("src/Mail/{key}"));
    assert_eq!(b.format, Some(rezzer_model::FormatId::Eml));
    assert_eq!(b.format, a.format);
    assert!(b.reader.is_some());
    assert_eq!(b.reader, a.reader);
    // Nothing of it in the level folder.
    let level: Vec<String> = std::fs::read_dir(out.join("src/Mail"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(level, ["_overview.md"]);
}

#[test]
fn a_child_named_like_a_sibling_but_for_case_gives_way() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    maildir(root, "Mail");
    maildir(root, "Mail/.sent");
    let m = mail(Some("case@example.org"), "case");
    put(root, "Mail/.sent/cur/1.host", m.as_bytes());
    put(root, "Mail/Sent/notes.txt", b"x");
    let w = walk(root);
    assert!(w.losses.is_empty(), "{:?}", losses(&w));
    let addresses: Vec<&str> = w.levels.iter().map(|l| l.address.as_str()).collect();
    assert!(addresses.contains(&"run/Mail/Sent"), "{addresses:?}");
    let u = unit(&w, "run/Mail/Sent/notes.txt");
    assert!(u.mail.is_none());
    assert_eq!(w.units.len(), 2);
}

#[test]
fn a_dotted_maildir_below_a_maildirpp_child_stays_hidden() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    maildir(root, "Mail");
    maildir(root, "Mail/.Sent");
    maildir(root, "Mail/.Sent/.Old");
    put(
        root,
        "Mail/.Sent/.Old/cur/1.host",
        mail(Some("old@example.org"), "old").as_bytes(),
    );
    let w = walk(root);
    assert!(w.units.is_empty(), "{:#?}", w.units);
    assert_eq!(
        losses(&w),
        [(
            "run/Mail/Sent/.Old",
            "hidden, not read; use --include-hidden"
        )]
    );
}

/// Once the folder is a Maildir, every message file is a mail, also one without any of
/// Message-ID, Date, From and Received (the re-review's probe: 10 messages, one bare).
#[test]
fn every_message_of_a_maildir_is_a_mail() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    maildir(root, "Mail");
    let mut want = Vec::new();
    for i in 0..9 {
        let m = mail(Some(&format!("p{i}@example.org")), "s");
        put(
            root,
            &format!("Mail/cur/17000000{i:02}.M1.host:2,S"),
            m.as_bytes(),
        );
        want.push(key_of(&m));
    }
    let bare = "Subject: only\r\nX-Foo: bar\r\n\r\nbody\r\n";
    put(root, "Mail/new/1700000099.M1.host", bare.as_bytes());
    want.push(key_of(bare));
    let w = walk(root);
    assert!(w.losses.is_empty(), "{:?}", losses(&w));
    let mut got: Vec<String> = w.units.iter().map(|u| u.leaf.clone()).collect();
    got.sort();
    want.sort();
    assert_eq!(got, want);
    assert!(w.units.iter().all(|u| u.mail.is_some()));
}

/// Half of the files look like mail, half do not: a tie goes to the plain folder.
#[test]
fn a_tie_is_a_plain_folder() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    maildir(root, "Box");
    for i in 0..2 {
        let m = mail(Some(&format!("t{i}@example.org")), "t");
        put(root, &format!("Box/cur/m{i}"), m.as_bytes());
        put(root, &format!("Box/new/notes{i}.txt"), b"plain text\n");
    }
    let w = walk(root);
    assert_eq!(w.units.len(), 4);
    assert!(w.units.iter().all(|u| u.mail.is_none()));
    // One more mail: 3 of 5, a Maildir (the plain text files hold no header: not-read lines).
    put(
        root,
        "Box/cur/m2",
        mail(Some("t2@example.org"), "t").as_bytes(),
    );
    let w = walk(root);
    assert_eq!(w.units.len(), 3);
    assert!(w.units.iter().all(|u| u.mail.is_some()));
    assert_eq!(w.losses.len(), 2, "{:?}", losses(&w));
}

/// A folder with `cur`, `new` and `tmp` whose files have dated or versioned names is no
/// Maildir: those names are not of the Maildir form.
#[test]
fn dated_file_names_do_not_make_a_maildir() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    maildir(root, "logs");
    for name in ["2024.01.csv", "2024.05.12.log", "1.2.3"] {
        put(root, &format!("logs/cur/{name}"), b"a,b\n");
    }
    let w = walk(root);
    assert_eq!(w.units.len(), 3);
    assert!(w.units.iter().all(|u| u.mail.is_none()), "{:#?}", w.units);
}
