// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The chrome move (spec 7.2): the page's main content first, its chrome (banner, navigation,
//! footer, sidebars, search, dialogs) after it, each in its own section. Only HTML elements and
//! ARIA roles tell the main content (spec 7, Rezzer's call 17); when they do not tell it
//! clearly, nothing moves.
//!
//! The mapping writes each region of the walk as a `Section` whose anchor is the marker
//! `region:<n>` (`n` numbers the regions in page order, see [`Found`]); this step, which runs
//! before the final pass, removes every marker:
//!
//! - One main region that shows content, at the top level of the body, and no main read in
//!   place: the main region's blocks become the body. The top-level blocks before and after it
//!   go, in page order, into one trailing `Section { title: "Outside the main content" }`: each
//!   chrome region as `Section { title: "<Words>: <label>" }`, each run of other content as
//!   `Section { title: "Other content outside the main region" }`, each opening with a `place`
//!   paragraph ("Before the main content" or "After the main content"). The headings of a
//!   moved section shift down together so they nest below its title (a site title `h1` in the
//!   banner would otherwise take the sections after it); the main content keeps its levels.
//!   A run of other content that holds only id marks and rules (`<a name="top"></a>`, an
//!   `hr`) shows nothing to move: it stays where it is, before or after the main content, so a
//!   link to it does not land in the chrome
//! - No main region: nothing moves; each top-level chrome region is wrapped where it stands
//! - Several main regions, a main region read in place, or the one main region inside other
//!   content (a quote, a list, a box, another region): nothing moves, the chrome is wrapped where
//!   it stands, and one Info Uncertain loss says why
//! - A main region that shows nothing (only id marks and rules: a page shell a script fills)
//!   is not the main content and no second main. With no other main nothing moves and one Info
//!   Uncertain loss says the main region is empty; an empty `main` with an id reads as one
//!   without, which gives no region at all and is counted by the walk
//!
//! Regions inside other content (a chrome region inside the main region or inside another
//! region, any region inside a list or a quote) are unwrapped: their blocks stay where they are.
//!
//! Ids: the walk puts the id of an element whose only content is a region (`<div id="menu">`
//! around a `nav`) inside the region, so it moves with it and a link to it lands on its
//! section. An empty element before a region (`<a name="menu"></a><nav>`) is not inside it: the
//! page does not say that the anchor names the region and not the place before it, so it stays
//! with the content before the region (kept in place before the main content when it shows
//! nothing). This is a known ambiguity; a link to it lands on the main content's first heading.
//!
//! Chrome sections get the reserved anchors `chrome:outside` and `chrome:<n>` here, which mark
//! them for the final pass: it gives them `h:<slug of the title>` in output order, as headings,
//! so in-page links land on them, and reports each slug, which goes into the section anchor of
//! the page's landmarks. The reserved names stay in the landmarks.

use htmlparts::{HBlock, LandmarkKind, WalkFacts};
use rezzer_model::{
    Anchor, Block, CalloutKind, Inline, Landmark, LossReason, SectionKind, plain_text,
};

use crate::losses::{self, Losses};
use crate::work;

/// The anchor prefix of a region's section between the mapping and this step. No anchor of the
/// page takes it (ids are `id:`, headings `h:`, tables `table:`), and none leaves this crate.
const MARK: &str = "region:";

/// The prefix of the reserved anchors of chrome sections (`chrome:<n>`, `chrome:outside`); the
/// final pass reads it ([`crate::finish`]).
pub(crate) const CHROME: &str = "chrome:";
/// The reserved anchor of the trailing section.
const OUTSIDE_ANCHOR: &str = "chrome:outside";

/// The title of the trailing section that holds the moved chrome.
pub(crate) const OUTSIDE: &str = "Outside the main content";
/// The title of a run of content outside the main region that is in no region.
pub(crate) const OTHER: &str = "Other content outside the main region";
/// The text of the `place` paragraph of a section moved from before the main content.
pub(crate) const BEFORE: &str = "Before the main content";
/// The text of the `place` paragraph of a section moved from after the main content.
pub(crate) const AFTER: &str = "After the main content";

