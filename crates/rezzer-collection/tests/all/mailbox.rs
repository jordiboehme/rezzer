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

#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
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
    // `X-Gmail-Labels` outside a Takeout mbox is any sender's header: no labels (spec line 108).
    assert!(ma.labels.is_empty());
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

#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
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

#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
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

#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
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

#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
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
    // The copy under another unique name folds into the unit: no line of its own. The same
    // unique name in new/ and cur/ is one message file, named once.
    assert_eq!(
        losses(&w),
        [(
            "run/Mail/1.host",
            "the same Maildir message as cur/1.host:2,S, read once"
        )]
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

#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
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
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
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
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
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

// Apple Mail mailboxes and unchanged mailboxes (Task 17a-2).

/// An account folder name of the Apple Mail form (a UUID).
const ACCOUNT_A: &str = "0A1B2C3D-0000-4000-8000-00000000000A";
const ACCOUNT_B: &str = "0A1B2C3D-0000-4000-8000-00000000000B";
/// The data folder of a mailbox (a UUID).
const BOX_DATA: &str = "5F6E7D8C-1111-4111-8111-111111111111";

/// Apple Mail's flags after the counted message: a property list.
fn plist(flags: u64) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\
         <key>flags</key><integer>{flags}</integer></dict></plist>\n"
    )
}

/// An `.emlx` file: the byte count line, the message and a property list.
fn emlx(message: &str, flags: u64) -> Vec<u8> {
    let mut file = format!("{}\n", message.len()).into_bytes();
    file.extend_from_slice(message.as_bytes());
    file.extend_from_slice(plist(flags).as_bytes());
    file
}

/// The key of the counted message of an `.emlx`.
fn emlx_key(message: &str) -> String {
    rezzer_read_mail::message_key(&emlx(message, 0), "1.emlx", SourceFormat::Emlx)
        .unwrap()
        .key
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Makes `root/rel` an Apple Mail mailbox folder with its `Info.plist`.
fn apple_mailbox(root: &Path, rel: &str) {
    put(root, &format!("{rel}/Info.plist"), plist(1).as_bytes());
}

/// Sets the modification time of `root/rel` to `secs` after 2024-01-01, so two writes in quick
/// succession never share one.
fn touch(root: &Path, rel: &str, secs: u64) {
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(root.join(rel))
        .unwrap();
    let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_704_067_200 + secs);
    file.set_modified(at).unwrap();
}

/// The journal of the run in `out`, every line in order.
fn journal(run_dir: &Path) -> Vec<rezzer_collection::Entry> {
    let text = std::fs::read_to_string(run_dir.join(".rezzer/journal.jsonl")).unwrap();
    text.lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

/// The last line of `address` in `lines`.
fn last<'e>(lines: &'e [rezzer_collection::Entry], address: &str) -> &'e rezzer_collection::Entry {
    lines
        .iter()
        .rev()
        .find(|e| e.address == address)
        .unwrap_or_else(|| panic!("no line {address}"))
}

/// Every file under `root/sub` with its bytes, by relative path.
fn files_under(root: &Path, sub: &str) -> Vec<(String, Vec<u8>)> {
    fn walk(dir: &Path, base: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        let Ok(read) = std::fs::read_dir(dir) else {
            return;
        };
        for e in read {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, base, out);
            } else {
                let rel = p.strip_prefix(base).unwrap().to_string_lossy().into_owned();
                out.push((rel, std::fs::read(&p).unwrap()));
            }
        }
    }
    let mut out = Vec::new();
    walk(&root.join(sub), root, &mut out);
    out.sort();
    out
}

/// The header blocks `f` reads on this thread; `None` in a release build.
fn headers_read_by<T>(f: impl FnOnce() -> T) -> (T, Option<u64>) {
    let before = header_blocks_read();
    let got = f();
    let after = header_blocks_read();
    (got, before.zip(after).map(|(b, a)| a - b))
}

/// A run's (read, unchanged, removed) counts.
fn counts(report: &rezzer_collection::RunReport) -> (u64, u64, u64) {
    (
        report.summary.read,
        report.summary.unchanged,
        report.summary.removed,
    )
}

#[test]
fn apple_mailbox_finds_emlx_under_data() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let store = format!("V10/{ACCOUNT_A}");
    let inbox = format!("{store}/INBOX.mbox");
    let sent = format!("{store}/Sent Messages.mbox");
    let (a, b, c) = (
        mail(Some("apple-a@example.org"), "New layout"),
        mail(Some("apple-b@example.org"), "Deep and partial"),
        mail(Some("apple-c@example.org"), "Old layout"),
    );
    apple_mailbox(root, &inbox);
    apple_mailbox(root, &sent);
    put(
        root,
        &format!("{inbox}/{BOX_DATA}/Data/Messages/11.emlx"),
        &emlx(&a, 1),
    );
    put(
        root,
        &format!("{inbox}/{BOX_DATA}/Data/1/2/Messages/12.partial.emlx"),
        &emlx(&b, 1),
    );
    put(root, &format!("{sent}/Messages/13.emlx"), &emlx(&c, 1));
    // A file in Messages/ that is no message.
    put(root, &format!("{sent}/Messages/notes.txt"), b"not mail");
    let (w, headers) = headers_read_by(|| walk(root));
    assert!(w.complete);
    #[cfg(debug_assertions)]
    assert!(headers.is_some(), "a debug build counts header blocks");
    if let Some(n) = headers {
        assert_eq!(n, 3, "one header block per message");
    }
    let (ka, kb, kc) = (emlx_key(&a), emlx_key(&b), emlx_key(&c));
    assert_eq!(w.units.len(), 3, "{:#?}", w.units);
    let ua = unit(&w, &format!("run/{inbox}/{ka}"));
    let ub = unit(&w, &format!("run/{inbox}/{kb}"));
    let uc = unit(&w, &format!("run/{sent}/{kc}"));
    assert_eq!(ua.parent, format!("run/{inbox}"));
    assert_eq!(
        ua.source_rel,
        format!("{inbox}/{BOX_DATA}/Data/Messages/11.emlx")
    );
    assert_eq!(
        ub.at,
        At::MailFile {
            dirs: [
                "V10",
                ACCOUNT_A,
                "INBOX.mbox",
                BOX_DATA,
                "Data",
                "1",
                "2",
                "Messages"
            ]
            .iter()
            .map(OsString::from)
            .collect(),
            name: OsString::from("12.partial.emlx"),
        }
    );
    let item = |u: &UnitItem| u.mail.clone().expect("a mail item");
    let (ma, mb, mc) = (item(ua), item(ub), item(uc));
    assert_eq!(
        (ma.folder.clone(), mb.folder.clone()),
        (path(&["INBOX"]), path(&["INBOX"]))
    );
    assert_eq!(mc.folder, path(&["Sent Messages"]));
    assert_eq!((ma.role, mc.role), (MailboxRole::Other, MailboxRole::Sent));
    assert_eq!(ma.source_format, SourceFormat::Emlx);
    assert_eq!(ma.head_from, ["anne@example.org"]);
    // `X-Gmail-Labels` outside a Takeout mbox is any sender's header: no labels (spec line 108).
    assert!(ma.labels.is_empty());
    assert_eq!(ma.delivered_utc, Some(1_704_182_400));
    // The walk hashes the counted message only, never the property list.
    assert_eq!(
        ma.sha256.as_deref(),
        Some(sha256_hex(a.as_bytes()).as_str())
    );
    assert_eq!(ma.account.as_deref(), Some(ACCOUNT_A));
    // The stamp is the message's content: a flag change in the plist keeps it.
    assert!(ua.stamp.starts_with("e:"), "{}", ua.stamp);
    // Storage folders are no levels; the mailboxes are titled by their names.
    let levels: Vec<(&str, &str)> = w
        .levels
        .iter()
        .filter(|l| l.address.ends_with(".mbox"))
        .map(|l| (l.address.as_str(), l.title.as_str()))
        .collect();
    assert_eq!(
        levels,
        [
            (format!("run/{inbox}").as_str(), "INBOX"),
            (format!("run/{sent}").as_str(), "Sent Messages"),
        ]
    );
    assert!(
        !w.levels
            .iter()
            .any(|l| l.address.contains("Messages/") || l.address.contains(BOX_DATA)),
        "{:#?}",
        w.levels
    );
    // Info.plist is Apple Mail's own file; the stray file in Messages/ is named.
    let lost = losses(&w);
    assert!(
        lost.iter()
            .any(|(a, why)| a.ends_with("INBOX.mbox/Info.plist") && why.contains("mail program")),
        "{lost:?}"
    );
    assert!(
        lost.iter()
            .any(|(a, why)| a.ends_with("notes.txt") && why.contains("no .emlx message")),
        "{lost:?}"
    );
}

#[test]
fn a_damaged_emlx_frame_is_a_not_read_line() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    apple_mailbox(root, "Box.mbox");
    let m = mail(Some("frame@example.org"), "frame");
    // No count line, and a count past the end of the file.
    put(root, "Box.mbox/Messages/1.emlx", m.as_bytes());
    let mut long = format!("{}\n", m.len() + 100).into_bytes();
    long.extend_from_slice(m.as_bytes());
    put(root, "Box.mbox/Messages/2.emlx", &long);
    let w = walk(root);
    assert!(w.units.is_empty(), "{:#?}", w.units);
    let lost = losses(&w);
    assert!(
        lost.contains(&(
            "run/Box.mbox/1.emlx",
            "no byte count line at its start: not an .emlx frame, not read"
        )),
        "{lost:?}"
    );
    assert!(
        lost.iter().any(|(a, why)| *a == "run/Box.mbox/2.emlx"
            && why.starts_with("its byte count asks for more bytes than the file holds")),
        "{lost:?}"
    );
    assert!(w.unknown_levels.is_empty());
}

#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn unchanged_mailbox_is_not_walked_again() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    // A Maildir++ root with an empty Sent child, and an Apple mailbox.
    maildir(&src, "Mail");
    maildir(&src, "Mail/.Sent");
    for n in 0..3 {
        let m = mail(Some(&format!("md{n}@example.org")), "maildir");
        put(
            &src,
            &format!("Mail/cur/170000000{n}.M1.host:2,S"),
            m.as_bytes(),
        );
    }
    apple_mailbox(&src, "Box.mbox");
    for n in 0..2 {
        let m = mail(Some(&format!("ap{n}@example.org")), "apple");
        put(
            &src,
            &format!("Box.mbox/{BOX_DATA}/Data/Messages/{n}.emlx"),
            &emlx(&m, 1),
        );
    }
    let opts = convert_opts(&src, &out);
    let (first, headers) = headers_read_by(|| convert(&mail_pipeline(), &opts).unwrap());
    // The counts below cannot tell a carried mailbox from a walked one: the header blocks can.
    #[cfg(debug_assertions)]
    assert!(headers.is_some(), "a debug build counts header blocks");
    assert_eq!(counts(&first), (5, 0, 0), "{first:?}");
    if let Some(n) = headers {
        assert_eq!(n, 5, "the first run reads every header block");
    }
    for run in 2..=3 {
        let (again, headers) = headers_read_by(|| convert(&mail_pipeline(), &opts).unwrap());
        assert_eq!(counts(&again), (0, 5, 0), "run {run}: {again:?}");
        if let Some(n) = headers {
            assert_eq!(n, 0, "run {run} carries both mailboxes");
        }
    }
    // A new mail in Sent: Sent is walked, INBOX and the Apple mailbox are carried.
    let s = mail(Some("sent-new@example.org"), "sent");
    put(&src, "Mail/.Sent/cur/1700000100.M1.host:2,S", s.as_bytes());
    let (fourth, headers) = headers_read_by(|| convert(&mail_pipeline(), &opts).unwrap());
    assert_eq!(counts(&fourth), (1, 5, 0), "{fourth:?}");
    if let Some(n) = headers {
        assert_eq!(n, 1, "only the changed mailbox is walked");
    }
    assert!(out.join(format!("mail/{}.md", key_of(&s))).exists());
    // A flag change renames the Maildir file: its mailbox stays carried.
    std::fs::rename(
        src.join("Mail/cur/1700000000.M1.host:2,S"),
        src.join("Mail/cur/1700000000.M1.host:2,RS"),
    )
    .unwrap();
    let (fifth, headers) = headers_read_by(|| convert(&mail_pipeline(), &opts).unwrap());
    assert_eq!(counts(&fifth), (0, 6, 0), "{fifth:?}");
    if let Some(n) = headers {
        assert_eq!(n, 0);
    }
    // A deleted message: the mailbox is walked again and the mail is removed.
    std::fs::remove_file(src.join("Mail/cur/1700000001.M1.host:2,S")).unwrap();
    let sixth = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&sixth), (0, 5, 1), "{sixth:?}");
}

#[test]
fn a_new_entry_in_a_carried_mailbox_is_named() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    apple_mailbox(&src, "Box.mbox");
    let m = mail(Some("named@example.org"), "named");
    put(&src, "Box.mbox/Messages/1.emlx", &emlx(&m, 1));
    let opts = convert_opts(&src, &out);
    convert(&mail_pipeline(), &opts).unwrap();
    let again = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(again.summary.not_read, 1, "Info.plist: {again:?}");
    // A folder in Messages/ is no message: the mailbox is walked and the folder named.
    std::fs::create_dir_all(src.join("Box.mbox/Messages/odd")).unwrap();
    let third = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(third.summary.not_read, 2, "{third:?}");
    let lines = journal(&third.run_dir);
    let odd = last(&lines, "src/Box.mbox//odd");
    assert_eq!(odd.kind, rezzer_collection::JournalKind::NotRead);
    // Carried again with its loss line kept.
    let fourth = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(
        (fourth.summary.not_read, fourth.summary.unchanged),
        (2, 1),
        "{fourth:?}"
    );
}

