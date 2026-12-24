// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use std::path::Path;

use rezzer_collection::{At, WalkOptions, Walked, file_stamp, walk_folder};
use rezzer_limits::Limits;
use rezzer_pipeline::Folder;

fn put(root: &Path, rel: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, b"x").unwrap();
}

fn walk_with(root: &Path, limits: &Limits, opts: &WalkOptions) -> Walked {
    let folder = Folder::open(root).unwrap().unwrap();
    walk_folder(&folder, "run", limits, opts).unwrap()
}

fn walk(root: &Path) -> Walked {
    walk_with(root, &Limits::default(), &WalkOptions::default())
}

fn unit_addresses(w: &Walked) -> Vec<&str> {
    w.units.iter().map(|u| u.address.as_str()).collect()
}

#[test]
fn walk_lists_files_by_path_with_levels_and_stamps() {
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), "a.txt");
    put(dir.path(), "sub/b.txt");
    put(dir.path(), "sub/deep/c.txt");
    let w = walk(dir.path());
    assert!(w.complete);
    assert!(w.losses.is_empty(), "{:?}", w.losses);
    assert_eq!(
        unit_addresses(&w),
        ["run/a.txt", "run/sub/b.txt", "run/sub/deep/c.txt"]
    );
    let levels: Vec<(&str, &str)> = w
        .levels
        .iter()
        .map(|l| (l.address.as_str(), l.parent.as_str()))
        .collect();
    assert_eq!(
        levels,
        [("run", ""), ("run/sub", "run"), ("run/sub/deep", "run/sub")]
    );
    let b = &w.units[1];
    assert_eq!(b.parent, "run/sub");
    assert_eq!(b.leaf, "b.txt");
    assert_eq!(b.source_rel, "sub/b.txt");
    assert_eq!(b.size, 1);
    let meta = std::fs::metadata(dir.path().join("sub/b.txt")).unwrap();
    let folder = Folder::open(&dir.path().join("sub")).unwrap().unwrap();
    let m = folder.meta(std::ffi::OsStr::new("b.txt")).unwrap().unwrap();
    assert_eq!(b.stamp, file_stamp(&m));
    assert!(b.stamp.starts_with(&format!("f:{}:", meta.len())));
    assert_eq!(
        b.at,
        At::File {
            dirs: vec!["sub".into()],
            name: "b.txt".into()
        }
    );
    assert_eq!(w.levels[0].source_rel, "");
    assert_eq!(w.levels[1].source_rel, "sub");
}

#[test]
fn the_walk_is_sorted_by_name_bytes() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["b.txt", "a.txt", "c.txt", "d/x.txt"] {
        put(dir.path(), name);
    }
    let w = walk(dir.path());
    assert_eq!(
        unit_addresses(&w),
        ["run/a.txt", "run/b.txt", "run/c.txt", "run/d/x.txt"]
    );
}

#[cfg(unix)]
#[test]
fn symlinks_fifos_and_sockets_are_not_read_and_not_followed() {
    let dir = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    put(target.path(), "inside.txt");
    put(dir.path(), "keep.txt");
    std::os::unix::fs::symlink(target.path(), dir.path().join("link")).unwrap();
    std::os::unix::fs::symlink(target.path().join("inside.txt"), dir.path().join("flink")).unwrap();
    // rustix has no `mknodat` on Apple systems, so the test runs the system `mkfifo` (a test helper, not Rezzer).
    let made = std::process::Command::new("mkfifo")
        .arg(dir.path().join("pipe"))
        .status()
        .unwrap();
    assert!(made.success());
    let _socket = std::os::unix::net::UnixListener::bind(dir.path().join("sock")).unwrap();
    let w = walk(dir.path());
    assert_eq!(unit_addresses(&w), ["run/keep.txt"]);
    let why = |name: &str| {
        w.losses
            .iter()
            .find(|l| l.source_rel == name)
            .unwrap_or_else(|| panic!("no loss for {name}: {:?}", w.losses))
    };
    assert_eq!(why("link").why, "symbolic link, not followed");
    assert_eq!(why("link").what, "symbolic link");
    assert_eq!(why("flink").why, "symbolic link, not followed");
    assert_eq!(why("pipe").why, "not a regular file");
    assert_eq!(why("sock").why, "not a regular file");
    assert_eq!(w.losses.len(), 4);
    assert_eq!(w.levels.len(), 1, "the linked folder is not a level");
}

