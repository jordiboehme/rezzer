// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Reads arbitrary bytes as a picture. Nothing may panic, and a search that says it is whole
//! has no stop.
#![no_main]

use std::time::Duration;

use libfuzzer_sys::fuzz_target;
use rezzer_limits::{Budget, Limits};
use rezzer_model::CodeScan;
use rezzer_picture::codes::ScanClock;
use rezzer_picture::{ScanLimits, read_picture};

fuzz_target!(|data: &[u8]| {
    let budget = Budget::new(Limits {
        max_memory_bytes: 256 << 20,
        max_time: Duration::from_secs(12),
        ..Limits::default()
    });
    let mut limits = ScanLimits::for_budget(&budget);
    // Small pictures for the speed, and none with a side near 65,535: rxing counts the pixels of
    // a row in 16 bits and overflows there, which `barcodes` contains and libFuzzer does not.
    limits.codes.max_pixels = 4_096;
    // 1 ms for the code scan: the target is about the decoders, and `barcodes_decode` has the
    // scan.
    limits.clock = ScanClock::new(Duration::from_millis(12), budget.elapsed());
    let read = read_picture(data, &limits, &budget);
    assert_eq!(read.is_some(), pictureinfo::sniff(data).is_some());
    if let Some(p) = read {
        let whole = matches!(p.facts.codes, CodeScan::Read { .. } | CodeScan::NoneFound);
        assert!(!whole || p.stop.is_none());
    }
});