#[test]
fn emlx_plist_change_keeps_the_document() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    apple_mailbox(&src, "Box.mbox");
    let m = mail(Some("flags@example.org"), "flags");
    let rel = format!("Box.mbox/{BOX_DATA}/Data/Messages/7.emlx");
    put(&src, &rel, &emlx(&m, 1));
    touch(&src, &rel, 0);
    let opts = convert_opts(&src, &out);
    let first = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&first), (1, 0, 0), "{first:?}");
    let address = format!("src/Box.mbox/{}", emlx_key(&m));
    let line = last(&journal(&first.run_dir), &address).clone();
    // The line's hash is the counted message's, not the file's.
    assert_eq!(
        line.sha256.as_deref(),
        Some(sha256_hex(m.as_bytes()).as_str())
    );
    assert_eq!(line.format, Some(rezzer_model::FormatId::Emlx));
    let mail_files = files_under(&out, "mail");
    let attachment_files = files_under(&out, "attachment");
    assert!(!mail_files.is_empty());
    // Apple Mail rewrites only the property list (a flag change): longer, and later.
    put(&src, &rel, &emlx(&m, 8_590_195_713));
    touch(&src, &rel, 60);
    let second = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&second), (0, 1, 0), "{second:?}");
    assert_eq!(files_under(&out, "mail"), mail_files);
    assert_eq!(files_under(&out, "attachment"), attachment_files);
    let kept = last(&journal(&second.run_dir), &address).clone();
    assert_eq!(kept.sha256, line.sha256);
    assert_eq!(kept.stamp, line.stamp);
    // A change of the message itself is read again.
    let changed = m.replace("A short note.", "A longer note.");
    assert_eq!(emlx_key(&changed), emlx_key(&m), "same Message-ID");
    put(&src, &rel, &emlx(&changed, 8_590_195_713));
    touch(&src, &rel, 120);
    let third = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&third), (1, 0, 0), "{third:?}");
    let doc = std::fs::read_to_string(out.join(format!("mail/{}.md", emlx_key(&m)))).unwrap();
    assert!(doc.contains("A longer note."), "{doc}");
    let read = last(&journal(&third.run_dir), &address).clone();
    assert_eq!(
        read.sha256.as_deref(),
        Some(sha256_hex(changed.as_bytes()).as_str())
    );
}

/// A partial message: its attachment part has headers and no body (Apple Mail keeps the body
/// in `Attachments/<stem>/<part>/`).
fn partial_message() -> String {
    "MIME-Version: 1.0\r\n\
     From: Barry <barry@example.com>\r\n\
     To: Anne <anne@example.com>\r\n\
     Subject: Big picture\r\n\
     Date: Fri, 20 Apr 2001 19:35:02 -0400\r\n\
     Message-ID: <partial-walk@example.com>\r\n\
     Content-Type: multipart/mixed; boundary=\"BOUNDARY\"\r\n\
     \r\n\
     --BOUNDARY\r\n\
     Content-Type: text/plain; charset=\"us-ascii\"\r\n\
     Content-Transfer-Encoding: 7bit\r\n\
     \r\n\
     See the picture.\r\n\
     \r\n\
     --BOUNDARY\r\n\
     Content-Type: text/plain; charset=\"us-ascii\"; name=\"big.txt\"\r\n\
     Content-Transfer-Encoding: base64\r\n\
     Content-Disposition: attachment; filename=\"big.txt\"\r\n\
     X-Apple-Content-Length: 57\r\n\
     \r\n\
     \r\n\
     --BOUNDARY--\r\n"
        .to_string()
}

#[test]
fn a_partial_emlx_reads_its_attachment_files() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    apple_mailbox(&src, "Box.mbox");
    let m = partial_message();
    let data = format!("Box.mbox/{BOX_DATA}/Data/3");
    put(
        &src,
        &format!("{data}/Messages/77.partial.emlx"),
        &emlx(&m, 1),
    );
    // An attachment folder of no partial message is named.
    put(
        &src,
        &format!("{data}/Attachments/78/2/other.bin"),
        b"orphan",
    );
    let opts = convert_opts(&src, &out);
    let first = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(first.summary.read, 1, "{first:?}");
    let address = format!("src/Box.mbox/{}", emlx_key(&m));
    let lines = journal(&first.run_dir);
    let line = last(&lines, &address);
    // Without its part file the read names the missing part.
    assert!(line.losses > 0, "{line:?}");
    assert_eq!(line.completeness.as_deref(), Some("partial"));
    let orphan = last(&lines, "src/Box.mbox//78");
    assert!(
        orphan
            .why
            .as_deref()
            .is_some_and(|w| w.contains("no partial message")),
        "{orphan:?}"
    );
    // The part's file arrives: the message is read again, and its bytes are the attachment.
    // Forty bytes: the size Apple Mail gave in `X-Apple-Content-Length` (base64, one line).
    let part = b"The picture is a forty byte long text.\r\n".to_vec();
    assert_eq!(part.len(), 40);
    put(&src, &format!("{data}/Attachments/77/2/big.txt"), &part);
    let second = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(second.summary.read, 1, "{second:?}");
    let line = last(&journal(&second.run_dir), &address).clone();
    let doc = std::fs::read_to_string(out.join(format!("mail/{}.md", emlx_key(&m)))).unwrap();
    assert_eq!(line.completeness.as_deref(), Some("complete"), "{doc}");
    let attachment = mailstore::attachment_key(&sha256_hex(&part));
    assert!(
        line.outputs
            .iter()
            .any(|o| o.path.starts_with(&format!("attachment/{attachment}"))),
        "{:?}",
        line.outputs
    );
}

#[test]
fn apple_store_accounts_give_mail_account() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    let (a, b) = (
        mail(Some("acct-a@example.org"), "first account"),
        mail(Some("acct-b@example.org"), "second account"),
    );
    for (account, m, n) in [(ACCOUNT_A, &a, 1), (ACCOUNT_B, &b, 2)] {
        apple_mailbox(&src, &format!("V10/{account}/INBOX.mbox"));
        put(
            &src,
            &format!("V10/{account}/INBOX.mbox/Messages/{n}.emlx"),
            &emlx(m, 1),
        );
    }
    let w = walk(&src);
    let accounts: Vec<Option<String>> = w
        .units
        .iter()
        .map(|u| u.mail.as_ref().unwrap().account.clone())
        .collect();
    assert_eq!(accounts.len(), 2);
    assert!(
        accounts.contains(&Some(ACCOUNT_A.to_string())),
        "{accounts:?}"
    );
    assert!(
        accounts.contains(&Some(ACCOUNT_B.to_string())),
        "{accounts:?}"
    );
    let report = convert(&mail_pipeline(), &convert_opts(&src, &out)).unwrap();
    assert_eq!(report.summary.read, 2, "{report:?}");
    let lines = journal(&report.run_dir);
    for (account, m) in [(ACCOUNT_A, &a), (ACCOUNT_B, &b)] {
        let key = emlx_key(m);
        let doc = std::fs::read_to_string(out.join(format!("mail/{key}.md"))).unwrap();
        let want = format!("mail_account: \"{account}\"");
        assert!(doc.lines().any(|l| l == want), "{doc}");
        // The folder stays the mailbox alone.
        assert!(
            doc.lines().any(|l| l == "mail_folders: [\"INBOX\"]"),
            "{doc}"
        );
        let line = last(&lines, &format!("src/V10/{account}/INBOX.mbox/{key}"));
        assert_eq!(
            line.mail.as_ref().and_then(|m| m.account.as_deref()),
            Some(account)
        );
    }
}

#[test]
fn a_single_apple_mailbox_has_no_account() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("Work.mbox");
    let out = dir.path().join("out");
    put(&src, "Info.plist", plist(1).as_bytes());
    let m = mail(Some("single@example.org"), "single");
    put(
        &src,
        &format!("{BOX_DATA}/Data/Messages/1.emlx"),
        &emlx(&m, 1),
    );
    let w = walk(&src);
    assert_eq!(w.units.len(), 1, "{:#?}", w.units);
    let item = w.units[0].mail.clone().unwrap();
    // Named by the run root's folder, without `.mbox`.
    assert_eq!(item.folder, path(&["Work"]));
    assert_eq!(item.account, None);
    let report = convert(&mail_pipeline(), &convert_opts(&src, &out)).unwrap();
    assert_eq!(report.summary.read, 1, "{report:?}");
    let doc = std::fs::read_to_string(out.join(format!("mail/{}.md", emlx_key(&m)))).unwrap();
    assert!(!doc.contains("mail_account"), "{doc}");
    assert!(
        doc.lines().any(|l| l == "mail_folders: [\"Work\"]"),
        "{doc}"
    );
    // A Maildir has no account either.
    let md = dir.path().join("md");
    maildir(&md, "Mail");
    put(
        &md,
        "Mail/cur/1700000000.M1.host",
        mail(Some("md@example.org"), "md").as_bytes(),
    );
    let w = walk(&md);
    assert_eq!(w.units[0].mail.as_ref().unwrap().account, None);
}

// Fix round 1 of Task 17a-2.

/// A pipeline that reads text and mail with `limits`, without a cache.
fn pipeline_with(limits: Limits) -> Pipeline {
    let mut registry = Registry::new();
    registry.register(Box::new(rezzer_read_text::TextReader));
    registry.register(Box::new(rezzer_read_mail::MailReader));
    Pipeline::new(
        Config {
            cache: false,
            limits,
            ..Config::default()
        },
        registry,
    )
}

/// The last line of every address in the journal of `run_dir`.
fn final_lines(run_dir: &Path) -> std::collections::BTreeMap<String, rezzer_collection::Entry> {
    journal(run_dir)
        .into_iter()
        .map(|e| (e.address.clone(), e))
        .collect()
}

/// The not-read lines of the journal's final state: (address, why).
fn not_read_lines(run_dir: &Path) -> Vec<(String, String)> {
    final_lines(run_dir)
        .into_values()
        .filter(|e| e.kind == rezzer_collection::JournalKind::NotRead)
        .map(|e| (e.address, e.why.unwrap_or_default()))
        .collect()
}

#[test]
fn a_depth_loss_stays_with_a_carried_mailbox() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    apple_mailbox(&src, "Box.mbox");
    let m = mail(Some("deep@example.org"), "deep");
    put(&src, "Box.mbox/Messages/1.emlx", &emlx(&m, 1));
    let limits = Limits {
        max_walk_depth: 1,
        ..Limits::default()
    };
    let opts = convert_opts(&src, &out);
    for run in 1..=3 {
        let r = convert(&pipeline_with(limits.clone()), &opts).unwrap();
        // Info.plist and the Messages folder past the depth.
        assert_eq!(r.summary.not_read, 2, "run {run}: {r:?}");
        let lines = not_read_lines(&r.run_dir);
        assert!(
            lines
                .iter()
                .any(|(a, why)| a == "src/Box.mbox//Messages" && why.contains("deeper than 1")),
            "run {run}: {lines:?}"
        );
    }
}

#[test]
fn parts_folders_that_are_not_listed_are_named() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    apple_mailbox(root, "Box.mbox");
    put(
        root,
        "Box.mbox/Messages/5.partial.emlx",
        &emlx(&partial_message(), 1),
    );
    put(root, "Box.mbox/Attachments/5/2/deep/big.txt", b"deep part");
    let walk_with = |depth: u32| {
        let limits = Limits {
            max_walk_depth: depth,
            ..Limits::default()
        };
        let folder = Folder::open(root).unwrap().unwrap();
        walk_folder(&folder, "run", &limits, &WalkOptions::default()).unwrap()
    };
    // `Box.mbox/Attachments/5/2/deep` is five folders down: cut at a depth of 4, named.
    let w = walk_with(4);
    assert_eq!(w.units.len(), 1);
    let lost = losses(&w);
    assert!(
        lost.iter()
            .any(|(a, why)| *a == "run/Box.mbox/deep" && why.contains("deeper than 4")),
        "{lost:?}"
    );
    // At a depth of 5 it is listed: no such line.
    let w = walk_with(5);
    assert!(
        !losses(&w).iter().any(|(_, why)| why.contains("deeper")),
        "{:?}",
        losses(&w)
    );
}

#[cfg(unix)]
#[test]
fn a_parts_folder_that_cannot_be_opened_is_named() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    apple_mailbox(root, "Box.mbox");
    put(
        root,
        "Box.mbox/Messages/5.partial.emlx",
        &emlx(&partial_message(), 1),
    );
    put(root, "Box.mbox/Attachments/5/2/big.txt", b"part");
    let part = root.join("Box.mbox/Attachments/5/2");
    std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o000)).unwrap();
    let w = walk(root);
    std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o755)).unwrap();
    let lost = losses(&w);
    assert!(
        lost.iter()
            .any(|(a, why)| *a == "run/Box.mbox/2" && why.contains("permission denied")),
        "{lost:?}"
    );
    assert_eq!(w.unknown_levels, ["run/Box.mbox"]);
}

#[test]
fn a_child_of_an_mbox_run_root_is_below_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Foo.mbox");
    put(&root, "Info.plist", plist(1).as_bytes());
    let own = mail(Some("own@example.org"), "own");
    let child = mail(Some("child@example.org"), "child");
    put(&root, "Messages/1.emlx", &emlx(&own, 1));
    apple_mailbox(&root, "B.mbox");
    put(&root, "B.mbox/Messages/2.emlx", &emlx(&child, 1));
    let w = walk(&root);
    let folder = |address: &str| unit(&w, address).mail.as_ref().unwrap().folder.clone();
    assert_eq!(folder(&format!("run/{}", emlx_key(&own))), path(&["Foo"]));
    assert_eq!(
        folder(&format!("run/B.mbox/{}", emlx_key(&child))),
        path(&["Foo", "B"])
    );
    let title = w
        .levels
        .iter()
        .find(|l| l.address == "run/B.mbox")
        .map(|l| l.title.as_str());
    assert_eq!(title, Some("Foo/B"));
}

#[test]
fn a_named_account_folder_gives_no_mail_account() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let named = "IMAP-anne@example.org";
    apple_mailbox(root, &format!("V10/{ACCOUNT_A}/INBOX.mbox"));
    let u = mail(Some("u@example.org"), "u");
    let n = mail(Some("n@example.org"), "n");
    put(
        root,
        &format!("V10/{ACCOUNT_A}/INBOX.mbox/Messages/1.emlx"),
        &emlx(&u, 1),
    );
    apple_mailbox(root, &format!("V10/{named}/INBOX.mbox"));
    put(
        root,
        &format!("V10/{named}/INBOX.mbox/Messages/2.emlx"),
        &emlx(&n, 1),
    );
    let w = walk(root);
    let item = |address: String| unit(&w, &address).mail.clone().unwrap();
    let a = item(format!("run/V10/{ACCOUNT_A}/INBOX.mbox/{}", emlx_key(&u)));
    assert_eq!(a.account.as_deref(), Some(ACCOUNT_A));
    let b = item(format!("run/V10/{named}/INBOX.mbox/{}", emlx_key(&n)));
    // A named folder may hold an address: never an account, it stays a folder segment.
    assert_eq!(b.account, None);
    assert_eq!(b.folder, path(&[named, "INBOX"]));
    // A store whose V10 holds no UUID folder at all: no account either.
    let other = tempfile::tempdir().unwrap();
    apple_mailbox(other.path(), &format!("V10/{named}/INBOX.mbox"));
    put(
        other.path(),
        &format!("V10/{named}/INBOX.mbox/Messages/2.emlx"),
        &emlx(&n, 1),
    );
    let w = walk(other.path());
    assert_eq!(w.units.len(), 1);
    assert_eq!(w.units[0].mail.as_ref().unwrap().account, None);
}

