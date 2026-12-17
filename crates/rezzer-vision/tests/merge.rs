// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The readings of a vision run put into the document.

use std::sync::Arc;

use pagevision::{BBox, Block as PvBlock, Cell as PvCell, Content, PageResult, Stats, Table};
use rezzer_model::{
    Anchor, Asset, Block, Cell, CellDiff, Confidence, Detection, Document, FormatId, Inline,
    LossReason, Png, SectionKind, Severity, SourceInfo, TargetKind, VISION_NOTE_ROLE, VisionTarget,
    plain_text,
};
use rezzer_vision::{CERTAINTY_FLOOR, StepReport, TargetFailure, TargetOutcome, apply};

const MODEL: &str = "test-model";

fn text(s: &str) -> Vec<Inline> {
    vec![Inline::plain(s)]
}

fn cells(rows: &[[&str; 2]]) -> Vec<Vec<Cell>> {
    rows.iter()
        .map(|r| r.iter().map(|c| Cell::new(text(c))).collect())
        .collect()
}

fn asset(id: &str) -> Asset {
    Asset {
        id: id.to_string(),
        path: None,
        sha256: String::new(),
        mime: "image/png".to_string(),
        caption: None,
        alt: None,
        needs_vision: true,
        codes: Vec::new(),
        code_unread: false,
        shows: None,
        vision_note: None,
    }
}

/// One page section: the page picture `p1:m1` (asset `page-1`), then the table `p1:t1`.
fn doc() -> Document {
    let mut doc = Document::new(SourceInfo {
        path: None,
        name: "a.pdf".to_string(),
        sha256: String::new(),
        size: 0,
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
    });
    doc.assets.push(asset("page-1"));
    doc.body.push(Block::Section {
        kind: SectionKind::Page,
        title: None,
        anchor: Some(Anchor("p1".to_string())),
        blocks: vec![
            Block::Media {
                asset: "page-1".to_string(),
                alt: None,
                anchor: Some(Anchor("p1:m1".to_string())),
            },
            Block::Table {
                caption: None,
                header_rows: 1,
                role: None,
                rows: cells(&[["a", "1"], ["b", "2"]]),
                alignments: Vec::new(),
                anchor: Some(Anchor("p1:t1".to_string())),
                layout: None,
            },
        ],
    });
    doc
}

fn page_blocks(doc: &Document) -> &[Block] {
    match &doc.body[0] {
        Block::Section { blocks, .. } => blocks,
        other => panic!("no page section: {other:?}"),
    }
}

fn target(kind: TargetKind, after: &str) -> VisionTarget {
    VisionTarget {
        id: "page-1".to_string(),
        part: "page-1".to_string(),
        page: 1,
        kind,
        render: Png(Arc::from(Vec::new())),
        bbox_px: None,
        needs_vision: true,
        skip: None,
        after: Some(Anchor(after.to_string())),
        scope: None,
    }
}

fn block(content: Content, certainty: f32) -> PvBlock {
    PvBlock {
        bbox: BBox {
            x0: 0,
            y0: 0,
            x1: 1000,
            y1: 1000,
        },
        certainty,
        content,
        markdown: "x".to_string(),
    }
}

fn result(blocks: Vec<PvBlock>) -> PageResult {
    PageResult {
        width_px: 100,
        height_px: 100,
        blocks,
        markdown: String::new(),
        truncated: false,
        stats: Stats::default(),
        fingerprint: pagevision::fingerprint(),
        raw: None,
    }
}

fn para(s: &str) -> Content {
    Content::Paragraph {
        text: s.to_string(),
    }
}

fn pv_table(rows: &[[&str; 2]]) -> Content {
    Content::Table(Table {
        rows: rows
            .iter()
            .map(|r| {
                r.iter()
                    .map(|c| PvCell {
                        text: c.to_string(),
                        row_span: 1,
                        col_span: 1,
                    })
                    .collect()
            })
            .collect(),
        header_rows: 1,
    })
}

fn report(outcomes: Vec<TargetOutcome>) -> StepReport {
    StepReport {
        model: MODEL.to_string(),
        outcomes,
        skipped: Vec::new(),
        unknown: Vec::new(),
        needed: Vec::new(),
    }
}

