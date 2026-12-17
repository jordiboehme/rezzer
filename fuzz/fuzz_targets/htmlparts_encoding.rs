// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The encoding sniff, the decode and the provenance scan on arbitrary bytes. None may
//! panic; a label in a note stays within its cap and a decoded page counts its characters.
#![no_main]

use htmlparts::{Caps, EncodingNote, decode, prescan, provenance, sniff};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    // The first byte picks the options, the next ones a transport charset.
    let (opts, rest) = data.split_first().map_or((0, data), |(o, r)| (*o, r));
    let cut = usize::from(opts >> 2).min(rest.len()).min(24);
    let (label, bytes) = rest.split_at(cut);
    let transport = (opts & 1 != 0).then(|| String::from_utf8_lossy(label).into_owned());
    let caps = Caps {
        max_label_bytes: 1 + usize::from(opts >> 6),
        ..Caps::default()
    };
    let sniffed = sniff(bytes, transport.as_deref(), opts & 2 != 0, &caps);
    for note in &sniffed.notes {
        match note {
            EncodingNote::UnknownLabel(l) | EncodingNote::DeclaredButUtf8 { declared: l } => {
                assert!(l.len() <= caps.max_label_bytes);
            }
        }
    }
    let decoded = decode(bytes, &sniffed);
    assert_eq!(decoded.chars, decoded.text.chars().count());
    let _ = prescan(bytes);
    let _ = provenance(bytes);
});