#[test]
fn a_deleted_document_of_a_carried_mailbox_is_written_back() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    apple_mailbox(&src, "Box.mbox");
    let m = mail(Some("back@example.org"), "back");
    put(&src, "Box.mbox/Messages/1.emlx", &emlx(&m, 1));
    let opts = convert_opts(&src, &out);
    convert(&mail_pipeline(), &opts).unwrap();
    let doc = out.join(format!("mail/{}.md", emlx_key(&m)));
    let bytes = std::fs::read(&doc).unwrap();
    std::fs::remove_file(&doc).unwrap();
    let again = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&again), (1, 0, 0), "{again:?}");
    assert_eq!(std::fs::read(&doc).unwrap(), bytes);
}

#[test]
fn a_message_that_was_not_read_is_tried_again() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    apple_mailbox(&src, "Box.mbox");
    let m = mail(Some("retry@example.org"), "retry");
    put(&src, "Box.mbox/Messages/1.emlx", &emlx(&m, 1));
    let mut opts = convert_opts(&src, &out);
    opts.hooks.open_error = Some(Arc::new(|_: &str| Some("injected".to_string())));
    let first = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(first.summary.read, 0, "{first:?}");
    opts.hooks.open_error = None;
    let (second, headers) = headers_read_by(|| convert(&mail_pipeline(), &opts).unwrap());
    assert_eq!(counts(&second), (1, 0, 0), "{second:?}");
    #[cfg(debug_assertions)]
    assert!(headers.is_some_and(|n| n > 0), "walked again: {headers:?}");
}

#[test]
fn a_part_file_changed_in_place_reads_the_message_again() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    apple_mailbox(&src, "Box.mbox");
    put(
        &src,
        "Box.mbox/Messages/77.partial.emlx",
        &emlx(&partial_message(), 1),
    );
    let p = "Box.mbox/Attachments/77/2/big.txt";
    put(&src, p, b"The picture is a forty byte long text.\r\n");
    touch(&src, p, 0);
    let opts = convert_opts(&src, &out);
    assert_eq!(convert(&mail_pipeline(), &opts).unwrap().summary.read, 1);
    assert_eq!(
        counts(&convert(&mail_pipeline(), &opts).unwrap()),
        (0, 1, 0)
    );
    // The same size, new bytes and a new time.
    put(&src, p, b"THE picture is a forty byte long text.\r\n");
    touch(&src, p, 60);
    let third = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&third), (1, 0, 0), "{third:?}");
}

#[test]
fn a_mailbox_frame_note_reads_as_the_file_note() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    apple_mailbox(&src, "Box.mbox");
    let m = mail(Some("tail@example.org"), "tail");
    let mut file = format!("{}\n", m.len()).into_bytes();
    file.extend_from_slice(m.as_bytes());
    file.extend_from_slice(b"not a property list\n");
    put(&src, "Box.mbox/Messages/1.emlx", &file);
    let report = convert(&mail_pipeline(), &convert_opts(&src, &out)).unwrap();
    assert_eq!(report.summary.read, 1, "{report:?}");
    let doc = std::fs::read_to_string(out.join(format!("mail/{}.md", emlx_key(&m)))).unwrap();
    assert!(
        doc.contains(
            "emlx: the bytes after the counted message are no property list: the count may be \
             wrong, the message may be cut"
        ),
        "{doc}"
    );
}

// Fix round 2 of Task 17a-2.

/// The not-read lines of the journal's final state as (source, why), sorted.
fn not_read_sources(run_dir: &Path) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = final_lines(run_dir)
        .into_values()
        .filter(|e| e.kind == rezzer_collection::JournalKind::NotRead)
        .map(|e| (e.source, e.why.unwrap_or_default()))
        .collect();
    out.sort();
    out
}

#[test]
fn a_read_loss_stays_with_a_carried_mailbox() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    apple_mailbox(&src, "Box.mbox");
    put(
        &src,
        "Box.mbox/Messages/1.emlx",
        &emlx(&mail(Some("fine@example.org"), "fine"), 1),
    );
    put(&src, "Box.mbox/Messages/2.emlx", b"no count line\n");
    let opts = convert_opts(&src, &out);
    let mut first = Vec::new();
    for run in 1..=3 {
        let r = convert(&mail_pipeline(), &opts).unwrap();
        let expect = if run == 1 { (1, 0, 0) } else { (0, 1, 0) };
        assert_eq!(counts(&r), expect, "run {run}: {r:?}");
        // Info.plist and the message without a count line.
        assert_eq!(r.summary.not_read, 2, "run {run}: {r:?}");
        let lines = not_read_sources(&r.run_dir);
        assert!(
            lines
                .iter()
                .any(|(s, why)| s == "Box.mbox/Messages/2.emlx" && why.contains("no byte count")),
            "run {run}: {lines:?}"
        );
        if run == 1 {
            first = lines;
        } else {
            assert_eq!(lines, first, "run {run}");
        }
    }
}

#[cfg(unix)]
#[test]
fn losses_of_one_name_in_two_folders_stay_once_each() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    apple_mailbox(&src, "Box.mbox");
    let one = format!("Box.mbox/{ACCOUNT_A}/Data/Messages");
    let two = format!("Box.mbox/{ACCOUNT_B}/Data/Messages");
    put(
        &src,
        &format!("{one}/1.emlx"),
        &emlx(&mail(Some("one@example.org"), "one"), 1),
    );
    // A link and a message without a count line, both named 3.emlx.
    std::os::unix::fs::symlink("/nonexistent", src.join(&one).join("3.emlx")).unwrap();
    put(&src, &format!("{two}/3.emlx"), b"no count line\n");
    let opts = convert_opts(&src, &out);
    for run in 1..=3 {
        let r = convert(&mail_pipeline(), &opts).unwrap();
        assert_eq!(r.summary.not_read, 3, "run {run}: {r:?}");
        let lines: Vec<(String, String)> = not_read_sources(&r.run_dir)
            .into_iter()
            .filter(|(s, _)| s.ends_with("3.emlx"))
            .collect();
        assert_eq!(lines.len(), 2, "run {run}: {lines:?}");
        assert_eq!(lines[0].0, format!("{one}/3.emlx"), "run {run}: {lines:?}");
        assert!(lines[0].1.contains("symbolic link"), "run {run}: {lines:?}");
        assert_eq!(lines[1].0, format!("{two}/3.emlx"), "run {run}: {lines:?}");
        assert!(lines[1].1.contains("no byte count"), "run {run}: {lines:?}");
    }
}

// Task 17b-1: mbox files as mailboxes and the copy order.

/// One message of an mbox: a separator line, then a mail with the Message-ID `id`, the
/// topmost Received date `received` and the body `body`, closed by an empty line so a message
/// appended after it leaves its bytes as they are.
fn mbox_message(id: &str, received: &str, body: &str) -> String {
    format!(
        "From anne@example.org Mon Jan  1 10:00:00 2024\n\
         Received: from mx.example.org by mail.example.org; {received}\n\
         From: Anne <anne@example.org>\n\
         To: bert@example.org\n\
         Subject: mbox mail\n\
         Date: Mon, 1 Jan 2024 10:00:00 +0200\n\
         Message-ID: <{id}>\n\
         Content-Type: text/plain; charset=utf-8\n\n\
         {body}\n\n"
    )
}

/// The message `mbox_message` makes, as a reader gets it: without its separator line and
/// without the empty line at its end, which belongs to the next separator.
fn contents(message: &str) -> &str {
    let all = &message[message.find('\n').unwrap() + 1..];
    all.strip_suffix('\n')
        .filter(|rest| rest.ends_with('\n'))
        .unwrap_or(all)
}

/// Bytes the mbox splits of this thread read so far; `None` in a release build.
fn split_by<T>(f: impl FnOnce() -> T) -> (T, Option<u64>) {
    let before = rezzer_collection::mbox_bytes_split();
    let got = f();
    let after = rezzer_collection::mbox_bytes_split();
    (got, before.zip(after).map(|(b, a)| a - b))
}

/// The unit lines under `level` that own outputs, and those of copies that were not read
/// (`same_as`, no outputs): one mail read once has one of the first and none of its copies
/// owns anything.
fn owners_and_copies(run_dir: &Path, level: &str) -> (usize, usize) {
    let lines = final_lines(run_dir);
    let under: Vec<&rezzer_collection::Entry> = lines
        .values()
        .filter(|e| e.kind == rezzer_collection::JournalKind::Unit && e.parent == level)
        .collect();
    let copies = under
        .iter()
        .filter(|e| e.mail.as_ref().is_some_and(|m| m.same_as.is_some()))
        .inspect(|e| assert!(e.outputs.is_empty(), "{e:?}"))
        .count();
    (under.len() - copies, copies)
}

/// The unit lines of the journal's final state under the level `level`: (address, stamp).
fn units_under(run_dir: &Path, level: &str) -> Vec<(String, String)> {
    final_lines(run_dir)
        .into_values()
        .filter(|e| e.kind == rezzer_collection::JournalKind::Unit && e.parent == level)
        .map(|e| (e.address, e.stamp))
        .collect()
}

/// The frontmatter value of `key` in the document of the mail `key_of`.
fn doc_of(out: &Path, key: &str) -> String {
    std::fs::read_to_string(out.join(format!("mail/{key}.md")))
        .unwrap_or_else(|e| panic!("no document of {key}: {e}"))
}

#[test]
fn delivery_dates_compare_as_instants() {
    // 10:00 at +0200 is 08:00 UTC: earlier than 09:30 at +0000, although its clock reads later.
    let early = mbox_message(
        "instants@example.org",
        "Mon, 1 Jan 2024 10:00:00 +0200",
        "the early copy",
    );
    let late = mbox_message(
        "instants@example.org",
        "Mon, 1 Jan 2024 09:30:00 +0000",
        "the late copy",
    );
    // Either file order: the walk order never picks the copy.
    for (n, file) in [format!("{late}{early}"), format!("{early}{late}")]
        .iter()
        .enumerate()
    {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        let out = dir.path().join("out");
        put(&src, "Inbox", file.as_bytes());
        let r = convert(&mail_pipeline(), &convert_opts(&src, &out)).unwrap();
        assert_eq!(r.summary.read, 1, "order {n}: {r:?}");
        let doc = doc_of(&out, &key_of(contents(&early)));
        assert!(doc.contains("the early copy"), "order {n}: {doc}");
        assert!(!doc.contains("the late copy"), "order {n}: {doc}");
    }
}

#[test]
fn mbox_messages_are_units_by_hash() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    let a = mbox_message("a@example.org", "Mon, 1 Jan 2024 08:00:00 +0000", "one");
    // A quoted `>From ` body line: the hash is over the unquoted contents.
    let b = mbox_message(
        "b@example.org",
        "Mon, 1 Jan 2024 08:00:00 +0000",
        "two\n>From here on",
    );
    put(&src, "Inbox", format!("{a}{b}").as_bytes());
    let r = convert(&mail_pipeline(), &convert_opts(&src, &out)).unwrap();
    assert_eq!(counts(&r), (2, 0, 0), "{r:?}");
    let unquoted_b = contents(&b).replace(">From here", "From here");
    let mut want = vec![
        (
            format!("src/Inbox/{}", key_of(contents(&a))),
            format!("m:{}", sha256_hex(contents(&a).as_bytes())),
        ),
        (
            format!("src/Inbox/{}", key_of(&unquoted_b)),
            format!("m:{}", sha256_hex(unquoted_b.as_bytes())),
        ),
    ];
    want.sort();
    assert_eq!(units_under(&r.run_dir, "src/Inbox"), want);
    let lines = final_lines(&r.run_dir);
    let line = &lines[&want[0].0];
    // No byte position in the source: a message keeps its source when others come or go.
    assert!(line.source.starts_with("Inbox/"), "{line:?}");
    assert!(!line.source.contains('#'), "{line:?}");
    let doc = doc_of(&out, &key_of(&unquoted_b));
    let tags = doc.lines().find(|l| l.starts_with("tags:")).unwrap();
    assert!(tags.contains("\"mbox\""), "{tags}");
    assert!(tags.contains("\"folder-inbox\""), "{tags}");
    assert!(doc.contains("From here on"), "{doc}");
    assert!(!doc.contains(">From here on"), "{doc}");
}

#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn two_copies_in_one_mailbox_fold_into_one_line() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    // The earlier delivery is the primary in both mailboxes. Only the other copy comes and goes
    // below, so the primary's own bytes and place never change and only the copies part of its
    // stamp can read it again.
    let one = mbox_message(
        "fold@example.org",
        "Mon, 1 Jan 2024 07:00:00 +0000",
        "first",
    );
    let two = mbox_message(
        "fold@example.org",
        "Mon, 1 Jan 2024 08:00:00 +0000",
        "second",
    );
    let key = key_of(contents(&one));
    put(&src, "Inbox", format!("{one}{two}").as_bytes());
    // A Maildir with two copies of one Message-ID under two unique names.
    let m1 = contents(&mbox_message(
        "md-fold@example.org",
        "Mon, 1 Jan 2024 07:00:00 +0000",
        "one",
    ))
    .to_string();
    let m2 = contents(&mbox_message(
        "md-fold@example.org",
        "Mon, 1 Jan 2024 08:00:00 +0000",
        "two",
    ))
    .to_string();
    maildir(&src, "Mail");
    put(&src, "Mail/cur/1700000001.M1.host:2,S", m1.as_bytes());
    put(&src, "Mail/cur/1700000002.M1.host:2,S", m2.as_bytes());
    let opts = convert_opts(&src, &out);
    let hashed_before = rezzer_collection::messages_hashed();
    let r = convert(&mail_pipeline(), &opts).unwrap();
    let hashed = hashed_before
        .zip(rezzer_collection::messages_hashed())
        .map(|(b, a)| a - b);
    assert_eq!(counts(&r), (2, 0, 0), "{r:?}");
    assert_eq!(r.summary.not_read, 0, "{r:?}");
    assert_eq!(units_under(&r.run_dir, "src/Inbox").len(), 1);
    assert_eq!(units_under(&r.run_dir, "src/Mail").len(), 1);
    if let Some(n) = hashed {
        assert_eq!(n, 2, "both Maildir copies are hashed to order them");
    }
    let (doc_box, doc_dir) = (doc_of(&out, &key), doc_of(&out, &key_of(&m1)));
    assert!(doc_box.contains("first"), "{doc_box}");
    assert!(doc_dir.contains("one"), "{doc_dir}");
    for doc in [doc_box, doc_dir] {
        assert!(doc.contains("mail_copies: 2\n"), "{doc}");
        assert!(doc.contains("mail_copies_differ: true\n"), "{doc}");
    }
    // The other copy goes: the document no longer says two copies.
    put(&src, "Inbox", one.as_bytes());
    std::fs::remove_file(src.join("Mail/cur/1700000002.M1.host:2,S")).unwrap();
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (2, 0, 0), "{r:?}");
    for k in [key.clone(), key_of(&m1)] {
        let doc = doc_of(&out, &k);
        assert!(!doc.contains("mail_copies"), "{doc}");
    }
    // It comes again: read again, two copies.
    put(&src, "Inbox", format!("{one}{two}").as_bytes());
    put(&src, "Mail/cur/1700000002.M1.host:2,S", m2.as_bytes());
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (2, 0, 0), "{r:?}");
    for k in [key.clone(), key_of(&m1)] {
        assert!(doc_of(&out, &k).contains("mail_copies: 2\n"));
    }
}