/// A region the mapping met, in page order.
#[derive(Debug, Clone)]
pub(crate) struct Found {
    pub(crate) kind: LandmarkKind,
    pub(crate) label: Option<String>,
    /// The region shows content ([`htmlparts::shows_nothing`] is false): only such a main
    /// region is the main content.
    pub(crate) shows: bool,
}

/// The marker anchor of the region numbered `n`.
pub(crate) fn marker(n: usize) -> Anchor {
    Anchor(format!("{MARK}{n}"))
}

/// The number of the region a block is the section of, if it is one.
fn region_of(b: &Block) -> Option<usize> {
    match b {
        Block::Section {
            anchor: Some(a), ..
        } => a.0.strip_prefix(MARK)?.parse().ok(),
        _ => None,
    }
}

/// What the step does, decided from the walk before the mapping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Plan {
    /// One main region: the chrome moves after it.
    Move,
    /// The chrome is wrapped where it stands; `loss` says why nothing moved, when the page has a
    /// main region that is not taken.
    Wrap { loss: Option<String> },
}

impl Plan {
    /// Levels of sections the step puts around a chrome region (see
    /// [`crate::map::Mapper::region_nest`]).
    pub(crate) fn nest(&self) -> usize {
        match self {
            Plan::Move => 2,
            Plan::Wrap { .. } => 1,
        }
    }
}

/// The loss when the page's only main region shows nothing.
pub(crate) const EMPTY: &str = "the page's main region is empty; none is taken as the main content";

/// Counts the main regions of the walk at every level, with those read in place and the empty
/// ones apart.
pub(crate) fn plan(blocks: &[HBlock], facts: &WalkFacts) -> Plan {
    let mut shown = 0u32;
    let mut empty = facts.empty_mains;
    let mut stack: Vec<&HBlock> = blocks.iter().collect();
    while let Some(b) = stack.pop() {
        work::add(1);
        match b {
            HBlock::Region { kind, blocks, .. } => {
                if *kind == LandmarkKind::Main {
                    if htmlparts::shows_nothing(blocks) {
                        empty = empty.saturating_add(1);
                    } else {
                        shown = shown.saturating_add(1);
                    }
                }
                stack.extend(blocks);
            }
            HBlock::List { items, .. } => items.iter().for_each(|i| stack.extend(i)),
            HBlock::Quote { blocks, .. }
            | HBlock::Details { blocks, .. }
            | HBlock::Figure { blocks, .. }
            | HBlock::Aside { blocks, .. } => stack.extend(blocks),
            _ => {}
        }
    }
    let in_place = facts.mains_in_place;
    let total = shown.saturating_add(in_place);
    match (total, in_place) {
        (0, _) => Plan::Wrap {
            loss: (empty > 0).then(|| EMPTY.to_string()),
        },
        (1, 0) => Plan::Move,
        (1, _) => Plan::Wrap {
            loss: Some(
                "the page's main region was read in place, not as a region (in a table cell, \
                 a list item, an inline element or below the depth limit); none is taken as \
                 the main content"
                    .into(),
            ),
        },
        (n, _) => Plan::Wrap {
            loss: Some(format!(
                "the page has {n} main regions; none is taken as the main content"
            )),
        },
    }
}

/// The loss when the one main region stands inside other content.
const INSIDE: &str = "the page's main region stands inside other content (a quote, a list, a \
                      box or another region); none is taken as the main content";

/// The kind of a landmark as the page facts name it.
fn kind_name(kind: LandmarkKind) -> &'static str {
    match kind {
        LandmarkKind::Main => "main",
        LandmarkKind::Banner => "header",
        LandmarkKind::Navigation => "navigation",
        LandmarkKind::ContentInfo => "footer",
        LandmarkKind::Complementary => "aside",
        LandmarkKind::Search => "search",
        LandmarkKind::Dialog => "dialog",
    }
}

/// The title of a chrome region's section: the kind in words, then the label.
fn title(found: &Found) -> String {
    match &found.label {
        Some(l) => format!("{}: {l}", found.kind.words()),
        None => found.kind.words().to_string(),
    }
}

