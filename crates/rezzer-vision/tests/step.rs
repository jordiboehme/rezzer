// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The selection and the vision step with the fake engine and a manual clock.

use std::io::Cursor;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use image::{ImageFormat, Rgb, RgbImage};
use pagevision::model::QWEN35_4B;
use pagevision::prepare::CROP_MARGIN;
use pagevision::{BBox, Content, PageError, Region, RegionKind};
use rezzer_limits::CancelToken;
use rezzer_model::{Png, TargetKind, VisionSelection, VisionTarget};
use rezzer_vision::{
    FAKE_MODEL, FakeAnswer, FakeEngine, ProgressFn, Selected, StepOptions, TILE_OVERLAP_SHARE,
    TargetFailure, VisionClock, VisionProgress, paragraph, run_step, select, tiles, tiles_with,
};
use sha2::{Digest, Sha256};

/// A white PNG with a black box in the middle.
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

fn page() -> Png {
    render(1000, 1400)
}

fn target(
    id: &str,
    part: &str,
    page: u32,
    kind: TargetKind,
    bbox: Option<[u32; 4]>,
) -> VisionTarget {
    VisionTarget {
        id: id.to_string(),
        part: part.to_string(),
        page,
        kind,
        render: self::page(),
        bbox_px: bbox,
        needs_vision: true,
        skip: None,
        after: None,
        scope: None,
    }
}

fn picture(id: &str, page: u32) -> VisionTarget {
    target(
        id,
        id,
        page,
        TargetKind::Picture,
        Some([100, 200, 400, 600]),
    )
}

fn parts(targets: &[VisionTarget]) -> Vec<&str> {
    targets.iter().map(|t| t.part.as_str()).collect()
}

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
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

fn read_all(targets: Vec<VisionTarget>) -> Selected {
    Selected {
        read: targets,
        ..Selected::default()
    }
}

fn whole() -> BBox {
    BBox {
        x0: 0,
        y0: 0,
        x1: 1000,
        y1: 1000,
    }
}

#[test]
fn needs_selects_only_what_needs_vision() {
    let mut later = picture("page-2-pic-1", 2);
    later.needs_vision = true;
    let mut no = picture("page-1-pic-1", 1);
    no.needs_vision = false;
    let region = target(
        "page-1-region-1",
        "page-1-region-1",
        1,
        TargetKind::Region,
        Some([0, 0, 500, 500]),
    );
    let sel = select(vec![later, no, region], &VisionSelection::Needs);
    assert_eq!(parts(&sel.read), ["page-1-region-1", "page-2-pic-1"]);
    assert!(sel.skipped.is_empty());
    assert!(sel.unknown.is_empty());
}

#[test]
fn all_skips_decoration_with_its_reason() {
    let mut logo = picture("page-1-pic-2", 1);
    logo.skip = Some("logo".to_string());
    logo.needs_vision = false;
    let mut plain = picture("page-1-pic-1", 1);
    plain.needs_vision = false;
    let sel = select(vec![plain, logo], &VisionSelection::All);
    assert_eq!(parts(&sel.read), ["page-1-pic-1"]);
    assert_eq!(
        sel.skipped,
        [("page-1-pic-2".to_string(), "logo".to_string())]
    );
}

#[test]
fn an_unknown_id_is_named() {
    let sel = select(
        vec![picture("page-1-pic-1", 1)],
        &VisionSelection::Ids(vec!["page-99".to_string()]),
    );
    assert_eq!(sel.unknown, ["page-99"]);
    assert!(sel.read.is_empty());
}