#[test]
fn deleting_an_earlier_message_rereads_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    let msgs: Vec<String> = (0..3)
        .map(|n| {
            mbox_message(
                &format!("del{n}@example.org"),
                "Mon, 1 Jan 2024 08:00:00 +0000",
                &format!("body {n}"),
            )
        })
        .collect();
    put(&src, "Inbox", msgs.concat().as_bytes());
    let opts = convert_opts(&src, &out);
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (3, 0, 0), "{r:?}");
    put(&src, "Inbox", msgs[1..].concat().as_bytes());
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (0, 2, 1), "{r:?}");
    assert!(
        !out.join(format!("mail/{}.md", key_of(contents(&msgs[0]))))
            .exists()
    );
    assert!(
        out.join(format!("mail/{}.md", key_of(contents(&msgs[1]))))
            .exists()
    );
}

#[test]
fn appended_mail_converts_only_the_new_message() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    let msgs: Vec<String> = (0..3)
        .map(|n| {
            mbox_message(
                &format!("app{n}@example.org"),
                "Mon, 1 Jan 2024 08:00:00 +0000",
                &format!("body {n}"),
            )
        })
        .collect();
    put(&src, "Inbox", msgs[..2].concat().as_bytes());
    let opts = convert_opts(&src, &out);
    let (r, split) = split_by(|| convert(&mail_pipeline(), &opts).unwrap());
    #[cfg(debug_assertions)]
    assert!(split.is_some(), "a debug build counts split bytes");
    assert_eq!(counts(&r), (2, 0, 0), "{r:?}");
    if let Some(n) = split {
        assert_eq!(
            n,
            msgs[..2].concat().len() as u64,
            "the first run splits the file"
        );
    }
    put(&src, "Inbox", msgs.concat().as_bytes());
    let (r, split) = split_by(|| convert(&mail_pipeline(), &opts).unwrap());
    assert_eq!(counts(&r), (1, 2, 0), "{r:?}");
    if let Some(n) = split {
        assert_eq!(
            n,
            msgs.concat().len() as u64,
            "a changed file is split again"
        );
    }
    assert!(
        out.join(format!("mail/{}.md", key_of(contents(&msgs[2]))))
            .exists()
    );
    // Unchanged: not split at all.
    let (r, split) = split_by(|| convert(&mail_pipeline(), &opts).unwrap());
    assert_eq!(counts(&r), (0, 3, 0), "{r:?}");
    if let Some(n) = split {
        assert_eq!(n, 0, "an unchanged mbox is not split again");
    }
}

/// An append written as an empty line and the new message after a last message that ends in
/// one newline (the shape of Python's `mailbox`): the empty line belongs to the new separator,
/// so the old message keeps its bytes and only the new one is read.
#[test]
fn an_append_after_one_newline_reads_only_the_new_message() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    let msgs: Vec<String> = (0..2)
        .map(|n| {
            let m = mbox_message(
                &format!("py{n}@example.org"),
                "Mon, 1 Jan 2024 08:00:00 +0000",
                &format!("body {n}"),
            );
            // Ends in one newline, no empty line after it.
            m.strip_suffix('\n').unwrap().to_string()
        })
        .collect();
    put(&src, "Inbox", msgs[0].as_bytes());
    let opts = convert_opts(&src, &out);
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (1, 0, 0), "{r:?}");
    put(
        &src,
        "Inbox",
        format!("{}\n{}", msgs[0], msgs[1]).as_bytes(),
    );
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (1, 1, 0), "{r:?}");
    assert!(
        out.join(format!("mail/{}.md", key_of(contents(&msgs[1]))))
            .exists()
    );
}

#[test]
fn oversized_is_a_not_read_line_and_undated_is_an_info_loss() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    let undated = mbox_message(
        "undated@example.org",
        "Mon, 1 Jan 2024 08:00:00 +0000",
        "first line\nFrom the start of the week on, we meet",
    );
    let big = mbox_message(
        "big@example.org",
        "Mon, 1 Jan 2024 08:00:00 +0000",
        &"x".repeat(5000),
    );
    // A relaxed separator (no seconds) right after a body line: kept as text.
    let merged = mbox_message(
        "merged@example.org",
        "Mon, 1 Jan 2024 08:00:00 +0000",
        "first line\nFrom anne@example.org Mon Jan  1 10:00 2024\nmore",
    );
    // Bytes before the first separator; the file still starts like an mbox (detection asks a
    // `From ` line and a header block), but this line has no date. Line 5 is a relaxed
    // separator after a text line: it may start a message, said in the preamble's one line.
    let preamble = "From the archive, no date\nX-Note: kept\n\nsome words\n\
                    From anne@example.org Mon Jan  1 10:00 2024\nmore\n\n";
    let file = format!("{preamble}{undated}{big}{merged}");
    put(&src, "Inbox", file.as_bytes());
    let limits = Limits {
        max_file_bytes: 2000,
        ..Limits::default()
    };
    let opts = convert_opts(&src, &out);
    let mut first = Vec::new();
    for run in 1..=3 {
        let (r, split) = split_by(|| convert(&pipeline_with(limits.clone()), &opts).unwrap());
        let expect = if run == 1 { (2, 0, 0) } else { (0, 2, 0) };
        assert_eq!(counts(&r), expect, "run {run}: {r:?}");
        if run > 1
            && let Some(n) = split
        {
            assert_eq!(n, 0, "run {run} carries the mbox");
        }
        // The preamble and the message over the limit.
        assert_eq!(r.summary.not_read, 2, "run {run}: {r:?}");
        let lines = not_read_lines(&r.run_dir);
        assert!(
            lines.iter().any(|(_, why)| why.contains("message 2")
                && why.contains(&format!("{} bytes", big.len()))
                && why.contains("max_file_bytes (2000 bytes)")),
            "run {run}: {lines:?}"
        );
        let before = format!("{} bytes before the first separator", preamble.len());
        assert!(
            lines.iter().any(|(_, why)| why.contains(&before)
                && why.contains("1 line in them may start a message (the first is line 5)")
                && why.contains("possible separator kept as text, messages may be merged")),
            "run {run}: {lines:?}"
        );
        if run == 1 {
            first = lines;
        } else {
            assert_eq!(lines, first, "run {run}");
        }
    }
    let doc = doc_of(&out, &key_of(contents(&undated)));
    assert!(
        doc.contains("a body line starting with From has no date and was kept as text"),
        "{doc}"
    );
    assert!(doc.contains("From the start of the week"), "{doc}");
    let doc = doc_of(&out, &key_of(contents(&merged)));
    assert!(
        doc.contains("possible separator kept as text, messages may be merged"),
        "{doc}"
    );
}

#[test]
fn without_the_mail_reader_an_mbox_is_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    let m = mbox_message(
        "plain@example.org",
        "Mon, 1 Jan 2024 08:00:00 +0000",
        "body",
    );
    put(&src, "Inbox", m.as_bytes());
    let mut registry = Registry::new();
    registry.register(Box::new(rezzer_read_text::TextReader));
    let pipeline = Pipeline::new(
        Config {
            cache: false,
            ..Config::default()
        },
        registry,
    );
    let r = convert(&pipeline, &convert_opts(&src, &out)).unwrap();
    let lines = final_lines(&r.run_dir);
    let line = &lines["src/Inbox"];
    assert_ne!(line.kind, rezzer_collection::JournalKind::Level, "{line:?}");
    assert!(!out.join("mail").exists());
}

#[test]
fn a_thunderbird_mbox_gives_its_account() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    let a = mbox_message("tb@example.org", "Mon, 1 Jan 2024 08:00:00 +0000", "tb");
    let b = mbox_message(
        "loose@example.org",
        "Mon, 1 Jan 2024 08:00:00 +0000",
        "loose",
    );
    put(&src, "Mail/Local Folders/Inbox", a.as_bytes());
    put(&src, "Mail/Local Folders/Inbox.msf", b"placeholder\n");
    put(&src, "Other/Inbox", b.as_bytes());
    convert(&mail_pipeline(), &convert_opts(&src, &out)).unwrap();
    let doc = doc_of(&out, &key_of(contents(&a)));
    assert!(doc.contains("mail_account: \"Local Folders\""), "{doc}");
    assert!(doc.contains("\"folder-inbox\""), "{doc}");
    // A plain folder of mbox files shows no account.
    let doc = doc_of(&out, &key_of(contents(&b)));
    assert!(!doc.contains("mail_account"), "{doc}");
}

/// The account of a Thunderbird mbox is the folder right under the profile's `Mail` or
/// `ImapMail` folder; any other folder that holds `.msf` indexes is no account (a user's own
/// folder may be named by an address), and a `.sbd` folder is a mail folder, never one.
#[test]
fn a_thunderbird_account_is_only_under_mail_or_imapmail() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    let cases = [
        ("Mail/Local Folders/Inbox.sbd/Sub", Some("Local Folders")),
        ("ImapMail/imap.example.org/INBOX", Some("imap.example.org")),
        ("Backup/jordi@example.org/Inbox", None),
        ("Mail/Archive.sbd/Inbox", None),
        ("Mail/jordi@example.org/Inbox", None),
    ];
    let mut mails = Vec::new();
    for (n, (rel, _)) in cases.iter().enumerate() {
        let m = mbox_message(
            &format!("acct{n}@example.org"),
            "Mon, 1 Jan 2024 08:00:00 +0000",
            &format!("body {n}"),
        );
        put(&src, rel, m.as_bytes());
        put(&src, &format!("{rel}.msf"), b"placeholder\n");
        mails.push(m);
    }
    put(&src, "Mail/Local Folders/Inbox", b"");
    put(&src, "Mail/Local Folders/Inbox.msf", b"placeholder\n");
    convert(&mail_pipeline(), &convert_opts(&src, &out)).unwrap();
    for ((rel, account), m) in cases.iter().zip(&mails) {
        let doc = doc_of(&out, &key_of(contents(m)));
        match account {
            Some(name) => assert!(
                doc.contains(&format!("mail_account: \"{name}\"")),
                "{rel}: {doc}"
            ),
            None => assert!(!doc.contains("mail_account"), "{rel}: {doc}"),
        }
    }
}

#[test]
fn an_mbox_message_without_message_id_gets_the_key_of_its_read() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    let with = mbox_message("with@example.org", "Mon, 1 Jan 2024 08:00:00 +0000", "with");
    let without = mbox_message(
        "x",
        "Mon, 1 Jan 2024 08:00:00 +0000",
        "without\n>From a quote",
    )
    .replace("Message-ID: <x>\n", "");
    put(&src, "Inbox", format!("{with}{without}").as_bytes());
    let r = convert(&mail_pipeline(), &convert_opts(&src, &out)).unwrap();
    assert_eq!(counts(&r), (2, 0, 0), "{r:?}");
    let unquoted = contents(&without).replace(">From a quote", "From a quote");
    let key = key_of(&unquoted);
    assert!(
        units_under(&r.run_dir, "src/Inbox")
            .iter()
            .any(|(a, _)| *a == format!("src/Inbox/{key}")),
        "{:?}",
        units_under(&r.run_dir, "src/Inbox")
    );
    assert!(doc_of(&out, &key).contains("From a quote"));
}

#[test]
fn the_entry_limit_counts_mbox_messages() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    let msgs: String = (0..3)
        .map(|n| {
            mbox_message(
                &format!("lim{n}@example.org"),
                "Mon, 1 Jan 2024 08:00:00 +0000",
                "x",
            )
        })
        .collect();
    put(&src, "Inbox", msgs.as_bytes());
    let opts = convert_opts(&src, &out);
    let limits = |max| Limits {
        max_container_entries: max,
        ..Limits::default()
    };
    // Two of three messages: one line names the rest, and the mbox is split again next time.
    for run in 1..=2 {
        let (r, split) = split_by(|| convert(&pipeline_with(limits(2)), &opts).unwrap());
        assert_eq!(units_under(&r.run_dir, "src/Inbox").len(), 2, "run {run}");
        let lines = not_read_lines(&r.run_dir);
        assert!(
            lines
                .iter()
                .any(|(a, why)| a == "src/Inbox//" && why.contains("more messages in Inbox")),
            "run {run}: {lines:?}"
        );
        if let Some(n) = split {
            assert!(n > 0, "run {run}: a cut mbox keeps no stamp");
        }
    }
    // Room for all three: no such line.
    let r = convert(&pipeline_with(limits(3)), &opts).unwrap();
    assert_eq!(units_under(&r.run_dir, "src/Inbox").len(), 3);
    assert!(
        !not_read_lines(&r.run_dir)
            .iter()
            .any(|(_, why)| why.contains("more messages")),
    );
}

#[test]
fn a_deleted_document_of_an_unchanged_mbox_is_written_back() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    let msgs: Vec<String> = (0..3)
        .map(|n| {
            mbox_message(
                &format!("back{n}@example.org"),
                "Mon, 1 Jan 2024 08:00:00 +0000",
                &format!("body {n}"),
            )
        })
        .collect();
    put(&src, "Inbox", msgs.concat().as_bytes());
    let opts = convert_opts(&src, &out);
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (3, 0, 0), "{r:?}");
    // The mbox is unchanged, one of its documents is gone: the mbox is split again (its level
    // known as an mbox from its line, never opened as an archive) and the mail written back.
    let gone = out.join(format!("mail/{}.md", key_of(contents(&msgs[1]))));
    std::fs::remove_file(&gone).unwrap();
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (1, 2, 0), "{r:?}");
    assert_eq!(r.summary.not_read, 0, "{r:?}");
    assert!(gone.exists());
    assert!(not_read_lines(&r.run_dir).is_empty());
    assert_eq!(units_under(&r.run_dir, "src/Inbox").len(), 3);
}

/// The open descriptors of this process (a test runs in its own process under nextest).
#[cfg(unix)]
fn open_descriptors() -> usize {
    std::fs::read_dir("/dev/fd").map_or(0, Iterator::count)
}