/// The regions' sections, the sections and the page's landmarks after the step. Every marker is
/// gone from `blocks` when it returns.
pub(crate) fn apply(
    blocks: &mut Vec<Block>,
    found: &[Found],
    plan: &Plan,
    l: &mut Losses,
) -> Vec<Landmark> {
    let shown_main = |f: &Found| f.kind == LandmarkKind::Main && f.shows;
    let main_at = blocks.iter().position(|b| {
        region_of(b)
            .and_then(|n| found.get(n))
            .is_some_and(shown_main)
    });
    let loss = match (plan, main_at) {
        (Plan::Move, Some(at)) => return move_chrome(blocks, at, found),
        // The mapping met the main region inside other content, or not at all (a limit
        // stopped it: that loss is said already).
        (Plan::Move, None) => found.iter().any(shown_main).then(|| INSIDE.to_string()),
        (Plan::Wrap { loss }, _) => loss.clone(),
    };
    if let Some(what) = loss {
        l.info(losses::BODY, what, LossReason::Uncertain);
    }
    wrap(blocks, found)
}

/// Moves the chrome after the main region at `at` (a top-level block).
fn move_chrome(blocks: &mut Vec<Block>, at: usize, found: &[Found]) -> Vec<Landmark> {
    let old = std::mem::take(blocks);
    let mut kept_after: Vec<Block> = Vec::new();
    let mut moved: Vec<Block> = Vec::new();
    let mut marks: Vec<Landmark> = Vec::new();
    let mut run: Vec<Block> = Vec::new();
    let mut numbered = 0usize;
    for (i, b) in old.into_iter().enumerate() {
        work::add(1);
        let before = i < at;
        if i == at {
            flush(
                &mut run,
                true,
                blocks,
                &mut moved,
                &mut marks,
                &mut numbered,
            );
            let label = region_of(&b)
                .and_then(|n| found.get(n))
                .and_then(|f| f.label.clone());
            let Block::Section { blocks: inner, .. } = b else {
                continue;
            };
            let content = unwrap(inner);
            marks.push(Landmark {
                kind: kind_name(LandmarkKind::Main).into(),
                label,
                anchor: None,
                moved: false,
                place: None,
                characters: characters(&content),
                section: None,
            });
            blocks.extend(content);
            continue;
        }
        // A main region that shows nothing is no chrome: it reads as other content.
        let region = region_of(&b)
            .and_then(|n| found.get(n))
            .filter(|f| f.kind != LandmarkKind::Main);
        let Some(f) = region else {
            run.push(b);
            continue;
        };
        flush(
            &mut run,
            before,
            if before { blocks } else { &mut kept_after },
            &mut moved,
            &mut marks,
            &mut numbered,
        );
        let Block::Section { blocks: inner, .. } = b else {
            continue;
        };
        let inner = unwrap(inner);
        numbered += 1;
        marks.push(Landmark {
            kind: kind_name(f.kind).into(),
            label: f.label.clone(),
            anchor: Some(chrome_anchor(numbered)),
            moved: true,
            place: Some(place_words(before).into()),
            characters: characters(&inner),
            section: None,
        });
        moved.push(section(title(f), before, inner, numbered));
    }
    flush(
        &mut run,
        false,
        &mut kept_after,
        &mut moved,
        &mut marks,
        &mut numbered,
    );
    blocks.append(&mut kept_after);
    let target = chrome_heading_level(blocks);
    for section in &mut moved {
        nest_headings(section, target);
    }
    if !moved.is_empty() {
        let total = marks
            .iter()
            .filter(|m| m.moved)
            .map(|m| m.characters)
            .fold(0u64, u64::saturating_add);
        marks.insert(
            0,
            Landmark {
                kind: "outside".into(),
                label: None,
                anchor: Some(Anchor(OUTSIDE_ANCHOR.into())),
                moved: true,
                place: None,
                characters: total,
                section: None,
            },
        );
        blocks.push(Block::Section {
            kind: SectionKind::Other,
            title: Some(OUTSIDE.into()),
            anchor: Some(Anchor(OUTSIDE_ANCHOR.into())),
            blocks: moved,
        });
    }
    marks
}

