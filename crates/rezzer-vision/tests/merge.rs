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
    assert_eq!(d.vision.as_ref().unwrap().read, ["page-1/table-1"]);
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
    assert!(d.vision.is_some());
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
