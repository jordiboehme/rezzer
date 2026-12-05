// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! layoutregions on arbitrary bytes read as a page: the whole engine must never panic or run
//! without end, and every run must stand in one decision. The body is in
//! common/layoutregions_page.rs, so the seed test of layoutregions runs it on stable.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "common/layoutregions_page.rs"]
mod body;

fuzz_target!(|data: &[u8]| {
    body::run(data);
});
