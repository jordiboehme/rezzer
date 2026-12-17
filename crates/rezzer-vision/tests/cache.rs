// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The vision cache: a model reading is stored by its exact input and found again.

use std::io::Cursor;
use std::sync::Arc;
use std::time::Duration;

use image::{ImageFormat, Rgb, RgbImage};
use pagevision::{BBox, PageError, Region, RegionKind, StopReason};
use rezzer_limits::CancelToken;
use rezzer_model::{Png, TargetKind, VisionTarget};
use rezzer_vision::{
    FakeAnswer, FakeEngine, ProgressFn, Selected, StepOptions, StepReport, TargetFailure,
    VisionCache, VisionClock, paragraph, run_step,
};

fn render(width: u32, height: u32) -> Png {
    let mut img = RgbImage::from_pixel(width, height, Rgb([255, 255, 255]));
    for y in height / 3..height / 2 {
        for x in width / 3..width / 2 {
            img.put_pixel(x, y, Rgb([0, 0, 0]));
        }
    }
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .unwrap();
    Png(out.into())
}

fn picture(id: &str) -> VisionTarget {
    VisionTarget {
        id: id.to_string(),
        part: id.to_string(),
        page: 1,
        kind: TargetKind::Picture,
        render: render(1000, 1400),
        bbox_px: Some([100, 200, 400, 600]),
        needs_vision: true,
        skip: None,
        after: None,
        scope: None,
    }
}

fn long_picture(id: &str) -> VisionTarget {
    VisionTarget {
        render: render(600, 9100),
        bbox_px: Some([100, 50, 500, 9050]),
        ..picture(id)
    }
}

fn opts() -> StepOptions {
    StepOptions {
        call_timeout: Duration::from_secs(300),
        clock: VisionClock::manual().0,
        cancel: CancelToken::default(),
    }
}

fn quiet() -> ProgressFn {
    Arc::new(|_| {})
}

fn step(t: VisionTarget, engine: &mut FakeEngine, cache: Option<&VisionCache>) -> StepReport {
    let selected = Selected {
        read: vec![t],
        ..Selected::default()
    };
    run_step(selected, engine, &opts(), cache, &quiet())
}

fn ok(text: &str) -> FakeAnswer {
    FakeAnswer::Blocks(vec![paragraph(text)])
}

fn entries(cache: &VisionCache) -> usize {
    std::fs::read_dir(cache.dir())
        .map(|d| d.count())
        .unwrap_or(0)
}

#[test]
fn a_second_run_does_not_call_the_model() {
    let dir = tempfile::tempdir().unwrap();
    let cache = VisionCache::new(dir.path().join("vision"));
    let mut engine = FakeEngine::new(vec![ok("seen")]);
    let calls = engine.calls();
    let first = step(picture("page-1-pic-1"), &mut engine, Some(&cache));
    let second = step(picture("page-1-pic-1"), &mut engine, Some(&cache));
    assert_eq!(calls.lock().unwrap().len(), 1);
    assert_eq!(first.outcomes[0].result.as_ref().unwrap().markdown, "seen");
    assert_eq!(first.outcomes, second.outcomes);
}

#[test]
fn without_a_cache_each_run_calls_the_model() {
    let mut engine = FakeEngine::new(vec![ok("one"), ok("two")]);
    let calls = engine.calls();
    step(picture("page-1-pic-1"), &mut engine, None);
    step(picture("page-1-pic-1"), &mut engine, None);
    assert_eq!(calls.lock().unwrap().len(), 2);
}

#[test]
fn the_same_picture_in_another_file_hits() {
    let dir = tempfile::tempdir().unwrap();
    let cache = VisionCache::new(dir.path().join("vision"));
    let mut engine = FakeEngine::new(vec![ok("logo text")]);
    let calls = engine.calls();
    step(picture("page-1-pic-1"), &mut engine, Some(&cache));
    // Another document, another id and page: the crop bytes are the same.
    let mut other = picture("page-7-pic-3");
    other.page = 7;
    let report = step(other, &mut engine, Some(&cache));
    assert_eq!(calls.lock().unwrap().len(), 1);
    assert_eq!(
        report.outcomes[0].result.as_ref().unwrap().markdown,
        "logo text"
    );
    // Other pixels are another input.
    let mut changed = picture("page-1-pic-1");
    changed.bbox_px = Some([100, 200, 401, 600]);
    let mut engine = FakeEngine::new(vec![ok("other")]);
    let calls = engine.calls();
    step(changed, &mut engine, Some(&cache));
    assert_eq!(calls.lock().unwrap().len(), 1);
}

