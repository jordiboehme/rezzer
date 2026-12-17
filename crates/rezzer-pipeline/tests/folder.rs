// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The public folder handle with its metadata and name helpers.

use std::ffi::OsStr;

use rezzer_pipeline::{
    EntryKind, Folder, WriteMode, Written, folder_stem, has_bundle_suffix, is_plain_component,
    main_name, same_but_generated, with_name_hash, with_name_hash_bytes,
};

#[cfg(unix)]
#[test]
fn meta_tells_a_symlink_from_a_fifo_and_reports_size_and_mtime() {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    let root = tempfile::tempdir().unwrap();
    let a = root.path().join("a.txt");
    std::fs::write(&a, b"hello").unwrap();
    std::os::unix::fs::symlink(&a, root.path().join("link")).unwrap();
    let fifo = std::ffi::CString::new(root.path().join("fifo").as_os_str().as_bytes()).unwrap();
    // SAFETY: a valid NUL-terminated path; mkfifo only reads it.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    let out = Folder::open(root.path()).unwrap().unwrap();

    let link = out.meta(OsStr::new("link")).unwrap().unwrap();
    assert_eq!(link.kind, EntryKind::Other);
    assert!(link.symlink);
    let fifo = out.meta(OsStr::new("fifo")).unwrap().unwrap();
    assert_eq!(fifo.kind, EntryKind::Other);
    assert!(!fifo.symlink);
    assert!(out.meta(OsStr::new("none")).unwrap().is_none());

    let file = out.meta(OsStr::new("a.txt")).unwrap().unwrap();
    assert_eq!(file.kind, EntryKind::File);
    assert!(!file.symlink);
    assert_eq!(file.size, 5);
    let std_meta = std::fs::symlink_metadata(&a).unwrap();
    let ns = i128::from(std_meta.mtime()) * 1_000_000_000 + i128::from(std_meta.mtime_nsec());
    assert_eq!(file.modified_ns, ns);
    assert_eq!(file.ino, std_meta.ino());
    assert_eq!(file.dev, std_meta.dev());
}

#[test]
fn self_meta_and_file_meta_match_std_metadata() {
    let root = tempfile::tempdir().unwrap();
    let a = root.path().join("a.txt");
    std::fs::write(&a, b"hello").unwrap();
    let out = Folder::open(root.path()).unwrap().unwrap();
    let me = out.self_meta().unwrap();
    assert_eq!(me.kind, EntryKind::Dir);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let std_meta = std::fs::metadata(root.path()).unwrap();
        assert_eq!((me.dev, me.ino), (std_meta.dev(), std_meta.ino()));
    }
    let meta = rezzer_pipeline::file_meta(&std::fs::File::open(&a).unwrap()).unwrap();
    assert_eq!(meta.size, 5);
    assert_eq!(meta.kind, EntryKind::File);
}

/// Every system Rezzer runs on gives a file identity on its usual file systems (on Windows the
/// volume serial number and file id): a hard link is the same file by name and by handle, a
/// second file and a folder are others. The removal step and the identity checks rely on it.
#[test]
fn every_entry_has_an_identity_and_a_hard_link_shares_it() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("a.txt"), b"a").unwrap();
    std::fs::write(root.path().join("b.txt"), b"b").unwrap();
    std::fs::hard_link(root.path().join("a.txt"), root.path().join("A2.txt")).unwrap();
    std::fs::create_dir(root.path().join("d")).unwrap();
    let out = Folder::open(root.path()).unwrap().unwrap();
    let id = |name: &str| {
        let m = out.meta(OsStr::new(name)).unwrap().unwrap();
        (m.dev, m.ino)
    };
    let a = id("a.txt");
    assert_ne!(a.1, 0, "no file identity");
    assert_eq!(id("A2.txt"), a);
    assert_ne!(id("b.txt"), a);
    let d = id("d");
    assert_ne!(d.1, 0, "no folder identity");
    assert_ne!(d, a);
    let sub = out.sub("d", false).unwrap().self_meta().unwrap();
    assert_eq!((sub.dev, sub.ino), d);
    let me = out.self_meta().unwrap();
    assert_ne!(me.ino, 0, "no identity of the folder itself");
    assert_ne!((me.dev, me.ino), d);
    let by_handle =
        rezzer_pipeline::file_meta(&std::fs::File::open(root.path().join("A2.txt")).unwrap())
            .unwrap();
    assert_eq!((by_handle.dev, by_handle.ino), a);
}