/// The level the shallowest heading of a moved section gets, so it renders below the
/// section's title. The renderer writes the top sections at level 2, the moved sections at 3,
/// and a heading at its level plus one when the body's shallowest heading is level 1, else at
/// its level (a leading level 1 heading, after paragraphs of anchor marks only, may be the
/// title line and is not counted). So level 3 is enough when the main content has a counted
/// level 1 heading, else 4. Main content is never shifted (spec 8.2, levels as written).
fn chrome_heading_level(main: &[Block]) -> u8 {
    let lead = main
        .iter()
        .position(|b| !b.marks_only())
        .unwrap_or(main.len());
    let counted = match main.get(lead) {
        Some(Block::Heading { level: 1, .. }) => &main[lead + 1..],
        _ => main,
    };
    let mut stack: Vec<&Block> = counted.iter().collect();
    while let Some(b) = stack.pop() {
        work::add(1);
        match b {
            Block::Heading { level: 1, .. } => return 3,
            Block::Section { blocks, .. }
            | Block::Quote { blocks, .. }
            | Block::Callout { blocks, .. } => stack.extend(blocks),
            Block::List { items, .. } => stack.extend(items.iter().flatten()),
            _ => {}
        }
    }
    4
}

/// Shifts the headings inside a moved section down together so the shallowest is at
/// `target` (at most level 6; deeper ones stop at 6), keeping their order. A section whose
/// headings already lie at `target` or deeper keeps them as written.
fn nest_headings(section: &mut Block, target: u8) {
    let mut min: Option<u8> = None;
    let mut stack: Vec<&Block> = vec![section];
    while let Some(b) = stack.pop() {
        work::add(1);
        match b {
            Block::Heading { level, .. } => min = Some(min.map_or(*level, |m| m.min(*level))),
            Block::Section { blocks, .. }
            | Block::Quote { blocks, .. }
            | Block::Callout { blocks, .. } => stack.extend(blocks),
            Block::List { items, .. } => stack.extend(items.iter().flatten()),
            _ => {}
        }
    }
    let Some(min) = min.filter(|m| *m < target) else {
        return;
    };
    let shift = target - min;
    let mut stack: Vec<&mut Block> = vec![section];
    while let Some(b) = stack.pop() {
        work::add(1);
        match b {
            Block::Heading { level, .. } => *level = level.saturating_add(shift).min(6),
            Block::Section { blocks, .. }
            | Block::Quote { blocks, .. }
            | Block::Callout { blocks, .. } => stack.extend(blocks.iter_mut()),
            Block::List { items, .. } => stack.extend(items.iter_mut().flatten()),
            _ => {}
        }
    }
}

fn place_words(before: bool) -> &'static str {
    if before { BEFORE } else { AFTER }
}

/// The reserved anchor of the chrome section numbered `n`.
fn chrome_anchor(n: usize) -> Anchor {
    Anchor(format!("{CHROME}{n}"))
}

/// A moved section: its `place` paragraph, then its blocks; it carries `chrome:<n>`.
fn section(title: String, before: bool, inner: Vec<Block>, n: usize) -> Block {
    let mut blocks = Vec::with_capacity(inner.len() + 1);
    blocks.push(Block::Paragraph {
        inlines: vec![Inline::plain(place_words(before))],
        role: Some("place".into()),
        anchor: None,
    });
    blocks.extend(inner);
    Block::Section {
        kind: SectionKind::Other,
        title: Some(title),
        anchor: Some(chrome_anchor(n)),
        blocks,
    }
}