/// Many mbox files: each is closed after its split and opened again only to feed its
/// messages, so the open handles stay bounded by the workers, not by the number of files.
/// The descriptors of the process are checked only under nextest, which CI uses.
#[cfg(unix)]
#[test]
fn many_mbox_files_hold_few_handles() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    let n = 300;
    for i in 0..n {
        put(
            &src,
            &format!("Box{i:03}"),
            mbox_message(
                &format!("many{i:03}@example.org"),
                "Mon, 1 Jan 2024 08:00:00 +0000",
                "body",
            )
            .as_bytes(),
        );
    }
    let workers = 2;
    let mut opts = convert_opts(&src, &out);
    opts.workers = workers;
    let most = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = most.clone();
    opts.hooks.before_read = Some(Arc::new(move |_: &str| {
        seen.fetch_max(open_descriptors(), std::sync::atomic::Ordering::SeqCst);
    }));
    let base = open_descriptors();
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (n, 0, 0), "{r:?}");
    let most = most.load(std::sync::atomic::Ordering::SeqCst);
    // The feeder's handle and one per job in the pool (running, queued, waiting), plus the
    // files a read and the journal have open meanwhile.
    let bound = 2 * workers + 2 + 16;
    // Under cargo test the other tests of this program open files at the same time, so the
    // descriptors of the process say nothing about this run.
    if std::env::var_os("NEXTEST").is_some() {
        assert!(
            most <= base + bound,
            "{most} descriptors open, {base} before the run"
        );
    } else {
        eprintln!("descriptors not checked, the test needs nextest (one process per test)");
    }
    // The mbox handles themselves: the feeder's and one per job in the pool (running, queued,
    // waiting), with no slack.
    if let Some(handles) = rezzer_collection::mbox_handles_most() {
        assert!(
            (1..=2 * workers + 2).contains(&handles),
            "{handles} mbox handles open at once"
        );
    }
}

/// An mbox is opened to feed only when it has a message to read: a touched one whose
/// messages are all unchanged is split again but not opened again.
#[test]
fn an_mbox_without_messages_to_read_is_not_opened_to_feed() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    let a = mbox_message("touch@example.org", "Mon, 1 Jan 2024 08:00:00 +0000", "one");
    put(&src, "Inbox", a.as_bytes());
    let events = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let mut opts = convert_opts(&src, &out);
    let seen = events.clone();
    opts.hooks.events = Some(Arc::new(move |what: &str| {
        seen.lock().unwrap().push(what.to_string());
    }));
    let opened = |events: &Arc<std::sync::Mutex<Vec<String>>>| {
        let mut all = events.lock().unwrap();
        let n = all.iter().filter(|e| *e == "open mbox Inbox").count();
        all.clear();
        n
    };
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (1, 0, 0), "{r:?}");
    assert_eq!(opened(&events), 1, "opened once to feed its message");
    let file = std::fs::File::options()
        .write(true)
        .open(src.join("Inbox"))
        .unwrap();
    file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60))
        .unwrap();
    drop(file);
    let (r, split) = split_by(|| convert(&mail_pipeline(), &opts).unwrap());
    assert_eq!(counts(&r), (0, 1, 0), "{r:?}");
    if let Some(n) = split {
        assert!(n > 0, "a touched mbox is split again");
    }
    assert_eq!(opened(&events), 0, "nothing to read: not opened to feed");
}

/// The feeder puts no message bytes into the queue: a worker reads its message.
#[test]
fn the_feeder_reads_no_message() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    let all: String = (0..4)
        .map(|n| {
            mbox_message(
                &format!("queue{n}@example.org"),
                "Mon, 1 Jan 2024 08:00:00 +0000",
                &format!("body {n}"),
            )
        })
        .collect();
    put(&src, "Inbox", all.as_bytes());
    let before = rezzer_collection::mbox_message_bytes_read();
    let r = convert(&mail_pipeline(), &convert_opts(&src, &out)).unwrap();
    let after = rezzer_collection::mbox_message_bytes_read();
    assert_eq!(counts(&r), (4, 0, 0), "{r:?}");
    if let (Some(before), Some(after)) = (before, after) {
        assert_eq!(after - before, 0, "the calling thread read no message");
    }
}

/// Two messages of equal length swap places in the file after the feeder opened it: their
/// reads fail the hash check and are not-read lines, no document gets the other's text, and
/// the next run reads them.
#[test]
fn a_message_changed_after_the_split_is_not_read() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    let msgs: Vec<String> = (0..6)
        .map(|n| {
            mbox_message(
                &format!("swap{n}@example.org"),
                "Mon, 1 Jan 2024 08:00:00 +0000",
                &format!("body {n}"),
            )
        })
        .collect();
    let path = src.join("Inbox");
    put(&src, "Inbox", msgs.concat().as_bytes());
    let mut swapped = msgs.clone();
    swapped.swap(4, 5);
    let swapped = swapped.concat();
    let mut opts = convert_opts(&src, &out);
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let once = done.clone();
    let target = path.clone();
    opts.hooks.before_read = Some(Arc::new(move |_: &str| {
        if !once.swap(true, std::sync::atomic::Ordering::SeqCst) {
            // In place: the same file, the same length.
            use std::io::Write;
            let mut f = std::fs::File::options().write(true).open(&target).unwrap();
            f.write_all(swapped.as_bytes()).unwrap();
        }
    }));
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (4, 0, 0), "{r:?}");
    let lines = not_read_lines(&r.run_dir);
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        lines
            .iter()
            .all(|(_, why)| why.contains("the message changed")),
        "{lines:?}"
    );
    for (n, m) in msgs.iter().enumerate() {
        let doc = out.join(format!("mail/{}.md", key_of(contents(m))));
        if let Ok(text) = std::fs::read_to_string(&doc) {
            for other in (0..6).filter(|o| *o != n) {
                assert!(!text.contains(&format!("body {other}")), "{n}: {text}");
            }
        }
    }
    let r = convert(&mail_pipeline(), &convert_opts(&src, &out)).unwrap();
    assert_eq!(counts(&r), (2, 4, 0), "{r:?}");
    assert!(not_read_lines(&r.run_dir).is_empty());
}

/// An mbox replaced by another file between the split and the feed (same bytes, size and
/// time, another inode, as a compaction leaves it): its messages are not-read lines, the run
/// goes on, and the next run reads them.
#[cfg(unix)]
#[test]
fn an_mbox_replaced_after_the_split_is_not_read() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    let mbox = |name: &str, count: usize| -> String {
        (0..count)
            .map(|n| {
                mbox_message(
                    &format!("{name}{n}@example.org"),
                    "Mon, 1 Jan 2024 08:00:00 +0000",
                    &format!("body {n}"),
                )
            })
            .collect()
    };
    put(&src, "A", mbox("a", 10).as_bytes());
    let b = mbox("b", 3);
    put(&src, "B", b.as_bytes());
    let mut opts = convert_opts(&src, &out);
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let once = done.clone();
    let (target, spare) = (src.join("B"), dir.path().join("B.new"));
    opts.hooks.before_read = Some(Arc::new(move |_: &str| {
        if !once.swap(true, std::sync::atomic::Ordering::SeqCst) {
            let time = std::fs::metadata(&target).unwrap().modified().unwrap();
            std::fs::write(&spare, b.as_bytes()).unwrap();
            let f = std::fs::File::options().write(true).open(&spare).unwrap();
            f.set_modified(time).unwrap();
            drop(f);
            std::fs::rename(&spare, &target).unwrap();
        }
    }));
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (10, 0, 0), "{r:?}");
    let lines = not_read_lines(&r.run_dir);
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(
        lines
            .iter()
            .all(|(at, why)| at.starts_with("src/B/") && why.contains("changed")),
        "{lines:?}"
    );
    let r = convert(&mail_pipeline(), &convert_opts(&src, &out)).unwrap();
    assert_eq!(counts(&r), (3, 10, 0), "{r:?}");
    assert!(not_read_lines(&r.run_dir).is_empty());
}

/// The Markdown files under `root` whose text holds `needle`.
fn md_with(root: &Path, needle: &str) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    let mut todo = vec![root.to_path_buf()];
    while let Some(dir) = todo.pop() {
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                todo.push(p);
            } else if p.extension().is_some_and(|x| x == "md")
                && std::fs::read_to_string(&p).is_ok_and(|t| t.contains(needle))
            {
                found.push(p);
            }
        }
    }
    found
}

/// A text file that starts like an mbox (a `From ` line and a header) but whose split gives
/// no message stays a plain file unit: its text is converted, no loss blames a separator.
#[test]
fn a_file_whose_split_gives_no_message_keeps_its_text() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    put(
        &src,
        "notes",
        b"From the desk of Anne\nSubject: notes\n\nHello world.\n",
    );
    let r = convert(&mail_pipeline(), &convert_opts(&src, &out)).unwrap();
    assert_eq!(counts(&r), (1, 0, 0), "{r:?}");
    assert!(
        not_read_lines(&r.run_dir).is_empty(),
        "{:?}",
        not_read_lines(&r.run_dir)
    );
    let docs = md_with(&out, "Hello world.");
    let doc = std::fs::read_to_string(out.join("src/notes.md")).unwrap_or_default();
    assert!(!docs.is_empty(), "the text is converted: {doc}");
    assert!(doc.contains("format: text"), "{doc}");
    let (r, split) = split_by(|| convert(&mail_pipeline(), &convert_opts(&src, &out)).unwrap());
    assert_eq!(counts(&r), (0, 1, 0), "{r:?}");
    assert!(not_read_lines(&r.run_dir).is_empty());
    if let Some(n) = split {
        assert_eq!(n, 0, "the plain file is not split again while it stays");
    }
}

/// An mbox with a UTF-8 byte order mark before its first separator is a mailbox: split once,
/// and not split or detected again while it stays.
#[test]
fn an_mbox_with_a_byte_order_mark_is_split_once() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    let msgs: Vec<String> = (0..2)
        .map(|n| {
            mbox_message(
                &format!("bom{n}@example.org"),
                "Mon, 1 Jan 2024 08:00:00 +0000",
                &format!("body {n}"),
            )
        })
        .collect();
    put(
        &src,
        "Inbox",
        format!("\u{FEFF}{}", msgs.concat()).as_bytes(),
    );
    let opts = convert_opts(&src, &out);
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (2, 0, 0), "{r:?}");
    for m in &msgs {
        doc_of(&out, &key_of(contents(m)));
    }
    assert!(not_read_lines(&r.run_dir).is_empty());
    let (r, split) = split_by(|| convert(&mail_pipeline(), &opts).unwrap());
    assert_eq!(counts(&r), (0, 2, 0), "{r:?}");
    if let Some(n) = split {
        assert_eq!(n, 0, "an unchanged mbox is not split again");
    }
}

/// Two byte-equal copies of one mail in one mbox: two copies that do not differ. When the copy
/// that is not the primary changes and the count stays, the stamp's copies hash changes: the
/// primary is read again and its document says the copies differ now.
#[test]
fn equal_copies_do_not_differ_and_a_changed_copy_is_seen() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    let received = "Mon, 1 Jan 2024 08:00:00 +0000";
    let copy = mbox_message("twin@example.org", received, "same body");
    put(&src, "Inbox", format!("{copy}{copy}").as_bytes());
    let opts = convert_opts(&src, &out);
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (1, 0, 0), "{r:?}");
    let key = key_of(contents(&copy));
    let doc = doc_of(&out, &key);
    assert!(doc.contains("mail_copies: 2\n"), "{doc}");
    assert!(doc.contains("mail_copies_differ: false\n"), "{doc}");
    // A changed second copy whose hash sorts after the first: the first stays the primary,
    // its own stamp part stays, only the copies part tells the change.
    let own = sha256_hex(contents(&copy).as_bytes());
    let changed = (0..)
        .map(|n| mbox_message("twin@example.org", received, &format!("other body {n}")))
        .find(|m| sha256_hex(contents(m).as_bytes()) > own)
        .unwrap();
    put(&src, "Inbox", format!("{copy}{changed}").as_bytes());
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (1, 0, 0), "{r:?}");
    let doc = doc_of(&out, &key);
    assert!(doc.contains("mail_copies: 2\n"), "{doc}");
    assert!(doc.contains("mail_copies_differ: true\n"), "{doc}");
    assert!(doc.contains("same body"), "{doc}");
}

/// A file whose split finds no message is read as text with one Info loss that names the
/// lines that looked like separators; a text file that does not start like an mbox, and the
/// mails of a real mbox, get none.
#[test]
fn a_text_unit_from_a_failed_split_says_its_possible_separators() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    put(
        &src,
        "notes",
        b"From the desk of Anne\nSubject: notes\n\nHello world.\nFrom here on, prose.\n",
    );
    put(&src, "plain.txt", b"Hello world.\nFrom here on, prose.\n");
    let m = mbox_message("real@example.org", "Mon, 1 Jan 2024 08:00:00 +0000", "real");
    put(&src, "Inbox", m.as_bytes());
    let opts = convert_opts(&src, &out);
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (3, 0, 0), "{r:?}");
    let notes = std::fs::read_to_string(out.join("src/notes.md")).unwrap();
    assert!(notes.contains("losses: 1\n"), "{notes}");
    assert_eq!(
        notes
            .matches("possible mbox separators kept as text")
            .count(),
        1,
        "{notes}"
    );
    // Both text files are read; only the one that started like an mbox has the note.
    assert_eq!(md_with(&out, "From here on, prose.").len(), 2);
    assert_eq!(
        md_with(&out, "possible mbox separators"),
        vec![out.join("src/notes.md")]
    );
    let mail = doc_of(&out, &key_of(contents(&m)));
    assert!(!mail.contains("possible mbox separators"), "{mail}");
    // Unchanged: the line and its document stay.
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (0, 3, 0), "{r:?}");
    let again = std::fs::read_to_string(out.join("src/notes.md")).unwrap();
    assert_eq!(again, notes);
}

/// A text unit made from a failed mbox split stays one when it is read again although the file
/// stayed: its output was deleted, or the settings changed. Each read gives the text, the
/// format text and the one Info loss; the run after it changes nothing.
#[test]
fn a_text_unit_from_a_failed_split_stays_one_when_its_output_is_deleted() {
    text_unit_read_again("deleted");
}

#[test]
fn a_text_unit_from_a_failed_split_stays_one_when_the_settings_change() {
    text_unit_read_again("settings");
}

