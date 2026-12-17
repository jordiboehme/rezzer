// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The readings of a vision run put into the document: a scanned page's blocks become blocks
//! of its page with a mark each; any other reading becomes a [`Block::ModelRead`] right after
//! the block it reads. A target the model could not read becomes a named loss.

use std::collections::HashSet;

use pagevision::{Content, PageResult, Table};
use rezzer_model::{
    Anchor, Block, Cell, CellDiff, Document, Inline, Loss, LossReason, ModelMark, READ_BY_MODEL,
    SectionKind, Severity, TargetKind, UNMAPPED_GLYPHS, VISION_NOTE_ROLE, VisionFacts,
    VisionFailure, VisionSkip, VisionTarget, plain_text,
};

use crate::{StepReport, TargetFailure, TargetOutcome};

/// A reading below this certainty is kept, and gets an `uncertain` loss that names its
/// target. Half way: pagevision's certainty is a share of 1, and below one half the model
/// itself rates its reading as more likely wrong than right.
pub const CERTAINTY_FLOOR: f32 = 0.5;

/// What vision reads in this version, said where a picture has no part the model can read.
pub const PDF_ONLY: &str = "vision reads PDF pages and PDF attachments only";

/// How many picture IDs the note on pictures vision cannot read names; the rest are counted.
/// The note is one loss per document, so a page with hundreds of pictures stays one short
/// line, while a few named IDs still let the caller find them.
const UNREAD_NAMED: usize = 10;

/// What the note of a reading cut at the model's answer length says.
const TRUNCATED: &str = "the model's answer was cut at its length limit, so the end may be missing";

/// What the note of a table reading says when a table has merged cells.
const MERGED: &str = "the cells are not compared with the table read from the file, because a \
     table has merged cells";

/// What the note of a table reading says when the answer holds no valid pipe table.
const NO_TABLE: &str = "the model gave no table in its answer, so the cells are not compared \
     with the table read from the file";