/// Page 3 has a text layer: a table and a picture of the page (asset `page-3`), a picture of
/// its own and a region; a logo of the page is skipped, the page ID does not name it.
fn page_three() -> Vec<VisionTarget> {
    let mut table = target(
        "page-3",
        "page-3/table-1",
        3,
        TargetKind::Table,
        Some([0, 0, 900, 300]),
    );
    table.needs_vision = false;
    let mut logo = target(
        "page-3",
        "page-3/picture-2",
        3,
        TargetKind::Picture,
        Some([0, 0, 50, 50]),
    );
    logo.skip = Some("logo".to_string());
    logo.needs_vision = false;
    vec![
        table,
        target(
            "page-3",
            "page-3/picture-1",
            3,
            TargetKind::Picture,
            Some([0, 400, 500, 900]),
        ),
        logo,
        picture("page-3-pic-1", 3),
        target(
            "page-3-region-1",
            "page-3-region-1",
            3,
            TargetKind::Region,
            Some([0, 900, 900, 1300]),
        ),
        picture("page-4-pic-1", 4),
    ]
}

#[test]
fn an_id_named_twice_or_inside_its_page_is_read_once() {
    let ids = ["page-3", "page-3", "page-3-pic-1"]
        .map(String::from)
        .to_vec();
    let sel = select(page_three(), &VisionSelection::Ids(ids));
    assert_eq!(
        parts(&sel.read),
        [
            "page-3/table-1",
            "page-3/picture-1",
            "page-3-pic-1",
            "page-3-region-1"
        ]
    );
    assert_eq!(
        sel.skipped,
        [("page-3/picture-2".to_string(), "logo".to_string())]
    );
    assert!(sel.unknown.is_empty());
}

#[test]
fn an_id_that_names_a_skipped_target_reads_it() {
    let mut logo = picture("page-1-pic-2", 1);
    logo.skip = Some("logo".to_string());
    let sel = select(
        vec![logo.clone()],
        &VisionSelection::Ids(vec!["page-1-pic-2".to_string()]),
    );
    assert_eq!(parts(&sel.read), ["page-1-pic-2"]);
    // Through its page it stays skipped.
    let sel = select(
        vec![logo],
        &VisionSelection::Ids(vec!["page-1".to_string()]),
    );
    assert!(sel.read.is_empty());
    assert_eq!(sel.skipped.len(), 1);
}

#[test]
fn a_crop_target_sends_only_its_crop() {
    let mut engine = FakeEngine::new(vec![FakeAnswer::Blocks(vec![paragraph("x")])]);
    let calls = engine.calls();
    let report = run_step(
        read_all(vec![picture("page-1-pic-1", 1)]),
        &mut engine,
        &opts(),
        None,
        &quiet(),
    );
    assert_eq!(report.model, FAKE_MODEL);
    assert!(report.outcomes[0].result.is_ok());
    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    let m = CROP_MARGIN;
    assert_eq!(
        (calls[0].width, calls[0].height),
        (300 + 2 * m, 400 + 2 * m)
    );
    assert_eq!(calls[0].regions.len(), 1);
    assert_eq!(calls[0].regions[0].kind, RegionKind::Drawing);
    assert_eq!(calls[0].regions[0].bbox, whole());
}

#[test]
fn a_crop_at_the_edge_is_clipped_to_the_render() {
    let mut engine = FakeEngine::new(vec![FakeAnswer::Blocks(vec![paragraph("x")])]);
    let calls = engine.calls();
    let t = target(
        "page-1",
        "page-1/picture-1",
        1,
        TargetKind::Diagram,
        Some([0, 0, 1000, 100]),
    );
    run_step(read_all(vec![t]), &mut engine, &opts(), None, &quiet());
    let calls = calls.lock().unwrap();
    assert_eq!((calls[0].width, calls[0].height), (1000, 100 + CROP_MARGIN));
    assert_eq!(calls[0].regions[0].kind, RegionKind::Drawing);
}