#[cfg(unix)]
#[test]
fn a_name_with_a_backslash_is_a_loss() {
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), "a\\b.txt");
    let w = walk(dir.path());
    assert!(w.units.is_empty());
    assert_eq!(w.losses.len(), 1);
    assert_eq!(w.losses[0].why, "name holds a backslash, not read");
    assert_eq!(w.losses[0].source_rel, "a\\b.txt");
}

#[test]
fn hidden_entries_are_one_line_each_and_not_descended() {
    let dir = tempfile::tempdir().unwrap();
    for i in 0..50 {
        put(dir.path(), &format!(".git/f{i}.txt"));
    }
    put(dir.path(), ".DS_Store");
    put(dir.path(), "a.txt");
    let w = walk(dir.path());
    assert_eq!(unit_addresses(&w), ["run/a.txt"]);
    assert_eq!(w.losses.len(), 2);
    assert!(
        w.losses
            .iter()
            .all(|l| l.why.starts_with("hidden, not read"))
    );
    assert!(w.losses.iter().all(|l| l.why.contains("--include-hidden")));
    assert_eq!(w.levels.len(), 1);
    let w = walk_with(
        dir.path(),
        &Limits::default(),
        &WalkOptions {
            include_hidden: true,
            ..WalkOptions::default()
        },
    );
    assert!(w.losses.is_empty(), "{:?}", w.losses);
    assert_eq!(w.units.len(), 52);
    assert_eq!(w.levels.len(), 2);
}

#[cfg(unix)]
#[test]
fn output_inside_source_is_skipped() {
    use std::os::unix::fs::MetadataExt;
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), "a.txt");
    put(dir.path(), "out/result.md");
    put(dir.path(), "out/deeper/more.md");
    let out = std::fs::metadata(dir.path().join("out")).unwrap();
    let skip = Some((out.dev(), out.ino()));
    let w = walk_with(
        dir.path(),
        &Limits::default(),
        &WalkOptions {
            skip,
            ..WalkOptions::default()
        },
    );
    assert_eq!(unit_addresses(&w), ["run/a.txt"]);
    assert_eq!(w.losses.len(), 1, "{:?}", w.losses);
    assert_eq!(w.losses[0].address, "run/out");
    assert_eq!(w.losses[0].why, "the output folder, not read as source");
    assert_eq!(w.levels.len(), 1);
    // Without the skip the folder is read.
    let w = walk(dir.path());
    assert_eq!(w.units.len(), 3);
    // Another identity skips nothing.
    let w = walk_with(
        dir.path(),
        &Limits::default(),
        &WalkOptions {
            skip: Some((out.dev(), out.ino() + 1)),
            ..WalkOptions::default()
        },
    );
    assert_eq!(w.units.len(), 3);
}

#[test]
fn a_folder_that_holds_a_run_is_not_walked() {
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), "a.txt");
    put(dir.path(), "other/.rezzer/run.json");
    put(dir.path(), "other/x.txt.md");
    // A `.rezzer/` without a run file is no run: walked as source (its dot folder is hidden).
    put(dir.path(), "plain/.rezzer/notes");
    put(dir.path(), "plain/y.txt");
    // A first run that stopped before its run file: only `lock` and an empty `tmp/`.
    put(dir.path(), "half/.rezzer/lock");
    std::fs::create_dir_all(dir.path().join("half/.rezzer/tmp")).unwrap();
    put(dir.path(), "half/z.txt.md");
    let w = walk(dir.path());
    assert_eq!(unit_addresses(&w), ["run/a.txt", "run/plain/y.txt"]);
    let why: Vec<(&str, &str)> = w
        .losses
        .iter()
        .map(|l| (l.address.as_str(), l.why.as_str()))
        .collect();
    assert!(
        why.contains(&("run/other", "a Rezzer run folder, not read as source")),
        "{why:?}"
    );
    assert!(
        why.contains(&("run/half", "a Rezzer run folder, not read as source")),
        "{why:?}"
    );
}