fn text_unit_read_again(case: &str) {
    {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        let out = dir.path().join("out");
        put(
            &src,
            "notes",
            b"From the desk of Anne\nSubject: notes\n\nHello world.\n",
        );
        let mut opts = convert_opts(&src, &out);
        let r = convert(&mail_pipeline(), &opts).unwrap();
        assert_eq!(counts(&r), (1, 0, 0), "{case}: {r:?}");
        let first = std::fs::read_to_string(out.join("src/notes.md")).unwrap();
        match case {
            "deleted" => std::fs::remove_file(out.join("src/notes.md")).unwrap(),
            _ => opts.request.part_size = Some(5000),
        }
        let check = |r: &rezzer_collection::RunReport, want: (u64, u64, u64)| {
            assert_eq!(counts(r), want, "{case}: {r:?}");
            assert!(not_read_lines(&r.run_dir).is_empty(), "{case}");
            let doc = std::fs::read_to_string(out.join("src/notes.md")).unwrap();
            assert!(doc.contains("format: text\n"), "{case}: {doc}");
            assert!(doc.contains("losses: 1\n"), "{case}: {doc}");
            assert!(doc.contains("Hello world."), "{case}: {doc}");
            assert_eq!(
                doc.matches("possible mbox separators kept as text").count(),
                1,
                "{case}: {doc}"
            );
            doc
        };
        let again = check(&convert(&mail_pipeline(), &opts).unwrap(), (1, 0, 0));
        assert_eq!(again, first, "{case}");
        let third = check(&convert(&mail_pipeline(), &opts).unwrap(), (0, 1, 0));
        assert_eq!(third, first, "{case}");
    }
}

// Task 17b-2: an mbox file as the run source, mail files in plain folders.

/// The `run.json` of the run in `run_dir`, as JSON.
fn run_json(run_dir: &Path) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(run_dir.join(".rezzer/run.json")).unwrap()).unwrap()
}

/// The names of the files in `out/mail`, sorted.
fn mail_names(out: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(out.join("mail"))
        .map(|d| {
            d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// The `tags:` line of the document `doc`.
fn tags_of(doc: &str) -> &str {
    doc.lines().find(|l| l.starts_with("tags:")).unwrap_or("")
}

#[test]
fn mbox_file_as_the_source() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    let a = mbox_message("src-a@example.org", "Mon, 1 Jan 2024 08:00:00 +0000", "one");
    let b = mbox_message("src-b@example.org", "Mon, 1 Jan 2024 09:00:00 +0000", "two");
    put(&src, "Inbox", format!("{a}{b}").as_bytes());
    // A file next to the source mbox is no part of the run.
    put(&src, "beside.txt", b"a sibling of the source, never read\n");
    let mbox = src.join("Inbox");
    assert_eq!(
        rezzer_collection::plan_run(&ConvertSource::Path(mbox.clone()), &out).unwrap(),
        "Inbox"
    );
    let opts = convert_opts(&mbox, &out);
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(r.address, "Inbox");
    assert_eq!(counts(&r), (2, 0, 0), "{r:?}");
    assert!(
        not_read_lines(&r.run_dir).is_empty(),
        "{:?}",
        not_read_lines(&r.run_dir)
    );
    let run = run_json(&r.run_dir);
    assert_eq!(run["source_kind"], "mbox", "{run}");
    // An mbox source is not hashed: an unchanged one is not read at all.
    assert!(run.get("source_sha256").is_none(), "{run}");
    let (ka, kb) = (key_of(contents(&a)), key_of(contents(&b)));
    let mut want = vec![format!("Inbox/{ka}"), format!("Inbox/{kb}")];
    want.sort();
    let units: Vec<String> = units_under(&r.run_dir, "Inbox")
        .into_iter()
        .map(|(a, _)| a)
        .collect();
    assert_eq!(units, want);
    let lines = final_lines(&r.run_dir);
    let level = &lines["Inbox"];
    assert_eq!(
        level.kind,
        rezzer_collection::JournalKind::Level,
        "{level:?}"
    );
    assert_eq!(
        level.format,
        Some(rezzer_model::FormatId::Mbox),
        "{level:?}"
    );
    assert!(level.stamp.starts_with("f:"), "{level:?}");
    for k in [&ka, &kb] {
        let doc = doc_of(&out, k);
        let tags = tags_of(&doc);
        assert!(tags.contains("\"mbox\""), "{tags}");
        assert!(tags.contains("\"folder-inbox\""), "{tags}");
    }
    assert!(md_with(&out, "never read").is_empty());
    assert!(!lines.keys().any(|a| a.contains("beside")), "{lines:?}");
    // Unchanged: carried whole, not split again.
    let (r, split) = split_by(|| convert(&mail_pipeline(), &opts).unwrap());
    assert_eq!(counts(&r), (0, 2, 0), "{r:?}");
    if let Some(n) = split {
        assert_eq!(n, 0, "an unchanged source mbox is not split again");
    }
    // A message appended: only it is read.
    let c = mbox_message(
        "src-c@example.org",
        "Mon, 1 Jan 2024 10:00:00 +0000",
        "three",
    );
    put(&src, "Inbox", format!("{a}{b}{c}").as_bytes());
    touch(&src, "Inbox", 60);
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (1, 2, 0), "{r:?}");
    doc_of(&out, &key_of(contents(&c)));
}

/// The same mbox once as the run source and once inside a folder gives the same mail
/// documents: the same keys, the same frontmatter and body apart from the lines that name
/// the run and its source paths. Both runs read through the same level code, with the same
/// bound on open mbox handles.
#[test]
fn an_mbox_as_the_source_reads_as_inside_a_folder() {
    source_reads_as_in_folder("Inbox", "folder-inbox");
}

/// As above for a Takeout-style `.mbox` name and its suffix in another case: the source's
/// mailbox is the file name without `.mbox`, as inside a folder.
#[test]
fn an_mbox_source_named_dot_mbox_reads_as_inside_a_folder() {
    source_reads_as_in_folder("All mail.mbox", "folder-all-mail");
    source_reads_as_in_folder("Work.MBOX", "folder-work");
}

fn source_reads_as_in_folder(file: &str, tag: &str) {
    let dir = tempfile::tempdir().unwrap();
    let msgs: Vec<String> = (0..5)
        .map(|n| {
            mbox_message(
                &format!("same{n}@example.org"),
                "Mon, 1 Jan 2024 08:00:00 +0000",
                &format!("body {n}\n>From a quoted line"),
            )
        })
        .collect();
    // An undated separator inside a message is kept as text with an Info loss in both runs.
    let all = format!("{}{}", msgs.concat(), msgs[0].replace("same0@", "dup0@"));
    let in_folder = dir.path().join("folder");
    put(&in_folder, file, all.as_bytes());
    let alone = dir.path().join("alone");
    put(&alone, file, all.as_bytes());
    let (out_folder, out_alone) = (dir.path().join("out1"), dir.path().join("out2"));
    let workers = 2;
    let mut opts = convert_opts(&in_folder, &out_folder);
    opts.workers = workers;
    let rf = convert(&mail_pipeline(), &opts).unwrap();
    let mut opts = convert_opts(&alone.join(file), &out_alone);
    opts.workers = workers;
    let ra = convert(&mail_pipeline(), &opts).unwrap();
    if let Some(handles) = rezzer_collection::mbox_handles_most() {
        assert!(
            (1..=2 * workers + 2).contains(&handles),
            "{handles} mbox handles open at once"
        );
    }
    assert_eq!(counts(&rf), counts(&ra), "{rf:?} {ra:?}");
    assert_eq!(rf.summary.not_read, ra.summary.not_read);
    let names = mail_names(&out_folder);
    assert_eq!(names.len(), 6, "{names:?}");
    assert_eq!(names, mail_names(&out_alone));
    // Only these lines may differ: they name the run and the source path.
    let differs = |l: &str| l.starts_with("resource:") || l.starts_with("source:");
    for name in &names {
        let f = std::fs::read_to_string(out_folder.join("mail").join(name)).unwrap();
        let a = std::fs::read_to_string(out_alone.join("mail").join(name)).unwrap();
        let keep = |t: &str| -> Vec<String> {
            t.lines()
                .filter(|l| !differs(l))
                .map(str::to_string)
                .collect()
        };
        assert_eq!(keep(&f), keep(&a), "{name}:\n{f}\n----\n{a}");
        assert!(tags_of(&a).contains(&format!("\"{tag}\"")), "{file}: {a}");
    }
    // The same unit lines: leaves and stamps (a leaf is the mail key).
    let leaves = |run: &Path| -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = final_lines(run)
            .into_values()
            .filter(|e| e.kind == rezzer_collection::JournalKind::Unit)
            .map(|e| (e.address.rsplit('/').next().unwrap().to_string(), e.stamp))
            .collect();
        out.sort();
        out
    };
    assert_eq!(leaves(&rf.run_dir), leaves(&ra.run_dir));
    let not_read = |run: &Path| -> Vec<String> {
        not_read_lines(run)
            .into_iter()
            .map(|(_, why)| why)
            .collect()
    };
    assert_eq!(not_read(&rf.run_dir), not_read(&ra.run_dir));
}

/// A source that starts like an mbox but whose split gives no message keeps its text: one
/// text unit below the run level, never a dropped file.
#[test]
fn a_source_whose_split_gives_no_message_keeps_its_text() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    put(
        &src,
        "notes",
        b"From the desk of Anne\nSubject: notes\n\nHello world.\n",
    );
    let opts = convert_opts(&src.join("notes"), &out);
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (1, 0, 0), "{r:?}");
    assert!(
        not_read_lines(&r.run_dir).is_empty(),
        "{:?}",
        not_read_lines(&r.run_dir)
    );
    let docs = md_with(&out, "Hello world.");
    assert_eq!(docs.len(), 1, "{docs:?}");
    let doc = std::fs::read_to_string(&docs[0]).unwrap();
    assert!(doc.contains("format: text\n"), "{doc}");
    assert!(
        doc.contains("possible mbox separators kept as text"),
        "{doc}"
    );
    assert!(!out.join("mail").exists());
    let (r, split) = split_by(|| convert(&mail_pipeline(), &opts).unwrap());
    assert_eq!(counts(&r), (0, 1, 0), "{r:?}");
    if let Some(n) = split {
        assert_eq!(n, 0, "the text source is not split again while it stays");
    }
    assert_eq!(std::fs::read_to_string(&docs[0]).unwrap(), doc);
}

const MSF_WHY: &str = "Thunderbird index of mailbox Inbox, not read";

#[test]
fn msf_index_is_a_not_read_line() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    let a = mbox_message("msf-a@example.org", "Mon, 1 Jan 2024 08:00:00 +0000", "a");
    let b = mbox_message("msf-b@example.org", "Mon, 1 Jan 2024 08:00:00 +0000", "b");
    put(&src, "Mail/Local Folders/Inbox", a.as_bytes());
    put(
        &src,
        "Mail/Local Folders/Inbox.msf",
        b"// <!-- <mdb:mork:z v=\"1.4\"/> -->\n",
    );
    put(&src, "Plain/Inbox", b.as_bytes());
    put(
        &src,
        "Plain/Inbox.MSF",
        b"// <!-- <mdb:mork:z v=\"1.4\"/> -->\n",
    );
    // An index with no mbox next to it is a file like any other.
    put(&src, "Plain/Notes.msf", b"stray index text\n");
    let opts = convert_opts(&src, &out);
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (3, 0, 0), "{r:?}");
    let mut lost: Vec<(String, String)> = not_read_sources(&r.run_dir);
    lost.sort();
    assert_eq!(
        lost,
        vec![
            (
                "Mail/Local Folders/Inbox.msf".to_string(),
                MSF_WHY.to_string()
            ),
            ("Plain/Inbox.MSF".to_string(), MSF_WHY.to_string()),
        ]
    );
    assert_eq!(r.summary.not_read, 2);
    assert!(md_with(&out, "mdb:mork").is_empty());
    assert_eq!(md_with(&out, "stray index text").len(), 1);
    // Carried with its mbox: still one line each, counted once.
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (0, 3, 0), "{r:?}");
    assert_eq!(r.summary.not_read, 2, "{r:?}");
    assert_eq!(not_read_sources(&r.run_dir).len(), 2);
    // The index of a source mbox lies outside the run: its line names the mailbox only.
    let out2 = dir.path().join("out2");
    let opts = convert_opts(&src.join("Mail/Local Folders/Inbox"), &out2);
    for run in 0..2 {
        let r = convert(&mail_pipeline(), &opts).unwrap();
        assert_eq!(r.summary.not_read, 1, "run {run}: {r:?}");
        let lost = not_read_sources(&r.run_dir);
        assert_eq!(lost, vec![("Inbox.msf".to_string(), MSF_WHY.to_string())]);
        let text = std::fs::read_to_string(r.run_dir.join(".rezzer/journal.jsonl")).unwrap();
        assert!(!text.contains("Local Folders"), "{text}");
        assert!(!text.contains(&*dir.path().to_string_lossy()), "{text}");
    }
}

/// A mail file in a plain folder is a mail unit: read into `mail/`, with the folder path as its
/// mailbox and the role of its name (Sent), never an account.
#[test]
fn eml_in_a_plain_folder_goes_to_mail() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    let sent = mail(Some("loose-sent@example.org"), "Sent loose");
    let deep = mail(Some("loose-deep@example.org"), "Deep loose");
    let top = mail(Some("loose-top@example.org"), "Top loose");
    put(&src, "Sent/a.eml", sent.as_bytes());
    put(&src, "Archive/2020/b.emlx", &emlx(&deep, 1));
    put(&src, "c.eml", top.as_bytes());
    let opts = convert_opts(&src, &out);
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (3, 0, 0), "{r:?}");
    assert!(not_read_lines(&r.run_dir).is_empty());
    let doc = doc_of(&out, &key_of(&sent));
    let tags = tags_of(&doc);
    assert!(tags.contains("\"folder-sent\""), "{tags}");
    // A plain folder's name is no layout: no direction from it.
    assert!(!tags.contains("\"sent\""), "{tags}");
    assert!(tags.contains("\"eml\""), "{tags}");
    let doc = doc_of(&out, &emlx_key(&deep));
    let tags = tags_of(&doc);
    assert!(tags.contains("\"folder-archive-2020\""), "{tags}");
    assert!(tags.contains("\"emlx\""), "{tags}");
    assert!(!tags.contains("\"sent\""), "{tags}");
    // The property list after the counted message never reaches the document.
    assert!(!doc.contains("plist"), "{doc}");
    let doc = doc_of(&out, &key_of(&top));
    assert!(!tags_of(&doc).contains("folder-"), "{doc}");
    for k in [key_of(&sent), emlx_key(&deep), key_of(&top)] {
        let doc = doc_of(&out, &k);
        assert!(!doc.contains("mail_account"), "{doc}");
    }
    // Nothing of a mail is in its level folder.
    for level in ["src/Sent", "src/Archive/2020"] {
        let names: Vec<String> = std::fs::read_dir(out.join(level))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["_overview.md"], "{level}");
    }
    let lines = final_lines(&r.run_dir);
    assert_eq!(
        lines["src/Archive/2020/b.emlx"].format,
        Some(rezzer_model::FormatId::Emlx)
    );
    assert!(lines["src/Archive/2020/b.emlx"].mail.is_some());
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (0, 3, 0), "{r:?}");
}