#[test]
fn a_table_target_sends_a_text_region() {
    for kind in [TargetKind::Table, TargetKind::Region] {
        let mut engine = FakeEngine::new(vec![FakeAnswer::Blocks(vec![paragraph("x")])]);
        let calls = engine.calls();
        let t = target(
            "page-1",
            "page-1/table-1",
            1,
            kind,
            Some([50, 50, 950, 300]),
        );
        run_step(read_all(vec![t]), &mut engine, &opts(), None, &quiet());
        let calls = calls.lock().unwrap();
        assert_eq!(calls[0].regions.len(), 1);
        assert_eq!(calls[0].regions[0].kind, RegionKind::Text);
        assert_eq!(calls[0].regions[0].bbox, whole());
    }
}

#[test]
fn a_scan_page_runs_the_detectors_first() {
    let found = vec![
        Region {
            bbox: BBox {
                x0: 0,
                y0: 0,
                x1: 1000,
                y1: 400,
            },
            kind: RegionKind::Text,
            certainty: 1.0,
            note: None,
        },
        Region {
            bbox: BBox {
                x0: 0,
                y0: 500,
                x1: 1000,
                y1: 900,
            },
            kind: RegionKind::Drawing,
            certainty: 0.9,
            note: None,
        },
    ];
    let mut engine =
        FakeEngine::new(vec![FakeAnswer::Blocks(vec![paragraph("x")])]).with_regions(found.clone());
    let (calls, region_calls) = (engine.calls(), engine.region_calls());
    let t = target("page-1", "page-1", 1, TargetKind::ScanPage, None);
    let whole_render = sha(&t.render.0);
    run_step(read_all(vec![t]), &mut engine, &opts(), None, &quiet());
    assert_eq!(
        *region_calls.lock().unwrap(),
        std::slice::from_ref(&whole_render)
    );
    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].png_sha256, whole_render);
    assert_eq!((calls[0].width, calls[0].height), (1000, 1400));
    assert_eq!(calls[0].regions, found);
}

#[test]
fn a_long_picture_is_read_in_overlapping_tiles() {
    let rule = QWEN35_4B.image;
    let m = CROP_MARGIN;
    // A 400 x 9000 px box; the crop adds the margin on each side.
    let (cw, ch) = (400 + 2 * m, 9000 + 2 * m);
    let boxes = tiles(cw, ch, &rule);
    assert_eq!(boxes.len(), 2, "{boxes:?}");
    for pair in boxes.windows(2) {
        let len = pair[0][3] - pair[0][1];
        let overlap = pair[0][3] - pair[1][1];
        assert!(
            overlap as f32 >= TILE_OVERLAP_SHARE * len as f32,
            "{pair:?}"
        );
        assert_eq!((pair[0][0], pair[0][2]), (0, cw));
    }
    assert_eq!(boxes.last().unwrap()[3], ch);

    let mut engine = FakeEngine::new(vec![
        FakeAnswer::Blocks(vec![paragraph("a\nb")]),
        FakeAnswer::Blocks(vec![paragraph("b\nc")]),
    ]);
    let calls = engine.calls();
    let mut t = target(
        "page-1-pic-1",
        "page-1-pic-1",
        1,
        TargetKind::Picture,
        Some([100, 50, 500, 9050]),
    );
    t.render = render(600, 9100);
    let report = run_step(read_all(vec![t]), &mut engine, &opts(), None, &quiet());
    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    for (call, b) in calls.iter().zip(&boxes) {
        assert_eq!((call.width, call.height), (b[2] - b[0], b[3] - b[1]));
    }
    let read = report.outcomes[0].result.as_ref().unwrap();
    assert_eq!(read.markdown, "a\nb\nc");
    assert_eq!(read.blocks.len(), 1);
    assert_eq!(
        read.blocks[0].content,
        Content::Paragraph {
            text: "a\nb\nc".to_string()
        }
    );
    assert_eq!(read.blocks[0].markdown, "a\nb\nc");
    assert_eq!((read.width_px, read.height_px), (cw, ch));
}

