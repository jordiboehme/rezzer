// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The whole engine on huge pages: the facts of the file, the segment tree, the typers, the
//! arbitration and the order, in work that is counted and pinned. Every run stands in exactly
//! one decision.

use std::collections::BTreeMap;

use layoutregions::file::{FilePage, learn};
use layoutregions::segment::drawn::grids;
use layoutregions::segment::segment_page_drawn;
use layoutregions::typers::{FileIndex, type_page};
use layoutregions::*;

fn run(text: &str, x: f32, y: f32, w: f32, size: f32, line: u32) -> TextRun {
    TextRun {
        text: text.to_string(),
        x,
        y,
        w,
        h: size,
        size,
        font: 1,
        font_kind: FontKind::Proportional,
        bold: false,
        italic: false,
        color: None,
        shift: Shift::Base,
        line,
        off_axis: false,
        gaps: Vec::new(),
    }
}

fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> RuleIn {
    RuleIn {
        x0,
        y0,
        x1,
        y1,
        thick: 0.5,
        dashed: false,
        rect: true,
    }
}

fn page(size: [f32; 2], texts: Vec<TextRun>, rules: Vec<RuleIn>) -> PageIn {
    PageIn {
        page: 1,
        size,
        turn: 0,
        texts,
        rules,
        boxes: Vec::new(),
        pictures: Vec::new(),
        codes: Vec::new(),
        given: Vec::new(),
        face: layoutregions::FaceIn::Unjudged,
    }
}

/// The page of `alternatives_and_depth_are_bounded` (tests/segment.rs): concentric boxes, 10
/// points apart, on a page large enough that the outermost is no frame; one run in the top
/// strip of each ring and the rest of `runs` in the innermost box, 224 to a line.
fn nested_page(boxes: usize, runs: usize) -> PageIn {
    let side = 10_000.0f32;
    let outer = 7_700.0f32;
    let lo = (side - outer) / 2.0;
    let mut rules = Vec::with_capacity(boxes);
    let mut texts = Vec::with_capacity(runs);
    for k in 0..boxes {
        let a = lo + 10.0 * k as f32;
        rules.push(rect(a, a, side - a, side - a));
        texts.push(run("Muster", a + 20.0, side - a - 8.0, 4.0, 4.0, k as u32));
    }
    let inner = lo + 10.0 * (boxes - 1) as f32;
    let cols = 224usize;
    for i in 0..runs - boxes {
        let (r, c) = (i / cols, i % cols);
        texts.push(run(
            "1.234,56",
            inner + 20.0 + 16.0 * c as f32,
            side - inner - 20.0 - 16.0 * r as f32,
            10.0,
            8.0,
            (boxes + r) as u32,
        ));
    }
    page([side, side], texts, rules)
}

/// What the engine made of a page: the kind and the primitives of each decision in the
/// engine's order, the issues of its segment tree, and the work steps it took (`None` in a
/// release build).
struct Read {
    decisions: Vec<(Kind, Vec<PrimId>)>,
    issues: Vec<Issue>,
    steps: Option<u64>,
}

/// The whole engine on `p`, as a reader runs it: the file's facts from the page, the segments
/// on the page's grids, every typer, one arbitration and the order of the regions.
fn engine(p: &PageIn, limits: &Limits) -> Read {
    let none = |_: &str| false;
    let before = work_steps();
    let file = [FilePage::of(p)];
    let facts = learn(&file, false, &none);
    let index = FileIndex::new(&facts);
    let (segs, drawn) = segment_page_drawn(p, &grids(&p.rules), limits, &|| false);
    let (segs, typed) = match drawn {
        Some(d) => type_page(p, &d, segs, &facts, &index, &none, limits),
        None => (segs, BTreeMap::new()),
    };
    let decided = arbitrate(&segs, &typed, &Margins::of(limits));
    let regions: Vec<Region> = decided
        .iter()
        .enumerate()
        .map(|(k, d)| {
            let prims = segs.all[d.seg.0 as usize].prims.clone();
            Region {
                id: RegionId(k as u32),
                kind: d.kind,
                bounds: layoutregions::segment::bounds_of(p, &prims).unwrap_or(Bounds {
                    x0: 0.0,
                    y0: 0.0,
                    x1: 0.0,
                    y1: 0.0,
                }),
                prims,
                page: p.page,
                certainty: Certainty::Rule,
                score: Score(0),
                signals: Vec::new(),
                alternatives: Vec::new(),
                parent: None,
                unsure: Vec::new(),
                host: 0,
            }
        })
        .collect();
    let placed = order(p, &regions);
    assert_eq!(placed.len(), regions.len(), "every region has its place");
    let steps = before.zip(work_steps()).map(|(b, a)| a - b);
    Read {
        decisions: regions.into_iter().map(|r| (r.kind, r.prims)).collect(),
        issues: segs.issues,
        steps,
    }
}

/// Every text run of `p` stands in exactly one decision of `read`.
fn assert_every_run_once(p: &PageIn, read: &Read) {
    let mut seen = vec![0u32; p.texts.len()];
    for (_, prims) in &read.decisions {
        for q in prims {
            if let PrimId::Text(t) = *q {
                seen[t as usize] += 1;
            }
        }
    }
    let off: Vec<usize> = (0..seen.len()).filter(|&t| seen[t] != 1).take(8).collect();
    assert!(off.is_empty(), "runs not in exactly one decision: {off:?}");
}

/// Work steps of the whole engine on the page of 50,000 runs in 200 nested boxes: measured,
/// with about ten in a hundred more allowed (see the test).
const ENGINE_BOUND: u64 = 69_000_000;