/// A mail without a Message-ID gets its key from its contents: as an `.eml` in a folder and as
/// an mbox entry whose body line is quoted (`>From`), both read by the reader, it is one key
/// and one `mail/<key>.md`.
#[test]
fn content_key_is_the_same_from_mbox_and_eml() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    let entry = mbox_message(
        "x",
        "Mon, 1 Jan 2024 08:00:00 +0000",
        "no id here\n>From a quoted line",
    )
    .replace("Message-ID: <x>\n", "");
    let unquoted = contents(&entry).replace(">From a quoted", "From a quoted");
    put(&src, "Inbox", entry.as_bytes());
    put(&src, "Loose/copy.eml", unquoted.as_bytes());
    let r = convert(&mail_pipeline(), &convert_opts(&src, &out)).unwrap();
    // Two copies of one mail: one is read, the other's line names it (Task 18a).
    assert_eq!(counts(&r), (1, 0, 0), "{r:?}");
    let key = key_of(&unquoted);
    assert_eq!(mail_names(&out), vec![format!("{key}.md")]);
    let lines = final_lines(&r.run_dir);
    let keys: Vec<String> = ["src/Loose/copy.eml".to_string(), format!("src/Inbox/{key}")]
        .iter()
        .map(|a| {
            let line = lines
                .get(a)
                .unwrap_or_else(|| panic!("no line {a}: {lines:?}"));
            line.mail.as_ref().expect("a mail line").key.clone()
        })
        .collect();
    assert_eq!(keys, vec![key.clone(), key.clone()]);
    let doc = doc_of(&out, &key);
    assert!(doc.contains("mail_id_from: \"content\""), "{doc}");
    assert!(doc.contains("From a quoted line"), "{doc}");
    assert!(!doc.contains(">From a quoted line"), "{doc}");
}

/// A text pipeline without the mail reader: a file that starts like an mbox is one file unit.
fn text_pipeline() -> Pipeline {
    let mut registry = Registry::new();
    registry.register(Box::new(rezzer_read_text::TextReader));
    Pipeline::new(
        Config {
            cache: false,
            ..Config::default()
        },
        registry,
    )
}

/// A unit a run without the mail reader journalled with format mbox (a memo that detects as
/// one) goes through the split when a run reads mail: it is read again as the text it is.
#[test]
fn a_unit_journalled_as_mbox_without_the_mail_reader_is_read_again() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    put(
        &src,
        "notes",
        b"From the desk of Anne\nSubject: notes\n\nHello world.\n",
    );
    let opts = convert_opts(&src, &out);
    let r = convert(&text_pipeline(), &opts).unwrap();
    let lines = final_lines(&r.run_dir);
    assert_eq!(
        lines["src/notes"].format,
        Some(rezzer_model::FormatId::Mbox),
        "{:?}",
        lines["src/notes"]
    );
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (1, 0, 0), "{r:?}");
    assert!(
        not_read_lines(&r.run_dir).is_empty(),
        "{:?}",
        not_read_lines(&r.run_dir)
    );
    let doc = std::fs::read_to_string(out.join("src/notes.md")).unwrap();
    assert!(doc.contains("format: text\n"), "{doc}");
    assert!(doc.contains("losses: 1\n"), "{doc}");
    assert!(doc.contains("Hello world."), "{doc}");
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (0, 1, 0), "{r:?}");
}

/// Appends a changed copy of the last line of `address` to the journal of `run_dir`.
fn edit_line(run_dir: &Path, address: &str, edit: impl FnOnce(&mut serde_json::Value)) {
    let path = run_dir.join(".rezzer/journal.jsonl");
    let text = std::fs::read_to_string(&path).unwrap();
    let mut line: serde_json::Value = text
        .lines()
        .rev()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
        .find(|v| v["address"] == address)
        .unwrap();
    edit(&mut line);
    let mut text = text;
    text.push_str(&serde_json::to_string(&line).unwrap());
    text.push('\n');
    std::fs::write(&path, text).unwrap();
}

/// A text unit from a failed split is read again, through the split, for each reason the
/// unchanged check knows: a time stop cut its read, or its reader changed.
#[test]
fn a_text_unit_from_a_failed_split_is_read_again_when_cut_by_time() {
    text_unit_edited("time_cut");
}

#[test]
fn a_text_unit_from_a_failed_split_is_read_again_when_its_reader_changed() {
    text_unit_edited("reader");
}

/// A password stopped its last read and the request has a password (the same in every run,
/// so the settings stay).
#[test]
fn a_text_unit_from_a_failed_split_is_read_again_for_a_password() {
    text_unit_edited("password");
}

fn text_unit_edited(case: &str) {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    put(
        &src,
        "notes",
        b"From the desk of Anne\nSubject: notes\n\nHello world.\n",
    );
    let mut opts = convert_opts(&src, &out);
    if case == "password" {
        opts.request.password = Some("not-the-password".to_string());
    }
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (1, 0, 0), "{case}: {r:?}");
    let first = std::fs::read_to_string(out.join("src/notes.md")).unwrap();
    edit_line(&r.run_dir, "src/notes", |line| match case {
        "time_cut" => line["time_cut"] = serde_json::Value::Bool(true),
        "password" => line["encrypted"] = serde_json::Value::Bool(true),
        _ => line["reader"] = serde_json::Value::String("text@0.0.0-old".to_string()),
    });
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (1, 0, 0), "{case}: {r:?}");
    assert!(not_read_lines(&r.run_dir).is_empty(), "{case}");
    let doc = std::fs::read_to_string(out.join("src/notes.md")).unwrap();
    assert_eq!(doc, first, "{case}");
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (0, 1, 0), "{case}: {r:?}");
}

/// A run whose pipeline has no mail reader takes an mbox file as one file: refused as a
/// source before anything is written.
#[test]
fn without_the_mail_reader_an_mbox_is_no_source() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    let m = mbox_message("nosrc@example.org", "Mon, 1 Jan 2024 08:00:00 +0000", "x");
    put(&src, "Inbox", m.as_bytes());
    let mbox = src.join("Inbox");
    let err = convert(&text_pipeline(), &convert_opts(&mbox, &out)).unwrap_err();
    assert!(
        matches!(&err, rezzer_collection::ConvertError::NotAContainer(p) if p.ends_with("Inbox")),
        "{err}"
    );
    assert!(!out.join("Inbox").exists());
}

// Task 17b-2 fix round 1.

/// A plain folder named Sent gives its folder segment but no direction, in a folder run and
/// for the file read alone; a Sent mailbox of a known layout (Maildir, Apple Mail) still gives
/// `sent`.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn a_plain_sent_folder_gives_no_direction_in_both_paths() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    let loose = mail(Some("plain-sent@example.org"), "Plain sent");
    let md = mail(Some("md-sent@example.org"), "Maildir sent");
    let apple = mail(Some("apple-sent@example.org"), "Apple sent");
    put(&src, "Sent/a.eml", loose.as_bytes());
    maildir(&src, "Mail");
    maildir(&src, "Mail/.Sent");
    put(&src, "Mail/.Sent/cur/1.host:2,S", md.as_bytes());
    apple_mailbox(&src, "Apple/Sent Messages.mbox");
    put(
        &src,
        "Apple/Sent Messages.mbox/Messages/1.emlx",
        &emlx(&apple, 1),
    );
    let r = convert(&mail_pipeline(), &convert_opts(&src, &out)).unwrap();
    assert_eq!(counts(&r), (3, 0, 0), "{r:?}");
    let doc = doc_of(&out, &key_of(&loose));
    assert!(tags_of(&doc).contains("\"folder-sent\""), "{doc}");
    assert!(!tags_of(&doc).contains("\"sent\""), "{doc}");
    for k in [key_of(&md), emlx_key(&apple)] {
        let doc = doc_of(&out, &k);
        assert!(tags_of(&doc).contains("\"sent\""), "{doc}");
    }
    // Read alone: no direction either.
    let alone = dir.path().join("alone");
    let req = Request {
        generated_at: Some("2026-12-07T10:00:00Z".to_string()),
        ..Request::default()
    };
    rezzer_mail::convert_file(&mail_pipeline(), &src.join("Sent/a.eml"), &req, &alone).unwrap();
    let doc = doc_of(&alone, &key_of(&loose));
    assert!(!tags_of(&doc).contains("\"sent\""), "{doc}");
}

/// The source's `.msf` is part of its level's stamp: deleting it removes its line, adding it
/// again brings the line back, while the mbox stays carried in between.
#[test]
fn deleting_the_source_msf_removes_its_line() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    let a = mbox_message(
        "msf-gone@example.org",
        "Mon, 1 Jan 2024 08:00:00 +0000",
        "a",
    );
    put(&src, "Inbox", a.as_bytes());
    put(&src, "Inbox.msf", b"index\n");
    let opts = convert_opts(&src.join("Inbox"), &out);
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(r.summary.not_read, 1, "{r:?}");
    std::fs::remove_file(src.join("Inbox.msf")).unwrap();
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(r.summary.not_read, 0, "{r:?}");
    assert!(
        not_read_sources(&r.run_dir).is_empty(),
        "{:?}",
        not_read_sources(&r.run_dir)
    );
    assert_eq!(counts(&r).0, 0, "{r:?}");
    put(&src, "Inbox.msf", b"index\n");
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(r.summary.not_read, 1, "{r:?}");
    assert_eq!(counts(&r).0, 0, "{r:?}");
}

/// Two copies of one mail in one plain folder fold into one unit, the primary by the copy
/// order, whatever their names and the worker order: the document is the same when the names
/// are swapped. Deleting the primary reads the other copy.
fn loose_copies_fold(case: &str) {
    let first = mail(Some("loose-copy@example.org"), "Loose copy");
    // A later delivery of the same Message-ID with other bytes.
    let later = first
        .replace("Tue, 2 Jan 2024 08:00:00", "Wed, 3 Jan 2024 08:00:00")
        .replace("A short note.", "A short note, later.");
    // The bytes of the primary and of the other copy, and two name orders for them.
    let (primary, other): (Vec<u8>, Vec<u8>) = match case {
        "eml_emlx" => (first.clone().into_bytes(), emlx(&first, 1)),
        _ => (first.clone().into_bytes(), later.clone().into_bytes()),
    };
    let names = match case {
        "eml_emlx" => [("a.eml", "c.emlx"), ("z.eml", "c.emlx")],
        _ => [("a.eml", "z.eml"), ("z.eml", "a.eml")],
    };
    let mut docs = Vec::new();
    for (pn, on) in names {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        let out = dir.path().join("out");
        put(&src, &format!("Box/{pn}"), &primary);
        put(&src, &format!("Box/{on}"), &other);
        let mut opts = convert_opts(&src, &out);
        opts.workers = 2;
        let (r, heads) = headers_read_by(|| convert(&mail_pipeline(), &opts).unwrap());
        assert_eq!(counts(&r), (1, 0, 0), "{case} {pn}: {r:?}");
        if let Some(n) = heads {
            assert!(
                n >= 2,
                "{case}: the header blocks of the copies are read ({n})"
            );
        }
        // One line owns the document; the other copy's line names it (Task 18a).
        assert_eq!(
            owners_and_copies(&r.run_dir, "src/Box"),
            (1, 1),
            "{case} {pn}"
        );
        assert_eq!(
            mail_names(&out).len(),
            1,
            "{case} {pn}: {:?}",
            mail_names(&out)
        );
        let doc = doc_of(&out, &key_of(&first));
        assert!(doc.contains("mail_copies: 2\n"), "{case} {pn}: {doc}");
        let differ = if case == "eml_emlx" { "false" } else { "true" };
        assert!(
            doc.contains(&format!("mail_copies_differ: {differ}\n")),
            "{case} {pn}: {doc}"
        );
        assert!(tags_of(&doc).contains("\"eml\""), "{case} {pn}: {doc}");
        assert!(!doc.contains("later"), "{case} {pn}: {doc}");
        // Unchanged: nothing read again.
        let again = convert(&mail_pipeline(), &opts).unwrap();
        assert_eq!(counts(&again), (0, 1, 0), "{case} {pn}: {again:?}");
        docs.push(doc);
        // The primary goes: the other copy is read, alone now.
        std::fs::remove_file(src.join(format!("Box/{pn}"))).unwrap();
        let r = convert(&mail_pipeline(), &opts).unwrap();
        assert_eq!(counts(&r).0, 1, "{case} {pn}: {r:?}");
        let doc = doc_of(&out, &key_of(&first));
        assert!(!doc.contains("mail_copies"), "{case} {pn}: {doc}");
        if case == "eml_emlx" {
            assert!(tags_of(&doc).contains("\"emlx\""), "{case} {pn}: {doc}");
        } else {
            assert!(doc.contains("later"), "{case} {pn}: {doc}");
        }
    }
    assert_eq!(docs[0], docs[1], "{case}: the names decide nothing");
}

#[test]
fn an_eml_and_an_emlx_of_one_mail_in_one_folder_fold() {
    loose_copies_fold("eml_emlx");
}

#[test]
fn two_eml_with_one_message_id_in_one_folder_fold() {
    loose_copies_fold("two_eml");
}

/// A file named `.eml` that starts with a `From ` line and holds one message is a loose mail of
/// its folder, not an mbox level named after the file.
#[test]
fn a_single_message_eml_with_a_from_line_is_a_loose_mail() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    let one = mbox_message(
        "fromline@example.org",
        "Mon, 1 Jan 2024 08:00:00 +0000",
        "one",
    );
    put(&src, "Plain/fromline.eml", one.as_bytes());
    let two = format!(
        "{}{}",
        mbox_message("two-a@example.org", "Mon, 1 Jan 2024 08:00:00 +0000", "a"),
        mbox_message("two-b@example.org", "Mon, 1 Jan 2024 08:00:00 +0000", "b")
    );
    put(&src, "Plain/two.eml", two.as_bytes());
    let opts = convert_opts(&src, &out);
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (3, 0, 0), "{r:?}");
    let lines = final_lines(&r.run_dir);
    let levels: Vec<&String> = lines
        .values()
        .filter(|e| e.kind == rezzer_collection::JournalKind::Level)
        .map(|e| &e.address)
        .collect();
    assert!(!levels.iter().any(|a| a.contains("fromline")), "{levels:?}");
    assert!(levels.iter().any(|a| a.contains("two")), "{levels:?}");
    let doc = doc_of(&out, &key_of(contents(&one)));
    let tags = tags_of(&doc);
    assert!(tags.contains("\"eml\""), "{tags}");
    assert!(tags.contains("\"folder-plain\""), "{tags}");
    assert!(!tags.contains("fromline"), "{tags}");
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (0, 3, 0), "{r:?}");
}