fn read(t: VisionTarget, blocks: Vec<PvBlock>) -> TargetOutcome {
    TargetOutcome {
        target: t,
        result: Ok(result(blocks)),
        notes: Vec::new(),
    }
}

fn anchor_of(b: &Block) -> Option<&str> {
    match b {
        Block::Heading { anchor, .. }
        | Block::Paragraph { anchor, .. }
        | Block::Table { anchor, .. }
        | Block::ModelRead { anchor, .. } => anchor.as_ref().map(|a| a.0.as_str()),
        _ => None,
    }
}

#[test]
fn scan_blocks_become_page_blocks_with_marks() {
    let mut d = doc();
    let added = apply(
        &mut d,
        report(vec![read(
            target(TargetKind::ScanPage, "p1:m1"),
            vec![
                block(
                    Content::Heading {
                        level: 1,
                        text: "Title".to_string(),
                    },
                    0.9,
                ),
                block(para("Body"), 0.8),
                block(pv_table(&[["x", "y"], ["1", "2"]]), 0.7),
            ],
        )]),
    );
    assert!(!added);
    let blocks = page_blocks(&d);
    assert!(matches!(blocks[0], Block::Media { .. }));
    assert!(
        matches!(&blocks[1], Block::Heading { level: 1, inlines, .. } if plain_text(inlines) == "Title")
    );
    assert!(
        matches!(&blocks[2], Block::Paragraph { inlines, .. } if plain_text(inlines) == "Body")
    );
    assert!(matches!(&blocks[3], Block::Table { header_rows: 1, rows, .. } if rows.len() == 2));
    let anchors: Vec<_> = blocks[1..4].iter().map(anchor_of).collect();
    assert_eq!(anchors, [Some("p1:v1"), Some("p1:v2"), Some("p1:v3")]);
    // The text-layer table stays after them.
    assert_eq!(anchor_of(&blocks[4]), Some("p1:t1"));
    let v = d.vision.as_ref().unwrap();
    assert_eq!(v.model, MODEL);
    assert_eq!(v.read, ["page-1"]);
    assert_eq!(v.marks.len(), 3);
    assert_eq!(v.marks[1].anchor.0, "p1:v2");
    assert_eq!(v.marks[1].certainty, 0.8);
    assert!(v.failed.is_empty());
    let a = &d.assets[0];
    assert_eq!(a.id, "page-1");
    assert!(!a.needs_vision);
    assert!(d.losses.is_empty());
}

#[test]
fn a_picture_reading_sits_below_its_picture() {
    let mut d = doc();
    apply(
        &mut d,
        report(vec![read(
            target(TargetKind::Picture, "p1:m1"),
            vec![block(
                Content::Picture {
                    description: "A red house".to_string(),
                },
                0.82,
            )],
        )]),
    );
    let blocks = page_blocks(&d);
    let Block::ModelRead {
        target,
        model,
        certainty,
        blocks: inner,
        differs,
        ..
    } = &blocks[1]
    else {
        panic!("no model reading after the picture: {blocks:#?}");
    };
    assert_eq!(target, "page-1");
    assert_eq!(model, MODEL);
    assert_eq!(*certainty, 0.82);
    assert!(differs.is_empty());
    assert!(
        matches!(&inner[..], [Block::Paragraph { inlines, .. }] if plain_text(inlines) == "A red house")
    );
    // A picture reading adds no marks: the reading is its own block.
    assert!(d.vision.as_ref().unwrap().marks.is_empty());
}

#[test]
fn a_diagram_comes_as_mermaid() {
    let mut d = doc();
    apply(
        &mut d,
        report(vec![read(
            target(TargetKind::Diagram, "p1:m1"),
            vec![block(
                Content::Diagram {
                    mermaid: "flowchart LR\n  A --> B".to_string(),
                    description: "A leads to B".to_string(),
                },
                0.9,
            )],
        )]),
    );
    let Block::ModelRead { blocks: inner, .. } = &page_blocks(&d)[1] else {
        panic!("no model reading");
    };
    assert!(
        matches!(&inner[0], Block::Code { lang: Some(l), text, .. } if l == "mermaid" && text.contains("A --> B"))
    );
    assert!(
        matches!(&inner[1], Block::Paragraph { inlines, .. } if plain_text(inlines) == "A leads to B")
    );
}