/// True when the blocks show something: anything but paragraphs of id marks and rules, also
/// inside regions (the model form of [`htmlparts::shows_nothing`]). Looked into with a stack.
fn shows(blocks: &[Block]) -> bool {
    let mut stack: Vec<&Block> = blocks.iter().collect();
    while let Some(b) = stack.pop() {
        work::add(1);
        match b {
            Block::Paragraph { inlines, .. } => {
                if inlines
                    .iter()
                    .any(|i| !matches!(i, Inline::AnchorMark { .. }))
                {
                    return true;
                }
            }
            Block::Rule { .. } => {}
            Block::Section { blocks, .. } if region_of(b).is_some() => stack.extend(blocks),
            _ => return true,
        }
    }
    false
}

/// Ends a run of content outside the main region that is in no region: moved as its own
/// section, or, when it shows nothing (only id marks and rules), kept in `keep`.
fn flush(
    run: &mut Vec<Block>,
    before: bool,
    keep: &mut Vec<Block>,
    moved: &mut Vec<Block>,
    marks: &mut Vec<Landmark>,
    numbered: &mut usize,
) {
    if run.is_empty() {
        return;
    }
    let blocks = unwrap(std::mem::take(run));
    if !shows(&blocks) {
        keep.extend(blocks);
        return;
    }
    *numbered += 1;
    marks.push(Landmark {
        kind: "other".into(),
        label: None,
        anchor: Some(chrome_anchor(*numbered)),
        moved: true,
        place: Some(place_words(before).into()),
        characters: characters(&blocks),
        section: None,
    });
    moved.push(section(OTHER.into(), before, blocks, *numbered));
}

/// Wraps each top-level chrome region where it stands and unwraps every other region.
fn wrap(blocks: &mut Vec<Block>, found: &[Found]) -> Vec<Landmark> {
    let old = std::mem::take(blocks);
    let mut marks = Vec::new();
    let mut numbered = 0usize;
    for b in old {
        work::add(1);
        let Some(f) = region_of(&b).and_then(|n| found.get(n)) else {
            blocks.extend(unwrap(vec![b]));
            continue;
        };
        let Block::Section { blocks: inner, .. } = b else {
            continue;
        };
        let inner = unwrap(inner);
        let characters = characters(&inner);
        if f.kind == LandmarkKind::Main {
            if !shows(&inner) {
                // No main content: it reads as the page shows it, without a landmark.
                blocks.extend(inner);
                continue;
            }
            marks.push(Landmark {
                kind: kind_name(f.kind).into(),
                label: f.label.clone(),
                anchor: None,
                moved: false,
                place: None,
                characters,
                section: None,
            });
            blocks.extend(inner);
            continue;
        }
        numbered += 1;
        marks.push(Landmark {
            kind: kind_name(f.kind).into(),
            label: f.label.clone(),
            anchor: Some(chrome_anchor(numbered)),
            moved: false,
            place: None,
            characters,
            section: None,
        });
        blocks.push(Block::Section {
            kind: SectionKind::Other,
            title: Some(title(f)),
            anchor: Some(chrome_anchor(numbered)),
            blocks: inner,
        });
    }
    marks
}

/// The blocks with every region's section replaced by its blocks, at every level. Regions are
/// taken apart with a stack, so nested regions of any depth cannot overflow; the containers
/// (lists, quotes, boxes) recurse, which the mapping bounds at [`crate::map::MAX_NEST`] levels.
fn unwrap(blocks: Vec<Block>) -> Vec<Block> {
    let mut out = Vec::with_capacity(blocks.len());
    let mut stack = vec![blocks.into_iter()];
    while let Some(top) = stack.last_mut() {
        let Some(b) = top.next() else {
            stack.pop();
            continue;
        };
        work::add(1);
        if region_of(&b).is_some() {
            if let Block::Section { blocks, .. } = b {
                stack.push(blocks.into_iter());
            }
            continue;
        }
        out.push(match b {
            Block::Section {
                kind,
                title,
                anchor,
                blocks,
            } => Block::Section {
                kind,
                title,
                anchor,
                blocks: unwrap(blocks),
            },
            Block::Quote {
                blocks,
                cite,
                kind,
                anchor,
            } => Block::Quote {
                blocks: unwrap(blocks),
                cite,
                kind,
                anchor,
            },
            Block::Callout {
                kind,
                title,
                folded,
                blocks,
                anchor,
            } => Block::Callout {
                kind,
                title,
                folded,
                blocks: unwrap(blocks),
                anchor,
            },
            Block::List {
                ordered,
                start,
                items,
                anchor,
            } => Block::List {
                ordered,
                start,
                items: items.into_iter().map(unwrap).collect(),
                anchor,
            },
            other => other,
        });
    }
    out
}

