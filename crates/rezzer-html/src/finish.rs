// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The one final pass over a body's blocks in output order (R1): it runs after every move of
//! blocks (the chrome move), so the heading slugs and the in-page link targets follow the
//! order the reader sees.
//!
//! It goes over the blocks twice, because a link can point forward. The first time it gives
//! the headings their slugs and notes the heading each id anchor stands under; the second
//! time it writes each in-page link as the fragment of that heading (plan Q4):
//!
//! - an id in or on a heading: that heading's slug
//! - an id after a heading or a chrome section title: the nearest one before it in output
//!   order. Ids with no content between them and the next heading (`<a name="x"></a><h2>`,
//!   `<section id="x"><h2>`) name that heading; after a move a chrome section's title is never
//!   named this way (it stands where the chrome was put, not where the id stands in the page)
//! - an id before any heading, `#`, `#top` (no element with that id), an empty `href` and a
//!   text fragment (`#:~:text=`): the first heading; with no heading at all the link text
//!   stays as text, with no loss. When the chrome was moved after the main content, no
//!   heading or section of the moved chrome is the first heading: the top of the page is the
//!   main content
//! - a fragment that names no element: the link text stays as text, counted as broken

use std::collections::{BTreeMap, BTreeSet};

use htmlparts::NodeId;
use rezzer_model::{Anchor, Block, Inline, plain_text};

use crate::chrome::CHROME;
use crate::links::{IdTargets, NAMED_BROKEN, element_part, named};
use crate::notes;
use crate::{BodyState, work};

/// What the pass found about the in-page links.
#[derive(Debug, Default)]
pub(crate) struct LinkFacts {
    /// In-page links whose fragment names no element: written as text.
    pub(crate) broken: u32,
    /// The first [`NAMED_BROKEN`] different broken fragments, as the loss names them.
    pub(crate) first: Vec<String>,
    /// In-page links whose target was claimed but whose mark the element limit dropped:
    /// written as text, never counted as broken.
    pub(crate) left_limit: u32,
    /// In-page links whose target is in the tree but the read never reached, by that element
    /// (the caller tells why: hidden, not read yet, a limit): written as text, never broken.
    pub(crate) left_at: BTreeMap<NodeId, u32>,
    /// In-page links past the check cap: counted, never looked up, written as text.
    pub(crate) unchecked: u32,
    /// In-page links whose target has no heading of its own and stands after a heading of
    /// another section (see [`crate::page::Scan::astray`]): written as text.
    pub(crate) astray: u32,
    /// In-page links looked up so far (the ones that count against the cap).
    checked: usize,
    /// For each fragment the link list asked for (see [`Plan::want`]): the slug of the
    /// heading its links land on. A fragment whose links stay text is not here.
    pub(crate) landed: BTreeMap<String, String>,
    /// The slug each chrome section got, by its reserved name (`chrome:outside`,
    /// `chrome:<n>`), which its anchor held until the pass.
    pub(crate) sections: BTreeMap<String, String>,
}

/// What the caller asks of the final pass besides the anchors.
#[derive(Debug, Default)]
pub(crate) struct Plan {
    /// The most in-page links looked up; the rest are left unchecked.
    pub(crate) max_internal: usize,
    /// The fragments of the in-page links in the link list, whose landing the pass reports.
    pub(crate) want: BTreeSet<String>,
    /// The chrome was moved after the main content: no heading or section from the first
    /// chrome section on is the top of the page.
    pub(crate) chrome_moved: bool,
    /// The body is a fragment of a larger document (an HTML block of a Markdown file): the
    /// document around it may hold what a link names. A link whose fragment names no element
    /// of the body, `#`, `#top`, and a link to an element before the body's first heading are
    /// left as written, as the document's own links are, never counted as broken.
    pub(crate) outside: bool,
    /// With `outside`: the slug of the document's last heading before the body. A link to an
    /// element of the body before its first heading lands on it; with none, the link text
    /// stays text (as on a page without headings). Never `#<id>` as written: the document
    /// may have a heading whose slug spells the same.
    pub(crate) heading_before: Option<String>,
}