#[test]
fn a_table_reading_lists_the_cells_that_differ() {
    let mut d = doc();
    let mut t = target(TargetKind::Table, "p1:t1");
    t.part = "page-1/table-1".to_string();
    apply(
        &mut d,
        report(vec![read(
            t,
            vec![block(pv_table(&[["a", "1"], ["b", "3"]]), 0.9)],
        )]),
    );
    let blocks = page_blocks(&d);
    assert_eq!(anchor_of(&blocks[1]), Some("p1:t1"));
    // The text-layer table is unchanged.
    assert!(
        matches!(&blocks[1], Block::Table { rows, .. } if *rows == cells(&[["a", "1"], ["b", "2"]]))
    );
    let Block::ModelRead {
        target, differs, ..
    } = &blocks[2]
    else {
        panic!("no model reading after the table: {blocks:#?}");
    };
    assert_eq!(target, "page-1/table-1");
    assert_eq!(
        differs,
        &[CellDiff {
            row: 1,
            column: 1,
            text_layer: "2".to_string(),
            model: "3".to_string(),
        }]
    );
    // The table carries the ID of its page asset: the asset counts as read.
    assert_eq!(d.vision.as_ref().unwrap().read, ["page-1"]);
}

/// A table target read by the real engine: pagevision reads it as a text region, so its
/// answer goes through `parse_text`, which keeps a pipe table as the text of a paragraph.
fn table_answer(answer: &str) -> Vec<Block> {
    let mut d = doc();
    let mut t = target(TargetKind::Table, "p1:t1");
    t.part = "page-1/table-1".to_string();
    let content = pagevision::parse::parse_text(answer);
    apply(&mut d, report(vec![read(t, vec![block(content, 0.9)])]));
    page_blocks(&d).to_vec()
}

fn reading(blocks: &[Block]) -> (&[Block], &[CellDiff]) {
    match &blocks[2] {
        Block::ModelRead {
            blocks, differs, ..
        } => (blocks, differs),
        other => panic!("no model reading after the table: {other:#?}"),
    }
}

#[test]
fn a_pipe_table_in_a_text_answer_becomes_a_table() {
    let blocks = table_answer("| a | 1 |\n| --- | --- |\n| b | 3 |");
    let (inner, differs) = reading(&blocks);
    assert!(
        inner.iter().any(|b| matches!(
            b,
            Block::Table { header_rows: 1, rows, .. } if *rows == cells(&[["a", "1"], ["b", "3"]])
        )),
        "{inner:#?}"
    );
    assert_eq!(
        differs,
        &[CellDiff {
            row: 1,
            column: 1,
            text_layer: "2".to_string(),
            model: "3".to_string(),
        }]
    );
}

#[test]
fn text_around_a_pipe_table_stays_and_escaped_pipes_are_cell_text() {
    let blocks = table_answer(
        "```markdown\nLand use\n\n| a | 1 |\n|:--|--:|\n| b \\| c | 2 |\n\nFrom the survey\n```",
    );
    let (inner, differs) = reading(&blocks);
    let texts: Vec<String> = inner
        .iter()
        .filter_map(|b| match b {
            Block::Paragraph { inlines, .. } => Some(plain_text(inlines)),
            _ => None,
        })
        .collect();
    assert_eq!(texts, ["Land use", "From the survey"], "{inner:#?}");
    assert!(
        inner.iter().any(|b| matches!(
            b,
            Block::Table { rows, .. } if *rows == cells(&[["a", "1"], ["b | c", "2"]])
        )),
        "{inner:#?}"
    );
    assert_eq!(differs.len(), 1, "{differs:?}");
}