#[test]
fn a_new_fingerprint_misses() {
    let dir = tempfile::tempdir().unwrap();
    let cache = VisionCache::new(dir.path().join("vision"));
    let mut engine = FakeEngine::new(vec![ok("old prompt"), ok("new prompt")]);
    let calls = engine.calls();
    step(picture("page-1-pic-1"), &mut engine, Some(&cache));
    // The same engine with the same fingerprint hits.
    step(picture("page-1-pic-1"), &mut engine, Some(&cache));
    assert_eq!(calls.lock().unwrap().len(), 1);
    let mut fingerprint = pagevision::fingerprint();
    fingerprint.prompt_sha256 = format!("{}x", fingerprint.prompt_sha256);
    let mut changed = engine.with_fingerprint(fingerprint);
    let report = step(picture("page-1-pic-1"), &mut changed, Some(&cache));
    assert_eq!(calls.lock().unwrap().len(), 2);
    assert_eq!(
        report.outcomes[0].result.as_ref().unwrap().markdown,
        "new prompt"
    );
}

#[test]
fn the_regions_are_part_of_the_key() {
    let fingerprint = pagevision::fingerprint();
    let region = |kind| Region {
        bbox: BBox {
            x0: 0,
            y0: 0,
            x1: 1000,
            y1: 1000,
        },
        kind,
        certainty: 1.0,
        note: None,
    };
    let text = VisionCache::key(b"png", &[region(RegionKind::Text)], &fingerprint);
    let drawing = VisionCache::key(b"png", &[region(RegionKind::Drawing)], &fingerprint);
    let none = VisionCache::key(b"png", &[], &fingerprint);
    assert_ne!(text, drawing);
    assert_ne!(text, none);
    assert_ne!(
        text,
        VisionCache::key(b"pnh", &[region(RegionKind::Text)], &fingerprint)
    );
    assert_eq!(
        text,
        VisionCache::key(b"png", &[region(RegionKind::Text)], &fingerprint)
    );
    assert_eq!(text.len(), 64);
    assert!(
        text.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    );
}

#[test]
fn failures_are_not_cached() {
    let dir = tempfile::tempdir().unwrap();
    let cache = VisionCache::new(dir.path().join("vision"));
    let mut engine = FakeEngine::new(vec![
        FakeAnswer::Error(PageError::Stopped(StopReason::Deadline)),
        FakeAnswer::Error(PageError::Engine("boom".to_string())),
        FakeAnswer::Empty,
        ok("fine"),
    ]);
    let calls = engine.calls();
    let first = step(picture("page-1-pic-1"), &mut engine, Some(&cache));
    assert_eq!(first.outcomes[0].result, Err(TargetFailure::Watchdog));
    let second = step(picture("page-1-pic-1"), &mut engine, Some(&cache));
    assert!(matches!(
        second.outcomes[0].result,
        Err(TargetFailure::Model(_))
    ));
    let third = step(picture("page-1-pic-1"), &mut engine, Some(&cache));
    assert_eq!(third.outcomes[0].result, Err(TargetFailure::Empty));
    assert_eq!(entries(&cache), 0);
    let fourth = step(picture("page-1-pic-1"), &mut engine, Some(&cache));
    assert!(fourth.outcomes[0].result.is_ok());
    assert_eq!(calls.lock().unwrap().len(), 4);
    assert_eq!(entries(&cache), 1);
}