fn deep_tree(root: &Path) {
    put(root, "top.txt");
    put(root, "l1/a.txt");
    put(root, "l1/l2/b.txt");
    put(root, "l1/l2/l3/c.txt");
    put(root, "l1/l2/l3/l4/d.txt");
}

#[test]
fn walk_depth_limit_cuts_with_a_loss() {
    let dir = tempfile::tempdir().unwrap();
    deep_tree(dir.path());
    let cut = |depth: u32| {
        walk_with(
            dir.path(),
            &Limits {
                max_walk_depth: depth,
                ..Limits::default()
            },
            &WalkOptions::default(),
        )
    };
    let w = cut(2);
    assert_eq!(
        unit_addresses(&w),
        ["run/l1/a.txt", "run/l1/l2/b.txt", "run/top.txt"]
    );
    assert_eq!(w.losses.len(), 1);
    assert_eq!(w.losses[0].why, "folder deeper than 2 levels");
    assert_eq!(w.losses[0].source_rel, "l1/l2/l3");
    // One level more: the next cut moves down by one.
    let w = cut(3);
    assert_eq!(w.units.len(), 4);
    assert_eq!(w.losses[0].source_rel, "l1/l2/l3/l4");
    let w = cut(4);
    assert_eq!(w.units.len(), 5);
    assert!(w.losses.is_empty());
    assert!(w.complete);
    assert_eq!(cut(0).units.len(), 1);
}

#[test]
fn entry_limit_stops_the_walk_honestly() {
    let dir = tempfile::tempdir().unwrap();
    for i in 0..5 {
        put(dir.path(), &format!("f{i}.txt"));
    }
    let with = |n: u64| {
        walk_with(
            dir.path(),
            &Limits {
                max_container_entries: n,
                ..Limits::default()
            },
            &WalkOptions::default(),
        )
    };
    let w = with(3);
    assert_eq!(w.units.len(), 3);
    assert!(!w.complete);
    assert_eq!(w.losses.len(), 1);
    assert!(
        w.losses[0].why.starts_with("2 more entries in "),
        "{}",
        w.losses[0].why
    );
    let w = with(4);
    assert_eq!(w.units.len(), 4);
    assert!(w.losses[0].why.starts_with("1 more entry in "));
    let w = with(5);
    assert_eq!(w.units.len(), 5);
    assert!(w.complete);
    assert!(w.losses.is_empty());
}

#[test]
fn entry_limit_names_folders_not_opened_yet() {
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), "a/one.txt");
    put(dir.path(), "a/two.txt");
    put(dir.path(), "b/three.txt");
    put(dir.path(), "z.txt");
    let w = walk_with(
        dir.path(),
        &Limits {
            max_container_entries: 3,
            ..Limits::default()
        },
        &WalkOptions::default(),
    );
    // Root lists a, b, z.txt (3 entries); a is opened and holds 2 more than the room (0).
    assert!(!w.complete);
    let why: Vec<&str> = w.losses.iter().map(|l| l.why.as_str()).collect();
    assert!(
        why.iter()
            .any(|w| w.starts_with("2 more entries in a not walked")),
        "{why:?}"
    );
    assert!(
        why.iter()
            .any(|w| w.starts_with("folder b not opened, and more entries not walked")),
        "{why:?}"
    );
    assert_eq!(unit_addresses(&w), ["run/z.txt"]);
}

#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_opened_is_a_loss() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), "ok.txt");
    put(dir.path(), "sub/hidden.txt");
    let sub = dir.path().join("sub");
    std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o000)).unwrap();
    // Root (or a file system that ignores modes) reads anything: the test cannot bind there.
    let readable = std::fs::read_dir(&sub).is_ok();
    let w = walk(dir.path());
    std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o755)).unwrap();
    // The part that does not need the permission always runs.
    assert!(unit_addresses(&w).contains(&"run/ok.txt"));
    if readable {
        eprintln!("SKIP: the folder is readable with mode 000 (running as root?)");
        return;
    }
    assert_eq!(unit_addresses(&w), ["run/ok.txt"]);
    assert_eq!(w.losses.len(), 1);
    assert_eq!(w.losses[0].source_rel, "sub");
    assert!(
        w.losses[0].why.contains("ermission denied"),
        "{}",
        w.losses[0].why
    );
    assert_eq!(w.levels.len(), 1);
    assert_eq!(w.unknown_levels, ["run/sub"]);
    assert!(w.complete, "an unreadable folder is not the entry limit");
    assert!(!w.losses[0].why.contains("os error"), "{}", w.losses[0].why);
}