/// The page of 50,000 runs in 200 nested boxes through the whole engine,
/// not the segmentation alone. The depth bound leaves the boxes past it whole with a `Limit`
/// issue, every run stands in one decision, and the work of all steps together is pinned.
#[test]
fn engine_work_is_bounded() {
    let p = nested_page(200, 50_000);
    let started = std::time::Instant::now();
    let read = engine(&p, &Limits::default());
    let took = started.elapsed();
    assert_every_run_once(&p, &read);
    assert!(
        read.issues
            .iter()
            .any(|i| i.kind == IssueKind::Limit && i.what.contains("nest deeper")),
        "{:?}",
        read.issues
    );
    if let Some(steps) = read.steps {
        eprintln!(
            "engine work steps {steps} in {took:?}, {} decisions",
            read.decisions.len()
        );
        assert!(steps <= ENGINE_BOUND, "{steps} steps");
        // Half the runs in the same boxes: the work grows about with the runs.
        let half = engine(&nested_page(200, 25_000), &Limits::default());
        let half = half.steps.expect("a debug build counts");
        eprintln!("engine work steps {half} for half the runs");
        assert!(
            steps * 10 <= half * 23,
            "{half} steps for 25,000 runs, {steps} for 50,000"
        );
    }
}

/// The steps `captions_near` takes for the box `b` over `runs` (one run a line) with the text
/// sizes `sizes`, and the line of the table caption it finds.
fn caption_search(runs: &[TextRun], b: [f32; 4], sizes: &[f32]) -> (Option<u64>, Option<usize>) {
    use layoutregions::extract::table::caption::{ByY, captions_near};
    let lines = layoutregions::extract::table::run_ranges(runs);
    let by_y = ByY::new(runs, &lines);
    let before = layoutregions::work_steps();
    let (table, _) = captions_near(runs, &lines, &by_y, b, sizes, &|_| false);
    let steps = layoutregions::work_steps().zip(before).map(|(a, z)| a - z);
    (steps, table)
}

/// The caption search of a table looks at the lines in a band around its box as wide as four
/// times its text size, and that size is at most 36 points ([`MAX_CAPTION_SIZE`]): a size as
/// high as the page (one huge glyph, a broken size) once made every table look at every line
/// of the page. Over 400 lines a page-high size looks at no more lines than a size of 36
/// points does, those within 144 points of the box (the band of a table set at 36 points:
/// raising the constant widens it), and a caption 100 points over a table set at 36 points is
/// still found (lowering the constant to under 25 points loses it).
#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "work steps are counted in debug builds only"
)]
fn a_page_high_size_does_not_widen_the_caption_search() {
    use layoutregions::extract::table::caption::MAX_CAPTION_SIZE;
    let runs: Vec<TextRun> = (0..400u32)
        .map(|k| run("x", 50.0, 10.0 + 12.0 * k as f32, 5.0, 10.0, k))
        .collect();
    let b = [50.0, 2000.0, 300.0, 2036.0];
    let (huge, _) = caption_search(&runs, b, &[1.0e6]);
    let (largest, _) = caption_search(&runs, b, &[36.0]);
    let near = runs
        .iter()
        .filter(|r| r.y >= b[1] - 144.0 && r.y <= b[3] + 144.0)
        .count() as u64;
    if let (Some(huge), Some(largest)) = (huge, largest) {
        assert_eq!(huge, largest, "a page-high size is taken as the largest");
        assert!(
            huge <= 1 + near,
            "{huge} steps, {near} lines in the band of 36 points"
        );
    }
    // A table set at 36 points with its caption 100 points over it.
    let page = vec![
        run("Table 1 Quill rates", 50.0, 2136.0, 300.0, 36.0, 0),
        run("x", 50.0, 2010.0, 5.0, 36.0, 1),
    ];
    let (_, found) = caption_search(&page, b, &[36.0]);
    assert_eq!(
        found,
        Some(0),
        "the caption over a table at {MAX_CAPTION_SIZE} points"
    );
}

/// A page of `n` lines without rules, each a label, a number set close before a second label
/// (half a size or so apart, in one piece), and a count far right: the numbers end anywhere
/// from 112 to 113 and the second labels start anywhere from 118 to 119, in another order, so
/// no two gaps after the numbers share an end and every one matches all the others.
fn jittered_column_page(n: usize) -> PageIn {
    let mut texts = Vec::with_capacity(4 * n);
    let top = 60.0 + 14.0 * n as f32;
    for k in 0..n {
        let y = top - 14.0 * k as f32;
        let (j1, j2) = (k as f32 / n as f32, ((k * 7919) % n) as f32 / n as f32);
        let line = k as u32;
        texts.push(run("Plorn", 40.0, y, 30.0, 10.0, line));
        texts.push(run("17", 100.0 + j1, y, 12.0, 10.0, line));
        texts.push(run("Dorn kind", 118.0 + j2, y, 50.0, 10.0, line));
        texts.push(run("3", 300.0, y, 6.0, 10.0, line));
    }
    page([600.0, top + 60.0], texts, Vec::new())
}

/// The engine typer names it in the page's issues when the look for column bounds inside the
/// lines of a segment stops at its work bound (`GUTTER_WORK` steps a gap): a column jittered at
/// both ends meets every other gap in each look, and three hundred lines pass the bound. The
/// segment is read as no table of those lines, and every run stands once.
#[test]
fn the_engine_names_the_stop_of_the_look_for_gutters() {
    let p = jittered_column_page(300);
    let read = engine(&p, &Limits::default());
    assert_every_run_once(&p, &read);
    let said: Vec<&Issue> = read
        .issues
        .iter()
        .filter(|i| {
            i.what
                .contains(layoutregions::extract::table::GUTTERS_STOPPED)
        })
        .collect();
    assert!(
        said.iter().any(|i| i.kind == IssueKind::Limit),
        "{:?}",
        read.issues
    );
}
