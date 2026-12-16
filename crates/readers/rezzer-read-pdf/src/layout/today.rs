// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The pre-pass reading of a page (the readers that read a page before the region engine
//! did), run once per page before it is segmented, as given-region pre-passes. Each class of
//! reader whose reading by area loses content stays a pre-pass until it moves into the
//! engine: its tables are given regions of the reader's kind, certainty `Rule`, with the
//! reader's own signal and found-by note. Every class of the untagged readers is such a
//! pre-pass, and every family keeps its refusals with it (text it refused stays where it
//! stands, with its notes, and no typer reads it); a class that moves into the engine has
//! its call taken out of [`read`].
//!
//! The readers run in a fixed order on one copy of the page's flow, so they see the lines they
//! saw before and veto each other as before: the running headers and footers and the footnote
//! legend are taken out first, then the underlined titles of a form page, the box pairs, and
//! the tables without tags (the columns of totals beside ruled sections, ruled grids, header
//! bands, rows of fields and their stacks, then the readers without rules), with the page's
//! segments made once on its drawn structure, as today.

use std::collections::HashSet;

use layoutregions::PageIn;
use layoutregions::file::Band;
use rezzer_model::LossReason;

use super::{Context, Drawn, Flow, Run, Slot, footnotes, lines};
use crate::tables::{self, BoxTitle, Planned, Unsure};

/// The families of the pre-pass readers by the call that runs them: their refusals (the text they
/// refused, with why, and their notes) cannot be told apart below a family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Family {
    /// The underlined titles of a form page.
    Titles,
    /// The box pairs.
    Boxes,
    /// The readers on drawn rules: side totals, ruled grids, header bands, rows of fields and
    /// their stacks.
    Ruled,
    /// The readers without rules.
    Borderless,
}

/// The signal of the text the family `f` refused and keeps as it stands.
pub(super) fn refused_id(f: Family) -> &'static str {
    match f {
        Family::Titles => "pdf.underlined_title.refused",
        Family::Boxes => "pdf.box_pairs.refused",
        Family::Ruled => "pdf.ruled.refused",
        Family::Borderless => "pdf.borderless.refused",
    }
}

