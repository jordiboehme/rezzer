// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The page handle on the public pages, with the real models. Built only with the
//! `model-tests` feature, which no CI job and no workspace run turns on; run them with
//! `scripts/vision-model-tests.sh` and `PAGEVISION_MODEL_DIR`.
#![cfg(feature = "model-tests")]

use std::path::PathBuf;

use pagevision::engine::PageVision;
use pagevision::llama::RunOptions;
use pagevision::model::ModelFiles;
use pagevision::{BBox, BlockKind, Region, RegionKind};

/// The four model files. An opted-in test without the folder fails and names the variable.
fn page_vision() -> PageVision {
    let dir = std::env::var_os("PAGEVISION_MODEL_DIR")
        .map(PathBuf::from)
        .expect("set PAGEVISION_MODEL_DIR to the folder with the four model files");
    let opts = RunOptions {
        keep_raw: true,
        ..RunOptions::default()
    };
    PageVision::load(&ModelFiles::in_dir(&dir), opts).unwrap()
}

fn public_png(page: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../../tests/corpus/vision/{page}.png"));
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// test2 has one text region and two diagram regions. The page read writes both diagrams in one
/// block; its two unconnected parts fill the two regions.
#[test]
fn read_page_test2_has_two_diagrams() {
    let mut pv = page_vision();
    let page = pv.read_page(&public_png("test2")).unwrap();
    eprintln!(
        "{}\n---\n{}",
        page.markdown,
        page.raw.as_deref().unwrap_or("")
    );
    let kinds: Vec<BlockKind> = page.blocks.iter().map(|b| b.kind()).collect();
    assert_eq!(kinds.len(), 3, "{kinds:?}");
    assert_eq!(kinds[0], BlockKind::Paragraph);
    assert_eq!(kinds[1], BlockKind::Diagram);
    assert_eq!(kinds[2], BlockKind::Diagram, "{kinds:?}");
    assert!(page.blocks[1].markdown.contains("search"));
    assert!(page.blocks[2].markdown.contains("MCP"));
    // The split took the block's description away; that costs the two diagrams no certainty.
    for b in &page.blocks[1..] {
        assert!(b.certainty > 0.5, "{}: {}", b.markdown, b.certainty);
    }
    for word in ["search", "Learn", "teach", "App", "DB", "MCP"] {
        assert!(page.markdown.contains(word), "{word}");
    }
    assert!(page.markdown.to_lowercase().contains("real-time"));
    assert!(!page.truncated);
    assert!(page.blocks.iter().all(|b| b.certainty <= 0.95));
}

#[test]
fn read_with_given_regions_skips_detection() {
    let mut pv = page_vision();
    // The text lines at the top of test2, given as one text region.
    let region = Region {
        bbox: BBox {
            x0: 103,
            y0: 114,
            x1: 739,
            y1: 249,
        },
        kind: RegionKind::Text,
        certainty: 1.0,
        note: None,
    };
    let page = pv
        .read(&public_png("test2"), std::slice::from_ref(&region))
        .unwrap();
    eprintln!("{}", page.markdown);
    assert_eq!(page.blocks.len(), 1);
    assert_eq!(page.blocks[0].bbox, region.bbox);
    assert!(page.markdown.to_lowercase().contains("real-time"));
    // Only the given region is read: none of the diagram labels below it.
    for word in ["search", "teach", "MCP", "App"] {
        assert!(!page.markdown.contains(word), "{word} in {}", page.markdown);
    }
}

/// test1 has only large handwriting: it is read at 1120 x 1504 (35 x 47 tiles), whether the
/// lines come from the `regions` call before or from the read itself.
#[test]
fn a_page_of_large_writing_is_read_smaller() {
    let mut pv = page_vision();
    let png = public_png("test1");
    let regions = pv.regions(&png).unwrap();
    let known = pv.read_page_with(&png, &regions).unwrap();
    assert_eq!(known.stats.image_tokens, 35 * 47);
    // Another page takes the place of the kept lines.
    pv.regions(&public_png("diag1")).unwrap();
    let found = pv.read_page_with(&png, &regions).unwrap();
    assert_eq!(found.stats.image_tokens, 35 * 47);
    assert_eq!(found.markdown, known.markdown);
}

/// The stop hook ends a call: from its 20th check on it asks to stop, which happens inside the
/// first call (before the encode, after it, then once per token).
#[test]
fn a_stop_hook_ends_a_call() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let mut pv = page_vision();
    let png = public_png("test1");
    let regions = pv.regions(&png).unwrap();
    let checks = AtomicUsize::new(0);
    let stop = pagevision::StopHook::new(move || {
        (checks.fetch_add(1, Ordering::Relaxed) + 1 >= 20)
            .then_some(pagevision::StopReason::Cancelled)
    });
    match pv.read_stoppable(&png, &regions.regions, &stop) {
        Err(pagevision::PageError::Stopped(pagevision::StopReason::Cancelled)) => {}
        other => panic!("{other:?}"),
    }
}
