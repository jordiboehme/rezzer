// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The emlx framing of mailstore on arbitrary bytes. The body is in common/mailstore_emlx.rs, so a seed test runs it on stable.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "common/mailstore_emlx.rs"]
mod body;

fuzz_target!(|data: &[u8]| {
    body::run(data);
});