/// A loose `.emlx` whose count line asks for more bytes than the file has: the message is read
/// from what is there, with a Damaged loss that says so.
#[test]
fn a_loose_emlx_with_a_count_past_the_end_is_read_with_a_loss() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    let m = mail(Some("big-count@example.org"), "Big count");
    let mut file = format!("{}\n", m.len() + 500).into_bytes();
    file.extend_from_slice(m.as_bytes());
    put(&src, "Plain/big.emlx", &file);
    let r = convert(&mail_pipeline(), &convert_opts(&src, &out)).unwrap();
    assert_eq!(counts(&r), (1, 0, 0), "{r:?}");
    assert_eq!(r.summary.failed, 0, "{r:?}");
    let names = mail_names(&out);
    assert_eq!(names.len(), 1, "{names:?}");
    let doc = std::fs::read_to_string(out.join("mail").join(&names[0])).unwrap();
    assert!(doc.contains("A short note."), "{doc}");
    let why = format!(
        "count line says {} bytes, the file has {}",
        m.len() + 500,
        m.len()
    );
    assert!(doc.contains(&why), "{doc}");
}

// Task 17b-2 fix round 2.

/// Runs `files` (name, bytes) under `Box/` with `workers`: the run, the unit lines under the
/// folder and the one mail document.
fn box_run(
    files: &[(&str, Vec<u8>)],
    workers: usize,
) -> (rezzer_collection::RunReport, usize, String) {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    for (name, bytes) in files {
        put(&src, &format!("Box/{name}"), bytes);
    }
    let mut opts = convert_opts(&src, &out);
    opts.workers = workers;
    let r = convert(&mail_pipeline(), &opts).unwrap();
    let names = mail_names(&out);
    assert_eq!(names.len(), 1, "{names:?}");
    let doc = std::fs::read_to_string(out.join("mail").join(&names[0])).unwrap();
    // The lines that own outputs; every other copy's line names the read one (Task 18a).
    let (lines, copies) = owners_and_copies(&r.run_dir, "src/Box");
    assert_eq!(lines + copies, files.len());
    (r, lines, doc)
}

/// A copy whose `.emlx` count line does not fit its file still folds with the readable copy:
/// one line, one document, the same bytes whatever the names and the worker count.
#[test]
fn a_damaged_emlx_copy_folds_with_its_eml() {
    let m = mail(Some("damaged-copy@example.org"), "Damaged copy");
    let mut damaged = format!("{}\n", m.len() + 500).into_bytes();
    damaged.extend_from_slice(m.as_bytes());
    let mut docs = Vec::new();
    for (eml, emlx_name) in [("a.eml", "c.emlx"), ("c.eml", "a.emlx")] {
        for workers in [1, 4] {
            let files = [(eml, m.clone().into_bytes()), (emlx_name, damaged.clone())];
            let (r, lines, doc) = box_run(&files, workers);
            assert_eq!(lines, 1, "{eml} {workers}: {r:?}");
            assert_eq!(r.summary.failed, 0, "{eml} {workers}: {r:?}");
            assert!(doc.contains("mail_copies: 2\n"), "{eml} {workers}: {doc}");
            docs.push(doc);
        }
    }
    assert!(docs.windows(2).all(|w| w[0] == w[1]), "{docs:#?}");
}

/// Copies whose header block is larger than the walk's header cap fold by their key too.
#[test]
fn copies_with_a_large_header_block_fold() {
    let pad: String = (0..300)
        .map(|n| format!("X-Pad-{n}: {}\r\n", "p".repeat(1000)))
        .collect();
    let one = mail(Some("big-head@example.org"), "Big head").replacen(
        "Content-Type:",
        &format!("{pad}Content-Type:"),
        1,
    );
    let two = one.replace("A short note.", "A short note, other.");
    let mut docs = Vec::new();
    for names in [("a.eml", "z.eml"), ("z.eml", "a.eml")] {
        for workers in [1, 4] {
            let files = [
                (names.0, one.clone().into_bytes()),
                (names.1, two.clone().into_bytes()),
            ];
            let (r, lines, doc) = box_run(&files, workers);
            assert_eq!(lines, 1, "{names:?} {workers}: {r:?}");
            assert!(doc.contains("mail_copies: 2\n"), "{names:?} {workers}");
            docs.push(doc);
        }
    }
    assert!(docs.windows(2).all(|w| w[0] == w[1]));
}

/// A loose `.emlx` whose count line says 0 is read from the bytes after it with a Damaged loss.
#[test]
fn a_loose_emlx_with_count_zero_is_read_with_a_loss() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    let m = mail(Some("zero-count@example.org"), "Zero count");
    let mut file = b"0\n".to_vec();
    file.extend_from_slice(m.as_bytes());
    put(&src, "Plain/zero.emlx", &file);
    let r = convert(&mail_pipeline(), &convert_opts(&src, &out)).unwrap();
    assert_eq!(counts(&r), (1, 0, 0), "{r:?}");
    assert_eq!(r.summary.failed, 0, "{r:?}");
    let doc = doc_of(&out, &key_of(&m));
    assert!(doc.contains("A short note."), "{doc}");
    let why = format!("count line says 0 bytes, the file has {}", m.len());
    assert!(doc.contains(&why), "{doc}");
}

// Final wave B.

/// The files under `out/mail` and `out/attachment`, path and bytes, `generated` aside.
fn mail_tree(out: &Path) -> Vec<(String, String)> {
    let mut files = Vec::new();
    for dir in ["mail", "attachment"] {
        let Ok(entries) = std::fs::read_dir(out.join(dir)) else {
            continue;
        };
        for e in entries {
            let e = e.unwrap();
            if !e.file_type().unwrap().is_file() {
                continue;
            }
            let text = std::fs::read_to_string(e.path()).unwrap();
            let text: String = text
                .lines()
                .filter(|l| !l.starts_with("generated:"))
                .map(|l| format!("{l}\n"))
                .collect();
            files.push((format!("{dir}/{}", e.file_name().to_string_lossy()), text));
        }
    }
    files.sort();
    files
}

/// An `.emlx` whose count line is wider than the bound the walk and the read look at for it
/// (here 70 spaces before the digits) has no count line for both: the read takes the whole
/// file as the message, and the walk keys it so too, so it folds with an `.eml` of the same
/// mail into one line that owns the document. The result is the same whatever the names and
/// the worker count.
#[test]
fn a_wide_count_line_is_no_count_line_for_walk_and_read() {
    let m = mail(Some("wide-count@example.org"), "Wide count");
    let mut wide = format!("{}{}\n", " ".repeat(70), m.len()).into_bytes();
    wide.extend_from_slice(m.as_bytes());
    wide.extend_from_slice(plist(0).as_bytes());
    let mut results = Vec::new();
    for (eml, emlx_name) in [("a.eml", "c.emlx"), ("c.eml", "a.emlx")] {
        for workers in [1, 4] {
            let dir = tempfile::tempdir().unwrap();
            let src = dir.path().join("src");
            let out = dir.path().join("out");
            put(&src, &format!("Box/{eml}"), m.as_bytes());
            put(&src, &format!("Box/{emlx_name}"), &wide);
            let mut opts = convert_opts(&src, &out);
            opts.workers = workers;
            let r = convert(&mail_pipeline(), &opts).unwrap();
            let tag = format!("{eml} {workers}");
            let (owners, copies) = owners_and_copies(&r.run_dir, "src/Box");
            // One mail, one owner: the other copy's line names it.
            assert_eq!((owners, copies), (1, 1), "{tag}: {r:?}");
            assert_eq!(r.summary.failed, 0, "{tag}: {r:?}");
            let lines = final_lines(&r.run_dir);
            let key = key_of(&m);
            let mail_keys: std::collections::BTreeSet<&str> = lines
                .values()
                .filter_map(|e| e.mail.as_ref().map(|l| l.key.as_str()))
                .collect();
            assert_eq!(
                mail_keys.into_iter().collect::<Vec<_>>(),
                [key.as_str()],
                "{tag}"
            );
            assert_eq!(mail_names(&out), [format!("{key}.md")], "{tag}");
            results.push((r.summary.read, r.summary.failed, mail_tree(&out)));
        }
    }
    assert!(results.windows(2).all(|w| w[0] == w[1]), "{results:#?}");
}

/// A text unit whose line stands, in a run that reads mail, is looked at once for its outputs:
/// the walk's check whether a text unit is read again through the split and the read decision
/// share that look.
#[test]
fn an_unchanged_text_unit_looks_at_its_outputs_once() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    put(
        &src,
        "notes",
        b"From the desk of Anne\nSubject: notes\n\nHello world.\n",
    );
    put(&src, "a.txt", b"Plain text a.\n");
    put(&src, "b.txt", b"Plain text b.\n");
    let opts = convert_opts(&src, &out);
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (3, 0, 0), "{r:?}");
    let before = rezzer_collection::output_looks().expect("counted in a debug build");
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (0, 3, 0), "{r:?}");
    let looks = rezzer_collection::output_looks().unwrap() - before;
    assert_eq!(looks, 3, "one look per unchanged unit");
    // A deleted output is still found: the unit is read again and its output written back.
    std::fs::remove_file(out.join("src/notes.md")).unwrap();
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (1, 2, 0), "{r:?}");
    assert!(out.join("src/notes.md").exists());
}

/// Final wave B: a flag change in an Apple Mail mailbox (Apple Mail rewrites a message file's
/// property list) hashes only the message files that changed: a message whose file has the
/// size and the time its line records keeps the hash of its counted message from that line.
/// The changed file's line takes its new size and time, so a later walk does not hash it again.
/// Lines of an older Rezzer (no file stamp) hash every message once, as before, and then take
/// the file stamps over.
#[test]
fn a_flag_change_hashes_only_the_changed_messages() {
    flag_change_case(false);
}

#[test]
fn a_flag_change_with_old_lines_hashes_every_message() {
    flag_change_case(true);
}

fn flag_change_case(old_lines: bool) {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    apple_mailbox(&src, "Box.mbox");
    let messages: Vec<String> = (1..=3)
        .map(|n| mail(Some(&format!("flag-{n}@example.org")), &format!("Flag {n}")))
        .collect();
    for (n, m) in messages.iter().enumerate() {
        let rel = format!("Box.mbox/Messages/{n}.emlx");
        put(&src, &rel, &emlx(m, 1));
        touch(&src, &rel, n as u64);
    }
    let opts = convert_opts(&src, &out);
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (3, 0, 0), "{r:?}");
    if old_lines {
        let path = r.run_dir.join(".rezzer/journal.jsonl");
        let text: String = std::fs::read_to_string(&path)
            .unwrap()
            .lines()
            .map(|l| {
                let mut v: serde_json::Value = serde_json::from_str(l).unwrap();
                v.as_object_mut().unwrap().remove("seen");
                format!("{}\n", serde_json::to_string(&v).unwrap())
            })
            .collect();
        std::fs::write(&path, text).unwrap();
    }
    let docs = mail_tree(&out);
    // A flag change: the property list of message 0 is rewritten (longer, and later).
    let rel = "Box.mbox/Messages/0.emlx";
    put(&src, rel, &emlx(&messages[0], 12345));
    touch(&src, rel, 100);
    let (hashed, heads) = (
        rezzer_collection::messages_hashed().unwrap(),
        header_blocks_read().unwrap(),
    );
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (0, 3, 0), "{r:?}");
    let hashed = rezzer_collection::messages_hashed().unwrap() - hashed;
    let heads = header_blocks_read().unwrap() - heads;
    assert_eq!((hashed, heads), (if old_lines { 3 } else { 1 }, 3));
    assert_eq!(mail_tree(&out), docs);
    // Another flag change, in message 1: only that file is hashed, message 0 is not again.
    let rel = "Box.mbox/Messages/1.emlx";
    put(&src, rel, &emlx(&messages[1], 54321));
    touch(&src, rel, 200);
    let hashed = rezzer_collection::messages_hashed().unwrap();
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(counts(&r), (0, 3, 0), "{r:?}");
    let hashed = rezzer_collection::messages_hashed().unwrap() - hashed;
    // The lines of the run before took the file stamps over: one hash, old lines or not.
    assert_eq!(hashed, 1);
    assert_eq!(mail_tree(&out), docs);
    // A message changed in place with its size and time kept is no flag change Rezzer can
    // see without a hash: as for any file, the size and the time are its stamp.
}

/// Final wave B: the same with a mail in two Apple Mail mailboxes (one read copy, one copy
/// line): a flag change on both copies hashes them once, and a later walk of both mailboxes
/// hashes neither again.
#[test]
fn a_flag_change_on_a_copy_hashes_it_once() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    apple_mailbox(&src, "A.mbox");
    apple_mailbox(&src, "B.mbox");
    let shared = mail(Some("flag-copy@example.org"), "Flag copy");
    let own = |b: &str| mail(Some(&format!("flag-own-{b}@example.org")), "Flag own");
    for (n, b) in ["A", "B"].iter().enumerate() {
        let rel = format!("{b}.mbox/Messages/1.emlx");
        put(&src, &rel, &emlx(&shared, 1));
        touch(&src, &rel, n as u64);
        let rel = format!("{b}.mbox/Messages/2.emlx");
        put(&src, &rel, &emlx(&own(b), 1));
        touch(&src, &rel, 10 + n as u64);
    }
    let opts = convert_opts(&src, &out);
    convert(&mail_pipeline(), &opts).unwrap();
    let docs = mail_tree(&out);
    let flag = |name: &str, flags: u64, secs: u64| {
        for b in ["A", "B"] {
            let rel = format!("{b}.mbox/Messages/{name}.emlx");
            let m = if name == "1" { shared.clone() } else { own(b) };
            put(&src, &rel, &emlx(&m, flags));
            touch(&src, &rel, secs);
        }
    };
    // Both copies of the shared mail change their flags: each is hashed once.
    flag("1", 12345, 100);
    let hashed = rezzer_collection::messages_hashed().unwrap();
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(r.summary.read, 0, "{r:?}");
    assert_eq!(rezzer_collection::messages_hashed().unwrap() - hashed, 2);
    // The other mails change theirs: both mailboxes are walked, and only those are hashed.
    flag("2", 54321, 200);
    let hashed = rezzer_collection::messages_hashed().unwrap();
    let r = convert(&mail_pipeline(), &opts).unwrap();
    assert_eq!(r.summary.read, 0, "{r:?}");
    assert_eq!(rezzer_collection::messages_hashed().unwrap() - hashed, 2);
    assert_eq!(mail_tree(&out), docs);
}