#[cfg(unix)]
#[test]
fn a_hidden_output_folder_gets_the_output_line() {
    use std::os::unix::fs::MetadataExt;
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), "a.txt");
    put(dir.path(), ".out/r.md");
    let out = std::fs::metadata(dir.path().join(".out")).unwrap();
    let opts = WalkOptions {
        skip: Some((out.dev(), out.ino())),
        ..WalkOptions::default()
    };
    let w = walk_with(dir.path(), &Limits::default(), &opts);
    // One line, as the output folder (not as a hidden one).
    assert_eq!(w.losses.len(), 1, "{:?}", w.losses);
    assert_eq!(w.losses[0].why, "the output folder, not read as source");
    assert_eq!(unit_addresses(&w), ["run/a.txt"]);
    // Without the identity it is an ordinary hidden folder.
    assert_eq!(walk(dir.path()).losses.len(), 1);
}

#[test]
fn names_that_collide_get_distinct_addresses() {
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), "a b.txt");
    put(dir.path(), "a_b.txt");
    let w = walk(dir.path());
    let addrs = unit_addresses(&w);
    assert_eq!(addrs.len(), 2);
    assert_ne!(addrs[0], addrs[1]);
}

#[test]
fn a_level_named_overview_is_not_given_a_reserved_leaf() {
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), "overview/x.txt");
    let w = walk(dir.path());
    assert_ne!(w.levels[1].address, "run/overview");
    assert!(w.levels[1].address.starts_with("run/overview-"));
}

#[cfg(unix)]
#[test]
fn an_entry_whose_meta_fails_marks_its_level_unknown() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), "a b.txt");
    // Open first, then take the search permission away: the names list, the stat of each fails.
    let folder = Folder::open(dir.path()).unwrap().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o444)).unwrap();
    let statable = std::fs::metadata(dir.path().join("a b.txt")).is_ok();
    let walked = walk_folder(&folder, "run", &Limits::default(), &WalkOptions::default());
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    if statable {
        eprintln!("SKIP: the entry can be read without search permission (running as root?)");
        return;
    }
    let Ok(w) = walked else {
        // macOS lists a folder through a search too; Linux lists and fails at the stat.
        eprintln!("SKIP: this system cannot list a folder without search permission");
        return;
    };
    assert!(w.units.is_empty());
    assert_eq!(w.losses.len(), 1);
    assert_eq!(w.losses[0].why, "permission denied");
    // The level's address, which a journal can match; never the slugged-away raw name.
    assert_eq!(w.unknown_levels, ["run"]);
    assert!(w.complete);
}

/// Without the `mail` feature a Maildir is a plain folder of files: its messages are units
/// of their `cur` and `new` folders, `tmp` included. Run it with
/// `cargo nextest run -p rezzer-collection --no-default-features --test all walk::`.
#[cfg(not(feature = "mail"))]
#[test]
fn without_mail_a_maildir_is_a_plain_folder() {
    let dir = tempfile::tempdir().unwrap();
    for rel in ["Mail/cur/1.host:2,S", "Mail/new/2.host", "Mail/tmp/3.host"] {
        put(dir.path(), rel);
    }
    std::fs::create_dir_all(dir.path().join("Mail/.Sent/cur")).unwrap();
    let w = walk(dir.path());
    assert_eq!(
        unit_addresses(&w),
        [
            "run/Mail/cur/1.host:2,S",
            "run/Mail/new/2.host",
            "run/Mail/tmp/3.host"
        ]
    );
    assert!(w.units.iter().all(|u| u.mail.is_none()));
    assert!(w.losses.iter().any(|l| l.address == "run/Mail/.Sent"));
}
