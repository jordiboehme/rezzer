// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The public folder handle with its metadata and name helpers.

use std::ffi::OsStr;

use rezzer_pipeline::{
    EntryKind, Folder, folder_stem, has_bundle_suffix, is_plain_component, main_name,
    with_name_hash, with_name_hash_bytes,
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
