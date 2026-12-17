// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Maildir names and mailbox store layouts. Every listing is built in code.

use mailstore::{
    DirEntry, DirKind, MailboxPath, classify_dir, is_maildir, is_maildir_name,
    is_maildir_program_file, mailbox_path, maildirpp_path, unique_name,
};
use std::collections::BTreeMap;

type Level = (&'static str, DirKind);
type Levels = Vec<Level>;

const UUID: &str = "0A1B2C3D-4E5F-6071-8293-A4B5C6D7E8F9";

fn dir(name: &str) -> DirEntry {
    DirEntry {
        name: name.to_string(),
        dir: true,
    }
}

fn file(name: &str) -> DirEntry {
    DirEntry {
        name: name.to_string(),
        dir: false,
    }
}

fn try_path_in(root: DirKind, levels: &[(&str, DirKind)]) -> Option<MailboxPath> {
    let owned: Vec<(String, DirKind)> = levels.iter().map(|(n, k)| (n.to_string(), *k)).collect();
    mailbox_path(root, &owned)
}

fn path_in(root: DirKind, levels: &[(&str, DirKind)]) -> MailboxPath {
    try_path_in(root, levels).unwrap_or_else(|| panic!("{root:?} {levels:?} has a path"))
}

/// The levels below a plain run root.
fn try_path(levels: &[(&str, DirKind)]) -> Option<MailboxPath> {
    try_path_in(Plain, levels)
}

fn path(levels: &[(&str, DirKind)]) -> MailboxPath {
    path_in(Plain, levels)
}

fn segs(s: &[&str]) -> MailboxPath {
    MailboxPath(s.iter().map(|s| s.to_string()).collect())
}

use DirKind::{AppleMailbox, AppleStore, Maildir, MaildirRoot, Plain, ThunderbirdChildren};

#[test]
fn maildir_unique_name_ignores_flags_and_folder() {
    let base = "1234.M1P2.host,S=4542,W=4642";
    assert_eq!(unique_name("1234.M1P2.host,S=4542,W=4642:2,Sb"), base);
    assert_eq!(unique_name("1234.M1P2.host,S=4542,W=4642:2,RSb"), base);
    // The same message in new/, before any flag was set.
    assert_eq!(unique_name(base), base);
    // File systems that forbid ':' get '!' from some tools.
    assert_eq!(unique_name("1234.M1P2.host,S=4542,W=4642!2,S"), base);
    assert_eq!(unique_name("1234.M1P2.host:2,"), "1234.M1P2.host");
    // mbsync writes ';' on Windows (its FieldDelimiter default), as the two files of
    // mail-parser's Maildir test folder have it.
    assert_eq!(unique_name("1234.M1P2.host,S=4542,W=4642;2,Sb"), base);
    assert_eq!(unique_name("1234.M1P2.host,S=4542,W=4642;2,"), base);
    assert!(is_maildir_name(
        "1234567890.M20046P2137.mailserver,S=4542,W=4642;2,Sb"
    ));
}

/// The time part of a Maildir name is a Unix time in seconds: 9 to 11 digits (11 lasts until
/// the year 5138). A longer number is no such time: a 14-digit `YYYYMMDDhhmmss` stamp of a
/// project file is no Maildir name, unless it has an info part.
#[test]
fn maildir_name_time_has_nine_to_eleven_digits() {
    assert!(is_maildir_name("123456789.M1P2.host"));
    assert!(is_maildir_name("1234567890.M1P2.host"));
    assert!(is_maildir_name("12345678901.M1P2.host"));
    assert!(!is_maildir_name("12345678.M1P2.host"));
    assert!(!is_maildir_name("123456789012.M1P2.host"));
    assert!(!is_maildir_name("20240101123456.backup.tar"));
    // With an info part it is a Maildir name whatever its stem.
    assert!(is_maildir_name("20240101123456.backup.tar:2,S"));
}

#[test]
fn unique_name_never_cuts_to_an_unsafe_stem() {
    for name in [
        ":2,S", "!2,S", ";2,S", ".:2,S", "..:2,", "..!2,RS", "..;2,S",
    ] {
        assert_eq!(unique_name(name), name, "{name:?}");
    }
    assert_eq!(unique_name("...:2,S"), "...");
}

#[test]
fn unique_name_is_stable_when_flags_are_added() {
    for x in ["a", "a!2,b", "a:2,b", "a!2,", "a;2,S", "x,S=1"] {
        let flagged = format!("{x}:2,S");
        assert_eq!(unique_name(&flagged), unique_name(x), "{x:?}");
        let banged = format!("{x}!2,RS");
        assert_eq!(unique_name(&banged), unique_name(x), "{x:?}");
        let semi = format!("{x};2,RS");
        assert_eq!(unique_name(&semi), unique_name(x), "{x:?}");
    }
}

#[test]
fn is_maildir_needs_cur_new_and_tmp_folders() {
    assert!(is_maildir(&[dir("cur"), dir("new"), dir("tmp")]));
    // Two folders named cur and new alone are no evidence: a project can have them.
    assert!(!is_maildir(&[dir("cur"), dir("new")]));
    assert!(!is_maildir(&[dir("cur"), dir("new"), file("tmp")]));
    assert!(!is_maildir(&[dir("cur"), dir("tmp")]));
    assert!(!is_maildir(&[dir("new"), dir("tmp")]));
    assert!(!is_maildir(&[file("cur"), dir("new")]));
    assert!(!is_maildir(&[dir("Cur"), dir("New")]));
    assert!(!is_maildir(&[]));
}

#[test]
fn maildirpp_names_split_on_dots() {
    let v = |s: &[&str]| Some(s.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert_eq!(maildirpp_path(".Archive.2019"), v(&["Archive", "2019"]));
    assert_eq!(maildirpp_path(".Sent"), v(&["Sent"]));
    assert_eq!(maildirpp_path(".Sent Items"), v(&["Sent Items"]));
    for bad in [
        ".",
        "..",
        "...",
        "",
        "Archive",
        ".Archive..2019",
        ".Archive.",
        "..Archive",
        ".a\\b",
        ".a\0b",
        ".a/b",
    ] {
        assert_eq!(maildirpp_path(bad), None, "{bad:?}");
    }
}

#[test]
fn maildirpp_names_decode_modified_utf7() {
    let v = |s: &[&str]| Some(s.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert_eq!(maildirpp_path(".Entw&APw-rfe"), v(&["Entw\u{fc}rfe"]));
    assert_eq!(maildirpp_path(".R&-D"), v(&["R&D"]));
    assert_eq!(maildirpp_path(".&-"), v(&["&"]));
    assert_eq!(
        maildirpp_path(".Archiv.Entw&APw-rfe"),
        v(&["Archiv", "Entw\u{fc}rfe"])
    );
    // A surrogate pair: U+1F600.
    assert_eq!(maildirpp_path(".&2D3eAA-"), v(&["\u{1f600}"]));
    // Not strictly valid: kept as written.
    for raw in [
        "R&D-Team",      // 6 bits: no whole UTF-16 unit
        "Entw&APw",      // no closing '-'
        "&APx-",         // pad bits not zero
        "&AGE-",         // 'a' is printable ASCII, which is never encoded
        "&AC8-",         // '/' the same
        "&2D0-",         // a lone high surrogate
        "&3gA-",         // a lone low surrogate
        "&AAA-",         // NUL
        "&AB8-",         // a control character
        "&A?w-",         // not a base64 letter
        "Entw\u{fc}rfe", // already UTF-8
    ] {
        assert_eq!(maildirpp_path(&format!(".{raw}")), v(&[raw]), "{raw:?}");
    }
}

#[test]
fn layouts_by_name() {
    assert_eq!(
        classify_dir("Maildir", &[dir("cur"), dir("new"), dir("tmp")]),
        Maildir
    );
    assert_eq!(classify_dir("Maildir", &[dir("cur"), dir("new")]), Plain);
    assert_eq!(
        classify_dir(
            "Maildir",
            &[dir("cur"), dir("new"), dir("tmp"), dir(".Archive")]
        ),
        MaildirRoot
    );
    assert_eq!(
        classify_dir("INBOX.mbox", &[file("Info.plist"), dir("Messages")]),
        AppleMailbox
    );
    assert_eq!(classify_dir("INBOX.mbox", &[dir(UUID)]), AppleMailbox);
    assert_eq!(
        classify_dir("V10", &[dir(UUID), dir("MailData")]),
        AppleStore
    );
    assert_eq!(
        classify_dir("Inbox.sbd", &[file("Projects"), file("Projects.msf")]),
        ThunderbirdChildren
    );
    assert_eq!(
        classify_dir("exports", &[dir("2020"), file("notes.txt")]),
        Plain
    );
}

#[test]
fn more_layout_cues() {
    // The account folder below V<n> holds the mailboxes.
    assert_eq!(
        classify_dir(UUID, &[dir("INBOX.mbox"), dir("Archive.mbox")]),
        AppleStore
    );
    assert_eq!(classify_dir("V2", &[dir(UUID)]), AppleStore);
    // A mailbox that only holds child mailboxes.
    assert_eq!(
        classify_dir("Archive.mbox", &[dir("2019.mbox")]),
        AppleMailbox
    );
    // A Thunderbird account folder: mbox files with their .msf summaries.
    assert_eq!(
        classify_dir(
            "Local Folders",
            &[file("Inbox"), file("Inbox.msf"), dir("Inbox.sbd")]
        ),
        ThunderbirdChildren
    );
    // Apple Mail's "Export Mailbox" writes a plain mbox file into X.mbox/: no cue.
    assert_eq!(
        classify_dir("INBOX.mbox", &[file("mbox"), file("table_of_contents")]),
        Plain
    );
    // Takeout keeps mbox files in Takeout/Mail/: the name Mail is no cue.
    assert_eq!(classify_dir("Mail", &[file("Inbox.mbox")]), Plain);
    assert_eq!(classify_dir("V10", &[dir("notes")]), Plain);
    assert_eq!(classify_dir("Vx", &[dir(UUID)]), Plain);
    assert_eq!(classify_dir("V", &[dir(UUID)]), Plain);
    assert_eq!(classify_dir("V10", &[file(UUID)]), Plain);
    assert_eq!(classify_dir("Box.mbox", &[file("Messages")]), Plain);
    // A Maildir++ root shows its `.Name` folders; a dotted file is no cue.
    assert_eq!(
        classify_dir(
            "Maildir",
            &[dir("cur"), dir("new"), dir("tmp"), file(".Archive")]
        ),
        Maildir
    );
    assert_eq!(
        classify_dir(
            "INBOX",
            &[dir("cur"), dir("new"), dir("tmp"), file("dovecot-uidlist")]
        ),
        Maildir
    );
    // Content cues come before name cues.
    assert_eq!(
        classify_dir("Inbox.sbd", &[dir("cur"), dir("new"), dir("tmp")]),
        Maildir
    );
}

#[test]
fn mailbox_path_strips_account_roots() {
    assert_eq!(
        path(&[
            ("V10", AppleStore),
            (UUID, AppleStore),
            ("Archive.mbox", AppleMailbox),
            ("2019.mbox", AppleMailbox),
        ]),
        segs(&["Archive", "2019"])
    );
    assert_eq!(
        path(&[
            ("Mail", Plain),
            ("Local Folders", ThunderbirdChildren),
            ("Inbox.sbd", ThunderbirdChildren),
            ("Projects", Plain),
        ]),
        segs(&["Inbox", "Projects"])
    );
    assert_eq!(
        path(&[("Maildir", MaildirRoot), (".Archive.2019", Maildir)]),
        segs(&["Archive", "2019"])
    );
    assert_eq!(
        path(&[("exports", Plain), ("2020", Plain)]),
        segs(&["exports", "2020"])
    );
}

#[test]
fn maildirpp_root_is_inbox_and_storage_levels_are_skipped() {
    assert_eq!(path(&[("Maildir", MaildirRoot)]), segs(&["INBOX"]));
    // A Maildir++ ".INBOX" would read as the root: it keeps its name.
    assert_eq!(
        path(&[("Maildir", MaildirRoot), (".INBOX", Maildir)]),
        segs(&[".INBOX"])
    );
    assert_eq!(
        path(&[("mail", Plain), ("Maildir", MaildirRoot)]),
        segs(&["INBOX"])
    );
    assert_eq!(
        path(&[("Maildir", MaildirRoot), ("cur", Plain)]),
        segs(&["INBOX"])
    );
    assert_eq!(
        path(&[("Maildir", MaildirRoot), (".Sent", Maildir), ("new", Plain)]),
        segs(&["Sent"])
    );
    assert_eq!(
        path(&[("Maildir", MaildirRoot), (".Entw&APw-rfe", Maildir)]),
        segs(&["Entw\u{fc}rfe"])
    );
    // Dovecot's LAYOUT=fs: a plain-named Maildir below the root.
    assert_eq!(
        path(&[("Maildir", MaildirRoot), ("Archive", Maildir)]),
        segs(&["Archive"])
    );
    // The folders inside an Apple mailbox are its storage, not mailboxes.
    assert_eq!(
        path(&[
            ("V10", AppleStore),
            (UUID, AppleStore),
            ("INBOX.mbox", AppleMailbox),
            (UUID, Plain),
            ("Data", Plain),
            ("0", Plain),
            ("Messages", Plain),
        ]),
        segs(&["INBOX"])
    );
    assert_eq!(path(&[]), segs(&[]));
}

#[test]
fn sibling_maildirs_keep_their_names() {
    // mbsync and offlineimap: one Maildir per mailbox, side by side in the run root.
    assert_eq!(path(&[("INBOX", Maildir)]), segs(&["INBOX"]));
    assert_eq!(path(&[("Sent", Maildir)]), segs(&["Sent"]));
    assert_eq!(path(&[("Archive", Maildir)]), segs(&["Archive"]));
    assert_eq!(
        path(&[("Archive", Maildir), ("2019", Maildir)]),
        segs(&["Archive", "2019"])
    );
    assert_eq!(
        path(&[("Archive", Maildir), ("cur", Plain)]),
        segs(&["Archive"])
    );
    // A bare Maildir with no Maildir++ folders is named by its folder.
    assert_eq!(path(&[("Maildir", Maildir)]), segs(&["Maildir"]));
    // No account root: the levels above stay.
    assert_eq!(
        path(&[("acct", Plain), ("Sent", Maildir)]),
        segs(&["acct", "Sent"])
    );
}

#[test]
fn dotted_folder_below_a_maildir_must_be_a_maildir() {
    assert_eq!(
        path(&[
            ("Maildir", MaildirRoot),
            (".git", Plain),
            ("objects", Plain)
        ]),
        segs(&[".git", "objects"])
    );
    assert_eq!(
        path(&[("Maildir", MaildirRoot), (".Sent", Plain)]),
        segs(&[".Sent"])
    );
}

#[test]
fn names_are_kept_as_written() {
    assert_eq!(path(&[("50% off", Plain)]), segs(&["50% off"]));
    assert_eq!(path(&[("...", Plain)]), segs(&["..."]));
    assert_eq!(path(&[("a%2Fb", Plain)]), segs(&["a%2Fb"]));
    // A stripped suffix never leaves an empty segment or a step up.
    assert_eq!(path(&[("...mbox", AppleMailbox)]), segs(&["...mbox"]));
    assert_eq!(path(&[("..mbox", AppleMailbox)]), segs(&["..mbox"]));
    assert_eq!(path(&[(".mbox", AppleMailbox)]), segs(&[".mbox"]));
    assert_eq!(
        path(&[("..sbd", ThunderbirdChildren), ("x", Plain)]),
        segs(&["..sbd", "x"])
    );
    // So two such names can share a segment (only hostile names do).
    assert_eq!(
        path(&[(".mbox.mbox", AppleMailbox)]),
        path(&[(".mbox", AppleMailbox)])
    );
    // A Maildir++ name that does not split is one segment, as written.
    assert_eq!(
        path(&[("Maildir", MaildirRoot), (".Archive..2019", Maildir)]),
        segs(&[".Archive..2019"])
    );
}

#[test]
fn a_name_no_listing_gives_has_no_path() {
    for bad in ["", ".", "..", "a/b", "/", "a\\b", "a\0b"] {
        assert_eq!(try_path(&[(bad, Plain)]), None, "{bad:?}");
        assert_eq!(
            try_path(&[("Maildir", MaildirRoot), (bad, Maildir)]),
            None,
            "{bad:?}"
        );
        // Also below a storage level, where the walk would stop.
        assert_eq!(
            try_path(&[("Archive", Maildir), ("cur", Plain), (bad, Plain)]),
            None,
            "{bad:?}"
        );
    }
}

#[test]
fn distinct_folders_of_one_store_never_collide() {
    let stores: Vec<Vec<Levels>> = vec![
        // Maildir++.
        vec![
            vec![("Maildir", MaildirRoot)],
            vec![("Maildir", MaildirRoot), (".Archive", Maildir)],
            vec![("Maildir", MaildirRoot), (".Archive.2019", Maildir)],
            vec![("Maildir", MaildirRoot), (".Archive2019", Maildir)],
            vec![("Maildir", MaildirRoot), (".Archive 2019", Maildir)],
            vec![("Maildir", MaildirRoot), (".Archive..2019", Maildir)],
            vec![("Maildir", MaildirRoot), ("Archive.2019", Maildir)],
            vec![("Maildir", MaildirRoot), (".INBOX", Maildir)],
            vec![("Maildir", MaildirRoot), (".INBOX.sub", Maildir)],
            vec![("Maildir", MaildirRoot), (".Entw&APw-rfe", Maildir)],
            vec![("Maildir", MaildirRoot), (".Entw&APw-rfe.x", Maildir)],
        ],
        // mbsync and offlineimap.
        vec![
            vec![("INBOX", Maildir)],
            vec![("Sent", Maildir)],
            vec![("Archive", Maildir)],
            vec![("Archive", Maildir), ("2019", Maildir)],
            vec![("Archive.2019", Maildir)],
        ],
        // Apple Mail, one account.
        vec![
            vec![
                ("V10", AppleStore),
                (UUID, AppleStore),
                ("INBOX.mbox", AppleMailbox),
            ],
            vec![
                ("V10", AppleStore),
                (UUID, AppleStore),
                ("Archive.mbox", AppleMailbox),
            ],
            vec![
                ("V10", AppleStore),
                (UUID, AppleStore),
                ("Archive.mbox", AppleMailbox),
                ("2019.mbox", AppleMailbox),
            ],
            vec![
                ("V10", AppleStore),
                (UUID, AppleStore),
                ("Archive 2019.mbox", AppleMailbox),
            ],
        ],
        // Thunderbird, one account.
        vec![
            vec![
                ("Mail", Plain),
                ("Local Folders", ThunderbirdChildren),
                ("Inbox", Plain),
            ],
            vec![
                ("Mail", Plain),
                ("Local Folders", ThunderbirdChildren),
                ("Inbox.sbd", ThunderbirdChildren),
                ("Projects", Plain),
            ],
            vec![
                ("Mail", Plain),
                ("Local Folders", ThunderbirdChildren),
                ("Projects", Plain),
            ],
            vec![
                ("Mail", Plain),
                ("Local Folders", ThunderbirdChildren),
                ("Inbox.Projects", Plain),
            ],
        ],
        // No store.
        vec![
            vec![("exports", Plain), ("2020", Plain)],
            vec![("exports", Plain), ("2020", Plain), ("a", Plain)],
            vec![("exports", Plain), ("2020.a", Plain)],
            vec![("exports", Plain), ("2020%2Fa", Plain)],
        ],
    ];
    for folders in &stores {
        let mut seen: BTreeMap<MailboxPath, &Levels> = BTreeMap::new();
        for levels in folders {
            let p = path(levels);
            if let Some(other) = seen.insert(p.clone(), levels) {
                panic!("{levels:?} and {other:?} both give {p:?}");
            }
        }
    }
}

#[test]
fn parent_mailbox_path_is_a_prefix_of_its_child() {
    let pairs: [(&[Level], &[Level]); 2] = [
        (
            &[
                ("V10", AppleStore),
                (UUID, AppleStore),
                ("Archive.mbox", AppleMailbox),
            ],
            &[
                ("V10", AppleStore),
                (UUID, AppleStore),
                ("Archive.mbox", AppleMailbox),
                ("2019.mbox", AppleMailbox),
            ],
        ),
        (
            &[
                ("Mail", Plain),
                ("Local Folders", ThunderbirdChildren),
                ("Inbox", Plain),
            ],
            &[
                ("Mail", Plain),
                ("Local Folders", ThunderbirdChildren),
                ("Inbox.sbd", ThunderbirdChildren),
                ("Projects", Plain),
            ],
        ),
    ];
    for (parent, child) in pairs {
        let (p, c) = (path(parent), path(child));
        assert!(!p.0.is_empty());
        assert!(c.0.starts_with(&p.0), "{p:?} is no prefix of {c:?}");
    }
}

#[test]
fn mailbox_paths_sort_by_segments() {
    let mut paths = vec![
        segs(&["Archive-x"]),
        segs(&["Archive", "2019"]),
        segs(&["Archive"]),
        segs(&["INBOX"]),
    ];
    paths.sort();
    // By segments "Archive/2019" comes before "Archive-x", though '/' sorts after '-'.
    assert_eq!(
        paths,
        vec![
            segs(&["Archive"]),
            segs(&["Archive", "2019"]),
            segs(&["Archive-x"]),
            segs(&["INBOX"]),
        ]
    );
    assert!("Archive/2019" > "Archive-x");
}

#[test]
fn run_root_that_is_a_maildirpp_root() {
    assert_eq!(path_in(MaildirRoot, &[]), segs(&["INBOX"]));
    assert_eq!(path_in(MaildirRoot, &[("cur", Plain)]), segs(&["INBOX"]));
    assert_eq!(path_in(MaildirRoot, &[(".Sent", Maildir)]), segs(&["Sent"]));
    assert_eq!(
        path_in(MaildirRoot, &[(".Archive.2019", Maildir), ("cur", Plain)]),
        segs(&["Archive", "2019"])
    );
}

#[test]
fn run_root_kinds_act_as_the_parent_of_the_first_level() {
    // The run root's own name is no level: a store root that is no account root has no name.
    assert_eq!(path_in(Maildir, &[]), segs(&[]));
    assert_eq!(path_in(Maildir, &[("new", Plain)]), segs(&[]));
    assert_eq!(path_in(Maildir, &[("2019", Maildir)]), segs(&["2019"]));
    assert_eq!(
        path_in(AppleMailbox, &[(UUID, Plain), ("Data", Plain)]),
        segs(&[])
    );
    assert_eq!(
        path_in(AppleMailbox, &[("2019.mbox", AppleMailbox)]),
        segs(&["2019"])
    );
    assert_eq!(
        path_in(
            AppleStore,
            &[(UUID, AppleStore), ("INBOX.mbox", AppleMailbox)]
        ),
        segs(&["INBOX"])
    );
    assert_eq!(
        path_in(ThunderbirdChildren, &[("Inbox", Plain)]),
        segs(&["Inbox"])
    );
    assert_eq!(try_path_in(MaildirRoot, &[("..", Maildir)]), None);
}

/// One store: the run root folder's name and kind, and the levels below it of each mailbox.
struct Store {
    name: &'static str,
    kind: DirKind,
    /// The store folder is an account root, so a folder above it adds nothing to a path.
    account_root: bool,
    mailboxes: Vec<Levels>,
}

#[test]
fn a_plain_folder_above_the_store_keeps_the_paths() {
    // Rule: with the store as run root and with one plain folder above it (the store folder
    // then being levels[0]) the paths are equal when the store folder is an account root
    // (Maildir++ root, Apple store, Thunderbird account folder), which drops what is above.
    // Else the store folder's own name comes first, as for any plain level.
    let stores = vec![
        Store {
            name: "Maildir",
            kind: MaildirRoot,
            account_root: true,
            mailboxes: vec![
                vec![],
                vec![("cur", Plain)],
                vec![(".Sent", Maildir)],
                vec![(".Archive.2019", Maildir), ("cur", Plain)],
                vec![(".Entw&APw-rfe", Maildir)],
                vec![(".INBOX", Maildir)],
                vec![(".git", Plain), ("objects", Plain)],
                vec![("Archive", Maildir)],
            ],
        },
        Store {
            name: "V10",
            kind: AppleStore,
            account_root: true,
            mailboxes: vec![
                vec![(UUID, AppleStore), ("INBOX.mbox", AppleMailbox)],
                vec![
                    (UUID, AppleStore),
                    ("Archive.mbox", AppleMailbox),
                    ("2019.mbox", AppleMailbox),
                ],
                vec![
                    (UUID, AppleStore),
                    ("INBOX.mbox", AppleMailbox),
                    (UUID, Plain),
                    ("Data", Plain),
                ],
            ],
        },
        Store {
            name: "Local Folders",
            kind: ThunderbirdChildren,
            account_root: true,
            mailboxes: vec![
                vec![("Inbox", Plain)],
                vec![("Inbox.sbd", ThunderbirdChildren), ("Projects", Plain)],
            ],
        },
        Store {
            name: "Mail",
            kind: Plain,
            account_root: false,
            mailboxes: vec![
                vec![("INBOX", Maildir)],
                vec![("Sent", Maildir), ("cur", Plain)],
                vec![("Archive", Maildir), ("2019", Maildir)],
            ],
        },
        Store {
            name: "exports",
            kind: Plain,
            account_root: false,
            mailboxes: vec![vec![("2020", Plain)], vec![("2020", Plain), ("a", Plain)]],
        },
    ];
    for store in &stores {
        for levels in &store.mailboxes {
            let as_root = path_in(store.kind, levels);
            let mut above: Levels = vec![(store.name, store.kind)];
            above.extend(levels.iter().copied());
            let below_plain = path_in(Plain, &above);
            let mut expected = as_root.0.clone();
            if !store.account_root {
                expected.insert(0, store.name.to_string());
            }
            assert_eq!(below_plain.0, expected, "{} {levels:?}", store.name);
        }
    }
}

#[test]
fn maildir_file_names_have_the_writers_form() {
    // `<time>.<unique>.<host>` (the Maildir spec), with or without the info part.
    for name in [
        "1700000000.M1P2.host",
        "1700000000.M1P2.host:2,S",
        "1700000000.M1P2.host,S=1234:2,RS",
        "1.2.h!2,",
        "1700000000.123_4.host.example.org",
        // The time is a Unix time: 9 digits from 1973 on.
        "123456789.a.b",
    ] {
        assert!(is_maildir_name(name), "{name}");
    }
    // An info part alone marks a Maildir file too: writers differ in the unique part.
    assert!(is_maildir_name("abc:2,S"));
    for name in [
        "notes.txt",
        "data.csv",
        "2024.csv",
        // Dated or versioned names: the first part is no Unix time.
        "2024.01.csv",
        "2024.05.12.log",
        "1.2.3",
        "12345678.a.b",
        "1700000000",
        "1700000000.host",
        ".1.2.host",
        "x1.2.host",
        "1..host",
        "1.2.",
        "",
        "abc:2",
    ] {
        assert!(!is_maildir_name(name), "{name}");
    }
}

#[test]
fn only_known_files_are_the_mail_programs() {
    for name in [
        "dovecot-uidlist",
        "dovecot-keywords",
        "dovecot.index",
        "dovecot.index.cache",
        "dovecot.index.log",
        "dovecot-uidvalidity",
        "dovecot-uidvalidity.5f3a2b1c",
        "dovecot.mailbox.log",
        "maildirfolder",
        "maildirsize",
        "subscriptions",
        "courierimapuiddb",
        "courierimapkeywords",
        "courierimapsubscribed",
        "courierpop3dsizelist",
        ".uidvalidity",
        ".mbsyncstate",
        ".isyncuidmap.db",
    ] {
        assert!(is_maildir_program_file(name), "{name}");
    }
    for name in [
        "README.md",
        "notes.txt",
        "dovecot",
        "index",
        "Subscriptions.txt",
        "courier",
    ] {
        assert!(!is_maildir_program_file(name), "{name}");
    }
}