/// No table in the answer, or a table whose rows do not all have the columns of its
/// delimiter row: the answer stays text, a note says no table came back and nothing is
/// compared. An `uncertain` loss names the target.
#[test]
fn an_answer_without_a_valid_pipe_table_stays_text_with_a_note() {
    for answer in [
        "a 1\nb 3",
        "| a | 1 |\n| b | 3 |",
        "| a | 1 |\n| --- | --- |\n| b | 3 | 4 |",
    ] {
        let mut d = doc();
        let mut t = target(TargetKind::Table, "p1:t1");
        t.part = "page-1/table-1".to_string();
        let content = pagevision::parse::parse_text(answer);
        apply(&mut d, report(vec![read(t, vec![block(content, 0.9)])]));
        let blocks = page_blocks(&d);
        let (inner, differs) = reading(blocks);
        assert!(differs.is_empty(), "{answer}: {differs:?}");
        assert!(
            !inner.iter().any(|b| matches!(b, Block::Table { .. })),
            "{answer}: {inner:#?}"
        );
        assert!(
            inner.iter().any(|b| matches!(
                b,
                Block::Paragraph { role: Some(r), inlines, .. }
                    if r == VISION_NOTE_ROLE && plain_text(inlines).contains("no table")
            )),
            "{answer}: {inner:#?}"
        );
        assert!(
            d.losses.iter().any(|l| l.why == LossReason::Uncertain
                && l.location == "page-1/table-1"
                && l.what.contains("no table")),
            "{answer}: {:?}",
            d.losses
        );
    }
}

/// A picture crop is read as a drawing: its answer goes through pagevision's sketch parse,
/// which keeps a pipe table in the description. A strictly valid table becomes a table; no
/// cells are compared (there is no table read from the file), and an answer without a table
/// gets no note and no loss.
#[test]
fn a_pipe_table_in_a_picture_answer_becomes_a_table() {
    let mut d = doc();
    let content = pagevision::parse::parse_sketch(
        "A bar chart of fruit.\n\n| a | 1 |\n| --- | --- |\n| b | 3 |",
    );
    apply(
        &mut d,
        report(vec![read(
            target(TargetKind::Picture, "p1:m1"),
            vec![block(content, 0.9)],
        )]),
    );
    let blocks = page_blocks(&d);
    let Block::ModelRead {
        blocks: inner,
        differs,
        ..
    } = &blocks[1]
    else {
        panic!("{blocks:#?}");
    };
    assert!(differs.is_empty(), "{differs:?}");
    assert!(
        inner.iter().any(|b| matches!(
            b,
            Block::Table { header_rows: 1, rows, .. } if *rows == cells(&[["a", "1"], ["b", "3"]])
        )),
        "{inner:#?}"
    );
    assert!(
        inner.iter().any(
            |b| matches!(b, Block::Paragraph { inlines, .. } if plain_text(inlines) == "A bar chart of fruit.")
        ),
        "{inner:#?}"
    );
    assert!(d.losses.is_empty(), "{:?}", d.losses);

    // A ragged table and plain prose stay text, with no note and no loss.
    for answer in ["| a | 1 |\n| --- | --- |\n| b | 3 | 4 |", "A red house"] {
        let mut d = doc();
        let content = pagevision::parse::parse_sketch(answer);
        apply(
            &mut d,
            report(vec![read(
                target(TargetKind::Picture, "p1:m1"),
                vec![block(content, 0.9)],
            )]),
        );
        let Block::ModelRead { blocks: inner, .. } = &page_blocks(&d)[1] else {
            panic!("{answer}");
        };
        assert!(
            !inner.iter().any(|b| matches!(b, Block::Table { .. })),
            "{answer}: {inner:#?}"
        );
        assert!(
            !inner
                .iter()
                .any(|b| matches!(b, Block::Paragraph { role: Some(_), .. })),
            "{answer}: {inner:#?}"
        );
        assert!(d.losses.is_empty(), "{answer}: {:?}", d.losses);
    }
}