#[cfg(unix)]
#[test]
fn sub_os_refuses_a_symlink_and_a_path() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("d")).unwrap();
    std::fs::write(root.path().join("d").join("in.txt"), b"x").unwrap();
    std::os::unix::fs::symlink(root.path().join("d"), root.path().join("link")).unwrap();
    std::fs::write(root.path().join("file"), b"x").unwrap();
    let out = Folder::open(root.path()).unwrap().unwrap();
    let names: Vec<_> = out
        .sub_os(OsStr::new("d"))
        .unwrap()
        .entries()
        .unwrap()
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    assert_eq!(names, [OsStr::new("in.txt")]);
    for bad in ["link", "file"] {
        let err = out.sub_os(OsStr::new(bad)).unwrap_err();
        assert!(
            err.to_string().contains("is not a plain directory"),
            "{err}"
        );
    }
    let err = out.sub_os(OsStr::new("a/b")).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
}

#[cfg(unix)]
#[test]
fn sub_os_opens_a_non_utf8_name() {
    use std::os::unix::ffi::OsStrExt;

    let root = tempfile::tempdir().unwrap();
    let odd = OsStr::from_bytes(b"d\xff");
    if let Err(e) = std::fs::create_dir(root.path().join(odd)) {
        // APFS refuses a name that is not UTF-8 (`EILSEQ`); anything else is a real failure.
        assert_eq!(e.raw_os_error(), Some(libc::EILSEQ), "{e}");
        eprintln!("skipped: this file system refuses a non-UTF-8 name");
        return;
    }
    std::fs::write(root.path().join(odd).join("in.txt"), b"x").unwrap();
    let out = Folder::open(root.path()).unwrap().unwrap();
    let names: Vec<_> = out
        .sub_os(odd)
        .unwrap()
        .entries()
        .unwrap()
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    assert_eq!(names, [OsStr::new("in.txt")]);
}

#[test]
fn with_name_hash_gives_nfd_and_nfc_the_same_hash() {
    let nfc = "caf\u{e9}.txt";
    let nfd = "cafe\u{301}.txt";
    assert_ne!(nfc, nfd);
    assert_eq!(with_name_hash("x", nfc), with_name_hash("x", nfd));
}

#[test]
fn is_plain_component_table() {
    for bad in ["", ".", "..", "a/b", "a\\b"] {
        assert!(!is_plain_component(OsStr::new(bad)), "{bad}");
    }
    for good in ["a", "a.txt", "日本語", " x "] {
        assert!(is_plain_component(OsStr::new(good)), "{good}");
    }
}

#[test]
fn with_name_hash_is_what_main_name_adds() {
    assert_eq!(
        main_name("index.txt"),
        with_name_hash("index.txt", "index.txt")
    );
    assert_ne!(
        with_name_hash_bytes("x", b"a\xff"),
        with_name_hash_bytes("x", b"a\xfe")
    );
    let hashed = with_name_hash_bytes("x", b"abc");
    assert_eq!(hashed, with_name_hash("x", "abc"));
    assert_eq!(hashed.len(), "x-".len() + 8);
}

#[test]
fn has_bundle_suffix_matches_folder_stem() {
    for n in ["x.md", "x.JSON", "x.assets", "x.Parts"] {
        assert!(has_bundle_suffix(n), "{n}");
    }
    assert!(!has_bundle_suffix("x.mdx"));
    assert!(folder_stem("x.md").starts_with("x.md-"));
}

