// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a vision run put into the document, as Markdown: the markers on pictures, the model's
//! readings and marks, the frontmatter keys and the counts.

use rezzer_model::{
    Anchor, Asset, Block, Cell, CellDiff, Completeness, Confidence, Detection, Document, FormatId,
    Inline, ModelMark, SectionKind, SourceInfo, VISION_NOTE_ROLE, VisionFacts,
};
use rezzer_render::{RenderOptions, render};

const MODEL: &str = "test-model";
const STATUS: &str =
    ":status[Read by model]{blue} Read by a local model (test-model), certainty 0.82.";

fn doc() -> Document {
    Document::new(SourceInfo {
        path: None,
        name: "scan.pdf".into(),
        sha256: "abc".into(),
        size: 1,
        format: FormatId::Pdf,
        detection: Detection {
            confidence: Confidence::Certain,
            evidence: String::new(),
        },
        modified: None,
        created: None,
        downloaded_from: None,
        file_tags: Vec::new(),
        encoding: None,
        reader: None,
    })
}

fn opts() -> RenderOptions {
    RenderOptions {
        generated_at: "2026-12-04T12:00:00Z".into(),
        rezzer_version: "0.1.0".into(),
        ..RenderOptions::default()
    }
}

fn asset(id: &str, needs_vision: bool, note: Option<&str>) -> Asset {
    Asset {
        id: id.into(),
        path: Some(format!("a/{id}.png")),
        sha256: String::new(),
        mime: "image/png".into(),
        caption: None,
        alt: None,
        needs_vision,
        codes: Vec::new(),
        code_unread: false,
        shows: None,
        vision_note: note.map(str::to_string),
        ..Asset::default()
    }
}

fn media(id: &str) -> Block {
    Block::Media {
        asset: id.into(),
        alt: None,
        anchor: None,
        place: None,
    }
}

fn text(s: &str) -> Vec<Inline> {
    vec![Inline::plain(s)]
}

fn para(s: &str, anchor: Option<&str>) -> Block {
    Block::Paragraph {
        inlines: text(s),
        role: None,
        anchor: anchor.map(|a| Anchor(a.into())),
    }
}

fn facts(read: &[&str], marks: &[&str]) -> VisionFacts {
    VisionFacts {
        model: MODEL.into(),
        read: read.iter().map(|s| s.to_string()).collect(),
        failed: Vec::new(),
        marks: marks
            .iter()
            .map(|a| ModelMark {
                anchor: Anchor(a.to_string()),
                certainty: 0.82,
            })
            .collect(),
        skipped: Vec::new(),
    }
}

fn page(blocks: Vec<Block>) -> Block {
    Block::Section {
        kind: SectionKind::Page,
        title: None,
        anchor: Some(Anchor("p1".into())),
        blocks,
    }
}

/// Lines of the Markdown with `needle`.
fn lines_with<'a>(md: &'a str, needle: &str) -> Vec<&'a str> {
    md.lines().filter(|l| l.contains(needle)).collect()
}

/// A picture that needs vision, two read by the model and one that needs none.
fn three_states() -> Document {
    let mut d = doc();
    d.assets = vec![
        asset("page-1-pic-1", true, None),
        asset("page-1-pic-2", false, None),
        asset("page-1-pic-4", false, None),
        asset("page-1-pic-3", false, Some("logo")),
    ];
    d.body = vec![page(vec![
        media("page-1-pic-1"),
        media("page-1-pic-2"),
        media("page-1-pic-4"),
        media("page-1-pic-3"),
    ])];
    d.vision = Some(facts(&["page-1-pic-2", "page-1-pic-4"], &[]));
    d
}

#[test]
fn markers_tell_the_three_states() {
    let md = render(&three_states(), Completeness::Complete, &opts());
    let yellow = lines_with(&md, "page-1-pic-1.png");
    assert!(yellow[0].ends_with(":status[Needs vision]{yellow}"), "{md}");
    let blue = lines_with(&md, "page-1-pic-2.png");
    assert!(blue[0].ends_with(":status[Read by model]{blue}"), "{md}");
    assert!(!blue[0].contains("yellow"));
    let grey = lines_with(&md, "page-1-pic-3.png");
    assert!(
        grey[0].ends_with(":status[No vision needed]{grey} (logo)"),
        "{md}"
    );
}

#[test]
fn the_grey_marker_needs_no_vision_run() {
    let mut d = three_states();
    d.vision = None;
    let md = render(&d, Completeness::Complete, &opts());
    let grey = lines_with(&md, "page-1-pic-3.png");
    assert!(grey[0].ends_with(":status[No vision needed]{grey} (logo)"));
    // Without a run nothing is read by a model.
    assert!(!md.contains("Read by model"));
}