/// Puts the readings of `report` into `doc` and records the run in `doc.vision`. Returns true
/// when it added a loss of severity warning (a target that needs vision not read), so the
/// caller lowers a complete result to partial.
///
/// Only targets that need vision decide whether their asset is read: a table or figure that
/// Rezzer read from the text layer carries its page's ID, but its reading is an extra. Its
/// failure is an info loss, and its success does not mark the page read. A target that needs
/// no vision but is a whole asset (a logo named by its ID) counts as read on success; its
/// failure is an info loss too. `read` lists only IDs of the document's assets.
pub fn apply(doc: &mut Document, report: StepReport) -> bool {
    let mut facts = VisionFacts {
        model: report.model,
        read: Vec::new(),
        failed: Vec::new(),
        marks: Vec::new(),
        skipped: Vec::new(),
    };
    let mut warned = false;
    let mut taken = anchors(&doc.body);
    // Each asset a target belongs to, in the order first read, and whether every one of its
    // targets was read.
    let mut assets: Vec<(String, bool)> = Vec::new();
    let mut seen = |id: &str, ok: bool| match assets.iter_mut().find(|(a, _)| a == id) {
        Some((_, all)) => *all &= ok,
        None => assets.push((id.to_string(), ok)),
    };
    // The parts read in this run.
    let mut done: HashSet<String> = HashSet::new();
    // The scanned pages the model read.
    let mut scans: Vec<String> = Vec::new();
    for outcome in report.outcomes {
        let TargetOutcome {
            target,
            result,
            notes,
        } = outcome;
        match result {
            Ok(result) => {
                let mut notes = notes;
                if result.truncated {
                    notes.push(TRUNCATED.to_string());
                }
                read(doc, &mut facts, &mut taken, &target, result, notes);
                done.insert(target.part.clone());
                // A target that is a whole asset counts for it even when it needs no vision:
                // the caller named that picture (a logo), and the model read it.
                let whole =
                    target.part == target.id && doc.assets.iter().any(|a| a.id == target.id);
                if target.needs_vision || whole {
                    seen(&target.id, true);
                }
                if target.kind == TargetKind::ScanPage {
                    // Where the page's losses stand: `p3`, or `attachment scan.pdf: p3` for a
                    // page of a mail's attachment.
                    let at = format!("p{}", target.page);
                    scans.push(match &target.scope {
                        Some(scope) => format!("{scope}: {at}"),
                        None => at,
                    });
                }
            }
            Err(failure) => {
                let reason = failure.to_string();
                // A part that needs no vision was asked for as an extra: nothing of the file is
                // missing when its reading fails.
                let (what, severity) = if target.needs_vision {
                    warned = true;
                    seen(&target.id, false);
                    (
                        format!("{} was not read by the vision model: {reason}", target.part),
                        Severity::Warning,
                    )
                } else {
                    (
                        format!(
                            "{} was not read by the vision model: {reason}. It needs no vision, \
                             so nothing of the file is missing",
                            target.part
                        ),
                        Severity::Info,
                    )
                };
                doc.losses.push(Loss {
                    location: target.part.clone(),
                    what,
                    why: loss_reason(&failure),
                    severity,
                });
                facts.failed.push(VisionFailure {
                    id: target.part,
                    reason,
                });
            }
        }
    }
    // An asset is read when every target of it that needs vision, in the whole file, was read
    // in this run: it no longer needs a look by the calling agent. One part read on its own
    // (a retry of `page-3/picture-2`) leaves the page as it was.
    for (id, all) in assets {
        let rest_read = report
            .needed
            .iter()
            .filter(|(of, _)| *of == id)
            .all(|(_, part)| done.contains(part));
        if !all || !rest_read {
            continue;
        }
        if let Some(a) = doc.assets.iter_mut().find(|a| a.id == id) {
            a.needs_vision = false;
            facts.read.push(id);
        }
    }
    // The glyphs of a read scanned page had no Unicode mapping: the loss stays true about the
    // text layer, but the page was read.
    for at in scans {
        for loss in doc.losses.iter_mut().filter(|l| {
            l.location == at && l.what.contains(UNMAPPED_GLYPHS) && !l.what.ends_with(READ_BY_MODEL)
        }) {
            loss.what.push_str(READ_BY_MODEL);
            loss.severity = Severity::Info;
        }
    }
    // An ID no target has: an info loss with the true reason. A picture of the file that the
    // model cannot read in this version (an HTML picture) says so; a picture of a PDF page
    // whose page was not prepared for the model points to the page's own losses; an ID that
    // names nothing says that.
    for id in report.unknown {
        let what = if !doc.assets.iter().any(|a| a.id == id) {
            format!("no part of the file has the vision ID {id}")
        } else if pdf_shaped(&id) {
            format!(
                "{id} has no part the vision model can read: its page was not prepared for the \
                 model, see the losses of its page"
            )
        } else {
            format!("{PDF_ONLY}; {id} was not read")
        };
        doc.losses.push(Loss {
            location: id.clone(),
            what,
            why: LossReason::Unsupported,
            severity: Severity::Info,
        });
    }
    // A part left out on purpose (a logo, a picture of a page read as a scan) gets a note with
    // the reason, not a loss: nothing of the file was lost.
    facts.skipped = report
        .skipped
        .into_iter()
        .map(|(id, reason)| VisionSkip { id, reason })
        .collect();
    doc.vision = Some(facts);
    warned
}

/// Whether `id` has the shape of a PDF picture: `page-N...`, after any attachment prefixes
/// (`att1-att2-page-3-pic-1`).
fn pdf_shaped(id: &str) -> bool {
    let mut rest = id;
    loop {
        if rest.starts_with("page-") {
            return true;
        }
        let Some(after) = rest.strip_prefix("att") else {
            return false;
        };
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        match after[digits..].strip_prefix('-') {
            Some(next) if digits > 0 => rest = next,
            _ => return false,
        }
    }
}

/// Notes, once per document, the pictures that still need vision and have no part the model
/// can read (`targeted` holds the asset IDs of every target the read gave): an HTML picture,
/// a picture in a mail's HTML body. A run that asked for every picture says why these were not
/// read, never nothing. A PDF picture without a target is left to the losses of its page.
pub fn note_unreachable(doc: &mut Document, targeted: &HashSet<String>) {
    let unread: Vec<&str> = doc
        .assets
        .iter()
        .filter(|a| a.needs_vision && !targeted.contains(&a.id) && !pdf_shaped(&a.id))
        .map(|a| a.id.as_str())
        .collect();
    let what = match unread.as_slice() {
        [] => return,
        [one] => format!("{PDF_ONLY}; the picture {one} was not read"),
        all => {
            let named = all[..all.len().min(UNREAD_NAMED)].join(", ");
            let more = all.len().saturating_sub(UNREAD_NAMED);
            let tail = if more > 0 {
                format!(" and {more} more")
            } else {
                String::new()
            };
            format!(
                "{PDF_ONLY}; {} pictures were not read: {named}{tail}",
                all.len()
            )
        }
    };
    doc.losses.push(Loss {
        location: "document".to_string(),
        what,
        why: LossReason::Unsupported,
        severity: Severity::Info,
    });
}