#[test]
fn tile_constants_move_both_ways() {
    let rule = QWEN35_4B.image;
    let share = TILE_OVERLAP_SHARE;
    // 1408 x 1856 is 44 x 58 = 2552 tokens, the cap: one tile. One row more is two.
    assert_eq!(tiles(1408, 1856, &rule), [[0, 0, 1408, 1856]]);
    assert_eq!(tiles(1408, 1857, &rule).len(), 2);
    // A lower cap splits the box at the cap; a higher one keeps the box over it whole.
    assert_eq!(tiles_with(1408, 1856, &rule, 2551, share).len(), 2);
    assert_eq!(tiles_with(1408, 1857, &rule, 2596, share).len(), 1);
    // No overlap share gives tiles that only touch; a bigger one overlaps more.
    let touching = tiles_with(1408, 6000, &rule, 2552, 0.0);
    assert!(touching.len() >= 2);
    for pair in touching.windows(2) {
        assert_eq!(pair[0][3], pair[1][1], "{touching:?}");
    }
    let overlap = |boxes: &[[u32; 4]]| boxes[0][3] - boxes[1][1];
    let normal = tiles_with(1408, 6000, &rule, 2552, share);
    let more = tiles_with(1408, 6000, &rule, 2552, 2.0 * share);
    assert!(overlap(&more) > overlap(&normal), "{normal:?} {more:?}");
    assert!(overlap(&normal) > 0);
}

#[test]
fn the_watchdog_stops_one_call_and_the_job_goes_on() {
    let (clock, hand) = VisionClock::manual();
    let mut engine = FakeEngine::new(vec![
        FakeAnswer::StallTokens(1000),
        FakeAnswer::Blocks(vec![paragraph("ok")]),
    ])
    .on_check(move || hand.advance(Duration::from_secs(1)));
    let calls = engine.calls();
    let opts = StepOptions { clock, ..opts() };
    let report = run_step(
        read_all(vec![picture("page-1-pic-1", 1), picture("page-2-pic-1", 2)]),
        &mut engine,
        &opts,
        None,
        &quiet(),
    );
    assert_eq!(report.outcomes[0].result, Err(TargetFailure::Watchdog));
    assert!(report.outcomes[1].result.is_ok());
    assert_eq!(calls.lock().unwrap().len(), 2);
}

#[test]
fn a_call_under_the_timeout_ends_normally() {
    let (clock, hand) = VisionClock::manual();
    let mut engine = FakeEngine::new(vec![FakeAnswer::StallTokens(300)])
        .on_check(move || hand.advance(Duration::from_secs(1)));
    let opts = StepOptions { clock, ..opts() };
    let report = run_step(
        read_all(vec![picture("page-1-pic-1", 1)]),
        &mut engine,
        &opts,
        None,
        &quiet(),
    );
    assert!(report.outcomes[0].result.is_ok());
}

#[test]
fn cancel_stops_at_the_next_token_and_marks_the_rest() {
    let cancel = CancelToken::default();
    let flag = cancel.clone();
    let mut engine = FakeEngine::new(vec![
        FakeAnswer::Blocks(vec![paragraph("one")]),
        FakeAnswer::StallTokens(10),
        FakeAnswer::Blocks(vec![paragraph("three")]),
    ])
    .on_check(move || flag.cancel());
    let calls = engine.calls();
    let opts = StepOptions { cancel, ..opts() };
    let report = run_step(
        read_all(vec![
            picture("page-1-pic-1", 1),
            picture("page-2-pic-1", 2),
            picture("page-3-pic-1", 3),
        ]),
        &mut engine,
        &opts,
        None,
        &quiet(),
    );
    assert!(report.outcomes[0].result.is_ok());
    assert_eq!(report.outcomes[1].result, Err(TargetFailure::Cancelled));
    assert_eq!(report.outcomes[2].result, Err(TargetFailure::Cancelled));
    assert_eq!(calls.lock().unwrap().len(), 2);
}