/// The next thing a frame gives.
enum Next<'a> {
    Block(&'a mut Block),
    Item(&'a mut Vec<Block>),
}

/// What the pass is in: a list of blocks, or the items of a list.
enum Frame<'a> {
    Blocks(std::slice::IterMut<'a, Block>),
    Items(std::slice::IterMut<'a, Vec<Block>>),
}

/// Calls `f` on every block in output order, with a stack, so nesting of any depth cannot
/// overflow. `f` sees a container before what it holds.
pub(crate) fn each_block(blocks: &mut [Block], f: &mut dyn FnMut(&mut Block)) {
    let mut stack = vec![Frame::Blocks(blocks.iter_mut())];
    loop {
        let next = match stack.last_mut() {
            None => break,
            Some(Frame::Blocks(it)) => it.next().map(Next::Block),
            Some(Frame::Items(it)) => it.next().map(Next::Item),
        };
        let block = match next {
            None => {
                stack.pop();
                continue;
            }
            Some(Next::Item(item)) => {
                stack.push(Frame::Blocks(item.iter_mut()));
                continue;
            }
            Some(Next::Block(b)) => b,
        };
        work::add(1);
        f(block);
        match block {
            Block::Section { blocks, .. }
            | Block::Quote { blocks, .. }
            | Block::Callout { blocks, .. } => stack.push(Frame::Blocks(blocks.iter_mut())),
            Block::List { items, .. } => stack.push(Frame::Items(items.iter_mut())),
            _ => {}
        }
    }
}

/// The inline lists of a block's own text: a paragraph's, a heading's, a task's, each cell's.
pub(crate) fn each_line(block: &mut Block, f: &mut dyn FnMut(&mut Vec<Inline>)) {
    match block {
        Block::Paragraph { inlines, .. }
        | Block::Heading { inlines, .. }
        | Block::Task { inlines, .. } => f(inlines),
        Block::Table { rows, .. } => rows.iter_mut().flatten().for_each(|c| f(&mut c.inlines)),
        _ => {}
    }
}

/// The fields whose control has no mark in the text (`placeable` leaves out the hidden
/// inputs, which have none by design), as one Info loss that counts them and names the first
/// few. A field gets no mark when its control stands in a part of the page that is not shown,
/// or when a cap or a stop cut the read before its place; the loss names neither cause.
pub(crate) fn unplaced_fields(
    blocks: &mut [Block],
    fields: &[rezzer_model::FormField],
    placeable: &[bool],
    l: &mut crate::losses::Losses,
) {
    /// The field anchors one loss names. Reason: as the archive's part losses, a few say
    /// where to look and the count says how many.
    const NAMED: usize = 5;
    if !placeable.iter().any(|p| *p) {
        return;
    }
    let mut placed: Vec<String> = Vec::new();
    each_block(blocks, &mut |b| {
        each_line(b, &mut |line| marks(line, &mut placed));
    });
    let placed: std::collections::HashSet<&str> = placed
        .iter()
        .map(String::as_str)
        .filter(|a| a.starts_with("field:"))
        .collect();
    let missing: Vec<&str> = fields
        .iter()
        .zip(placeable)
        .filter(|(f, p)| {
            work::add(1);
            **p && !placed.contains(f.anchor.0.as_str())
        })
        .map(|(f, _)| f.anchor.0.as_str())
        .collect();
    if missing.is_empty() {
        return;
    }
    let n = missing.len();
    let mut named = missing[..n.min(NAMED)].join(", ");
    if n > NAMED {
        named.push_str(&format!(" and {} more", n - NAMED));
    }
    let what = if n == 1 {
        format!(
            "1 form field not placed: no mark in the text shows where its control stands; it is \
             listed with the form fields: {named}"
        )
    } else {
        format!(
            "{n} form fields not placed: no mark in the text shows where their controls stand; \
             they are listed with the form fields: {named}"
        )
    };
    l.info(
        crate::losses::FORMS,
        what,
        rezzer_model::LossReason::Unsupported,
    );
}

/// The anchors of the marks in `list` and its link texts, in order. Link texts nest at most
/// [`crate::map::MAX_NEST`] levels, which bounds the recursion.
fn marks(list: &[Inline], out: &mut Vec<String>) {
    for i in list {
        work::add(1);
        match i {
            Inline::AnchorMark { anchor } => out.push(anchor.0.clone()),
            Inline::Link { inlines, .. } => marks(inlines, out),
            _ => {}
        }
    }
}

fn block_anchor(b: &Block) -> Option<&str> {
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
        | Block::Rule { anchor, .. }
        | Block::ModelRead { anchor, .. }
        | Block::Task { anchor, .. } => anchor.as_ref().map(|a| a.0.as_str()),
    }
}

/// Where the id anchors stand: anchor -> the slug of the heading it is under (`None`: before
/// any heading), and the first heading's slug.
#[derive(Default)]
struct Places {
    at: BTreeMap<String, Option<String>>,
    first: Option<String>,
    /// The slug of the last heading or titled section in output order.
    last: Option<String>,
    /// The anchors that landed on the heading after them (marks directly before a heading),
    /// not on the one before.
    forward: BTreeSet<String>,
    /// The slug each chrome section got, by its reserved name.
    sections: BTreeMap<String, String>,
}

/// The first pass: heading slugs in output order, and the place of each id anchor that starts
/// with `ids` (`id:<anchor_prefix>`).
///
/// An anchor lands on the nearest heading before it (Q4), with one refinement where a browser
/// shows the target at the top of the next section: a paragraph that holds only marks and
/// stands directly before a heading (no content between them) lands on that heading. This is
/// how an `a name` before a heading (`<a name="x"></a><h2>`) and an ancestor id of a heading
/// (`<section id="x"><h2>`, whose id the walk puts before the heading) are read. An anchor
/// that would land on the heading before it, while that heading stands in a section that does
/// not hold the target (a `section` with no heading of its own after another section's last
/// heading), lands nowhere: its links stay text (see [`crate::page::Scan::astray`]).
///
/// In a fragment (`outside`) the reader's own `Footnotes` section gets no slug and no anchor:
/// the caller moves its definitions into the document's footnotes.
fn slugs(
    blocks: &mut [Block],
    state: &mut BodyState,
    ids: &str,
    chrome_moved: bool,
    outside: bool,
) -> Places {
    let mut places = Places::default();
    // Once a moved chrome section is met, everything after it is chrome (the trailing section).
    let mut in_chrome = false;
    let mut current: Option<String> = None;
    // Anchors of paragraphs that hold only marks: they name the next heading when no content
    // comes before it.
    let mut waiting: Vec<String> = Vec::new();
    each_block(blocks, &mut |block| {
        // A chrome section carries its reserved name until here (`chrome:<n>`), and so does
        // the reader's own `Footnotes` section.
        let reserved = match block {
            Block::Section {
                title: Some(_),
                anchor: Some(a),
                ..
            } if a.0.starts_with(CHROME) || a.0 == notes::SECTION_ANCHOR => Some(a.0.clone()),
            _ => None,
        };
        // After a move a chrome section stands where the chrome was put, not where the page
        // shows it: an id waiting before it does not name it, and it is not the top. The
        // footnotes always stand where the reader put them, at the end.
        let moved = reserved
            .as_deref()
            .is_some_and(|r| chrome_moved || r == notes::SECTION_ANCHOR);
        let slug = match block {
            Block::Heading {
                inlines, anchor, ..
            } => {
                let slug = state.slugs.unique(&plain_text(inlines));
                *anchor = Some(Anchor(format!("h:{slug}")));
                Some(slug)
            }
            Block::Section { title, anchor, .. } => match (title.as_deref(), anchor.as_ref()) {
                (Some(t), None) => {
                    let slug = state.slugs.unique(t);
                    *anchor = Some(Anchor(format!("h:{slug}")));
                    Some(slug)
                }
                (Some(_), Some(_))
                    if outside && reserved.as_deref() == Some(notes::SECTION_ANCHOR) =>
                {
                    *anchor = None;
                    None
                }
                (Some(t), Some(_)) if reserved.is_some() => {
                    let slug = state.slugs.unique(t);
                    *anchor = Some(Anchor(format!("h:{slug}")));
                    if let Some(r) = &reserved {
                        places.sections.insert(r.clone(), slug.clone());
                    }
                    Some(slug)
                }
                (_, Some(a)) => a.0.strip_prefix("h:").map(str::to_string),
                (None, None) => None,
            },
            _ => None,
        };
        let only_marks = match block {
            Block::Paragraph { inlines, .. } => inlines
                .iter()
                .all(|i| matches!(i, Inline::AnchorMark { .. })),
            _ => false,
        };
        let content = match block {
            // Containers show nothing of their own; what they hold decides.
            Block::Section { .. } | Block::Quote { .. } | Block::List { .. } => false,
            Block::Callout { title, .. } => title.is_some(),
            Block::Paragraph { .. } => !only_marks,
            _ => true,
        };
        in_chrome |= moved;
        if let Some(s) = &slug {
            if !in_chrome {
                places.first.get_or_insert_with(|| s.clone());
            }
            let named = if moved {
                current.clone()
            } else {
                Some(s.clone())
            };
            for a in waiting.drain(..) {
                if !moved {
                    places.forward.insert(a.clone());
                }
                places.at.insert(a, named.clone());
            }
            current = Some(s.clone());
        } else if content {
            for a in waiting.drain(..) {
                places.at.insert(a, current.clone());
            }
        }
        let mut found: Vec<String> = Vec::new();
        if let Some(a) = block_anchor(block)
            && a.starts_with(ids)
        {
            found.push(a.to_string());
        }
        each_line(block, &mut |list| marks(list, &mut found));
        found.retain(|a| a.starts_with(ids));
        if only_marks {
            waiting.extend(found);
        } else {
            for a in found {
                places.at.insert(a, current.clone());
            }
        }
    });
    for a in waiting {
        places.at.insert(a, current.clone());
    }
    places.last = current;
    places
}

/// The second pass's view: the ids and where they stand.
struct Resolver<'a> {
    targets: &'a IdTargets,
    places: &'a Places,
    plan: &'a Plan,
}

