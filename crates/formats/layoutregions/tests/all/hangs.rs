// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Reads that ran without end on a size or a place that is no number: each loop over a sorted
//! list must take at least one item a turn. Each read runs on a thread, so a read that does not
//! end fails its test after a minute instead of holding the run.

use std::time::Duration;

use layoutregions::file::{FilePage, learn};
use layoutregions::segment::drawn::grids;
use layoutregions::segment::segment_page_drawn;
use layoutregions::*;

fn run(text: &str, x: f32, y: f32, size: f32, line: u32) -> TextRun {
    TextRun {
        text: text.to_string(),
        x,
        y,
        w: 40.0,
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

fn rule(x0: f32, y0: f32, x1: f32, y1: f32, rect: bool) -> RuleIn {
    RuleIn {
        x0,
        y0,
        x1,
        y1,
        thick: 0.5,
        dashed: false,
        rect,
    }
}

fn page(texts: Vec<TextRun>, rules: Vec<RuleIn>) -> PageIn {
    PageIn {
        page: 1,
        size: [600.0, 800.0],
        turn: 0,
        texts,
        rules,
        boxes: Vec::new(),
        pictures: Vec::new(),
        codes: Vec::new(),
        given: Vec::new(),
        face: FaceIn::Unjudged,
    }
}

/// Runs `f` on a thread; fails when it does not end within a minute.
fn ends<T: Send + 'static>(what: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(Duration::from_secs(60))
        .unwrap_or_else(|_| panic!("{what}: the read did not end"))
}

/// A running line (a line in the top band of the page) whose size is no number, negative, or
/// whose place is not finite: the grouping of its heights took no line a turn.
#[test]
fn a_running_line_of_no_size_ends_the_learn() {
    let cases = [
        ("size NaN", 790.0, f32::NAN),
        ("size negative", 790.0, -10.0),
        ("place infinite", f32::INFINITY, 10.0),
        ("place minus infinite", f32::NEG_INFINITY, 10.0),
    ];
    for (what, y, size) in cases {
        ends(what, move || {
            let p = page(
                vec![
                    run("Plimzeile", 50.0, y, size, 0),
                    run("Vell gorm zarn", 50.0, 400.0, 10.0, 1),
                ],
                Vec::new(),
            );
            let none = |_: &str| false;
            learn(&[FilePage::of(&p)], false, &none);
        });
    }
}

/// Flat rules at a height that is no number, and a box with an edge that is not finite: the
/// search for the joints of the rules took no rule a turn.
#[test]
fn a_rule_at_no_height_ends_the_segments() {
    let cases = [
        (
            "flat rules at NaN",
            vec![
                rule(50.0, f32::NAN, 300.0, f32::NAN, false),
                rule(300.0, f32::NAN, 550.0, f32::NAN, false),
            ],
        ),
        (
            "box with an infinite edge",
            vec![
                rule(50.0, 100.0, 300.0, f32::INFINITY, true),
                rule(300.0, 100.0, 550.0, 200.0, true),
            ],
        ),
        (
            "box with a NaN edge",
            vec![
                rule(f32::NAN, 100.0, 300.0, 200.0, true),
                rule(300.0, f32::NAN, 550.0, 200.0, true),
            ],
        ),
    ];
    for (what, rules) in cases {
        ends(what, move || {
            let p = page(vec![run("Vell gorm zarn", 60.0, 150.0, 10.0, 0)], rules);
            segment_page_drawn(&p, &grids(&p.rules), &Limits::default(), &|| false);
        });
    }
}

/// A run of a negative or infinite size: its half point is the least `i32`, which the choice of
/// the body size negated and overflowed (a panic in a build with overflow checks).
#[test]
fn a_run_of_negative_size_does_not_overflow_the_body_size() {
    for size in [-10.0, f32::NEG_INFINITY, -3.0e38] {
        let p = page(
            vec![run("Vell gorm zarn", 50.0, 400.0, size, 0)],
            Vec::new(),
        );
        let none = |_: &str| false;
        learn(&[FilePage::of(&p)], false, &none);
    }
}

/// The whole engine on `p`, as a reader runs it: the facts, the grids, the segments, the
/// typers and one arbitration. Returns the segments' issues.
fn read_page(p: &PageIn) -> Vec<Issue> {
    use layoutregions::typers::{FileIndex, type_page};
    let none = |_: &str| false;
    let facts = learn(&[FilePage::of(p)], false, &none);
    let index = FileIndex::new(&facts);
    let limits = Limits::default();
    let (segs, drawn) = segment_page_drawn(p, &grids(&p.rules), &limits, &|| false);
    let (segs, typed) = match drawn {
        Some(d) => type_page(p, &d, segs, &facts, &index, &none, &limits),
        None => (segs, std::collections::BTreeMap::new()),
    };
    arbitrate(&segs, &typed, &Margins::of(&limits));
    segs.issues
}

/// A code box with its edges the wrong way round (its top under its bottom): the search for
/// the lines under and over it ended before it began and its count overflowed (a panic in a
/// build with overflow checks).
#[test]
fn a_code_box_upside_down_reads() {
    let mut p = page(
        vec![
            run("Vell gorm zarn", 50.0, 400.0, 10.0, 0),
            run("12345678", 50.0, 380.0, 10.0, 1),
        ],
        Vec::new(),
    );
    p.codes.push(CodeIn {
        bounds: Bounds {
            x0: 40.0,
            y0: 600.0,
            x1: 200.0,
            y1: 100.0,
        },
    });
    read_page(&p);
}

/// Runs, rules and boxes with numbers that are not finite, a run of size 0 and a run of a
/// subnormal size: the engine leaves them out and its segments say so in one `Damaged` issue
/// with their count.
#[test]
fn unusable_pieces_are_left_out_with_one_damaged_issue() {
    let mut p = page(
        vec![
            run("Vell gorm zarn", 50.0, 400.0, 10.0, 0),
            run("Wexdorn", f32::NAN, 380.0, 10.0, 1),
            run("Wexdorn", 50.0, 360.0, 0.0, 2),
            run("Wexdorn", 50.0, 340.0, f32::INFINITY, 3),
            run("Wexdorn", 50.0, 320.0, f32::from_bits(5), 4),
        ],
        vec![
            rule(50.0, 300.0, 300.0, 300.0, false),
            rule(50.0, f32::NAN, 300.0, 280.0, false),
        ],
    );
    p.boxes.push(BoxIn {
        bounds: Bounds {
            x0: 0.0,
            y0: f32::NEG_INFINITY,
            x1: 10.0,
            y1: 10.0,
        },
        filled: true,
        stroked: false,
        widget: false,
    });
    assert_eq!(
        p.unusable(),
        vec![
            PrimId::Text(1),
            PrimId::Text(2),
            PrimId::Text(3),
            PrimId::Text(4),
            PrimId::Rule(1),
            PrimId::Box(0)
        ]
    );
    let issues = read_page(&p);
    let damaged: Vec<&Issue> = issues
        .iter()
        .filter(|i| i.kind == IssueKind::Damaged)
        .collect();
    assert_eq!(damaged.len(), 1, "{issues:?}");
    assert!(
        damaged[0].what.starts_with("6 pieces"),
        "{}",
        damaged[0].what
    );
    // A clean page has no such issue.
    let clean = page(
        vec![run("Vell gorm zarn", 50.0, 400.0, 10.0, 0)],
        Vec::new(),
    );
    assert!(
        read_page(&clean)
            .iter()
            .all(|i| i.kind != IssueKind::Damaged)
    );
}

/// The issue says "1 piece ... has" for one piece and "n pieces ... have" for more.
#[test]
fn the_damaged_issue_counts_in_singular_and_plural() {
    let said = |n: usize| {
        let mut runs = vec![run("Vell gorm zarn", 50.0, 400.0, 10.0, 0)];
        for k in 0..n {
            runs.push(run(
                "Wexdorn",
                f32::NAN,
                380.0 - 20.0 * k as f32,
                10.0,
                1 + k as u32,
            ));
        }
        let issues = read_page(&page(runs, Vec::new()));
        let damaged: Vec<&Issue> = issues
            .iter()
            .filter(|i| i.kind == IssueKind::Damaged)
            .collect();
        assert_eq!(damaged.len(), 1, "{issues:?}");
        damaged[0].what.clone()
    };
    assert!(
        said(1).starts_with("1 piece of the page has "),
        "{}",
        said(1)
    );
    assert!(said(1).ends_with("leaves it out"), "{}", said(1));
    assert!(
        said(2).starts_with("2 pieces of the page have "),
        "{}",
        said(2)
    );
    assert!(said(2).ends_with("leaves them out"), "{}", said(2));
}

/// A host's candidate that holds a run the engine cannot read is refused: the run is named as
/// damage by the segments, so no region may hold it too (that would read it twice).
#[test]
fn a_host_offer_with_an_unusable_run_is_refused() {
    let p = page(
        vec![
            run("Vell gorm zarn", 50.0, 400.0, 10.0, 0),
            run("Wexdorn", 50.0, 380.0, f32::NAN, 1),
        ],
        Vec::new(),
    );
    let mut arb = InOrder::new(&p, &Limits::default());
    assert!(arb.is_taken(PrimId::Text(1)));
    assert!(!arb.is_taken(PrimId::Text(0)));
    let c = |prims: Vec<PrimId>| Candidate {
        kind: Kind::Paragraph,
        prims,
        bounds: Bounds {
            x0: 50.0,
            y0: 380.0,
            x1: 90.0,
            y1: 410.0,
        },
        score: Score(500),
        signals: Vec::new(),
        host: 0,
    };
    assert_eq!(
        arb.offer(c(vec![PrimId::Text(0), PrimId::Text(1)])),
        Offer::Unusable
    );
    assert_eq!(
        arb.offer(c(vec![PrimId::Text(0)])),
        Offer::Accepted(RegionId(0))
    );
    let read = arb.finish();
    assert_eq!(read.regions.len(), 1);
}

/// A run the engine cannot read sets no edge of the spatial grid and stands in no line range:
/// the grid and the lines are those of the page without it.
#[test]
fn an_unusable_run_sets_no_grid_and_no_line() {
    use layoutregions::extract::spatial::page_grid;
    use layoutregions::extract::table::run_ranges;
    let good = vec![
        run("Vell gorm zarn", 50.0, 400.0, 10.0, 0),
        run("plim", 100.0, 400.0, 10.0, 0),
    ];
    let mut bad = good.clone();
    bad.insert(1, run("Wexdorn", f32::NEG_INFINITY, 400.0, 10.0, 0));
    let want = page_grid(&page(good.clone(), Vec::new())).expect("a grid");
    let got = page_grid(&page(bad.clone(), Vec::new())).expect("a grid");
    assert_eq!((got.left, got.unit), (want.left, want.unit));
    let ranges: Vec<(usize, usize)> = run_ranges(&bad).iter().map(|r| (r.start, r.end)).collect();
    assert_eq!(ranges, vec![(0, 1), (2, 3)]);
}

/// A page with lines in a monospaced face and a run of a negative or infinite size: the face
/// judgement chose the body size by a negated tenth of a point, which a size of the least
/// `i64` overflowed (a panic in a build with overflow checks). Found by the page fuzz target.
#[test]
fn a_run_of_negative_size_does_not_overflow_the_face_judgement() {
    for size in [-10.0, f32::NEG_INFINITY, -3.0e38] {
        let mut texts = vec![run("Vell gorm zarn", 50.0, 500.0, size, 0)];
        for (k, line) in ["let plim = 1;", "let gorm = 2;", "zarn(plim);"]
            .into_iter()
            .enumerate()
        {
            let mut r = run(line, 50.0, 400.0 - 12.0 * k as f32, 10.0, 1 + k as u32);
            r.font = 2;
            r.font_kind = FontKind::Monospace;
            texts.push(r);
        }
        let p = page(texts, Vec::new());
        segment_page_drawn(&p, &grids(&p.rules), &Limits::default(), &|| false);
    }
}
