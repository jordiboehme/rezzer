// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The capped HTML tree on arbitrary bytes (lossy UTF-8), under small caps so every cap is
//! reached often. It must never panic, and the tree must stay within the caps.
#![no_main]

use htmlparts::{Caps, NodeId, parse_html};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let caps = Caps {
        max_nodes: 300,
        max_depth: 12,
        max_attrs: 4,
        max_attr_bytes: 32,
        max_data_url_bytes: 64,
        chunk_bytes: 17,
        max_tag_attrs: 8,
        max_formatting_attrs: 2,
        max_formatting_attr_bytes: 16,
        max_work_per_byte: 8,
        max_open_elements: 24,
        max_formatting_entries: 6,
        max_pending_table_text: 5,
        max_label_bytes: 8,
    };
    let mut ticks = 0u32;
    let parsed = parse_html(&text, &caps, &mut || {
        ticks += 1;
        ticks < 200
    });
    let tree = &parsed.tree;
    assert!(tree.len() <= caps.max_nodes);
    let mut stack = vec![(tree.document(), 0u32)];
    while let Some((id, depth)) = stack.pop() {
        assert!(depth <= caps.max_depth);
        let mut next: Vec<NodeId> = tree.children(id).to_vec();
        if let Some(e) = tree.element(id) {
            assert!(e.attrs.len() <= caps.max_attrs);
            next.extend(e.template);
            next.extend(e.shadow);
        }
        stack.extend(next.into_iter().map(|c| (c, depth + 1)));
    }
});