impl Resolver<'_> {
    /// The slug an in-page link with this fragment lands on; `None` when it stays text
    /// (counted in `facts` when the fragment names no element).
    fn land(&self, fragment: &str, facts: &mut LinkFacts) -> Option<String> {
        let element = element_part(fragment);
        if !element.is_empty()
            && let Some(anchor) = self.targets.find(element)
        {
            return match self.places.at.get(&anchor.0) {
                // The heading before names a section that does not hold the target: a wrong
                // place is worse than the link text alone.
                Some(Some(_))
                    if !self.places.forward.contains(&anchor.0)
                        && self.targets.is_astray(element) =>
                {
                    facts.astray = facts.astray.saturating_add(1);
                    None
                }
                Some(Some(slug)) => Some(slug.clone()),
                Some(None) if self.plan.outside => self.plan.heading_before.clone(),
                Some(None) => self.places.first.clone(),
                // Claimed, but the element limit dropped its mark.
                None => {
                    facts.left_limit = facts.left_limit.saturating_add(1);
                    None
                }
            };
        }
        if !element.is_empty()
            && let Some(node) = self.targets.node_of(element)
        {
            // In the page, but the read never reached it.
            let n = facts.left_at.entry(node).or_insert(0);
            *n = n.saturating_add(1);
            return None;
        }
        if self.plan.outside {
            return Some(fragment.to_string());
        }
        let directive = element.len() != fragment.len();
        if element.is_empty() || directive || element.eq_ignore_ascii_case("top") {
            return self.places.first.clone();
        }
        facts.broken = facts.broken.saturating_add(1);
        if facts.first.len() < NAMED_BROKEN {
            let name = named(fragment);
            if !facts.first.contains(&name) {
                facts.first.push(name);
            }
        }
        None
    }

    /// Writes the in-page links of `list` as heading fragments, or as their text. Link texts
    /// nest at most [`crate::map::MAX_NEST`] levels, which bounds the recursion.
    fn rewrite(&self, list: &mut Vec<Inline>, facts: &mut LinkFacts) {
        if !list.iter().any(|i| matches!(i, Inline::Link { .. })) {
            return;
        }
        let old = std::mem::take(list);
        list.reserve(old.len());
        for mut inline in old {
            work::add(1);
            if let Inline::Link {
                target,
                internal,
                inlines,
                ..
            } = &mut inline
            {
                self.rewrite(inlines, facts);
                if *internal && let Some(fragment) = target.strip_prefix('#') {
                    if facts.checked >= self.plan.max_internal {
                        facts.unchecked = facts.unchecked.saturating_add(1);
                        list.append(inlines);
                        continue;
                    }
                    facts.checked += 1;
                    match self.land(fragment, facts) {
                        Some(slug) => {
                            if self.plan.want.contains(fragment)
                                && !facts.landed.contains_key(fragment)
                            {
                                facts.landed.insert(fragment.to_string(), slug.clone());
                            }
                            *target = format!("#{slug}");
                        }
                        None => {
                            list.append(inlines);
                            continue;
                        }
                    }
                }
            }
            list.push(inline);
        }
    }
}

