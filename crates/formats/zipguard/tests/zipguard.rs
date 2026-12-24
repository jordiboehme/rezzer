// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use std::io::{Cursor, Write};

use zip::CompressionMethod;
use zip::write::{SimpleFileOptions, ZipWriter};
use zipguard::{Archive, Limits, ZipError};

fn build(entries: &[(&str, &[u8], CompressionMethod)]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data, method) in entries {
        let options = SimpleFileOptions::default().compression_method(*method);
        zip.start_file(*name, options).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// Replaces every little-endian u32 `from` that follows a header signature with `to`
/// at the given offset from the signature.
fn patch_u32(bytes: &mut [u8], signature: [u8; 4], offset: usize, from: u32, to: u32) -> usize {
    let mut hits = 0;
    for i in 0..bytes.len().saturating_sub(offset + 4) {
        if bytes[i..i + 4] == signature {
            let at = i + offset;
            if bytes[at..at + 4] == from.to_le_bytes() {
                bytes[at..at + 4].copy_from_slice(&to.to_le_bytes());
                hits += 1;
            }
        }
    }
    hits
}

#[test]
fn reads_a_stored_and_a_deflated_entry() {
    let text = "hello hello hello hello ".repeat(20);
    let bytes = build(&[
        ("a.txt", b"stored", CompressionMethod::Stored),
        ("dir/b.txt", text.as_bytes(), CompressionMethod::Deflated),
    ]);
    let mut archive = Archive::open(&bytes, Limits::default()).unwrap();
    assert_eq!(archive.names(), vec!["a.txt", "dir/b.txt"]);
    assert!(archive.contains("a.txt"));
    assert!(!archive.contains("nope"));
    assert_eq!(archive.read("a.txt").unwrap(), b"stored");
    assert_eq!(archive.read("dir/b.txt").unwrap(), text.as_bytes());
    assert_eq!(archive.measure("dir/b.txt").unwrap(), text.len() as u64);
    // Each entry counts once, however often it is read.
    assert_eq!(archive.unpacked(), (6 + text.len()) as u64);
    assert_eq!(
        archive.read("nope"),
        Err(ZipError::Missing("nope".to_string()))
    );
}

#[test]
fn declared_size_lie_is_caught() {
    let big = vec![b'x'; 10_000_000];
    let mut bytes = build(&[("lie.txt", &big, CompressionMethod::Deflated)]);
    // Local header: size at 22. Central directory: size at 24.
    let local = patch_u32(
        &mut bytes,
        [0x50, 0x4b, 0x03, 0x04],
        22,
        big.len() as u32,
        10,
    );
    let central = patch_u32(
        &mut bytes,
        [0x50, 0x4b, 0x01, 0x02],
        24,
        big.len() as u32,
        10,
    );
    assert_eq!((local, central), (1, 1));
    let limits = Limits {
        max_entry_bytes: 1 << 20,
        max_ratio: u64::MAX / 2,
        ..Limits::default()
    };
    let mut archive = Archive::open(&bytes, limits).unwrap();
    assert!(matches!(
        archive.read("lie.txt"),
        Err(ZipError::Limit { .. })
    ));
    assert!(matches!(
        archive.measure("lie.txt"),
        Err(ZipError::Limit { .. })
    ));
    // Nothing past the limit was counted.
    assert!(archive.unpacked() <= 2 * (1 << 20));
}

#[test]
fn ratio_bomb_stops() {
    let data = vec![0u8; 200_000];
    let bytes = build(&[("bomb.bin", &data, CompressionMethod::Deflated)]);
    let mut archive = Archive::open(&bytes, Limits::default()).unwrap();
    match archive.read("bomb.bin") {
        Err(ZipError::Limit { what }) => assert!(what.contains("ratio"), "{what}"),
        other => panic!("expected a ratio limit, got {other:?}"),
    }
    // A generous ratio lets the same entry through.
    let limits = Limits {
        max_ratio: 100_000,
        ..Limits::default()
    };
    let mut archive = Archive::open(&bytes, limits).unwrap();
    assert_eq!(archive.read("bomb.bin").unwrap().len(), 200_000);
}

#[test]
fn total_budget_spans_entries() {
    let bytes = build(&[
        ("a", &[1u8; 600], CompressionMethod::Stored),
        ("b", &[2u8; 600], CompressionMethod::Stored),
    ]);
    let limits = Limits {
        max_total_bytes: 1000,
        ..Limits::default()
    };
    let mut archive = Archive::open(&bytes, limits).unwrap();
    assert_eq!(archive.measure("a").unwrap(), 600);
    assert!(matches!(archive.read("b"), Err(ZipError::Limit { .. })));
    assert_eq!(archive.unpacked(), 1000);
}

#[test]
fn each_entry_counts_once() {
    let bytes = build(&[
        ("a", &[1u8; 600], CompressionMethod::Stored),
        ("b", &[2u8; 390], CompressionMethod::Stored),
    ]);
    let limits = Limits {
        max_total_bytes: 1000,
        ..Limits::default()
    };
    let mut archive = Archive::open(&bytes, limits).unwrap();
    assert_eq!(archive.measure("a").unwrap(), 600);
    assert_eq!(archive.measure("b").unwrap(), 390);
    // The archive is near its total limit, and its entries can still be read again.
    for _ in 0..3 {
        assert_eq!(archive.read("a").unwrap().len(), 600);
        assert_eq!(archive.read("b").unwrap().len(), 390);
    }
    assert_eq!(archive.unpacked(), 990);
}

#[test]
fn entry_count_is_limited() {
    let bytes = build(&[
        ("a", b"1", CompressionMethod::Stored),
        ("b", b"2", CompressionMethod::Stored),
    ]);
    let limits = Limits {
        max_entries: 1,
        ..Limits::default()
    };
    assert!(matches!(
        Archive::open(&bytes, limits),
        Err(ZipError::Limit { .. })
    ));
}

#[test]
fn encrypted_entry_is_reported() {
    let mut bytes = build(&[("secret.txt", b"classified", CompressionMethod::Stored)]);
    // Set the encryption bit (bit 0) of the general purpose flags in both headers.
    for (signature, at) in [([0x50, 0x4b, 0x03, 0x04], 6), ([0x50, 0x4b, 0x01, 0x02], 8)] {
        let i = bytes.windows(4).position(|w| w == signature).unwrap();
        bytes[i + at] |= 1;
    }
    let mut archive = Archive::open(&bytes, Limits::default()).unwrap();
    assert_eq!(
        archive.read("secret.txt"),
        Err(ZipError::Encrypted("secret.txt".to_string()))
    );
    assert_eq!(archive.unpacked(), 0);
}

#[test]
fn traversal_name_is_damaged() {
    for name in [
        "../evil.txt",
        "a/../../evil.txt",
        "/abs.txt",
        "C:/win.txt",
        "a\\..\\b",
    ] {
        let bytes = build(&[(name, b"x", CompressionMethod::Stored)]);
        assert!(
            matches!(
                Archive::open(&bytes, Limits::default()),
                Err(ZipError::Damaged(_))
            ),
            "{name}"
        );
    }
    let bytes = build(&[("ok\0bad", b"x", CompressionMethod::Stored)]);
    assert!(matches!(
        Archive::open(&bytes, Limits::default()),
        Err(ZipError::Damaged(_))
    ));
    // A dot-dot inside a name part is fine.
    let bytes = build(&[("a..b/c.txt", b"x", CompressionMethod::Stored)]);
    assert!(Archive::open(&bytes, Limits::default()).is_ok());
}

#[test]
fn not_a_zip() {
    for bytes in [&b""[..], b"hello world, not a zip at all", &[0u8; 100][..]] {
        assert!(matches!(
            Archive::open(bytes, Limits::default()),
            Err(ZipError::NotZip)
        ));
    }
}

#[test]
fn damaged_entry_data_is_damaged() {
    let mut bytes = build(&[("a.txt", b"some stored text here", CompressionMethod::Stored)]);
    // Flip a data byte so the checksum fails.
    let i = bytes.windows(9).position(|w| w == b"some stor").unwrap();
    bytes[i] ^= 0xff;
    let mut archive = Archive::open(&bytes, Limits::default()).unwrap();
    assert!(matches!(archive.read("a.txt"), Err(ZipError::Damaged(_))));
}

#[test]
fn errors_display() {
    assert_eq!(ZipError::NotZip.to_string(), "not a ZIP archive");
    assert!(
        ZipError::Limit { what: "x".into() }
            .to_string()
            .contains("limit")
    );
}

#[test]
fn duplicate_entry_names_are_damaged() {
    let mut bytes = build(&[
        ("a.xml", b"first", CompressionMethod::Stored),
        ("b.xml", b"second", CompressionMethod::Stored),
    ]);
    // Rename b.xml to a.xml in its local and central headers.
    let mut patched = 0;
    for i in 0..bytes.len() - 5 {
        if &bytes[i..i + 5] == b"b.xml" {
            bytes[i] = b'a';
            patched += 1;
        }
    }
    assert_eq!(patched, 2);
    match Archive::open(&bytes, Limits::default()) {
        Err(ZipError::Damaged(why)) => assert!(why.contains("duplicate"), "{why}"),
        Err(e) => panic!("{e}"),
        Ok(a) => panic!("opened with {:?}", a.names()),
    }
}

#[test]
fn central_name_unlike_its_local_header_is_damaged() {
    let mut bytes = build(&[("a.xml", b"first", CompressionMethod::Stored)]);
    // Only the local header says x.xml.
    let at = bytes.windows(5).position(|w| w == b"a.xml").unwrap();
    bytes[at] = b'x';
    assert!(matches!(
        Archive::open(&bytes, Limits::default()),
        Err(ZipError::Damaged(_))
    ));
}

/// CRC-32 (IEEE), bit by bit: enough for the few bytes of a hand-built archive.
fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// A stored archive written by hand, so each entry can carry an extra field the zip
/// writer would not make: `(name, data, extra field id, extra field data)`. The extra field
/// is in the local header and in the central directory.
fn hand_built(entries: &[(&str, &[u8], u16, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data, id, field) in entries {
        let offset = u32::try_from(out.len()).unwrap();
        let mut extra = Vec::new();
        extra.extend_from_slice(&id.to_le_bytes());
        extra.extend_from_slice(&u16::try_from(field.len()).unwrap().to_le_bytes());
        extra.extend_from_slice(field);
        let crc = crc32(data);
        let size = u32::try_from(data.len()).unwrap();
        let name_len = u16::try_from(name.len()).unwrap();
        let extra_len = u16::try_from(extra.len()).unwrap();
        // Local file header.
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&0u16.to_le_bytes()); // stored
        out.extend_from_slice(&0u32.to_le_bytes()); // time and date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&extra_len.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(&extra);
        out.extend_from_slice(data);
        // Central directory header.
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes()); // version made by
        central.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&name_len.to_le_bytes());
        central.extend_from_slice(&extra_len.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // comment
        central.extend_from_slice(&0u16.to_le_bytes()); // disk
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attributes
        central.extend_from_slice(&0u32.to_le_bytes()); // external attributes
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
        central.extend_from_slice(&extra);
    }
    let start = u32::try_from(out.len()).unwrap();
    let count = u16::try_from(entries.len()).unwrap();
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&u32::try_from(central.len()).unwrap().to_le_bytes());
    out.extend_from_slice(&start.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

/// The alignment extra fields: 0xa11e from Apache Commons Compress and 0xd935 from
/// Android's ZFile. Both always hold at least the 2-byte alignment. A shorter field is
/// malformed data that no known tool writes; zip refuses such an archive as damaged
/// ("Alignment extra field too short") since 9.1.3, and zipguard passes that on as
/// [`ZipError::Damaged`]. A normal field of either kind opens and its entry reads.
#[test]
fn alignment_extra_fields_short_and_normal() {
    let bytes = hand_built(&[
        ("commons.txt", b"commons field", 0xa11e, &[4, 0]),
        ("android.txt", b"android field", 0xd935, &[4, 0, 0, 0]),
    ]);
    let mut archive = Archive::open(&bytes, Limits::default()).expect("the archive opens");
    assert_eq!(archive.names(), ["commons.txt", "android.txt"]);
    assert_eq!(archive.read("commons.txt").unwrap(), b"commons field");
    assert_eq!(archive.read("android.txt").unwrap(), b"android field");

    for id in [0xa11e, 0xd935] {
        for field in [&[][..], &[4][..]] {
            let bytes = hand_built(&[
                ("normal.txt", b"normal field", 0xa11e, &[4, 0]),
                ("short.txt", b"short field", id, field),
            ]);
            match Archive::open(&bytes, Limits::default()) {
                Err(ZipError::Damaged(why)) => {
                    assert!(why.contains("Alignment extra field too short"), "{why}");
                }
                Err(other) => panic!("{id:#06x} with {} bytes: {other}", field.len()),
                Ok(_) => panic!("{id:#06x} with {} bytes opened", field.len()),
            }
        }
    }
}

#[test]
fn names_that_differ_only_in_the_separator_are_damaged() {
    // `\` is a separator to many unpackers, so `blim\plor.xml` and `blim/plor.xml` name one
    // file: a reader could take one copy and a checker the other.
    let bytes = build(&[
        ("blim/plor.xml", b"first", CompressionMethod::Stored),
        ("blim\\plor.xml", b"second", CompressionMethod::Stored),
    ]);
    match Archive::open(&bytes, Limits::default()) {
        Err(ZipError::Damaged(why)) => assert!(why.contains("same name"), "{why}"),
        Err(e) => panic!("{e}"),
        Ok(a) => panic!("opened with {:?}", a.names()),
    }
}

#[test]
fn names_that_differ_only_in_empty_or_dot_parts_are_damaged() {
    for (one, two) in [
        ("blim/plor.xml", "blim//plor.xml"),
        ("blim/plor.xml", "./blim/plor.xml"),
        ("blim/plor.xml", "blim/./plor.xml"),
    ] {
        let bytes = build(&[
            (one, b"first", CompressionMethod::Stored),
            (two, b"second", CompressionMethod::Stored),
        ]);
        match Archive::open(&bytes, Limits::default()) {
            Err(ZipError::Damaged(why)) => assert!(why.contains("same name"), "{two}: {why}"),
            Err(e) => panic!("{two}: {e}"),
            Ok(a) => panic!("{two}: opened with {:?}", a.names()),
        }
    }
}

#[test]
fn names_in_another_case_stay_two_entries() {
    let bytes = build(&[
        ("blim/plor.xml", b"first", CompressionMethod::Stored),
        ("blim/Plor.xml", b"second", CompressionMethod::Stored),
    ]);
    let archive = Archive::open(&bytes, Limits::default()).unwrap();
    assert_eq!(archive.names(), ["blim/plor.xml", "blim/Plor.xml"]);
}

// SeekArchive: archives read through `Read + Seek`, with facts per entry.

use std::io::{Read, Seek, SeekFrom};

use zipguard::{Caps, SeekArchive};

const GENEROUS: Caps = Caps {
    max_entry_bytes: 1 << 30,
    max_ratio: 100,
    remaining_total: 4 << 30,
};

fn seek_open(bytes: &[u8], max_entries: usize) -> Result<SeekArchive<Cursor<&[u8]>>, ZipError> {
    SeekArchive::open(Cursor::new(bytes), max_entries)
}

fn copy(
    archive: &mut SeekArchive<Cursor<&[u8]>>,
    index: usize,
    caps: Caps,
) -> (Result<u64, ZipError>, Vec<u8>) {
    let mut out = Vec::new();
    let result = archive.copy_to(index, &mut out, caps);
    (result, out)
}

/// The offset of the end of central directory record of an archive without a comment.
fn eocd_at(bytes: &[u8]) -> usize {
    let at = bytes.len() - 22;
    assert_eq!(bytes[at..at + 4], [0x50, 0x4b, 0x05, 0x06]);
    at
}

#[test]
fn unsafe_names_are_reported_per_entry() {
    let bytes = build(&[
        ("../evil.txt", b"1", CompressionMethod::Stored),
        ("/etc/x", b"2", CompressionMethod::Stored),
        ("C:\\x", b"3", CompressionMethod::Stored),
        ("ok.txt", b"5", CompressionMethod::Stored),
        ("dir\\sub/./x.txt", b"6", CompressionMethod::Stored),
        ("d:x", b"7", CompressionMethod::Stored),
        ("\\server\\share", b"8", CompressionMethod::Stored),
        ("a..b/c.txt", b"9", CompressionMethod::Stored),
    ]);
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("unsafe-names.zip");
    std::fs::write(&path, &bytes).unwrap();
    let file = std::fs::File::open(&path).unwrap();
    let mut archive = SeekArchive::open(file, 100).expect("unsafe names do not fail the archive");
    let parts: Vec<_> = archive.entries().iter().map(|e| e.parts.clone()).collect();
    assert_eq!(parts[0], Err("climbs out with .."));
    assert_eq!(parts[1], Err("is an absolute path"));
    assert_eq!(parts[2], Err("is an absolute path"));
    assert_eq!(parts[3], Ok(vec!["ok.txt".to_string()]));
    // `\` is a separator on every platform, and `.` parts are left out.
    assert_eq!(
        parts[4],
        Ok(vec![
            "dir".to_string(),
            "sub".to_string(),
            "x.txt".to_string()
        ])
    );
    // A drive letter is absolute also without a separator after it.
    assert_eq!(parts[5], Err("is an absolute path"));
    assert_eq!(parts[6], Err("is an absolute path"));
    assert_eq!(parts[7], Ok(vec!["a..b".to_string(), "c.txt".to_string()]));
    assert_eq!(archive.entries()[0].name, "../evil.txt");
    // The safe entry reads.
    let mut out = Vec::new();
    assert_eq!(archive.copy_to(3, &mut out, GENEROUS), Ok(1));
    assert_eq!(out, b"5");
}

/// A NUL byte in a name hides the rest of the name from many programs. The archive is refused
/// with that reason.
#[test]
fn a_nul_byte_in_a_name_refuses_the_archive() {
    let bytes = build(&[
        ("ok.txt", b"1", CompressionMethod::Stored),
        ("a\0b", b"2", CompressionMethod::Stored),
    ]);
    match SeekArchive::open(Cursor::new(bytes), 100) {
        Err(ZipError::Damaged(why)) => assert!(why.contains("null byte"), "{why}"),
        other => panic!("not refused: {:?}", other.map(|a| a.entries().len())),
    }
}

#[test]
fn a_symlink_entry_is_marked() {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    zip.add_symlink("link", "target.txt", SimpleFileOptions::default())
        .unwrap();
    zip.start_file(
        "mode-link",
        SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
    )
    .unwrap();
    zip.write_all(b"target.txt").unwrap();
    zip.start_file("plain.txt", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"plain").unwrap();
    zip.add_directory("folder/", SimpleFileOptions::default())
        .unwrap();
    let mut bytes = zip.finish().unwrap().into_inner();
    // The writer keeps only permission bits, so the link type goes into the central record of
    // mode-link by hand: made by Unix (3), external attributes 0o120777 in the high half.
    let name_at = bytes.windows(9).rposition(|w| w == b"mode-link").unwrap();
    let record = name_at - 46;
    assert_eq!(bytes[record..record + 4], [0x50, 0x4b, 0x01, 0x02]);
    bytes[record + 5] = 3;
    bytes[record + 38..record + 42].copy_from_slice(&(0o120_777u32 << 16).to_le_bytes());
    let archive = seek_open(&bytes, 100).unwrap();
    let flags: Vec<_> = archive
        .entries()
        .iter()
        .map(|e| (e.name.as_str(), e.is_symlink, e.is_dir))
        .collect();
    assert_eq!(
        flags,
        [
            ("link", true, false),
            ("mode-link", true, false),
            ("plain.txt", false, false),
            ("folder/", false, true),
        ]
    );
}

#[test]
fn duplicate_names_fail_the_archive() {
    let mut bytes = build(&[
        ("a.txt", b"first", CompressionMethod::Stored),
        ("b.txt", b"second", CompressionMethod::Stored),
    ]);
    let mut patched = 0;
    for i in 0..bytes.len() - 5 {
        if &bytes[i..i + 5] == b"b.txt" {
            bytes[i] = b'a';
            patched += 1;
        }
    }
    assert_eq!(patched, 2);
    assert!(matches!(seek_open(&bytes, 100), Err(ZipError::Damaged(_))));
    // Names that differ only in the separator or in `.` parts name one path.
    for (one, two) in [
        ("blim/plor.xml", "blim\\plor.xml"),
        ("blim/plor.xml", "./blim//plor.xml"),
    ] {
        let bytes = build(&[
            (one, b"first", CompressionMethod::Stored),
            (two, b"second", CompressionMethod::Stored),
        ]);
        match seek_open(&bytes, 100) {
            Err(ZipError::Damaged(why)) => assert!(why.contains("same name"), "{two}: {why}"),
            Err(e) => panic!("{two}: {e}"),
            Ok(_) => panic!("{two}: opened"),
        }
    }
    // Letter case keeps two entries apart.
    let bytes = build(&[
        ("blim/plor.xml", b"first", CompressionMethod::Stored),
        ("blim/Plor.xml", b"second", CompressionMethod::Stored),
    ]);
    assert_eq!(seek_open(&bytes, 100).unwrap().entries().len(), 2);
}

#[test]
fn a_local_header_unlike_the_central_directory_fails_the_archive() {
    let mut bytes = build(&[("a.xml", b"first", CompressionMethod::Stored)]);
    let at = bytes.windows(5).position(|w| w == b"a.xml").unwrap();
    bytes[at] = b'x';
    assert!(matches!(seek_open(&bytes, 100), Err(ZipError::Damaged(_))));
}

#[test]
fn ratio_and_entry_caps_count_real_bytes() {
    let zeros = vec![0u8; 64 << 20];
    let bytes = build(&[("zeros.bin", &zeros, CompressionMethod::Deflated)]);
    let mut archive = seek_open(&bytes, 10).unwrap();
    let info = archive.entries()[0].clone();
    assert_eq!(info.size, 64 << 20);
    assert!(info.size / info.compressed > 500, "{info:?}");
    let caps = Caps {
        max_entry_bytes: 128 << 20,
        max_ratio: 100,
        remaining_total: 1 << 30,
    };
    match archive.copy_to(0, &mut std::io::sink(), caps) {
        Err(ZipError::Limit { what }) => assert!(what.contains("compression ratio"), "{what}"),
        other => panic!("expected the ratio limit, got {other:?}"),
    }
    let caps = Caps {
        max_ratio: 2000,
        ..caps
    };
    assert_eq!(archive.copy_to(0, &mut std::io::sink(), caps), Ok(64 << 20));

    // The entry size cap, both ways.
    let data = vec![7u8; 1000];
    let bytes = build(&[("seven.bin", &data, CompressionMethod::Stored)]);
    let mut archive = seek_open(&bytes, 10).unwrap();
    let caps = Caps {
        max_entry_bytes: 999,
        ..GENEROUS
    };
    let (result, out) = copy(&mut archive, 0, caps);
    match result {
        Err(ZipError::Limit { what }) => assert!(what.contains("entry size"), "{what}"),
        other => panic!("expected the entry size limit, got {other:?}"),
    }
    // Everything up to the cap is written, the byte that proves the overflow is not.
    assert_eq!(out.len(), 999);
    let caps = Caps {
        max_entry_bytes: 1000,
        ..GENEROUS
    };
    assert_eq!(copy(&mut archive, 0, caps).0, Ok(1000));

    // A member whose header understates its size.
    let big = vec![b'x'; 10_000_000];
    let mut bytes = build(&[("lie.txt", &big, CompressionMethod::Deflated)]);
    let local = patch_u32(
        &mut bytes,
        [0x50, 0x4b, 0x03, 0x04],
        22,
        big.len() as u32,
        10,
    );
    let central = patch_u32(
        &mut bytes,
        [0x50, 0x4b, 0x01, 0x02],
        24,
        big.len() as u32,
        10,
    );
    assert_eq!((local, central), (1, 1));
    let mut archive = seek_open(&bytes, 10).unwrap();
    assert_eq!(archive.entries()[0].size, 10);
    let caps = Caps {
        max_entry_bytes: 1 << 30,
        max_ratio: u64::MAX / 2,
        remaining_total: 1 << 30,
    };
    match archive.copy_to(0, &mut std::io::sink(), caps) {
        Err(ZipError::Limit { what }) => {
            assert!(what.contains("larger than its declared size"), "{what}");
        }
        other => panic!("expected the size lie, got {other:?}"),
    }
}

#[test]
fn the_total_runs_out_mid_entry() {
    let bytes = build(&[
        ("a", &[1u8; 600], CompressionMethod::Stored),
        ("b", &[2u8; 600], CompressionMethod::Stored),
    ]);
    let mut archive = seek_open(&bytes, 10).unwrap();
    let mut budget = 1000u64;
    let caps = Caps {
        remaining_total: budget,
        ..GENEROUS
    };
    assert_eq!(copy(&mut archive, 0, caps).0, Ok(600));
    budget -= 600;
    let caps = Caps {
        remaining_total: budget,
        ..GENEROUS
    };
    let (result, out) = copy(&mut archive, 1, caps);
    match result {
        Err(ZipError::Limit { what }) => assert!(what.contains("total unpacked size"), "{what}"),
        other => panic!("expected the total limit, got {other:?}"),
    }
    // The bytes written so far are counted, exactly the rest of the budget.
    assert_eq!(out.len() as u64, budget);
    assert_eq!(archive.unpacked(), 1000);
    // An entry that fits the budget exactly is read whole.
    let caps = Caps {
        remaining_total: 600,
        ..GENEROUS
    };
    assert_eq!(copy(&mut archive, 1, caps).0, Ok(600));
    assert_eq!(archive.unpacked(), 1600);
}

#[test]
fn entry_count_over_the_limit_fails_open() {
    let names = ["a", "b", "c", "d", "e"];
    let entries: Vec<_> = names
        .iter()
        .map(|n| (*n, &b"x"[..], CompressionMethod::Stored))
        .collect();
    let bytes = build(&entries);
    assert!(matches!(seek_open(&bytes, 3), Err(ZipError::Limit { .. })));
    assert!(matches!(seek_open(&bytes, 4), Err(ZipError::Limit { .. })));
    assert_eq!(seek_open(&bytes, 5).unwrap().entries().len(), 5);
}

#[test]
fn a_claimed_entry_count_over_the_limit_fails_before_the_directory_is_read() {
    let names = ["a", "b", "c", "d", "e"];
    let entries: Vec<_> = names
        .iter()
        .map(|n| (*n, &b"x"[..], CompressionMethod::Stored))
        .collect();
    let bytes = build(&entries);
    // The end record claims 60000 entries on this disk and in total.
    let mut lie = bytes.clone();
    let at = eocd_at(&lie);
    lie[at + 8..at + 10].copy_from_slice(&60000u16.to_le_bytes());
    lie[at + 10..at + 12].copy_from_slice(&60000u16.to_le_bytes());
    match seek_open(&lie, 3) {
        // Only the claim names 60000: the directory itself holds 5 entries.
        Err(ZipError::Limit { what }) => assert!(what.contains("60000"), "{what}"),
        other => panic!("expected the claim to fail, got {:?}", other.map(|_| ())),
    }

    // A ZIP64 end record that claims 2^40 entries.
    let zip64 = |count: u64| {
        let at = eocd_at(&bytes);
        let mut out = bytes[..at].to_vec();
        let eocd = &bytes[at..];
        let cd_size = u32::from_le_bytes(eocd[12..16].try_into().unwrap());
        let cd_offset = u32::from_le_bytes(eocd[16..20].try_into().unwrap());
        let record_at = out.len() as u64;
        out.extend_from_slice(&0x0606_4b50u32.to_le_bytes());
        out.extend_from_slice(&44u64.to_le_bytes()); // size of the rest of the record
        out.extend_from_slice(&45u16.to_le_bytes()); // version made by
        out.extend_from_slice(&45u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u32.to_le_bytes()); // this disk
        out.extend_from_slice(&0u32.to_le_bytes()); // disk with the directory
        out.extend_from_slice(&count.to_le_bytes()); // entries on this disk
        out.extend_from_slice(&count.to_le_bytes()); // entries in total
        out.extend_from_slice(&u64::from(cd_size).to_le_bytes());
        out.extend_from_slice(&u64::from(cd_offset).to_le_bytes());
        out.extend_from_slice(&0x0706_4b50u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // disk with the record
        out.extend_from_slice(&record_at.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes()); // disks
        out.extend_from_slice(&eocd[..8]);
        out.extend_from_slice(&u16::MAX.to_le_bytes());
        out.extend_from_slice(&u16::MAX.to_le_bytes());
        out.extend_from_slice(&eocd[12..]);
        out
    };
    // The honest ZIP64 record opens, so the record is well formed.
    assert_eq!(seek_open(&zip64(5), 5).unwrap().entries().len(), 5);
    assert!(matches!(
        seek_open(&zip64(5), 4),
        Err(ZipError::Limit { .. })
    ));
    match seek_open(&zip64(1 << 40), 5) {
        Err(ZipError::Limit { what }) => assert!(what.contains("1099511627776"), "{what}"),
        other => panic!("expected the claim to fail, got {:?}", other.map(|_| ())),
    }
    // A ZIP64 locator whose record is not where it points: no record is taken.
    let mut lost = zip64(5);
    let record = lost
        .windows(4)
        .rposition(|w| w == [0x50, 0x4b, 0x06, 0x06])
        .unwrap();
    lost[record] = b'X';
    assert!(seek_open(&lost, 5).is_err());
}

#[test]
fn a_zip_as_the_last_member_still_opens() {
    let inner = build(&[
        ("in1.txt", b"one", CompressionMethod::Stored),
        ("in2.txt", b"two", CompressionMethod::Stored),
    ]);
    let bytes = build(&[
        ("a.txt", b"a", CompressionMethod::Stored),
        ("b.txt", b"b", CompressionMethod::Stored),
        ("inner.zip", &inner, CompressionMethod::Stored),
    ]);
    let mut archive = seek_open(&bytes, 3).unwrap();
    let names: Vec<_> = archive.entries().iter().map(|e| e.name.clone()).collect();
    assert_eq!(names, ["a.txt", "b.txt", "inner.zip"]);
    let (result, out) = copy(&mut archive, 2, GENEROUS);
    assert_eq!(result, Ok(inner.len() as u64));
    assert_eq!(out, inner);
}

#[test]
fn entry_facts_need_no_decompression() {
    let text = "facts facts facts facts ".repeat(50);
    let bytes = build(&[
        ("stored.txt", b"stored bytes", CompressionMethod::Stored),
        ("deflated.txt", text.as_bytes(), CompressionMethod::Deflated),
    ]);
    let mut reference = zip::ZipArchive::new(Cursor::new(&bytes[..])).unwrap();
    let archive = seek_open(&bytes, 10).unwrap();
    for (i, data) in [&b"stored bytes"[..], text.as_bytes()].iter().enumerate() {
        let info = &archive.entries()[i];
        let raw = reference.by_index_raw(i).unwrap();
        assert_eq!(info.crc32, crc32(data));
        assert_eq!(info.size, data.len() as u64);
        assert_eq!(info.compressed, raw.compressed_size());
        assert!(!info.encrypted && !info.is_dir && !info.is_symlink);
    }
    assert!(archive.entries()[1].compressed < archive.entries()[1].size);

    // Broken entry data does not stop open or the facts: nothing is unpacked there.
    let mut broken = bytes.clone();
    let at = broken
        .windows(12)
        .position(|w| w == b"stored bytes")
        .unwrap();
    broken[at] ^= 0xff;
    let mut archive = seek_open(&broken, 10).unwrap();
    assert_eq!(archive.entries()[0].crc32, crc32(b"stored bytes"));
    assert!(matches!(
        copy(&mut archive, 0, GENEROUS).0,
        Err(ZipError::Damaged(_))
    ));
}

/// A local file header for a stored entry.
fn local_header(name: &[u8], data: &[u8], flags: u16) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
    out.extend_from_slice(&20u16.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&crc32(data).to_le_bytes());
    out.extend_from_slice(&u32::try_from(data.len()).unwrap().to_le_bytes());
    out.extend_from_slice(&u32::try_from(data.len()).unwrap().to_le_bytes());
    out.extend_from_slice(&u16::try_from(name.len()).unwrap().to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(name);
    out
}

/// A central directory for stored entries `(name, data, local header offset)` after `body`,
/// with its end record.
fn with_directory(body: Vec<u8>, entries: &[(&[u8], &[u8], u32)]) -> Vec<u8> {
    with_flagged_directory(body, entries, 0)
}

/// [`with_directory`] with `flags` in every central record.
fn with_flagged_directory(
    mut body: Vec<u8>,
    entries: &[(&[u8], &[u8], u32)],
    flags: u16,
) -> Vec<u8> {
    let mut central = Vec::new();
    for (name, data, offset) in entries {
        let size = u32::try_from(data.len()).unwrap();
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&flags.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&crc32(data).to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&u16::try_from(name.len()).unwrap().to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name);
    }
    let start = u32::try_from(body.len()).unwrap();
    let count = u16::try_from(entries.len()).unwrap();
    body.extend_from_slice(&central);
    body.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    body.extend_from_slice(&0u16.to_le_bytes());
    body.extend_from_slice(&0u16.to_le_bytes());
    body.extend_from_slice(&count.to_le_bytes());
    body.extend_from_slice(&count.to_le_bytes());
    body.extend_from_slice(&u32::try_from(central.len()).unwrap().to_le_bytes());
    body.extend_from_slice(&start.to_le_bytes());
    body.extend_from_slice(&0u16.to_le_bytes());
    body
}

#[test]
fn overlapping_entries_fail_the_archive() {
    // Entry b with its local header lies inside the stored data of entry a, so its bytes
    // can be read as part of a or as b.
    let mut b_entry = local_header(b"b.txt", b"inner", 0);
    let b_header_len = b_entry.len();
    b_entry.extend_from_slice(b"inner");
    let mut body = local_header(b"a.txt", &b_entry, 0);
    let b_offset = u32::try_from(body.len()).unwrap();
    assert_eq!(b_header_len, 30 + 5);
    body.extend_from_slice(&b_entry);
    let bytes = with_directory(
        body.clone(),
        &[(b"a.txt", &b_entry, 0), (b"b.txt", b"inner", b_offset)],
    );
    match seek_open(&bytes, 10) {
        Err(ZipError::Damaged(why)) => assert!(why.contains("overlapping"), "{why}"),
        Err(e) => panic!("{e}"),
        Ok(a) => panic!("opened with {} entries", a.entries().len()),
    }
    // The same bytes with only entry a open: the inner header is plain data then.
    let bytes = with_directory(body, &[(b"a.txt", &b_entry, 0)]);
    match seek_open(&bytes, 10) {
        Ok(archive) => assert_eq!(archive.entries().len(), 1),
        // The zip crate may see the inner local header as one missing from the directory.
        Err(ZipError::Damaged(why)) => assert!(why.contains("local file header"), "{why}"),
        Err(e) => panic!("{e}"),
    }
}

/// A stored archive of `names`, each with the data `data`, with `flags` in every header.
fn named(names: &[&[u8]], flags: u16) -> Vec<u8> {
    let mut body = Vec::new();
    let mut entries: Vec<(&[u8], &[u8], u32)> = Vec::new();
    for name in names {
        let offset = u32::try_from(body.len()).unwrap();
        body.extend_from_slice(&local_header(name, b"data", flags));
        body.extend_from_slice(b"data");
        entries.push((name, b"data", offset));
    }
    with_flagged_directory(body, &entries, flags)
}

#[test]
fn a_name_without_the_utf8_flag_is_read_as_cp437() {
    // APPNOTE D.2: without bit 11 a name is in code page 437, where 0x84 is a-umlaut and
    // 0xE1 sharp s, as old Windows zippers write them.
    let bytes = named(&[&b"\x84pfel/Stra\xe1e.txt"[..], b"fine.txt"], 0);
    let mut archive = seek_open(&bytes, 10).unwrap();
    let infos = archive.entries().to_vec();
    assert_eq!(infos[0].name, "\u{e4}pfel/Stra\u{df}e.txt");
    assert_eq!(
        infos[0].parts,
        Ok(vec![
            "\u{e4}pfel".to_string(),
            "Stra\u{df}e.txt".to_string()
        ])
    );
    assert_eq!(infos[1].parts, Ok(vec!["fine.txt".to_string()]));
    assert!(infos[0].name_cp437);
    assert!(!infos[1].name_cp437);
    assert_eq!(copy(&mut archive, 0, GENEROUS).0, Ok(4));
    // Valid UTF-8 without the flag stays UTF-8, as Unix and macOS zippers write it.
    let bytes = named(&["\u{e4}pfel.txt".as_bytes()], 0);
    let archive = seek_open(&bytes, 10).unwrap();
    assert_eq!(archive.entries()[0].name, "\u{e4}pfel.txt");
    assert!(!archive.entries()[0].name_cp437);
}

#[test]
fn a_flagged_utf8_name_with_bad_bytes_is_reported_per_entry() {
    // Bit 11 says UTF-8; bytes that are not UTF-8 are not guessed.
    let bytes = named(&[&b"bad\xff.txt"[..], b"bad\xfe.txt", b"fine.txt"], 0x0800);
    let mut archive = seek_open(&bytes, 10).expect("two bad names are not one name");
    let infos = archive.entries().to_vec();
    assert_eq!(infos.len(), 3);
    for info in &infos[..2] {
        assert_eq!(info.parts, Err("is not valid UTF-8"));
        assert!(info.name.starts_with("bad") && info.name.ends_with(".txt"));
        assert!(!info.name_cp437);
    }
    assert_eq!(infos[2].parts, Ok(vec!["fine.txt".to_string()]));
    assert_eq!(copy(&mut archive, 2, GENEROUS).0, Ok(4));
}

#[test]
fn a_cp437_name_and_a_utf8_name_for_one_path_fail_the_archive() {
    let bytes = named(&[&b"\x84pfel.txt"[..], "\u{e4}pfel.txt".as_bytes()], 0);
    match seek_open(&bytes, 10) {
        // The two names look the same; the numbers and the code page tell them apart.
        Err(ZipError::Damaged(why)) => assert_eq!(
            why,
            "entry 0 \u{e4}pfel.txt (name read as CP437) and entry 1 \u{e4}pfel.txt \
             have the same name (path \u{e4}pfel.txt)"
        ),
        other => panic!("expected duplicates, got {:?}", other.map(|_| ())),
    }
}

#[test]
fn a_file_and_a_directory_with_one_path_fail_the_archive() {
    for (one, two) in [(&b"a"[..], &b"a/"[..]), (b"a", b"a\\"), (b"x/a/", b"x\\a")] {
        let bytes = named(&[one, two], 0);
        match seek_open(&bytes, 10) {
            Err(ZipError::Damaged(why)) => assert!(why.contains("same name"), "{why}"),
            other => panic!("expected duplicates, got {:?}", other.map(|_| ())),
        }
    }
}

#[test]
fn a_directory_pointer_past_the_end_is_damaged() {
    let mut bytes = build(&[("a.txt", b"a", CompressionMethod::Stored)]);
    let at = eocd_at(&bytes);
    let past = u32::try_from(bytes.len() + 1000).unwrap();
    bytes[at + 16..at + 20].copy_from_slice(&past.to_le_bytes());
    match seek_open(&bytes, 10) {
        Err(ZipError::Damaged(why)) => {
            assert_eq!(why, "its directory points past the end of the file");
        }
        other => panic!("expected a damaged archive, got {:?}", other.map(|_| ())),
    }
}

#[test]
fn an_encrypted_entry_is_marked_and_not_read() {
    let mut bytes = build(&[
        ("secret.txt", b"classified", CompressionMethod::Stored),
        ("open.txt", b"public", CompressionMethod::Stored),
    ]);
    for (signature, at) in [([0x50, 0x4b, 0x03, 0x04], 6), ([0x50, 0x4b, 0x01, 0x02], 8)] {
        let i = bytes.windows(4).position(|w| w == signature).unwrap();
        bytes[i + at] |= 1;
    }
    let mut archive = seek_open(&bytes, 10).unwrap();
    assert!(archive.entries()[0].encrypted);
    assert!(!archive.entries()[1].encrypted);
    let (result, out) = copy(&mut archive, 0, GENEROUS);
    assert_eq!(result, Err(ZipError::Encrypted("secret.txt".to_string())));
    assert!(out.is_empty());
    assert_eq!(archive.unpacked(), 0);
    assert_eq!(copy(&mut archive, 1, GENEROUS).0, Ok(6));
}

#[test]
fn an_index_out_of_range_is_an_error() {
    let bytes = build(&[("a", b"x", CompressionMethod::Stored)]);
    let mut archive = seek_open(&bytes, 10).unwrap();
    for index in [1, usize::MAX] {
        assert!(matches!(
            copy(&mut archive, index, GENEROUS).0,
            Err(ZipError::Missing(_))
        ));
    }
}

#[test]
fn a_failing_writer_is_a_write_error() {
    struct Full;
    impl Write for Full {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("disk full"))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let bytes = build(&[("a", b"some bytes", CompressionMethod::Stored)]);
    let mut archive = seek_open(&bytes, 10).unwrap();
    match archive.copy_to(0, &mut Full, GENEROUS) {
        Err(ZipError::Write(why)) => assert!(why.contains("disk full"), "{why}"),
        other => panic!("expected a write error, got {other:?}"),
    }
    assert_eq!(archive.unpacked(), 0);
}

#[test]
fn seek_not_a_zip() {
    for bytes in [&b""[..], b"hello world, not a zip at all", &[0u8; 100][..]] {
        assert!(matches!(seek_open(bytes, 10), Err(ZipError::NotZip)));
    }
}

#[test]
fn seek_archive_reads_through_any_seekable_reader() {
    // A reader that hands out a few bytes per call still reads whole entries.
    struct Trickle<'a>(Cursor<&'a [u8]>);
    impl Read for Trickle<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = buf.len().min(3);
            self.0.read(&mut buf[..n])
        }
    }
    impl Seek for Trickle<'_> {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            self.0.seek(pos)
        }
    }
    let text = "trickle ".repeat(100);
    let bytes = build(&[("t.txt", text.as_bytes(), CompressionMethod::Deflated)]);
    let mut archive = SeekArchive::open(Trickle(Cursor::new(&bytes)), 10).unwrap();
    let mut out = Vec::new();
    assert_eq!(
        archive.copy_to(0, &mut out, GENEROUS),
        Ok(text.len() as u64)
    );
    assert_eq!(out, text.as_bytes());
}

