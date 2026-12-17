// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! zipguard on arbitrary bytes: open, then measure and read every entry under small limits,
//! once through `Archive` and once through `SeekArchive`. It must never panic and never
//! unpack more than the limits allow.
#![no_main]

use std::io::Cursor;

use libfuzzer_sys::fuzz_target;
use zipguard::{Archive, Caps, Limits, SeekArchive};

const LIMITS: Limits = Limits {
    max_entries: 1_000,
    max_entry_bytes: 4 << 20,
    max_total_bytes: 16 << 20,
    max_ratio: 100,
};

fuzz_target!(|data: &[u8]| {
    archive(data);
    seek_archive(data);
});

fn archive(data: &[u8]) {
    let Ok(mut zip) = Archive::open(data, LIMITS) else {
        return;
    };
    let names: Vec<String> = zip.names().into_iter().map(str::to_string).collect();
    for name in &names {
        let _ = zip.contains(name);
        let _ = zip.measure(name);
        if let Ok(bytes) = zip.read(name) {
            assert!(bytes.len() as u64 <= LIMITS.max_entry_bytes);
        }
    }
    assert!(zip.unpacked() <= LIMITS.max_total_bytes);
}

fn seek_archive(data: &[u8]) {
    let Ok(mut zip) = SeekArchive::open(Cursor::new(data), LIMITS.max_entries) else {
        return;
    };
    assert!(zip.entries().len() <= LIMITS.max_entries);
    let mut remaining = LIMITS.max_total_bytes;
    // One index past the end checks that a wrong index is an error, not a panic.
    for index in 0..=zip.entries().len() {
        let caps = Caps {
            max_entry_bytes: LIMITS.max_entry_bytes,
            max_ratio: LIMITS.max_ratio,
            remaining_total: remaining,
        };
        let before = zip.unpacked();
        let mut out = Vec::new();
        let result = zip.copy_to(index, &mut out, caps);
        let written = zip.unpacked() - before;
        assert_eq!(written, out.len() as u64);
        assert!(written <= LIMITS.max_entry_bytes.min(remaining));
        if let Ok(n) = result {
            assert_eq!(n, written);
        }
        remaining -= written;
    }
    assert!(zip.unpacked() <= LIMITS.max_total_bytes);
}
