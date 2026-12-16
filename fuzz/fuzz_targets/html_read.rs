// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The HTML reader on arbitrary bytes: detected as `fuzz.html`, read under small limits and
//! small tree caps (so the caps are reached often), with pictures extracted when the last
//! byte is odd. The document is enriched and rendered as the pipeline does. Nothing may
//! panic, and every blob belongs to an asset.
#![no_main]

use std::time::Duration;

use libfuzzer_sys::fuzz_target;
use rezzer_limits::{Budget, Limits};
use rezzer_model::ReadOptions;

fuzz_target!(|data: &[u8]| {
    let Some(&pick) = data.last() else {
        return;
    };
    let limits = Limits {
        max_depth: 32,
        max_time: Duration::from_secs(5),
        max_elements: 20_000,
        max_text_bytes: 64 << 10,
        max_markup_bytes: 1 << 20,
        ..Limits::default()
    };
    let Ok(src) = rezzer_detect::from_bytes("fuzz.html", data.to_vec(), &limits) else {
        return;
    };
    let caps = htmlparts::Caps {
        max_nodes: 5_000,
        max_depth: 24,
        max_attr_bytes: 256,
        max_data_url_bytes: 4_096,
        chunk_bytes: 97,
        max_open_elements: 64,
        max_formatting_entries: 16,
        max_links: 64,
        max_internal_links: 256,
        ..htmlparts::Caps::default()
    };
    let opts = ReadOptions {
        extract_assets: pick % 2 == 1,
        ..ReadOptions::default()
    };
    let budget = Budget::new(limits);
    let mut out = rezzer_read_html::read_with_caps(&src, &opts, &budget, &caps);
    for blob in &out.blobs {
        assert!(out.document.assets.iter().any(|a| a.id == blob.asset));
    }
    rezzer_enrich::enrich(&mut out.document, &rezzer_enrich::EnrichOptions::default());
    let render = rezzer_render::RenderOptions {
        generated_at: "2026-01-01T00:00:00Z".to_string(),
        rezzer_version: "0.0.0".to_string(),
        ..Default::default()
    };
    let _ = rezzer_render::render(&out.document, out.completeness, &render);
    let _ = rezzer_render::render_overview(&out.document);
});
