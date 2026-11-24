// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! MIME parsing on arbitrary bytes, with small caps picked by the first byte. It may not
//! panic; the parts within the caps (the cap counts the parts below the message's own
//! body, which is listed too when it is not a multipart), ids unique, bytes within the part
//! size cap and equal to the decoded length.
#![no_main]

use libfuzzer_sys::fuzz_target;
use mimeparts::{Caps, parse};

fuzz_target!(|data: &[u8]| {
    let (opts, bytes) = data.split_first().map_or((0, data), |(o, r)| (*o, r));
    let caps = Caps {
        max_parts: 1 + usize::from(opts & 7),
        max_depth: u32::from(opts >> 3 & 3),
        max_part_bytes: 1 + u64::from(opts >> 5) * 64,
        max_header_bytes: 16 + usize::from(opts) * 4,
        min_search_bytes: u64::from(opts) * 1024,
        max_total_header_bytes: 64 + usize::from(opts) * 16,
    };
    let Ok(message) = parse(bytes, &caps) else {
        return;
    };
    assert!(message.parts.len() <= caps.max_parts + 1);
    let mut ids: Vec<&str> = message.parts.iter().map(|p| p.id.as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), message.parts.len());
    for part in &message.parts {
        if let Some(bytes) = part.bytes() {
            assert!(bytes.len() as u64 <= caps.max_part_bytes);
            assert_eq!(bytes.len() as u64, part.decoded_len);
        }
    }
});
