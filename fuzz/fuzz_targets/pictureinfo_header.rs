// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Picture types and headers on arbitrary bytes. It must never panic, and a header is read
//! only for a type whose signature the bytes carry.
#![no_main]

use libfuzzer_sys::fuzz_target;
use pictureinfo::Kind;

fuzz_target!(|data: &[u8]| {
    let sniffed = pictureinfo::sniff(data);
    assert_eq!(sniffed, Kind::ALL.into_iter().find(|k| k.signs(data)));
    for kind in Kind::ALL {
        if pictureinfo::header(data, kind).is_some() {
            assert!(kind.signs(data));
        }
    }
});