#[test]
fn a_model_reading_is_marked_and_apart() {
    let mut d = doc();
    d.assets = vec![asset("page-1-pic-1", false, None)];
    d.body = vec![page(vec![
        media("page-1-pic-1"),
        Block::ModelRead {
            target: "page-1-pic-1".into(),
            model: MODEL.into(),
            certainty: 0.82,
            blocks: vec![
                Block::Paragraph {
                    inlines: text("read in 2 pieces"),
                    role: Some(VISION_NOTE_ROLE.into()),
                    anchor: None,
                },
                para("A *red* house", None),
            ],
            differs: vec![CellDiff {
                row: 1,
                column: 1,
                text_layer: "2".into(),
                model: "3".into(),
            }],
            anchor: Some(Anchor("p1:v1".into())),
        },
    ])];
    d.vision = Some(facts(&["page-1-pic-1"], &[]));
    let md = render(&d, Completeness::Complete, &opts());
    let first = format!("> {STATUS} This is a reading, not the file's text.");
    let start = md.find(&first).unwrap_or_else(|| panic!("{md}"));
    let quote: Vec<&str> = md[start..]
        .lines()
        .take_while(|l| l.starts_with('>'))
        .collect();
    let body = quote.join("\n");
    assert!(body.contains("> read in 2 pieces"), "{body}");
    // Text from the model is escaped like text from a file.
    assert!(body.contains("> A \\*red\\* house"), "{body}");
    assert!(body.contains("> Cells that differ:"), "{body}");
    assert!(
        body.contains("> - row 2, column 2: text layer \"2\", model \"3\""),
        "{body}"
    );
    // The reading comes after its picture.
    assert!(md.find("page-1-pic-1.png").unwrap() < start);
}

#[test]
fn scan_marks_show_on_the_first_block_and_on_headings_and_tables() {
    let mut d = doc();
    d.assets = vec![asset("page-1", false, None)];
    let marked = ["p1:v1", "p1:v2", "p1:v3", "p1:v4", "p1:v5"];
    d.body = vec![page(vec![
        media("page-1"),
        para("First model line", Some("p1:v1")),
        para("Second model line", Some("p1:v2")),
        Block::Heading {
            level: 2,
            inlines: text("Model heading"),
            anchor: Some(Anchor("p1:v3".into())),
        },
        para("Third model line", Some("p1:v4")),
        Block::Table {
            caption: None,
            header_rows: 1,
            role: None,
            rows: vec![
                vec![Cell::new(text("x")), Cell::new(text("y"))],
                vec![Cell::new(text("1")), Cell::new(text("2"))],
            ],
            alignments: Vec::new(),
            anchor: Some(Anchor("p1:v5".into())),
            layout: None,
        },
        para("Not marked", Some("p1:b9")),
    ])];
    d.vision = Some(facts(&["page-1"], &marked));
    let md = render(&d, Completeness::Complete, &opts());
    let body: Vec<&str> = md
        .split("\n\n")
        .skip_while(|b| !b.contains("page-1.png"))
        .collect();
    let at = |needle: &str| {
        body.iter()
            .position(|b| b.contains(needle))
            .unwrap_or_else(|| panic!("{needle} missing:\n{md}"))
    };
    assert_eq!(body.iter().filter(|b| **b == STATUS).count(), 3, "{md}");
    assert_eq!(body[at("First model line") + 1], STATUS);
    assert_eq!(body[at("Model heading") + 1], STATUS);
    assert_eq!(body[at("| x") - 1], STATUS);
    assert!(!md.contains("This is a reading"));
}

#[test]
fn vision_frontmatter_keys_come_last_and_only_after_a_vision_run() {
    let mut d = three_states();
    let md = render(&d, Completeness::Complete, &opts());
    let front: Vec<&str> = md
        .strip_prefix("---\n")
        .unwrap()
        .split("\n---\n")
        .next()
        .unwrap()
        .lines()
        .collect();
    let n = front.len();
    assert_eq!(
        front[n - 3..],
        [
            "vision_model: \"test-model\"",
            "vision_read: 2",
            "needs_vision: 1"
        ]
    );
    d.vision = None;
    let md = render(&d, Completeness::Complete, &opts());
    for key in ["vision_model:", "vision_read:", "needs_vision:"] {
        assert!(!md.contains(key), "{key} without a run");
    }
}

#[test]
fn the_overview_counts_all_three() {
    let md = render(&three_states(), Completeness::Complete, &opts());
    assert!(
        md.contains(
            "1 picture that needs vision, 2 pictures read by the model, 1 picture that needs no vision"
        ),
        "{md}"
    );
}