fn loss_reason(failure: &TargetFailure) -> LossReason {
    match failure {
        TargetFailure::Watchdog | TargetFailure::Cancelled => LossReason::Limit,
        TargetFailure::RefusedSize(_) | TargetFailure::Empty => LossReason::Unsupported,
        TargetFailure::Model(_) => LossReason::Internal,
    }
}

/// One reading into the document.
fn read(
    doc: &mut Document,
    facts: &mut VisionFacts,
    taken: &mut HashSet<String>,
    target: &VisionTarget,
    result: PageResult,
    notes: Vec<String>,
) {
    let note_blocks: Vec<Block> = notes.iter().map(|n| note(n)).collect();
    // pagevision reads a text region as text and a drawing as a description: a pipe table in
    // the answer comes as text. A strictly valid one becomes a table here, for every kind of
    // target; a ragged one stays text.
    let (pv_blocks, found) = recover_tables(result.blocks);
    let new: Vec<Block> = if target.kind == TargetKind::ScanPage {
        let mut out = Vec::new();
        for (i, b) in pv_blocks.iter().enumerate() {
            for mut block in blocks_of(b) {
                let anchor = fresh(taken, target);
                set_anchor(&mut block, anchor.clone());
                if b.certainty < CERTAINTY_FLOOR {
                    doc.losses
                        .push(uncertain(target, b.certainty, Some(&anchor)));
                }
                facts.marks.push(ModelMark {
                    anchor,
                    certainty: b.certainty,
                });
                out.push(block);
            }
            // The notes stand right after the first model block, where its mark is shown.
            if i == 0 {
                out.extend(note_blocks.iter().cloned());
            }
        }
        out
    } else {
        let certainty = pv_blocks
            .iter()
            .map(|b| b.certainty)
            .fold(f32::INFINITY, f32::min);
        let certainty = if certainty.is_finite() {
            certainty
        } else {
            0.0
        };
        if certainty < CERTAINTY_FLOOR {
            doc.losses.push(uncertain(target, certainty, None));
        }
        let mut inner = note_blocks;
        // Only a table target has cells to compare: without a table in its answer it says so.
        if target.kind == TargetKind::Table && !found {
            inner.push(note(NO_TABLE));
            doc.losses.push(Loss {
                location: target.part.clone(),
                what: format!(
                    "the vision model gave no table in its reading of {}, so its cells \
                     are not compared",
                    target.part
                ),
                why: LossReason::Uncertain,
                severity: Severity::Info,
            });
        }
        let differs = match target.kind {
            TargetKind::Table => {
                let model = pv_blocks.iter().find_map(|b| match &b.content {
                    Content::Table(t) => Some(t),
                    _ => None,
                });
                match (
                    model,
                    target.after.as_ref().and_then(|a| find(&doc.body, a)),
                ) {
                    (Some(model), Some(Block::Table { rows, .. })) => {
                        // A merged cell shifts the cells after it: by index they would be
                        // compared with the wrong cells. No compare is better than a wrong one.
                        let merged = rows
                            .iter()
                            .flatten()
                            .any(|c| c.row_span > 1 || c.col_span > 1)
                            || model
                                .rows
                                .iter()
                                .flatten()
                                .any(|c| c.row_span > 1 || c.col_span > 1);
                        if merged {
                            inner.push(note(MERGED));
                            Vec::new()
                        } else {
                            cell_diffs(rows, model)
                        }
                    }
                    _ => Vec::new(),
                }
            }
            _ => Vec::new(),
        };
        inner.extend(pv_blocks.iter().flat_map(blocks_of));
        vec![Block::ModelRead {
            target: target.part.clone(),
            model: facts.model.clone(),
            certainty,
            blocks: inner,
            differs,
            anchor: Some(fresh(taken, target)),
        }]
    };
    place(&mut doc.body, target, new);
}

/// The blocks of a reading with each pipe table in a paragraph's text or a picture's
/// description as a table, and whether a table is among them. A block without a valid pipe
/// table stays as it is.
fn recover_tables(blocks: Vec<pagevision::Block>) -> (Vec<pagevision::Block>, bool) {
    let mut out = Vec::new();
    for b in blocks {
        let parts = match &b.content {
            Content::Paragraph { text } => crate::pipetable::split(text),
            Content::Picture { description } => crate::pipetable::split(description),
            _ => None,
        };
        match parts {
            Some(parts) => out.extend(parts.into_iter().map(|content| pagevision::Block {
                bbox: b.bbox,
                certainty: b.certainty,
                markdown: pagevision::parse::block_markdown(&content, None),
                content,
            })),
            None => out.push(b),
        }
    }
    let found = out.iter().any(|b| matches!(b.content, Content::Table(_)));
    (out, found)
}