#[test]
fn the_claim_is_checked_behind_the_longest_comment() {
    // The end record sits 65535 comment bytes before the end of the file, the farthest a
    // reader looks; its claim is still checked before the directory is read.
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file("a", SimpleFileOptions::default()).unwrap();
    zip.write_all(b"x").unwrap();
    zip.set_raw_comment(vec![b'c'; 65535].into_boxed_slice())
        .unwrap();
    let mut bytes = zip.finish().unwrap().into_inner();
    let at = bytes.len() - 22 - 65535;
    assert_eq!(bytes[at..at + 4], [0x50, 0x4b, 0x05, 0x06]);
    assert_eq!(seek_open(&bytes, 1).unwrap().entries().len(), 1);
    bytes[at + 8..at + 10].copy_from_slice(&60000u16.to_le_bytes());
    bytes[at + 10..at + 12].copy_from_slice(&60000u16.to_le_bytes());
    match seek_open(&bytes, 1) {
        Err(ZipError::Limit { what }) => assert!(what.contains("60000"), "{what}"),
        other => panic!("expected the claim to fail, got {:?}", other.map(|_| ())),
    }
}

#[test]
fn a_name_without_parts_is_reported() {
    let mut body = Vec::new();
    let mut entries: Vec<(&[u8], &[u8], u32)> = Vec::new();
    for name in [&b"./"[..], b"", b"keep.txt"] {
        let offset = u32::try_from(body.len()).unwrap();
        body.extend_from_slice(&local_header(name, b"", 0));
        entries.push((name, b"", offset));
    }
    let bytes = with_directory(body, &entries);
    let archive = seek_open(&bytes, 10).unwrap();
    let parts: Vec<_> = archive.entries().iter().map(|e| e.parts.clone()).collect();
    assert_eq!(
        parts,
        [
            Err("has no name"),
            Err("has no name"),
            Ok(vec!["keep.txt".to_string()])
        ]
    );
}