/// The names in `dir`, sorted.
fn names(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn write_atomic_new_never_replaces() {
    let dir = tempfile::tempdir().unwrap();
    let f = Folder::create(dir.path()).unwrap();
    assert_eq!(
        f.write_atomic("a.md", b"one", WriteMode::New, None)
            .unwrap(),
        Written::Created
    );
    assert!(
        f.write_atomic("a.md", b"two", WriteMode::New, None)
            .is_err()
    );
    assert_eq!(std::fs::read(dir.path().join("a.md")).unwrap(), b"one");
    assert_eq!(names(dir.path()), ["a.md"]);
}

#[test]
fn replace_modes_say_what_they_did() {
    let dir = tempfile::tempdir().unwrap();
    let f = Folder::create(dir.path()).unwrap();
    let w = |bytes: &[u8], mode| f.write_atomic("a.bin", bytes, mode, None).unwrap();
    assert_eq!(w(b"1", WriteMode::Replace), Written::Created);
    assert_eq!(w(b"2", WriteMode::Replace), Written::Replaced);
    assert_eq!(w(b"2", WriteMode::ReplaceIfChanged), Written::Unchanged);
    assert_eq!(w(b"3", WriteMode::ReplaceIfChanged), Written::Replaced);
    assert_eq!(std::fs::read(dir.path().join("a.bin")).unwrap(), b"3");
    assert_eq!(
        f.write_atomic("b.bin", b"x", WriteMode::ReplaceIfChanged, None)
            .unwrap(),
        Written::Created
    );
    // A directory in the way fails and leaves no temporary file.
    std::fs::create_dir(dir.path().join("d")).unwrap();
    assert!(f.write_atomic("d", b"x", WriteMode::Replace, None).is_err());
    assert!(
        f.write_atomic("d", b"x", WriteMode::ReplaceIfChanged, None)
            .is_err()
    );
    assert_eq!(names(dir.path()), ["a.bin", "b.bin", "d"]);
}

#[test]
fn replace_if_changed_ignores_only_the_generated_line() {
    let dir = tempfile::tempdir().unwrap();
    let f = Folder::create(dir.path()).unwrap();
    let old =
        b"---\ntype: source\ngenerated: { by: rezzer/0.2.0, at: 2026-01-01T00:00:00Z }\n---\n\nx\n";
    let same =
        b"---\ntype: source\ngenerated: { by: rezzer/0.2.0, at: 2026-02-02T00:00:00Z }\n---\n\nx\n";
    let other =
        b"---\ntype: source\ngenerated: { by: rezzer/0.2.0, at: 2026-02-02T00:00:00Z }\n---\n\ny\n";
    let read = || std::fs::read(dir.path().join("a.md")).unwrap();
    f.write_atomic("a.md", old, WriteMode::New, None).unwrap();
    assert_eq!(
        f.write_atomic("a.md", same, WriteMode::ReplaceIfChanged, None)
            .unwrap(),
        Written::Unchanged
    );
    assert_eq!(read(), old);
    assert_eq!(
        f.write_atomic("a.md", other, WriteMode::ReplaceIfChanged, None)
            .unwrap(),
        Written::Replaced
    );
    assert_eq!(read(), other);
    // A name that is not `.md` compares bytes, also with a generated line.
    f.write_atomic("a.txt", old, WriteMode::New, None).unwrap();
    assert_eq!(
        f.write_atomic("a.txt", same, WriteMode::ReplaceIfChanged, None)
            .unwrap(),
        Written::Replaced
    );
}

#[test]
fn a_generated_line_in_the_body_is_compared() {
    assert!(!same_but_generated(
        b"---\na: 1\n---\ngenerated: 1\n",
        b"---\na: 1\n---\ngenerated: 2\n"
    ));
    // Only the first one in the block goes; a second one there is compared.
    assert!(same_but_generated(
        b"---\ngenerated: 1\nb: 1\n---\n",
        b"---\ngenerated: 2\nb: 1\n---\n"
    ));
    assert!(!same_but_generated(
        b"---\ngenerated: 1\ngenerated: 3\n---\n",
        b"---\ngenerated: 2\ngenerated: 4\n---\n"
    ));
    // No closed block: bytes. A missing block on one side: bytes.
    assert!(!same_but_generated(
        b"---\ngenerated: 1\n",
        b"---\ngenerated: 2\n"
    ));
    assert!(!same_but_generated(b"generated: 1\n", b"generated: 2\n"));
    assert!(!same_but_generated(b"---\ngenerated: 1\n---\n", b"x"));
    assert!(same_but_generated(b"same", b"same"));
    // A generated line that moved inside the block is a change.
    assert!(!same_but_generated(
        b"---\ngenerated: 1\nb: 1\n---\n",
        b"---\nb: 1\ngenerated: 1\n---\n"
    ));
    assert!(!same_but_generated(
        b"---\ngenerated: 1\nb: 1\n---\n",
        b"---\nb: 1\n---\n"
    ));
    // CRLF fences work.
    assert!(same_but_generated(
        b"---\r\ngenerated: 1\r\n---\r\nx",
        b"---\r\ngenerated: 2\r\n---\r\nx"
    ));
}

#[test]
fn write_atomic_uses_the_tmp_folder_and_leaves_nothing_there() {
    let dir = tempfile::tempdir().unwrap();
    let f = Folder::create(dir.path()).unwrap();
    let tmp = f.sub(".t", true).unwrap();
    for mode in [
        WriteMode::New,
        WriteMode::Replace,
        WriteMode::ReplaceIfChanged,
    ] {
        let name = format!("{mode:?}.md");
        f.write_atomic(&name, b"x", mode, Some(&tmp)).unwrap();
        assert_eq!(std::fs::read(dir.path().join(&name)).unwrap(), b"x");
    }
    // Unchanged and a failed New leave the temporary folder empty too.
    assert_eq!(
        f.write_atomic("Replace.md", b"x", WriteMode::ReplaceIfChanged, Some(&tmp))
            .unwrap(),
        Written::Unchanged
    );
    assert!(
        f.write_atomic("New.md", b"y", WriteMode::New, Some(&tmp))
            .is_err()
    );
    assert!(names(&dir.path().join(".t")).is_empty());
    assert!(f.write_atomic("a/b", b"y", WriteMode::New, None).is_err());
}

#[cfg(unix)]
#[test]
fn rename_into_moves_across_folders_and_never_replaces() {
    let dir = tempfile::tempdir().unwrap();
    let f = Folder::create(dir.path()).unwrap();
    let src = f.sub("src", true).unwrap();
    let dst = f.sub("dst", true).unwrap();
    std::fs::write(dir.path().join("src/a.md"), "a").unwrap();
    src.rename_into(OsStr::new("a.md"), &dst, "b.md").unwrap();
    assert_eq!(std::fs::read(dir.path().join("dst/b.md")).unwrap(), b"a");
    assert!(names(&dir.path().join("src")).is_empty());
    // An existing file or symlink fails it, and both stay.
    std::fs::write(dir.path().join("src/c.md"), "c").unwrap();
    assert!(src.rename_into(OsStr::new("c.md"), &dst, "b.md").is_err());
    std::os::unix::fs::symlink("nowhere", dir.path().join("dst/l")).unwrap();
    assert!(src.rename_into(OsStr::new("c.md"), &dst, "l").is_err());
    assert_eq!(std::fs::read(dir.path().join("src/c.md")).unwrap(), b"c");
    assert_eq!(std::fs::read(dir.path().join("dst/b.md")).unwrap(), b"a");
    assert!(
        std::fs::symlink_metadata(dir.path().join("dst/l"))
            .unwrap()
            .is_symlink()
    );
    // A name with a separator is refused.
    assert!(src.rename_into(OsStr::new("c.md"), &dst, "x/y").is_err());
    f.sync().unwrap();
}

#[cfg(unix)]
#[test]
fn open_append_and_create_file_never_follow_a_symlink() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let f = Folder::create(dir.path()).unwrap();
    std::fs::write(dir.path().join("target"), "keep").unwrap();
    std::os::unix::fs::symlink(dir.path().join("target"), dir.path().join("j")).unwrap();
    assert!(f.open_append("j").is_err());
    assert!(f.create_file("j").is_err());
    assert_eq!(std::fs::read(dir.path().join("target")).unwrap(), b"keep");
    f.open_append("log").unwrap().write_all(b"a").unwrap();
    f.open_append("log").unwrap().write_all(b"b").unwrap();
    assert_eq!(std::fs::read(dir.path().join("log")).unwrap(), b"ab");
    f.create_file("new").unwrap().write_all(b"n").unwrap();
    assert!(f.create_file("new").is_err());
    assert_eq!(std::fs::read(dir.path().join("new")).unwrap(), b"n");
    assert!(f.create_file("a/b").is_err());
}