fn note(text: &str) -> Block {
    Block::Paragraph {
        inlines: vec![Inline::plain(text)],
        role: Some(VISION_NOTE_ROLE.to_string()),
        anchor: None,
    }
}

fn uncertain(target: &VisionTarget, certainty: f32, anchor: Option<&Anchor>) -> Loss {
    let at = anchor.map_or(String::new(), |a| format!(" at {}", a.0));
    Loss {
        location: target.part.clone(),
        what: format!(
            "the vision model is unsure of its reading of {}{at} (certainty {certainty:.2})",
            target.part
        ),
        why: LossReason::Uncertain,
        severity: Severity::Info,
    }
}

/// The blocks of one model block.
fn blocks_of(b: &pagevision::Block) -> Vec<Block> {
    let text = |s: &str| Block::paragraph(vec![Inline::plain(s)]);
    match &b.content {
        Content::Heading { level, text: t } => vec![Block::Heading {
            level: (*level).clamp(1, 6),
            inlines: vec![Inline::plain(t)],
            anchor: None,
        }],
        Content::Paragraph { text: t } => vec![text(t)],
        Content::List { items } => vec![Block::List {
            ordered: false,
            start: None,
            items: items.iter().map(|i| vec![text(i)]).collect(),
            anchor: None,
        }],
        Content::Table(t) => vec![table(t)],
        Content::Diagram {
            mermaid,
            description,
        } => {
            let mut out = vec![Block::Code {
                lang: Some("mermaid".to_string()),
                text: mermaid.clone(),
                anchor: None,
            }];
            if !description.trim().is_empty() {
                out.push(text(description));
            }
            out
        }
        Content::Picture { description } => vec![text(description)],
        Content::Text { text: t, .. } => vec![text(t)],
        // A kind this build does not know yet: the model's text as a paragraph.
        _ => vec![text(&b.markdown)],
    }
}

/// A model table, its first row as the header.
fn table(t: &Table) -> Block {
    let rows: Vec<Vec<Cell>> = t
        .rows
        .iter()
        .map(|r| {
            r.iter()
                .map(|c| {
                    let mut cell = Cell::new(vec![Inline::plain(&c.text)]);
                    cell.row_span = u32::from(c.row_span.max(1));
                    cell.col_span = u32::from(c.col_span.max(1));
                    cell
                })
                .collect()
        })
        .collect();
    Block::Table {
        caption: None,
        header_rows: usize::from(!rows.is_empty()),
        role: None,
        rows,
        alignments: Vec::new(),
        anchor: None,
        layout: None,
    }
}

/// The cells whose trimmed text differs, by row and column of each table's grid; a cell only
/// one table has counts against an empty one.
fn cell_diffs(text_layer: &[Vec<Cell>], model: &Table) -> Vec<CellDiff> {
    let rows = text_layer.len().max(model.rows.len());
    let mut out = Vec::new();
    for row in 0..rows {
        let ours = text_layer.get(row).map_or(&[][..], Vec::as_slice);
        let theirs = model.rows.get(row).map_or(&[][..], Vec::as_slice);
        for column in 0..ours.len().max(theirs.len()) {
            let a = ours.get(column).map(|c| plain_text(&c.inlines));
            let a = a.as_deref().unwrap_or("").trim();
            let b = theirs.get(column).map_or("", |c| c.text.trim());
            if a != b {
                out.push(CellDiff {
                    row,
                    column,
                    text_layer: a.to_string(),
                    model: b.to_string(),
                });
            }
        }
    }
    out
}

/// Every block anchor of `body`, nested ones included.
fn anchors(body: &[Block]) -> HashSet<String> {
    let mut out = HashSet::new();
    let mut stack: Vec<&Block> = body.iter().collect();
    while let Some(b) = stack.pop() {
        if let Some(a) = anchor_of(b) {
            out.insert(a.0.clone());
        }
        stack.extend(children(b).iter());
    }
    out
}

/// A new anchor `p<page>:v<n>` (with the target's ID prefix, `att1-p<page>:v<n>`), the
/// smallest `n` not taken.
fn fresh(taken: &mut HashSet<String>, target: &VisionTarget) -> Anchor {
    let page = target.page_anchor().0;
    let mut n = 1usize;
    loop {
        let a = format!("{page}:v{n}");
        if taken.insert(a.clone()) {
            return Anchor(a);
        }
        n += 1;
    }
}