/// A part of the pre-pass reading given as a region: a table or a title (placed as its reader made
/// it, taken once), or text a family refused, with why.
pub(super) enum Part {
    Table(Option<Planned>),
    Title(Option<BoxTitle>),
    Refused(Family, &'static str),
}

/// What the pre-pass readers found on a page: its tables in the order the readers made them, the
/// titles of boxes and bars, and the copy of the flow they left (a run cut at a field edge or
/// a column line may have left a piece in it). Each refusal and note with its family.
#[derive(Default)]
pub(super) struct Reading {
    pub tables: Vec<Planned>,
    pub titles: Vec<(Family, BoxTitle)>,
    pub left: Flow,
    /// The notes of the readers, with why: what they refused, left out or did not look at.
    pub notes: Vec<(Family, String, LossReason)>,
    pub unsure: Vec<(Family, Unsure)>,
    /// The text the readers refused and keep as it stands: the ids of its runs and why.
    pub doubts: Vec<(Family, Vec<u32>, &'static str)>,
    /// The runs of `doubts` kept as laid out, aligned (see `tables::Found::laid`).
    pub laid: Vec<u32>,
    /// What a bound or the stop cut short in the segments the readers read by.
    pub issues: Vec<layoutregions::Issue>,
    /// The cells of rows of fields the ruled pass read apart: the ids of each cell's runs
    /// (see `tables::Found::cells`).
    pub cells: Vec<Vec<u32>>,
    /// The runs whose lines stay lines of their own, by their ids (see
    /// `tables::Found::own_lines`).
    pub own_lines: Vec<u32>,
    /// The printed label found for each widget's field, by the field's index in the form.
    pub labels: Vec<(u32, String)>,
}

/// Today's reading of the page whose flow (the tables of its tag tree taken out) is `flow`:
/// `geometry` is false on a tagged page whose tag tree holds, where no pre-pass reader ran on
/// the drawn structure. `page_in` is the page as the region engine takes it.
#[allow(clippy::too_many_arguments)]
pub(super) fn read(
    page: u32,
    height: f32,
    flow: &Flow,
    page_in: &PageIn,
    drawn: &Drawn<'_>,
    cx: &Context<'_>,
    geometry: bool,
    stop: &dyn Fn() -> bool,
) -> Reading {
    let mut out = Reading::default();
    let mut copy = flow.copied();
    // The values of form fields with the labels printed for them, first: the box of a value
    // is the strongest evidence the page has.
    if let Some(items) = drawn.items {
        let read = tables::field_values(
            &mut copy,
            &items.fields,
            &items.field_labels,
            drawn.rules,
            None,
        );
        // The labels of the fields: on a page the tag tree places, only these, for the
        // form's list (its tables stay the tag tree's).
        out.labels = read.labels;
        // The labels of the check boxes, but a text a text field is nearer to, or as near
        // to, is not a check box's label (one text names one field).
        out.labels.extend(
            items
                .field_labels
                .iter()
                .filter(|l| !l.lost && l.field.is_none_or(|f| !read.lost.contains(&f)))
                .filter_map(|l| Some((l.field?, l.words.clone()))),
        );
        if geometry {
            out.tables.extend(read.tables);
        } else {
            // On a page the tag tree places, a row of fields is read as on the same page
            // without tags where the tags say nothing against it: the widgets' values stand in
            // no element, and each label is a paragraph element of its own.
            out.tables.extend(
                read.tables
                    .into_iter()
                    .filter(|t| whole_elements(flow, &t.ids)),
            );
        }
    }
    if !geometry || flow.runs.is_empty() {
        return out;
    }
    // The running headers and footers: one band of each per page; text the tag tree places is
    // content, wherever it stands.
    let footers: Vec<Run> = {
        let all = lines(&copy.runs);
        let content: Vec<bool> = if cx.tree.is_some() {
            let mut at = 0;
            all.iter()
                .map(|l| {
                    let s = &copy.slots[at..at + l.runs.len()];
                    at += l.runs.len();
                    s.iter().any(|s| *s != Slot::Free)
                })
                .collect()
        } else {
            vec![false; all.len()]
        };
        let by_line = cx.style.furniture(&all, height, &content);
        let mut bands = Vec::with_capacity(copy.runs.len());
        for (l, b) in all.iter().zip(by_line) {
            bands.extend(std::iter::repeat_n(b, l.runs.len()));
        }
        drop(all);
        copy.take(|i, _| bands[i].is_some())
            .into_iter()
            .zip(bands.iter().flatten())
            .filter(|(_, b)| **b == Band::Bottom)
            .map(|(t, _)| t.run)
            .collect()
    };
    // Code is no table and holds no pairs, so no reader here sees it: not the lines of a
    // preformatted block, and on a page whose monospaced face is code or unsure, no line with
    // code in its text (the engine reads them as code and as text with code spans). Text in a
    // grid of drawn lines is the text of its cells, and a value in the face a cell gap from its
    // label is data: both stay (see `layoutregions::segment::mono::code_text`).
    let code = code_text(page_in, &grid_frames(drawn));
    // The code that stays for the cells of a grid: the reader of drawn grids may refuse it.
    let grid_code: std::collections::HashSet<u32> =
        code_text(page_in, &[]).difference(&code).copied().collect();
    if !code.is_empty() {
        let ids = copy.ids.clone();
        let _ = copy.take(|i, _| code.contains(&ids[i]));
    }
    // The footnote legend of an untagged page: a legend set in columns is no table.
    if cx.tree.is_none() {
        let _ = footnotes::take(page, &mut copy, cx.style.legends.get(&page));
    }
    let text_sizes = {
        let two_page_lines = lines(&footers);
        let two_page = two_page_lines
            .iter()
            .filter(|l| cx.style.two_page_line(l, height))
            .flat_map(|l| l.runs.iter());
        layoutregions::file::text_sizes(copy.runs.iter().chain(two_page))
    };
    // A bold title alone over a rule no grid takes, and the lines under it, on a page drawn as
    // a form without form fields.
    if drawn.widgets.is_empty() && tables::form_drawn(drawn.grids(), drawn.boxes) {
        let (titles, halted) =
            tables::underlined_titles(&mut copy, (drawn.rules, drawn.grids()), stop);
        out.titles
            .extend(titles.into_iter().map(|t| (Family::Titles, t)));
        if let Some(why) = halted {
            out.notes.push((
                Family::Titles,
                format!(
                    "underlined titles on page {page} are looked for only in part: {why}; the \
                     text past that is read as it stands"
                ),
                LossReason::Limit,
            ));
        }
    }
    // Drawn boxes of a label over its value, before the tables: a row of them is no header
    // band. A page with form fields is the form's.
    if drawn.widgets.is_empty() {
        let (found, titles, (unsure, doubts), skipped) = tables::box_pairs(
            page,
            &mut copy,
            drawn.boxes,
            drawn.grids(),
            &text_sizes,
            stop,
        );
        out.tables.extend(found);
        let b = Family::Boxes;
        out.titles.extend(titles.into_iter().map(|t| (b, t)));
        out.notes
            .extend(unsure.into_iter().map(|w| (b, w, LossReason::Uncertain)));
        out.doubts
            .extend(doubts.into_iter().map(|(ids, why)| (b, ids, why)));
        out.notes.extend(skipped.map(|w| (b, w, LossReason::Limit)));
    }
    // On a page with form fields, boxes and aligned labels are the form: the pre-pass table
    // readers read no table there (as before the switch); the fields are the form layer's.
    if !drawn.widgets.is_empty() {
        out.left = copy;
        return out;
    }
    // The tables without tags, on the segments of the page's drawn structure.
    let segments = layoutregions::segment::segment_drawn(
        page_in,
        drawn.structure,
        &rezzer_layout::pdf::engine_limits(cx.budget),
        stop,
    );
    let (found, mark) =
        tables::untagged_marked(page, &mut copy, drawn, &segments, height, &grid_code, stop);
    out.issues = segments.issues;
    let by = |k: usize, ruled: usize| {
        if k < ruled {
            Family::Ruled
        } else {
            Family::Borderless
        }
    };
    out.tables.extend(found.tables);
    out.laid = found.laid;
    out.cells = found.cells;
    out.own_lines = found.own_lines;
    out.unsure.extend(
        found
            .unsure
            .into_iter()
            .enumerate()
            .map(|(k, u)| (by(k, mark.unsure), u)),
    );
    out.doubts.extend(
        found
            .doubts
            .into_iter()
            .enumerate()
            .map(|(k, (ids, why))| (by(k, mark.doubts), ids, why)),
    );
    for (k, w) in found.skipped.into_iter().enumerate() {
        out.notes.push((by(k, mark.skipped), w, LossReason::Limit));
    }
    // Where the notes of `found.uncertain` start among the notes: a note on a row of fields
    // the last pass reads is taken out there (see below).
    let uncertain_at = out.notes.len();
    for (k, w) in found.uncertain.into_iter().enumerate() {
        out.notes
            .push((by(k, mark.uncertain), w, LossReason::Uncertain));
    }
    // The grids, bands and regions refused without a note: one loss per kind and family.
    let (ruled_quiet, borderless_quiet): (Vec<_>, Vec<_>) = found
        .quiet
        .into_iter()
        .enumerate()
        .partition(|(k, _)| *k < mark.quiet);
    for (family, quiet) in [
        (Family::Ruled, ruled_quiet),
        (Family::Borderless, borderless_quiet),
    ] {
        let quiet = quiet.into_iter().map(|(_, q)| q).collect();
        for w in super::refused_quietly(page, quiet) {
            out.notes.push((family, w, LossReason::Uncertain));
        }
    }
    // Values a flattener drew without marking them, on the lines of their fields: last, of
    // what the tables left (a grid or a box of fields is read as a table).
    let before: std::collections::HashSet<u32> = copy.ids.iter().copied().collect();
    let read = tables::field_values(&mut copy, &[], &[], drawn.rules, Some(drawn.body_size));
    out.tables.extend(read.tables);
    // A row of fields left as text whose runs this pass read as fields is read: its note
    // would say the opposite of the read.
    let after: std::collections::HashSet<u32> = copy.ids.iter().copied().collect();
    let read_now = |i: &u32| before.contains(i) && !after.contains(i);
    let mut dropped: Vec<usize> = found
        .row_notes
        .iter()
        .filter(|(_, ids)| !ids.is_empty() && ids.iter().all(read_now))
        .map(|(k, _)| uncertain_at + *k)
        .collect();
    dropped.sort_unstable();
    dropped.dedup();
    for k in dropped.into_iter().rev() {
        out.notes.remove(k);
    }
    out.left = copy;
    out
}

/// The block of each run of `page` that stands in a preformatted block (see
/// [`layoutregions::segment::mono::block_of_runs`]), by the run's id: the index of its block on
/// the page, as the page's one judgement of its face ([`PageIn::face`]) names them.
pub(super) fn code_blocks(page: &PageIn) -> std::collections::HashMap<u32, u32> {
    layoutregions::segment::mono::block_of_runs(judged_face(page), page.texts.len())
        .into_iter()
        .enumerate()
        .filter(|(_, b)| *b != u32::MAX)
        .map(|(i, b)| (i as u32, b))
        .collect()
}

/// The ids of the runs of `page` that are code no reader of tables or pairs reads (see
/// [`layoutregions::segment::mono::code_text`]), by the page's one judgement of its face
/// ([`PageIn::face`]). `grids` are the frames of the page's grids of drawn lines.
pub(super) fn code_text(
    page: &PageIn,
    grids: &[layoutregions::Bounds],
) -> std::collections::HashSet<u32> {
    layoutregions::segment::mono::code_text(judged_face(page), &page.texts, grids)
        .iter()
        .enumerate()
        .filter(|(_, c)| **c)
        .map(|(i, _)| i as u32)
        .collect()
}

/// The frames of the grids of drawn lines of two cells or more on the page (see
/// [`layoutregions::segment::drawn::grid_frame`]): the grids the engine segments as grids.
pub(super) fn grid_frames(drawn: &Drawn<'_>) -> Vec<layoutregions::Bounds> {
    let Ok(g) = drawn.grids() else {
        return Vec::new();
    };
    g.groups
        .iter()
        .filter_map(|group| layoutregions::segment::drawn::grid_frame(g, group))
        .map(|(b, _, _)| b)
        .collect()
}

/// The page's one judgement of its face ([`PageIn::face`]), which the reader always gives (see
/// `judge_face`).
fn judged_face(page: &PageIn) -> Option<&layoutregions::segment::mono::PageFace> {
    match &page.face {
        layoutregions::FaceIn::Judged(face) => Some(face),
        layoutregions::FaceIn::NoFace => None,
        layoutregions::FaceIn::Unjudged => {
            debug_assert!(false, "the reader judges the face of every page it reads");
            None
        }
    }
}

/// Whether the runs `ids` of `flow` take only whole elements of the tag tree: each run is free
/// (in no element, as the value a widget shows) or in a plain paragraph element all of whose
/// runs are among `ids`. A heading, a list item, a table cell, a note or a caption is never
/// taken, and no element is split.
pub(super) fn whole_elements(flow: &Flow, ids: &[u32]) -> bool {
    let taken: HashSet<u32> = ids.iter().copied().collect();
    let mut elements: HashSet<usize> = HashSet::new();
    for (slot, id) in flow.slots.iter().zip(&flow.ids) {
        if !taken.contains(id) {
            continue;
        }
        match *slot {
            Slot::Free => {}
            Slot::Para(e, None) => {
                elements.insert(e);
            }
            _ => return false,
        }
    }
    flow.slots.iter().zip(&flow.ids).all(|(slot, id)| {
        !matches!(*slot, Slot::Para(e, _) if elements.contains(&e)) || taken.contains(id)
    })
}
