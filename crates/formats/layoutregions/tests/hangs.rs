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
        let p = page(vec![run("Vell gorm zarn", 50.0, 400.0, size, 0)], Vec::new());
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