/// A scanned page's text regions go through pagevision's text parse, which keeps a pipe table
/// as a paragraph. A strictly valid one becomes a table block of the page with its own mark.
#[test]
fn a_pipe_table_on_a_scanned_page_becomes_a_marked_table() {
    let mut d = doc();
    let content =
        pagevision::parse::parse_text("Prices\n\n| Fruit | Price |\n|---|---|\n| Pears | 0.80 |");
    let added = apply(
        &mut d,
        report(vec![read(
            target(TargetKind::ScanPage, "p1:m1"),
            vec![block(content, 0.9)],
        )]),
    );
    assert!(!added);
    let blocks = page_blocks(&d);
    assert!(
        matches!(&blocks[1], Block::Paragraph { inlines, role: None, .. } if plain_text(inlines) == "Prices"),
        "{blocks:#?}"
    );
    assert!(
        matches!(&blocks[2], Block::Table { header_rows: 1, rows, .. } if *rows == cells(&[["Fruit", "Price"], ["Pears", "0.80"]])),
        "{blocks:#?}"
    );
    let marks: Vec<&str> = d
        .vision
        .as_ref()
        .unwrap()
        .marks
        .iter()
        .map(|m| m.anchor.0.as_str())
        .collect();
    assert_eq!(
        marks,
        [
            anchor_of(&blocks[1]).unwrap(),
            anchor_of(&blocks[2]).unwrap()
        ]
    );
    assert!(d.losses.is_empty(), "{:?}", d.losses);

    // A ragged table stays the text of a paragraph.
    let mut d = doc();
    let content = pagevision::parse::parse_text("| a | 1 |\n| --- | --- |\n| b | 3 | 4 |");
    apply(
        &mut d,
        report(vec![read(
            target(TargetKind::ScanPage, "p1:m1"),
            vec![block(content, 0.9)],
        )]),
    );
    let blocks = page_blocks(&d);
    assert!(matches!(&blocks[1], Block::Paragraph { .. }), "{blocks:#?}");
    assert!(
        !blocks
            .iter()
            .any(|b| matches!(b, Block::Table { anchor: Some(a), .. } if a.0.starts_with("p1:v")))
    );
}

fn uncertain_losses(certainty: f32) -> usize {
    let mut d = doc();
    apply(
        &mut d,
        report(vec![read(
            target(TargetKind::Picture, "p1:m1"),
            vec![block(para("maybe"), certainty)],
        )]),
    );
    assert!(matches!(&page_blocks(&d)[1], Block::ModelRead { .. }));
    d.losses
        .iter()
        .filter(|l| l.why == LossReason::Uncertain && l.location.contains("page-1"))
        .count()
}

#[test]
fn low_certainty_is_kept_with_an_uncertain_loss() {
    assert_eq!(uncertain_losses(0.4), 1);
}

#[test]
fn the_certainty_floor_moves_both_ways() {
    assert_eq!(CERTAINTY_FLOOR, 0.5);
    assert_eq!(uncertain_losses(CERTAINTY_FLOOR - 0.01), 1);
    assert_eq!(uncertain_losses(CERTAINTY_FLOOR), 0);
}

#[test]
fn a_low_scan_block_gets_an_uncertain_loss_too() {
    let mut d = doc();
    apply(
        &mut d,
        report(vec![read(
            target(TargetKind::ScanPage, "p1:m1"),
            vec![block(para("sure"), 0.9), block(para("unsure"), 0.3)],
        )]),
    );
    let unsure: Vec<_> = d
        .losses
        .iter()
        .filter(|l| l.why == LossReason::Uncertain)
        .collect();
    assert_eq!(unsure.len(), 1, "{:#?}", d.losses);
    assert!(unsure[0].location.contains("page-1"));
    assert!(unsure[0].what.contains("p1:v2"));
}

#[test]
fn each_failure_is_a_named_loss() {
    let cases = [
        (TargetFailure::Watchdog, LossReason::Limit),
        (TargetFailure::Cancelled, LossReason::Limit),
        (
            TargetFailure::RefusedSize("too wide".to_string()),
            LossReason::Unsupported,
        ),
        (
            TargetFailure::Model("boom".to_string()),
            LossReason::Internal,
        ),
    ];
    for (failure, why) in cases {
        let mut d = doc();
        let mut t = target(TargetKind::Picture, "p1:m1");
        t.part = "page-1/picture-2".to_string();
        let reason = failure.to_string();
        let added = apply(
            &mut d,
            report(vec![TargetOutcome {
                target: t,
                result: Err(failure),
                notes: Vec::new(),
            }]),
        );
        assert!(added);
        assert_eq!(d.losses.len(), 1);
        let loss = &d.losses[0];
        assert_eq!(loss.why, why);
        assert_eq!(loss.severity, Severity::Warning);
        assert!(loss.what.contains("page-1/picture-2"), "{}", loss.what);
        assert!(loss.what.contains(&reason), "{}", loss.what);
        let v = d.vision.as_ref().unwrap();
        assert_eq!(v.failed.len(), 1);
        assert_eq!(v.failed[0].id, "page-1/picture-2");
        assert_eq!(v.failed[0].reason, reason);
        assert!(v.read.is_empty());
        // No reading, and the picture still needs vision.
        assert_eq!(page_blocks(&d).len(), 2);
        assert!(d.assets[0].needs_vision);
    }
}