fn anchor_of(b: &Block) -> Option<&Anchor> {
    match b {
        Block::Section { anchor, .. }
        | Block::Heading { anchor, .. }
        | Block::Paragraph { anchor, .. }
        | Block::List { anchor, .. }
        | Block::Table { anchor, .. }
        | Block::Code { anchor, .. }
        | Block::Spatial { anchor, .. }
        | Block::Quote { anchor, .. }
        | Block::Math { anchor, .. }
        | Block::Media { anchor, .. }
        | Block::Callout { anchor, .. }
        | Block::Rule { anchor }
        | Block::ModelRead { anchor, .. }
        | Block::Task { anchor, .. } => anchor.as_ref(),
    }
}

fn set_anchor(b: &mut Block, to: Anchor) {
    match b {
        Block::Section { anchor, .. }
        | Block::Heading { anchor, .. }
        | Block::Paragraph { anchor, .. }
        | Block::List { anchor, .. }
        | Block::Table { anchor, .. }
        | Block::Code { anchor, .. }
        | Block::Spatial { anchor, .. }
        | Block::Quote { anchor, .. }
        | Block::Math { anchor, .. }
        | Block::Media { anchor, .. }
        | Block::Callout { anchor, .. }
        | Block::Rule { anchor }
        | Block::ModelRead { anchor, .. }
        | Block::Task { anchor, .. } => *anchor = Some(to),
    }
}

/// The blocks inside a block that hold the file's own blocks (not a model reading's).
fn children(b: &Block) -> &[Block] {
    match b {
        Block::Section { blocks, .. }
        | Block::Quote { blocks, .. }
        | Block::Callout { blocks, .. } => blocks,
        _ => &[],
    }
}

fn find<'a>(body: &'a [Block], anchor: &Anchor) -> Option<&'a Block> {
    let mut stack: Vec<&Block> = body.iter().collect();
    while let Some(b) = stack.pop() {
        if anchor_of(b) == Some(anchor) {
            return Some(b);
        }
        stack.extend(children(b).iter());
    }
    None
}

/// Puts `new` right after the block anchored `target.after`, after any model reading that
/// already follows it; without that block at the end of the target's page section, else at
/// the end of the body.
fn place(body: &mut Vec<Block>, target: &VisionTarget, new: Vec<Block>) {
    let new = match target.after.as_ref() {
        Some(after) => match insert_after(body, after, new) {
            Ok(()) => return,
            Err(new) => new,
        },
        None => new,
    };
    let page = target.page_anchor();
    if let Some(Block::Section { blocks, .. }) = body.iter_mut().find(|b| {
        matches!(b, Block::Section { kind: SectionKind::Page, anchor: Some(a), .. } if *a == page)
    }) {
        blocks.extend(new);
    } else {
        body.extend(new);
    }
}

/// Inserts `new` after the block anchored `after`, at any depth, or gives `new` back. A walk
/// with a stack, not a recursion: a hostile file can nest blocks very deeply.
fn insert_after(list: &mut Vec<Block>, after: &Anchor, new: Vec<Block>) -> Result<(), Vec<Block>> {
    let Some(path) = path_to(list, after) else {
        return Err(new);
    };
    let (last, outer) = path.split_last().expect("a path has a last step");
    let mut here = list;
    for &i in outer {
        here = match &mut here[i] {
            Block::Section { blocks, .. }
            | Block::Quote { blocks, .. }
            | Block::Callout { blocks, .. } => blocks,
            _ => unreachable!("a path steps only into blocks that hold blocks"),
        };
    }
    let mut at = last + 1;
    while matches!(here.get(at), Some(Block::ModelRead { .. })) {
        at += 1;
    }
    here.splice(at..at, new);
    Ok(())
}

/// The indices from `list` down to the first block anchored `anchor`, in document order.
fn path_to(list: &[Block], anchor: &Anchor) -> Option<Vec<usize>> {
    let mut stack: Vec<(&[Block], Vec<usize>)> = vec![(list, Vec::new())];
    while let Some((blocks, path)) = stack.pop() {
        // Later siblings go on the stack first, so the first match in order is found first.
        let mut inner = Vec::new();
        for (i, b) in blocks.iter().enumerate() {
            let mut here = path.clone();
            here.push(i);
            if anchor_of(b) == Some(anchor) {
                return Some(here);
            }
            let kids = children(b);
            if !kids.is_empty() {
                inner.push((kids, here));
            }
        }
        stack.extend(inner.into_iter().rev());
    }
    None
}