/// Five stored entries with a ZIP64 end: a record P where the locator points, which claims
/// `pointed_claim` but does not reach the locator, then a record X that claims
/// `hidden_claim`, carries 8 bytes of its own data and ends exactly at the locator. A reader
/// that takes X sees a prefix of 56 bytes (the distance from P to X), so X's directory offset
/// is 56 less, and the directory is found where it is.
fn zip64_with_a_hidden_record(pointed_claim: u64, hidden_claim: u64) -> Vec<u8> {
    let names = ["a", "b", "c", "d", "e"];
    let entries: Vec<_> = names
        .iter()
        .map(|n| (*n, &b"x"[..], CompressionMethod::Stored))
        .collect();
    let bytes = build(&entries);
    let at = eocd_at(&bytes);
    let eocd = &bytes[at..];
    let cd_size = u64::from(u32::from_le_bytes(eocd[12..16].try_into().unwrap()));
    let cd_offset = u64::from(u32::from_le_bytes(eocd[16..20].try_into().unwrap()));
    let mut out = bytes[..at].to_vec();
    let record = |out: &mut Vec<u8>, size: u64, count: u64, cd_offset: u64| {
        out.extend_from_slice(&0x0606_4b50u32.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&45u16.to_le_bytes());
        out.extend_from_slice(&45u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
    };
    let pointed_at = out.len() as u64;
    record(&mut out, 44, pointed_claim, cd_offset);
    record(&mut out, 52, hidden_claim, cd_offset - 56);
    out.extend_from_slice(&[0u8; 8]);
    out.extend_from_slice(&0x0706_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&pointed_at.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&eocd[..8]);
    out.extend_from_slice(&u16::MAX.to_le_bytes());
    out.extend_from_slice(&u16::MAX.to_le_bytes());
    out.extend_from_slice(&eocd[12..]);
    out
}

#[test]
fn a_zip64_record_away_from_its_locator_pointer_is_never_taken() {
    // A reader that searched between the pointer and the locator would take X, whose claim
    // was never checked before the directory was read.
    let bytes = zip64_with_a_hidden_record(1, 5);
    for max in [4, 5, 100] {
        match seek_open(&bytes, max) {
            Ok(a) => panic!("max {max}: opened with {} entries", a.entries().len()),
            Err(ZipError::Limit { what }) => {
                assert!(!what.starts_with("5 entries"), "max {max}: {what}");
            }
            Err(_) => {}
        }
    }
}

#[test]
fn a_nested_zip_claim_does_not_fail_the_outer_archive() {
    // The inner archive's end record is in the tail window, but its directory offset does not
    // point at a central header of the outer file, so no reader takes it.
    let inner = build(&[
        ("in1.txt", b"one", CompressionMethod::Stored),
        ("in2.txt", b"two", CompressionMethod::Stored),
        ("in3.txt", b"three", CompressionMethod::Stored),
        ("in4.txt", b"four", CompressionMethod::Stored),
    ]);
    let bytes = build(&[
        ("a.txt", b"a", CompressionMethod::Stored),
        ("inner.zip", &inner, CompressionMethod::Stored),
    ]);
    assert_eq!(seek_open(&bytes, 2).unwrap().entries().len(), 2);
    assert!(matches!(seek_open(&bytes, 1), Err(ZipError::Limit { .. })));
}

#[test]
fn bytes_in_front_of_the_archive_are_refused() {
    // Archive (in memory, for packaged formats) finds an archive behind a prefix;
    // SeekArchive reads only an archive that starts at offset 0, so every end record it may
    // take is one whose claim was checked.
    let mut bytes = b"MZ prefix of a self-extracting program ".to_vec();
    bytes.extend_from_slice(&build(&[("a.txt", b"a", CompressionMethod::Stored)]));
    assert_eq!(
        Archive::open(&bytes, Limits::default()).unwrap().names(),
        ["a.txt"]
    );
    match seek_open(&bytes, 10) {
        Err(ZipError::Damaged(why)) => assert_eq!(
            why,
            "has data before the archive (for example a self-extracting program); \
             only archives that start at the first byte are read"
        ),
        other => panic!("expected a damaged archive, got {:?}", other.map(|_| ())),
    }
}

#[test]
fn a_file_also_used_as_a_folder_fails_the_archive() {
    // `a` is a file, and `a/b` needs `a` to be a folder: the archive unpacks two ways.
    for (one, two) in [
        (&b"a"[..], &b"a/b"[..]),
        (b"a/b", b"a"),
        (b"x\\a", b"x/a/b/c.txt"),
        (b"x/a/b/", b"x/a"),
    ] {
        let bytes = named(&[one, two], 0);
        match seek_open(&bytes, 10) {
            Err(ZipError::Damaged(why)) => {
                let (one, two) = (String::from_utf8_lossy(one), String::from_utf8_lossy(two));
                assert!(why.contains(&*one.escape_debug().to_string()), "{why}");
                assert!(why.contains(&*two.escape_debug().to_string()), "{why}");
                assert!(why.contains("file and a folder"), "{why}");
            }
            other => panic!(
                "{one:?} {two:?}: expected a damaged archive, got {:?}",
                other.map(|_| ())
            ),
        }
    }
    // A folder entry and a file below it are fine, and so are names that only share a start.
    for (one, two) in [
        (&b"a/"[..], &b"a/b"[..]),
        (b"a", b"ab/c"),
        (b"a.txt", b"a/b"),
    ] {
        let bytes = named(&[one, two], 0);
        assert_eq!(seek_open(&bytes, 10).unwrap().entries().len(), 2);
    }
}

use zipguard::{Listed, listable_members};

/// Sets the encryption bit of the first entry in its local header and in the central
/// directory.
fn mark_first_encrypted(bytes: &mut [u8]) {
    for (signature, at) in [([0x50, 0x4b, 0x03, 0x04], 6), ([0x50, 0x4b, 0x01, 0x02], 8)] {
        let i = bytes.windows(4).position(|w| w == signature).unwrap();
        bytes[i + at] |= 1;
    }
}

fn verdicts(listed: &[Listed]) -> Vec<(String, Option<String>)> {
    listed
        .iter()
        .map(|l| match l {
            Listed::Member(info) => (info.name.clone(), None),
            Listed::Refused { name, why } => (name.clone(), Some(why.clone())),
        })
        .collect()
}

#[test]
fn listable_members_refuses_encrypted_and_capped() {
    let stored = CompressionMethod::Stored;
    let mut bytes = build(&[
        ("secret.txt", b"classified", stored),
        ("big.txt", &[b'x'; 100], stored),
        ("dir/", b"", stored),
        ("small.txt", b"0123456789", stored),
        ("later.txt", b"0123456789", stored),
    ]);
    mark_first_encrypted(&mut bytes);
    let archive = seek_open(&bytes, 10).unwrap();
    let entries = archive.entries();
    // No cap reached: only the encrypted entry is refused, one item per entry in order.
    let listed = listable_members(entries, &GENEROUS);
    let got = verdicts(&listed);
    assert_eq!(got.len(), entries.len());
    assert_eq!(got[0].0, "secret.txt");
    assert!(
        got[0].1.as_deref().unwrap().contains("encrypted"),
        "{got:?}"
    );
    assert!(got[1..].iter().all(|(_, why)| why.is_none()), "{got:?}");
    // An entry over the entry cap is refused by its declared size.
    let caps = Caps {
        max_entry_bytes: 50,
        ..GENEROUS
    };
    let got = verdicts(&listable_members(entries, &caps));
    let why = got[1].1.as_deref().unwrap();
    assert!(why.contains("100") && why.contains("50"), "{why}");
    assert_eq!(got[3], ("small.txt".to_string(), None));
    // The total: big.txt (100) and small.txt (10) fit in 110, later.txt does not. A refused
    // entry spends nothing, a directory spends nothing.
    let caps = Caps {
        remaining_total: 110,
        ..GENEROUS
    };
    let got = verdicts(&listable_members(entries, &caps));
    assert_eq!(got[1].1, None);
    assert_eq!(got[2].1, None);
    assert_eq!(got[3].1, None);
    assert!(got[4].1.as_deref().unwrap().contains("110"), "{got:?}");
    // The ratio is no rule of the list: copy_to holds it on the real bytes.
    let caps = Caps {
        max_ratio: 0,
        ..GENEROUS
    };
    assert!(
        verdicts(&listable_members(entries, &caps))[1..]
            .iter()
            .all(|(_, w)| w.is_none())
    );
}

#[test]
fn listable_members_refuses_unsafe_names_and_links() {
    let bytes = build(&[("ok.txt", b"fine", CompressionMethod::Stored)]);
    let archive = seek_open(&bytes, 10).unwrap();
    let mut entries = archive.entries().to_vec();
    let mut link = entries[0].clone();
    link.name = "link".into();
    link.is_symlink = true;
    let mut bad = entries[0].clone();
    bad.name = "../up.txt".into();
    bad.parts = Err("climbs out");
    entries.push(link);
    entries.push(bad);
    let got = verdicts(&listable_members(&entries, &GENEROUS));
    assert_eq!(got[0], ("ok.txt".to_string(), None));
    assert!(
        got[1].1.as_deref().unwrap().contains("symbolic link"),
        "{got:?}"
    );
    assert!(
        got[2].1.as_deref().unwrap().contains("climbs out"),
        "{got:?}"
    );
}

#[test]
fn listable_members_total_is_sticky() {
    let stored = CompressionMethod::Stored;
    let bytes = build(&[
        ("a.txt", &[b'a'; 60], stored),
        ("b.txt", &[b'b'; 60], stored),
        ("c.txt", b"tiny", stored),
    ]);
    let archive = seek_open(&bytes, 10).unwrap();
    let caps = Caps {
        remaining_total: 100,
        ..GENEROUS
    };
    let got = verdicts(&listable_members(archive.entries(), &caps));
    assert_eq!(got[0].1, None);
    assert!(got[1].1.is_some(), "{got:?}");
    // c.txt would fit in the 40 bytes left, but the archive is cut at b.txt.
    assert!(got[2].1.is_some(), "{got:?}");
}

#[test]
fn entries_can_be_rewritten() {
    let text = "hello ".repeat(500);
    let bytes = build(&[
        ("a.txt", b"stored", CompressionMethod::Stored),
        ("dir/", b"", CompressionMethod::Stored),
        ("dir/b.txt", text.as_bytes(), CompressionMethod::Deflated),
        ("c.txt", b"last", CompressionMethod::Stored),
    ]);
    let mut archive = Archive::open(&bytes, Limits::default()).unwrap();
    let mut seen = Vec::new();
    let new = archive
        .rewrite(&["a.txt", "c.txt", "nope"].into(), &mut |name, old| {
            seen.push((name.to_string(), old));
            (name == "a.txt").then(|| text.clone().into_bytes())
        })
        .unwrap();
    assert_eq!(
        seen,
        [
            ("a.txt".to_string(), b"stored".to_vec()),
            ("c.txt".to_string(), b"last".to_vec())
        ]
    );
    let mut copy = Archive::open(&new, Limits::default()).unwrap();
    assert_eq!(copy.names(), archive.names());
    assert_eq!(copy.read("a.txt").unwrap(), text.as_bytes());
    assert_eq!(copy.read("dir/b.txt").unwrap(), text.as_bytes());
    assert_eq!(copy.read("c.txt").unwrap(), b"last");
}

#[test]
fn rewritten_content_keeps_the_entry_limit() {
    let bytes = build(&[("a.txt", b"stored", CompressionMethod::Stored)]);
    let limits = Limits {
        max_entry_bytes: 10,
        ..Limits::default()
    };
    for (size, fits) in [(10, true), (11, false)] {
        let mut archive = Archive::open(&bytes, limits).unwrap();
        let new = archive.rewrite(&["a.txt"].into(), &mut |_, _| Some(vec![b'x'; size]));
        match new {
            Ok(_) => assert!(fits, "{size}"),
            Err(e) => assert!(!fits && matches!(e, ZipError::Limit { .. }), "{size}: {e}"),
        }
    }
}

#[test]
fn measuring_shows_every_byte_once() {
    let data: Vec<u8> = (0..200_000u32).map(|n| (n % 251) as u8).collect();
    let bytes = build(&[("a", &data, CompressionMethod::Stored)]);
    let mut archive = Archive::open(&bytes, Limits::default()).unwrap();
    let mut seen = Vec::new();
    let n = archive
        .measure_with("a", &mut |chunk| seen.extend_from_slice(chunk))
        .unwrap();
    assert_eq!(n, data.len() as u64);
    assert_eq!(seen, data);
}

/// An extended timestamp field (0x5455) with room for all three times and fewer flags, as some
/// writers leave it, is no damage. zip 9.9.0 refused the whole archive for it.
#[test]
fn a_timestamp_field_longer_than_its_flags_opens() {
    for flags in [0u8, 1, 3, 7] {
        let mut field = vec![flags];
        for _ in 0..3 {
            field.extend(1_700_000_000u32.to_le_bytes());
        }
        let bytes = hand_built(&[("a.txt", b"some text", 0x5455, &field)]);
        let mut archive = Archive::open(&bytes, Limits::default())
            .unwrap_or_else(|e| panic!("flags {flags}: {e}"));
        assert_eq!(archive.read("a.txt").unwrap(), b"some text");
        let archive = SeekArchive::open(Cursor::new(bytes), 10)
            .unwrap_or_else(|e| panic!("flags {flags}: {e}"));
        assert_eq!(archive.entries().len(), 1);
    }
}

/// Other lengths that do not fit the flags are damage, also in 9.10.1.
#[test]
fn a_timestamp_field_with_a_wrong_length_is_refused() {
    let time = 1_700_000_000u32.to_le_bytes();
    let two_times = [&[1u8][..], &time, &time].concat();
    let mut cut = vec![7u8];
    cut.extend([time; 3].concat());
    // The field says 13 bytes, the extra field ends after 12.
    let mut cut_archive = hand_built(&[("a.txt", b"some text", 0x5455, &cut[..12])]);
    let at = 30 + "a.txt".len() + 2;
    assert_eq!(cut_archive[at], 12);
    cut_archive[at] = 13;
    for (what, bytes) in [
        (
            "9 bytes with one flag",
            hand_built(&[("a.txt", b"some text", 0x5455, &two_times)]),
        ),
        ("cut", cut_archive),
    ] {
        let got = SeekArchive::open(Cursor::new(bytes), 10).map(|_| ());
        assert!(matches!(got, Err(ZipError::Damaged(_))), "{what}: {got:?}");
    }
}

/// An entry with a local header that the central directory does not list: another reader, one
/// that goes from header to header, would show a file this one does not.
#[test]
fn an_entry_missing_from_the_directory_refuses_the_archive() {
    let field: &[u8] = &[];
    let all = [
        ("a.txt", &b"one"[..], 0x7777, field),
        ("b.txt", b"two", 0x7777, field),
        ("c.txt", b"three", 0x7777, field),
    ];
    let bytes = hand_built(&all);
    assert_eq!(seek_open(&bytes, 10).unwrap().entries().len(), 3);

    let end = bytes.len() - 22;
    let u32_at = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
    let (size, start) = (u32_at(end + 12), u32_at(end + 16));
    let header = size / 3;
    for hidden in 0..3 {
        let mut cut = bytes.clone();
        cut[end + 8..end + 10].copy_from_slice(&2u16.to_le_bytes());
        cut[end + 10..end + 12].copy_from_slice(&2u16.to_le_bytes());
        cut[end + 12..end + 16].copy_from_slice(&((size - header) as u32).to_le_bytes());
        let at = start + hidden * header;
        cut.drain(at..at + header);
        let got = seek_open(&cut, 10).map(|a| a.entries().len());
        assert!(
            matches!(&got, Err(ZipError::Damaged(why)) if why.contains("missing from central directory")),
            "{hidden}: {got:?}"
        );
    }
}