/// Characters of text the blocks show: paragraphs, headings, cells, captions, code, details
/// summaries and picture texts, counted with a stack.
fn characters(blocks: &[Block]) -> u64 {
    let count = |list: &[Inline]| plain_text(list).chars().count() as u64;
    let mut n = 0u64;
    let mut stack: Vec<&Block> = blocks.iter().collect();
    while let Some(b) = stack.pop() {
        work::add(1);
        let here = match b {
            Block::Paragraph { inlines, .. }
            | Block::Heading { inlines, .. }
            | Block::Task { inlines, .. } => count(inlines),
            Block::Table { rows, caption, .. } => {
                rows.iter()
                    .flatten()
                    .map(|c| count(&c.inlines))
                    .sum::<u64>()
                    + caption.as_deref().map_or(0, |c| c.chars().count() as u64)
            }
            Block::Code { text, .. } => text.chars().count() as u64,
            Block::Media { alt, .. } => alt.as_deref().map_or(0, |a| a.chars().count() as u64),
            // A details box's title is the page's summary; a sidebar's is Rezzer's own word.
            Block::Callout {
                kind,
                title,
                blocks,
                ..
            } => {
                stack.extend(blocks);
                match (kind, title) {
                    (CalloutKind::Details, Some(t)) => t.chars().count() as u64,
                    _ => 0,
                }
            }
            Block::Section { blocks, .. } | Block::Quote { blocks, .. } => {
                stack.extend(blocks);
                0
            }
            Block::List { items, .. } => {
                items.iter().for_each(|i| stack.extend(i));
                0
            }
            _ => 0,
        };
        n = n.saturating_add(here);
    }
    n
}

/// The text of the first level 1 heading of the main content, white space folded; `None`
/// when it has none with text. Runs before the final pass: the chrome sections (moved or
/// wrapped in place) still carry their reserved anchors and are left out. Only sections are
/// entered; a heading inside a quote, a list or a box is no heading of the page.
pub(crate) fn first_heading(blocks: &[Block]) -> Option<String> {
    let mut stack: Vec<std::slice::Iter<'_, Block>> = vec![blocks.iter()];
    while let Some(top) = stack.last_mut() {
        let Some(block) = top.next() else {
            stack.pop();
            continue;
        };
        work::add(1);
        match block {
            Block::Heading {
                level: 1, inlines, ..
            } => {
                let text = crate::fold(&plain_text(inlines));
                if !text.is_empty() {
                    return Some(text);
                }
            }
            Block::Section { anchor, blocks, .. }
                if !anchor.as_ref().is_some_and(|a| a.0.starts_with(CHROME)) =>
            {
                stack.push(blocks.iter());
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use rezzer_model::{Anchor, Block, Inline};

    use super::chrome_heading_level;

    fn h(level: u8) -> Block {
        Block::Heading {
            level,
            inlines: vec![Inline::plain("T")],
            anchor: None,
        }
    }

    #[test]
    fn a_leading_title_heading_after_marks_is_not_counted() {
        let marks = Block::paragraph(vec![Inline::AnchorMark {
            anchor: Anchor("id:top".into()),
        }]);
        // The leading level 1 heading is the title line: the moved headings go to level 4.
        assert_eq!(chrome_heading_level(&[h(1), h(2)]), 4);
        assert_eq!(chrome_heading_level(&[marks.clone(), h(1), h(2)]), 4);
        // Text before it: the heading is counted, level 3 is enough.
        let text = Block::paragraph(vec![Inline::plain("x")]);
        assert_eq!(chrome_heading_level(&[text, h(1), h(2)]), 3);
        assert_eq!(chrome_heading_level(&[marks, h(1), h(1)]), 3);
    }
}
