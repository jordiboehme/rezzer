// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The hiding-rule scanner on arbitrary text, under small caps so every cap is reached often.
//! It must never panic, and what it keeps must stay within the caps.
#![no_main]

use htmlparts::{Caps, inline_style_hides, style_sheet};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let (opts, rest) = data.split_first().map_or((0, data), |(o, r)| (*o, r));
    let css = String::from_utf8_lossy(rest);
    let caps = Caps {
        max_css_bytes: 64 + usize::from(opts) * 8,
        max_css_rules: 1 + usize::from(opts & 15),
        max_css_depth: 1 + u32::from(opts >> 4),
        ..Caps::default()
    };
    let (sheet, facts) = style_sheet(&css, &caps);
    assert!(sheet.len() <= caps.max_css_rules);
    assert!(facts.rules as usize <= caps.max_css_rules);
    assert!(facts.imports.len() <= 256);
    let mut checks = 0;
    let _got = sheet.hides_counted("div", &[("class", "a b"), ("id", "x"), ("hidden", "")], &mut checks);
    assert!(checks <= caps.max_css_checks as u64 + 1);
    let _ = sheet.hides_counted("", &[], &mut 0);
    let _ = inline_style_hides(&css);
    // The whole text under the default caps too.
    let (full, _) = style_sheet(&css, &Caps::default());
    let _ = full.hides_counted("p", &[("class", "a")], &mut 0);
});