#[test]
fn a_cancelled_run_stores_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let cache = VisionCache::new(dir.path().join("vision"));
    let cancel = CancelToken::default();
    cancel.cancel();
    let opts = StepOptions { cancel, ..opts() };
    let mut engine = FakeEngine::new(vec![ok("x")]);
    let selected = Selected {
        read: vec![picture("page-1-pic-1")],
        ..Selected::default()
    };
    let report = run_step(selected, &mut engine, &opts, Some(&cache), &quiet());
    assert_eq!(report.outcomes[0].result, Err(TargetFailure::Cancelled));
    assert_eq!(entries(&cache), 0);
}

#[test]
fn each_tile_is_cached_on_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let cache = VisionCache::new(dir.path().join("vision"));
    // The first tile reads, the second runs into the watchdog: the target fails, the first
    // tile is kept.
    let mut engine = FakeEngine::new(vec![
        ok("a\nb"),
        FakeAnswer::Error(PageError::Stopped(StopReason::Deadline)),
        ok("b\nc"),
    ]);
    let calls = engine.calls();
    let first = step(long_picture("page-1-pic-1"), &mut engine, Some(&cache));
    assert_eq!(first.outcomes[0].result, Err(TargetFailure::Watchdog));
    assert_eq!(entries(&cache), 1);
    // The retry calls the model for the second tile only.
    let second = step(long_picture("page-1-pic-1"), &mut engine, Some(&cache));
    assert_eq!(calls.lock().unwrap().len(), 3);
    assert_eq!(
        second.outcomes[0].result.as_ref().unwrap().markdown,
        "a\nb\nc"
    );
    assert_eq!(entries(&cache), 2);
    // Now both are kept: a third run makes no call and reads the same.
    let third = step(long_picture("page-1-pic-1"), &mut engine, Some(&cache));
    assert_eq!(calls.lock().unwrap().len(), 3);
    assert_eq!(second.outcomes, third.outcomes);
}

#[test]
fn a_scan_page_is_cached_by_its_regions() {
    let dir = tempfile::tempdir().unwrap();
    let cache = VisionCache::new(dir.path().join("vision"));
    let page = VisionTarget {
        kind: TargetKind::ScanPage,
        bbox_px: None,
        ..picture("page-1")
    };
    let mut engine = FakeEngine::new(vec![ok("page text")]);
    let calls = engine.calls();
    let first = step(page.clone(), &mut engine, Some(&cache));
    let second = step(page, &mut engine, Some(&cache));
    assert_eq!(calls.lock().unwrap().len(), 1);
    assert_eq!(first.outcomes, second.outcomes);
}

#[test]
fn an_entry_that_does_not_parse_is_ignored_and_rewritten() {
    let dir = tempfile::tempdir().unwrap();
    let cache = VisionCache::new(dir.path().join("vision"));
    let mut engine = FakeEngine::new(vec![ok("one"), ok("two")]);
    let calls = engine.calls();
    step(picture("page-1-pic-1"), &mut engine, Some(&cache));
    let entry = std::fs::read_dir(cache.dir())
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::write(&entry, b"{ not json").unwrap();
    let report = step(picture("page-1-pic-1"), &mut engine, Some(&cache));
    assert_eq!(calls.lock().unwrap().len(), 2);
    assert_eq!(report.outcomes[0].result.as_ref().unwrap().markdown, "two");
    // The entry is whole again.
    let third = step(picture("page-1-pic-1"), &mut engine, Some(&cache));
    assert_eq!(calls.lock().unwrap().len(), 2);
    assert_eq!(third.outcomes[0].result.as_ref().unwrap().markdown, "two");
}

#[test]
fn a_hit_refreshes_the_file_time_for_eviction() {
    let dir = tempfile::tempdir().unwrap();
    let cache = VisionCache::new(dir.path().join("vision"));
    let mut engine = FakeEngine::new(vec![ok("one")]);
    step(picture("page-1-pic-1"), &mut engine, Some(&cache));
    let entry = std::fs::read_dir(cache.dir())
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let old = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
    std::fs::File::options()
        .write(true)
        .open(&entry)
        .unwrap()
        .set_modified(old)
        .unwrap();
    step(picture("page-1-pic-1"), &mut engine, Some(&cache));
    let modified = std::fs::metadata(&entry).unwrap().modified().unwrap();
    assert!(modified > old + Duration::from_secs(1_000_000));
}