/// Page 3 with its picture, the two parts of it read (the second one failed when `fail`), as
/// the vision step puts them in.
fn two_parts_of_one_asset(fail: bool) -> String {
    use rezzer_model::{Png, TargetKind, VisionTarget};
    use rezzer_vision::{StepReport, TargetFailure, TargetOutcome, apply};
    let mut d = doc();
    d.assets = vec![asset("page-3", true, None)];
    d.body = vec![Block::Section {
        kind: SectionKind::Page,
        title: None,
        anchor: Some(Anchor("p3".into())),
        blocks: vec![Block::Media {
            asset: "page-3".into(),
            alt: None,
            anchor: Some(Anchor("p3:m1".into())),
            place: None,
        }],
    }];
    let part = |k: usize| VisionTarget {
        id: "page-3".into(),
        part: format!("page-3/picture-{k}"),
        page: 3,
        kind: TargetKind::Picture,
        render: Png(Vec::new().into()),
        bbox_px: None,
        needs_vision: true,
        skip: None,
        after: Some(Anchor("p3:m1".into())),
        scope: None,
    };
    let reading = |s: &str| pagevision::PageResult {
        width_px: 10,
        height_px: 10,
        blocks: vec![pagevision::Block {
            bbox: pagevision::BBox {
                x0: 0,
                y0: 0,
                x1: 1000,
                y1: 1000,
            },
            certainty: 0.9,
            content: pagevision::Content::Paragraph { text: s.into() },
            markdown: s.into(),
        }],
        markdown: s.into(),
        truncated: false,
        stats: pagevision::Stats::default(),
        fingerprint: pagevision::fingerprint(),
        raw: None,
    };
    let second = if fail {
        Err(TargetFailure::Watchdog)
    } else {
        Ok(reading("second"))
    };
    apply(
        &mut d,
        StepReport {
            model: MODEL.into(),
            outcomes: vec![
                TargetOutcome {
                    target: part(1),
                    result: Ok(reading("first")),
                    notes: Vec::new(),
                },
                TargetOutcome {
                    target: part(2),
                    result: second,
                    notes: Vec::new(),
                },
            ],
            skipped: Vec::new(),
            unknown: Vec::new(),
            needed: Vec::new(),
        },
    );
    render(&d, Completeness::Complete, &opts())
}

#[test]
fn an_asset_read_in_parts_is_marked_and_counted_as_read() {
    let md = two_parts_of_one_asset(false);
    let line = lines_with(&md, "page-3.png");
    assert!(line[0].ends_with(":status[Read by model]{blue}"), "{md}");
    assert!(!md.contains("Needs vision"), "{md}");
    assert!(md.contains("vision_read: 1\nneeds_vision: 0\n---"), "{md}");
    assert!(md.contains("1 picture read by the model"), "{md}");
}

#[test]
fn an_asset_with_a_failed_part_still_needs_vision() {
    let md = two_parts_of_one_asset(true);
    let line = lines_with(&md, "page-3.png");
    assert!(line[0].ends_with(":status[Needs vision]{yellow}"), "{md}");
    assert!(md.contains("vision_read: 0\nneeds_vision: 1\n---"), "{md}");
    assert!(!md.contains("picture read by the model"), "{md}");
}

/// The parts a vision run left out on purpose (a logo under `all`, a picture of a page read as
/// a scan) get a note with the reason: a table in the Embedded section, no loss.
#[test]
fn parts_left_out_by_the_vision_run_are_listed_with_the_reason() {
    use rezzer_vision::{StepReport, apply};
    let mut d = doc();
    d.assets = vec![asset("page-1-pic-1", true, None)];
    d.body = vec![page(vec![media("page-1-pic-1")])];
    apply(
        &mut d,
        StepReport {
            model: String::new(),
            outcomes: Vec::new(),
            skipped: vec![
                ("page-2/picture-2".into(), "logo".into()),
                ("page-1-pic-1".into(), rezzer_vision::IN_SCAN.to_string()),
            ],
            unknown: Vec::new(),
            needed: Vec::new(),
        },
    );
    let md = render(&d, Completeness::Complete, &opts());
    let at = md
        .find("### Parts the vision run left out")
        .unwrap_or_else(|| panic!("{md}"));
    let table = &md[at..];
    assert!(table.contains("| page-2/picture-2 | logo |"), "{md}");
    assert!(
        table.contains("| page-1-pic-1 | read with the scanned page |"),
        "{md}"
    );
    assert!(d.losses.is_empty(), "{:?}", d.losses);
    // Without a skip there is no such table.
    let mut d = doc();
    d.vision = Some(facts(&[], &[]));
    let md = render(&d, Completeness::Complete, &opts());
    assert!(!md.contains("left out"), "{md}");
}