#[test]
fn an_empty_answer_is_a_loss_not_a_block() {
    let mut d = doc();
    let added = apply(
        &mut d,
        report(vec![TargetOutcome {
            target: target(TargetKind::Picture, "p1:m1"),
            result: Err(TargetFailure::Empty),
            notes: Vec::new(),
        }]),
    );
    assert!(added);
    assert!(
        !page_blocks(&d)
            .iter()
            .any(|b| matches!(b, Block::ModelRead { .. }))
    );
    assert_eq!(d.losses.len(), 1);
    assert!(d.losses[0].what.contains("the model gave no text"));
    let v = d.vision.as_ref().unwrap();
    assert!(v.read.is_empty());
    assert_eq!(v.failed[0].id, "page-1");
}

#[test]
fn an_unknown_id_is_a_loss_that_names_it() {
    let mut d = doc();
    let mut r = report(Vec::new());
    r.unknown = vec!["page-99".to_string()];
    apply(&mut d, r);
    assert_eq!(d.losses.len(), 1);
    assert_eq!(d.losses[0].why, LossReason::Unsupported);
    assert!(d.losses[0].what.contains("page-99"));
}

#[test]
fn skipped_targets_are_no_losses() {
    let mut d = doc();
    let mut r = report(Vec::new());
    r.skipped = vec![("page-1/picture-1".to_string(), "logo".to_string())];
    assert!(!apply(&mut d, r));
    assert!(d.losses.is_empty());
    let v = d.vision.as_ref().unwrap();
    assert_eq!(
        v.skipped,
        [rezzer_model::VisionSkip {
            id: "page-1/picture-1".to_string(),
            reason: "logo".to_string(),
        }]
    );
}

#[test]
fn notes_go_with_their_reading() {
    let mut d = doc();
    let mut outcome = read(
        target(TargetKind::Picture, "p1:m1"),
        vec![block(para("left and right"), 0.9)],
    );
    outcome.notes = vec!["read in 2 side-by-side pieces".to_string()];
    apply(&mut d, report(vec![outcome]));
    let Block::ModelRead { blocks: inner, .. } = &page_blocks(&d)[1] else {
        panic!("no model reading");
    };
    let note = inner.iter().find_map(|b| match b {
        Block::Paragraph {
            inlines,
            role: Some(r),
            ..
        } if r == VISION_NOTE_ROLE => Some(plain_text(inlines)),
        _ => None,
    });
    assert_eq!(note.as_deref(), Some("read in 2 side-by-side pieces"));
}

#[test]
fn a_scan_note_follows_the_first_model_block() {
    let mut d = doc();
    let mut outcome = read(
        target(TargetKind::ScanPage, "p1:m1"),
        vec![block(para("one"), 0.9), block(para("two"), 0.9)],
    );
    outcome.notes = vec!["a note".to_string()];
    apply(&mut d, report(vec![outcome]));
    let blocks = page_blocks(&d);
    assert!(matches!(&blocks[1], Block::Paragraph { role: None, .. }));
    assert!(
        matches!(&blocks[2], Block::Paragraph { role: Some(r), inlines, .. } if r == VISION_NOTE_ROLE && plain_text(inlines) == "a note")
    );
}

#[test]
fn a_target_without_its_block_goes_to_the_end_of_its_page() {
    let mut d = doc();
    let mut t = target(TargetKind::Picture, "p1:gone");
    t.after = None;
    apply(&mut d, report(vec![read(t, vec![block(para("x"), 0.9)])]));
    let blocks = page_blocks(&d);
    assert!(matches!(blocks.last(), Some(Block::ModelRead { .. })));
}

fn picture_part(k: usize) -> VisionTarget {
    let mut t = target(TargetKind::Picture, "p1:m1");
    t.part = format!("page-1/picture-{k}");
    t
}