#[test]
fn a_refused_size_is_named() {
    let mut engine = FakeEngine::new(vec![FakeAnswer::Error(PageError::UnknownImageSize {
        width: 7,
        height: 9,
    })]);
    let report = run_step(
        read_all(vec![picture("page-1-pic-1", 1)]),
        &mut engine,
        &opts(),
        None,
        &quiet(),
    );
    match &report.outcomes[0].result {
        Err(TargetFailure::RefusedSize(s)) => assert!(s.contains("7x9"), "{s}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn other_failures_are_model_or_empty() {
    let mut engine = FakeEngine::new(vec![
        FakeAnswer::Error(PageError::Engine("boom".to_string())),
        FakeAnswer::Empty,
        FakeAnswer::Blocks(vec![paragraph("  ")]),
        FakeAnswer::Error(PageError::Unreadable {
            reason: "no region gave a block: 1 empty, 0 failed".to_string(),
        }),
    ]);
    let targets = (1..=4)
        .map(|p| picture(&format!("page-{p}-pic-1"), p))
        .collect();
    let report = run_step(read_all(targets), &mut engine, &opts(), None, &quiet());
    let results: Vec<_> = report.outcomes.iter().map(|o| o.result.clone()).collect();
    match &results[0] {
        Err(TargetFailure::Model(s)) => assert!(s.contains("boom"), "{s}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(results[1], Err(TargetFailure::Empty));
    assert_eq!(results[2], Err(TargetFailure::Empty));
    assert_eq!(results[3], Err(TargetFailure::Empty));
}

#[test]
fn the_report_keeps_what_the_selection_left_out() {
    let mut engine = FakeEngine::new(vec![]);
    let selected = Selected {
        read: vec![],
        skipped: vec![("page-1-pic-2".to_string(), "logo".to_string())],
        unknown: vec!["page-99".to_string()],
        needed: vec![("page-1".to_string(), "page-1/picture-1".to_string())],
    };
    let report = run_step(selected, &mut engine, &opts(), None, &quiet());
    assert!(report.outcomes.is_empty());
    assert_eq!(report.skipped.len(), 1);
    assert_eq!(report.unknown, ["page-99"]);
    assert_eq!(report.needed.len(), 1);
}

#[test]
fn progress_goes_up_with_the_target_ids() {
    let seen: Arc<Mutex<Vec<VisionProgress>>> = Arc::default();
    let sink = seen.clone();
    let progress: ProgressFn = Arc::new(move |p| sink.lock().unwrap().push(p));
    let mut engine = FakeEngine::new(vec![
        FakeAnswer::Blocks(vec![paragraph("one")]),
        FakeAnswer::Blocks(vec![paragraph("two")]),
    ]);
    let scan = target("page-1", "page-1", 1, TargetKind::ScanPage, None);
    run_step(
        read_all(vec![scan, picture("page-2-pic-1", 2)]),
        &mut engine,
        &opts(),
        None,
        &progress,
    );
    let seen = seen.lock().unwrap();
    let messages: Vec<&str> = seen.iter().map(|p| p.message.as_str()).collect();
    assert_eq!(
        messages,
        [
            "vision 1 of 2: page-1",
            "vision 1 of 2: page-1 done",
            "vision 2 of 2: page-2-pic-1",
            "vision 2 of 2: page-2-pic-1 done",
        ]
    );
    assert!(seen.windows(2).all(|w| w[0].progress < w[1].progress));
    assert!(seen.iter().all(|p| p.total == 2));
    assert_eq!(seen.last().unwrap().progress, 2.0);
}

fn long_picture() -> VisionTarget {
    let mut t = target(
        "page-1-pic-1",
        "page-1-pic-1",
        1,
        TargetKind::Picture,
        Some([100, 50, 500, 9050]),
    );
    t.render = render(600, 9100);
    t
}

#[test]
fn an_empty_tile_adds_nothing_and_a_failed_tile_fails_the_target() {
    let mut engine = FakeEngine::new(vec![
        FakeAnswer::Empty,
        FakeAnswer::Blocks(vec![paragraph("b\nc")]),
    ]);
    let report = run_step(
        read_all(vec![long_picture()]),
        &mut engine,
        &opts(),
        None,
        &quiet(),
    );
    assert_eq!(report.outcomes[0].result.as_ref().unwrap().markdown, "b\nc");

    let mut engine = FakeEngine::new(vec![
        FakeAnswer::Blocks(vec![paragraph("a\nb")]),
        FakeAnswer::Error(PageError::Engine("boom".to_string())),
    ]);
    let report = run_step(
        read_all(vec![long_picture()]),
        &mut engine,
        &opts(),
        None,
        &quiet(),
    );
    assert!(matches!(
        report.outcomes[0].result,
        Err(TargetFailure::Model(_))
    ));

    let mut engine = FakeEngine::new(vec![FakeAnswer::Empty, FakeAnswer::Empty]);
    let report = run_step(
        read_all(vec![long_picture()]),
        &mut engine,
        &opts(),
        None,
        &quiet(),
    );
    assert_eq!(report.outcomes[0].result, Err(TargetFailure::Empty));
}

/// A scanned page 5 with a table box and a small picture of its own.
fn scanned_page() -> Vec<VisionTarget> {
    let mut table = target(
        "page-5",
        "page-5/table-1",
        5,
        TargetKind::Table,
        Some([0, 0, 900, 300]),
    );
    table.needs_vision = false;
    vec![
        target("page-5", "page-5", 5, TargetKind::ScanPage, None),
        table,
        picture("page-5-pic-1", 5),
        picture("page-6-pic-1", 6),
    ]
}

#[test]
fn a_scanned_page_is_read_whole_and_once() {
    let in_scan = |part: &str| (part.to_string(), rezzer_vision::IN_SCAN.to_string());
    let sel = select(
        scanned_page(),
        &VisionSelection::Ids(vec!["page-5".to_string()]),
    );
    assert_eq!(parts(&sel.read), ["page-5"]);
    assert_eq!(
        sel.skipped,
        [in_scan("page-5/table-1"), in_scan("page-5-pic-1")]
    );

    let sel = select(scanned_page(), &VisionSelection::Needs);
    assert_eq!(parts(&sel.read), ["page-5", "page-6-pic-1"]);
    assert_eq!(sel.skipped, [in_scan("page-5-pic-1")]);

    // An ID that names the picture still reads it; without its page the scan is not read.
    let ids = ["page-5", "page-5-pic-1"].map(String::from).to_vec();
    let sel = select(scanned_page(), &VisionSelection::Ids(ids));
    assert_eq!(parts(&sel.read), ["page-5", "page-5-pic-1"]);
    let sel = select(
        scanned_page(),
        &VisionSelection::Ids(vec!["page-5-pic-1".to_string()]),
    );
    assert_eq!(parts(&sel.read), ["page-5-pic-1"]);
}

#[test]
fn a_very_wide_picture_is_read_in_side_by_side_pieces_with_a_note() {
    let rule = QWEN35_4B.image;
    let (w, h) = (41_000, 100);
    let boxes = tiles(w, h, &rule);
    assert!(boxes.iter().any(|b| b[0] > 0), "{boxes:?}");
    // Every call answers its own text; the first piece ends with "y", the second starts with it.
    let first_of_second = boxes.iter().position(|b| b[0] > 0).unwrap();
    let mut answers: Vec<FakeAnswer> = (0..boxes.len())
        .map(|i| FakeAnswer::Blocks(vec![paragraph(&format!("p{i}"))]))
        .collect();
    answers[first_of_second - 1] = FakeAnswer::Blocks(vec![paragraph("x\ny")]);
    answers[first_of_second] = FakeAnswer::Blocks(vec![paragraph("y\nz")]);
    let mut engine = FakeEngine::new(answers);
    let mut t = target("page-1-pic-1", "page-1-pic-1", 1, TargetKind::Picture, None);
    t.render = render(w, h);
    let report = run_step(read_all(vec![t]), &mut engine, &opts(), None, &quiet());
    let outcome = &report.outcomes[0];
    let read = outcome.result.as_ref().unwrap();
    let md: Vec<&str> = read.blocks.iter().map(|b| b.markdown.as_str()).collect();
    assert!(md.contains(&"x\ny") && md.contains(&"y\nz"), "{md:?}");
    // Each band answers its own text, so the seams inside a piece do not join either.
    assert_eq!(outcome.notes.len(), 2, "{:?}", outcome.notes);
    assert!(
        outcome.notes[0].contains("side-by-side"),
        "{:?}",
        outcome.notes
    );
    assert_eq!(outcome.notes[1], rezzer_vision::SEAM_UNSURE);
}

#[test]
fn a_tall_picture_has_no_note() {
    let mut engine = FakeEngine::new(vec![
        FakeAnswer::Blocks(vec![paragraph("a\nb")]),
        FakeAnswer::Blocks(vec![paragraph("b\nc")]),
    ]);
    let report = run_step(
        read_all(vec![long_picture()]),
        &mut engine,
        &opts(),
        None,
        &quiet(),
    );
    assert!(report.outcomes[0].notes.is_empty());
}

/// A part ID as `vision_failed` prints it (`page-5/table-1`) names that part directly: it is
/// read on its own, even inside a scanned page, and it is no unknown ID.
#[test]
fn a_part_id_names_its_part() {
    let sel = select(
        scanned_page(),
        &VisionSelection::Ids(vec!["page-5/table-1".to_string()]),
    );
    assert_eq!(parts(&sel.read), ["page-5/table-1"]);
    assert!(sel.unknown.is_empty(), "{:?}", sel.unknown);

    // A part ID of a page that has no such part is unknown.
    let sel = select(
        scanned_page(),
        &VisionSelection::Ids(vec!["page-5/table-9".to_string()]),
    );
    assert!(sel.read.is_empty());
    assert_eq!(sel.unknown, ["page-5/table-9"]);
}

/// When the text at a seam does not match, both copies stay (no value is lost), and a note
/// says that lines near a seam may appear twice. A seam that joins gets no note.
#[test]
fn a_seam_that_does_not_join_gets_a_note() {
    let mut engine = FakeEngine::new(vec![
        FakeAnswer::Blocks(vec![paragraph("a\nb")]),
        FakeAnswer::Blocks(vec![paragraph("b.\nc")]),
    ]);
    let report = run_step(
        read_all(vec![long_picture()]),
        &mut engine,
        &opts(),
        None,
        &quiet(),
    );
    let outcome = &report.outcomes[0];
    let read = outcome.result.as_ref().unwrap();
    let md: Vec<&str> = read.blocks.iter().map(|b| b.markdown.as_str()).collect();
    assert_eq!(md, ["a\nb", "b.\nc"]);
    assert_eq!(outcome.notes.len(), 1, "{:?}", outcome.notes);
    assert!(
        outcome.notes[0].contains("may appear twice"),
        "{:?}",
        outcome.notes
    );
}

/// The selection keeps every target of the file that needs vision, read or not, so the merge
/// can tell when one part alone was read.
#[test]
fn the_selection_keeps_every_part_that_needs_vision() {
    let sel = select(
        scanned_page(),
        &VisionSelection::Ids(vec!["page-6-pic-1".to_string()]),
    );
    assert_eq!(parts(&sel.read), ["page-6-pic-1"]);
    let needed: Vec<&str> = sel.needed.iter().map(|(_, p)| p.as_str()).collect();
    assert_eq!(needed, ["page-5", "page-5-pic-1", "page-6-pic-1"]);
}