/// A lock file is made when missing, never emptied, and its handle takes an exclusive and a
/// shared lock (on Windows an append-only handle is refused by `LockFileEx`). A missing file is
/// `NotFound` for `open_file`, on every system.
#[test]
fn open_lock_makes_a_lockable_file_and_keeps_its_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let f = Folder::create(dir.path()).unwrap();
    let missing = f.open_file(OsStr::new("lock")).unwrap_err();
    assert_eq!(missing.kind(), std::io::ErrorKind::NotFound);
    let lock = f.open_lock("lock").unwrap();
    lock.try_lock().unwrap();
    let probe = f.open_file(OsStr::new("lock")).unwrap().unwrap();
    assert!(matches!(
        probe.try_lock_shared(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    lock.unlock().unwrap();
    probe.try_lock_shared().unwrap();
    probe.unlock().unwrap();
    drop((lock, probe));
    std::fs::write(dir.path().join("lock"), "keep").unwrap();
    drop(f.open_lock("lock").unwrap());
    assert_eq!(std::fs::read(dir.path().join("lock")).unwrap(), b"keep");
    assert!(f.open_lock("a/b").is_err());
    std::fs::create_dir(dir.path().join("d")).unwrap();
    assert!(f.open_lock("d").is_err());
}

#[cfg(unix)]
#[test]
fn open_lock_never_follows_a_symlink() {
    let dir = tempfile::tempdir().unwrap();
    let f = Folder::create(dir.path()).unwrap();
    std::fs::write(dir.path().join("target"), "keep").unwrap();
    std::os::unix::fs::symlink(dir.path().join("target"), dir.path().join("lock")).unwrap();
    assert!(f.open_lock("lock").is_err());
    std::os::unix::fs::symlink(dir.path().join("none"), dir.path().join("dangling")).unwrap();
    assert!(f.open_lock("dangling").is_err());
    assert!(!dir.path().join("none").exists());
    assert_eq!(std::fs::read(dir.path().join("target")).unwrap(), b"keep");
}

#[test]
fn an_old_file_much_longer_than_the_new_one_is_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let f = Folder::create(dir.path()).unwrap();
    let new = b"---\ngenerated: 2\n---\nx\n";
    let mut old = b"---\ngenerated: 1\n---\nx\n".to_vec();
    f.write_atomic("a.md", &old, WriteMode::New, None).unwrap();
    assert_eq!(
        f.write_atomic("a.md", new, WriteMode::ReplaceIfChanged, None)
            .unwrap(),
        Written::Unchanged
    );
    // The same head with a long tail is another file.
    old.extend(std::iter::repeat_n(b'y', 10_000));
    f.write_atomic("a.md", &old, WriteMode::Replace, None)
        .unwrap();
    assert_eq!(
        f.write_atomic("a.md", new, WriteMode::ReplaceIfChanged, None)
            .unwrap(),
        Written::Replaced
    );
    assert_eq!(std::fs::read(dir.path().join("a.md")).unwrap(), new);
}

#[test]
fn create_temp_gives_a_new_random_hidden_name_each_time() {
    let dir = tempfile::tempdir().unwrap();
    let folder = Folder::open(dir.path()).unwrap().unwrap();
    let (a, mut fa) = folder.create_temp("x.csv").unwrap();
    let (b, _) = folder.create_temp("x.csv").unwrap();
    assert_ne!(a, b);
    assert!(a.starts_with(".x.csv.rezzer-"), "{a}");
    std::io::Write::write_all(&mut fa, b"data").unwrap();
    assert_eq!(std::fs::read(dir.path().join(&a)).unwrap(), b"data");
}