/// Gives every heading the anchor `h:<slug>` in output order, with slugs from `state`, so they
/// stay unique across all bodies of one document; a section with a title and no anchor, and a
/// chrome section (its anchor a reserved `chrome:` name, which the slug replaces; see
/// [`LinkFacts::sections`]), get the slug of their title the same way. `h:` anchors never take
/// `anchor_prefix`. Then writes each in-page link (`internal: true`, target `#<fragment>`) as
/// the fragment of the heading its target stands under, or as its text (see the module).
pub(crate) fn finish(
    blocks: &mut [Block],
    targets: &IdTargets,
    state: &mut BodyState,
    anchor_prefix: &str,
    plan: &Plan,
) -> LinkFacts {
    let ids = format!("id:{anchor_prefix}");
    let places = slugs(blocks, state, &ids, plan.chrome_moved, plan.outside);
    if let Some(last) = &places.last {
        state.heading_before = Some(last.clone());
    }
    let resolver = Resolver {
        targets,
        places: &places,
        plan,
    };
    let mut facts = LinkFacts {
        sections: places.sections.clone(),
        ..LinkFacts::default()
    };
    each_block(blocks, &mut |block| {
        each_line(block, &mut |list| resolver.rewrite(list, &mut facts));
    });
    facts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_claimed_id_whose_mark_was_dropped_is_left_out_not_broken() {
        let wanted: std::collections::BTreeSet<String> = ["x".to_string()].into();
        let present = [("x".to_string(), NodeId(0))].into();
        let mut targets = IdTargets::new(wanted, present, "");
        // Claimed by the mapping, but the element limit stopped it before the mark was
        // written: no block holds `id:x`.
        assert!(targets.claim("x").is_some());
        let mut blocks = vec![
            Block::Heading {
                level: 1,
                inlines: vec![Inline::plain("T")],
                anchor: None,
            },
            Block::paragraph(vec![Inline::Link {
                target: "#x".into(),
                title: None,
                internal: true,
                wiki: false,
                inlines: vec![Inline::plain("l")],
            }]),
        ];
        let facts = finish(
            &mut blocks,
            &targets,
            &mut BodyState::default(),
            "",
            &Plan {
                max_internal: usize::MAX,
                ..Plan::default()
            },
        );
        assert_eq!((facts.broken, facts.left_limit), (0, 1));
        assert!(facts.left_at.is_empty());
        assert_eq!(blocks[1], Block::paragraph(vec![Inline::plain("l")]));
    }

    /// A heading, a paragraph holding only the mark of `x`, then `section`; a link to `x`.
    fn before_section(section: Block, chrome_moved: bool) -> (Vec<Block>, LinkFacts) {
        let wanted: BTreeSet<String> = ["x".to_string()].into();
        let present = [("x".to_string(), NodeId(0))].into();
        let mut targets = IdTargets::new(wanted, present, "");
        let mark = targets.claim("x").expect("claimed");
        let mut blocks = vec![
            Block::Heading {
                level: 1,
                inlines: vec![Inline::plain("T")],
                anchor: None,
            },
            Block::paragraph(vec![Inline::AnchorMark { anchor: mark }]),
            section,
            Block::paragraph(vec![Inline::Link {
                target: "#x".into(),
                title: None,
                internal: true,
                wiki: false,
                inlines: vec![Inline::plain("l")],
            }]),
        ];
        let facts = finish(
            &mut blocks,
            &targets,
            &mut BodyState::default(),
            "",
            &Plan {
                max_internal: usize::MAX,
                chrome_moved,
                ..Plan::default()
            },
        );
        (blocks, facts)
    }

    fn link_target(blocks: &[Block]) -> String {
        match &blocks[3] {
            Block::Paragraph { inlines, .. } => match &inlines[0] {
                Inline::Link { target, .. } => target.clone(),
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_titled_section_that_is_no_chrome_takes_the_ids_before_it() {
        let section = |anchor: Option<&str>| Block::Section {
            kind: rezzer_model::SectionKind::Other,
            title: Some("S".into()),
            anchor: anchor.map(|a| Anchor(a.into())),
            blocks: vec![Block::paragraph(vec![Inline::plain("s")])],
        };
        // Not chrome: it takes the waiting id, after a move too.
        for moved in [false, true] {
            let (blocks, facts) = before_section(section(None), moved);
            assert_eq!(link_target(&blocks), "#s", "moved {moved}");
            assert!(facts.sections.is_empty());
        }
        // A chrome section wrapped in place takes it too, and reports its slug.
        let (blocks, facts) = before_section(section(Some("chrome:1")), false);
        assert_eq!(link_target(&blocks), "#s");
        assert_eq!(
            facts.sections.get("chrome:1").map(String::as_str),
            Some("s")
        );
        // After a move it does not: the id falls to the heading before it.
        let (blocks, facts) = before_section(section(Some("chrome:1")), true);
        assert_eq!(link_target(&blocks), "#t");
        assert_eq!(
            facts.sections.get("chrome:1").map(String::as_str),
            Some("s")
        );
        match &blocks[2] {
            Block::Section { anchor, .. } => assert_eq!(anchor, &Some(Anchor("h:s".into()))),
            other => panic!("{other:?}"),
        }
    }
}