#[test]
fn an_asset_counts_as_read_when_all_its_selected_parts_are() {
    let mut d = doc();
    apply(
        &mut d,
        report(vec![
            read(picture_part(1), vec![block(para("one"), 0.9)]),
            read(picture_part(2), vec![block(para("two"), 0.9)]),
        ]),
    );
    let v = d.vision.as_ref().unwrap();
    assert_eq!(v.read, ["page-1"]);
    assert!(!d.assets[0].needs_vision);
    let targets: Vec<&str> = page_blocks(&d)
        .iter()
        .filter_map(|b| match b {
            Block::ModelRead { target, .. } => Some(target.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(targets, ["page-1/picture-1", "page-1/picture-2"]);
}

#[test]
fn an_asset_with_a_failed_part_is_not_read() {
    let mut d = doc();
    let added = apply(
        &mut d,
        report(vec![
            read(picture_part(1), vec![block(para("one"), 0.9)]),
            TargetOutcome {
                target: picture_part(2),
                result: Err(TargetFailure::Watchdog),
                notes: Vec::new(),
            },
        ]),
    );
    assert!(added);
    let v = d.vision.as_ref().unwrap();
    assert!(v.read.is_empty(), "{:?}", v.read);
    assert_eq!(v.failed.len(), 1);
    assert_eq!(v.failed[0].id, "page-1/picture-2");
    assert!(d.assets[0].needs_vision);
}

fn glyph_loss() -> rezzer_model::Loss {
    rezzer_model::Loss {
        location: "p1".to_string(),
        what: "3 glyphs without a Unicode mapping on page 1".to_string(),
        why: LossReason::Unsupported,
        severity: Severity::Info,
    }
}

#[test]
fn a_read_scan_page_keeps_its_glyph_loss_as_read() {
    let mut d = doc();
    d.losses.push(glyph_loss());
    apply(
        &mut d,
        report(vec![read(
            target(TargetKind::ScanPage, "p1:m1"),
            vec![block(para("text"), 0.9)],
        )]),
    );
    let loss = &d.losses[0];
    assert_eq!(
        loss.what,
        "3 glyphs without a Unicode mapping on page 1; the page was read by the local model"
    );
    assert_eq!(loss.severity, Severity::Info);
    assert!(!loss.is_not_read());
}

#[test]
fn a_failed_scan_page_keeps_its_glyph_loss_as_it_is() {
    let mut d = doc();
    d.losses.push(glyph_loss());
    apply(
        &mut d,
        report(vec![TargetOutcome {
            target: target(TargetKind::ScanPage, "p1:m1"),
            result: Err(TargetFailure::Watchdog),
            notes: Vec::new(),
        }]),
    );
    assert_eq!(d.losses[0], glyph_loss());
    assert!(d.losses[0].is_not_read());
}

/// A table reading where one table has a cell over two columns.
fn merged_cells(in_text_layer: bool) -> Document {
    let mut d = doc();
    if in_text_layer {
        let Block::Section { blocks, .. } = &mut d.body[0] else {
            unreachable!()
        };
        let Block::Table { rows, .. } = &mut blocks[1] else {
            unreachable!()
        };
        rows[0] = vec![Cell {
            col_span: 2,
            ..Cell::new(text("a"))
        }];
    }
    let mut model = pv_table(&[["a", "1"], ["b", "3"]]);
    if !in_text_layer && let Content::Table(t) = &mut model {
        t.rows[0] = vec![PvCell {
            text: "a".to_string(),
            row_span: 1,
            col_span: 2,
        }];
    }
    let mut t = target(TargetKind::Table, "p1:t1");
    t.part = "page-1/table-1".to_string();
    apply(&mut d, report(vec![read(t, vec![block(model, 0.9)])]));
    d
}

fn merged_note(d: &Document) -> (usize, Option<String>) {
    let Block::ModelRead {
        differs, blocks, ..
    } = &page_blocks(d)[2]
    else {
        panic!("no model reading");
    };
    let note = blocks.iter().find_map(|b| match b {
        Block::Paragraph {
            inlines,
            role: Some(r),
            ..
        } if r == VISION_NOTE_ROLE => Some(plain_text(inlines)),
        _ => None,
    });
    (differs.len(), note)
}

#[test]
fn merged_cells_in_the_text_layer_skip_the_cell_compare() {
    let (n, note) = merged_note(&merged_cells(true));
    assert_eq!(n, 0);
    assert!(note.is_some_and(|n| n.contains("merged cells")));
}

#[test]
fn merged_cells_in_the_model_table_skip_the_cell_compare() {
    let (n, note) = merged_note(&merged_cells(false));
    assert_eq!(n, 0);
    assert!(note.is_some_and(|n| n.contains("merged cells")));
}

/// A table of a text-layer page, read only because its page was asked for: it needs no
/// vision and carries the ID of its page.
fn optional_table() -> VisionTarget {
    let mut t = target(TargetKind::Table, "p1:t1");
    t.part = "page-1/table-1".to_string();
    t.needs_vision = false;
    t
}

/// A failed reading of a part that needs no vision is an info loss: nothing of the file is
/// missing, so the result stays complete. The failure is still listed.
#[test]
fn a_failed_optional_reading_is_info_and_keeps_the_result_complete() {
    let mut d = doc();
    let added = apply(
        &mut d,
        report(vec![TargetOutcome {
            target: optional_table(),
            result: Err(TargetFailure::Watchdog),
            notes: Vec::new(),
        }]),
    );
    assert!(!added);
    assert_eq!(d.losses.len(), 1, "{:?}", d.losses);
    let loss = &d.losses[0];
    assert_eq!(loss.severity, Severity::Info);
    assert_eq!(loss.why, LossReason::Limit);
    assert!(loss.what.contains("page-1/table-1"), "{}", loss.what);
    assert!(loss.what.contains("needs no vision"), "{}", loss.what);
    let v = d.vision.as_ref().unwrap();
    assert_eq!(v.failed.len(), 1);
    assert_eq!(v.failed[0].id, "page-1/table-1");
    assert!(v.read.is_empty());
    // The page picture's own state is not touched by its table.
    assert!(d.assets[0].needs_vision);
}

/// A reading of a part that needs no vision says nothing about the asset whose ID it carries:
/// the page still needs a look, and `read` lists only assets the model read.
#[test]
fn an_optional_reading_does_not_count_as_its_page_read() {
    let mut d = doc();
    apply(
        &mut d,
        report(vec![read(
            optional_table(),
            vec![block(para("| a | 1 |\n| --- | --- |\n| b | 2 |"), 0.9)],
        )]),
    );
    let v = d.vision.as_ref().unwrap();
    assert!(v.read.is_empty(), "{:?}", v.read);
    assert!(d.assets[0].needs_vision);

    // The same on a page without a page asset: no ID that names no asset is listed.
    let mut d = doc();
    d.assets.clear();
    apply(
        &mut d,
        report(vec![read(optional_table(), vec![block(para("x"), 0.9)])]),
    );
    assert!(d.vision.as_ref().unwrap().read.is_empty());
}

/// A picture part that needs vision still decides its page: read, the page is read; a read
/// table beside it changes nothing, and a failed table does not undo it.
#[test]
fn only_parts_that_need_vision_decide_their_asset() {
    let mut d = doc();
    let added = apply(
        &mut d,
        report(vec![
            read(picture_part(1), vec![block(para("one"), 0.9)]),
            TargetOutcome {
                target: optional_table(),
                result: Err(TargetFailure::Model("boom".to_string())),
                notes: Vec::new(),
            },
        ]),
    );
    assert!(!added);
    let v = d.vision.as_ref().unwrap();
    assert_eq!(v.read, ["page-1"]);
    assert!(!d.assets[0].needs_vision);
    assert_eq!(v.failed[0].id, "page-1/table-1");
}

/// A picture that needs no vision and is its own asset (a logo named by its ID): a failed
/// reading is an info loss and keeps the result complete.
#[test]
fn a_failed_reading_of_a_named_logo_is_info() {
    let mut d = doc();
    d.assets.push(asset("page-1-pic-1"));
    d.assets[1].needs_vision = false;
    let mut t = target(TargetKind::Picture, "p1:m1");
    t.id = "page-1-pic-1".to_string();
    t.part = "page-1-pic-1".to_string();
    t.needs_vision = false;
    t.skip = Some("logo".to_string());
    let added = apply(
        &mut d,
        report(vec![TargetOutcome {
            target: t,
            result: Err(TargetFailure::Watchdog),
            notes: Vec::new(),
        }]),
    );
    assert!(!added);
    assert_eq!(d.losses[0].severity, Severity::Info);
    assert!(d.vision.as_ref().unwrap().read.is_empty());
}
