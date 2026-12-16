// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The hidden check: which nodes of a page a browser does not show.
//!
//! Three kinds of node are told apart:
//!
//! - Author-hidden: the `hidden` attribute (not `hidden="until-found"`, which is findable
//!   content), an inline `style` or a style sheet rule that hides (see [`crate::style_sheet`]),
//!   a `dialog` without `open`, `noembed`, `noframes` outside a frameset page, and the light
//!   children of a shadow host that no `slot` takes (or whose slot is hidden). These are left
//!   out, counted (the outermost element of each hidden part once) and the first part with
//!   text is named. Raw text that holds markup (a `<` or a `&` as characters, in an
//!   `iframe`, `noembed`, `noframes`, `xmp`, `plaintext`, `textarea` or `title`, see
//!   [`Tree::holds_raw_text`]) never names a part.
//! - Not content: `head`, `script`, `style`, `template`, `title`, `input type=hidden`, `param`,
//!   `datalist`, `area` and `rp`, SVG `script` and `style`, and everything inside an element
//!   whose content never shows as text ([`Tree::hides_text`]) but the raw text of that
//!   element itself. Left out like hidden content, but never counted and never
//!   named, so a script's text (a session token) never reaches a loss text.
//! - Never hidden: a `math` element, everything inside it, and the path to it: each ancestor
//!   from the nearest block (included) down to the `math` ignores its own hiding cue
//!   (MediaWiki hides the MathML of every formula behind a picture; the display form wraps it
//!   in a hidden `div`, which is that block). Only the path is shown: every other child of a
//!   path element whose cue was ignored stays hidden, and all such children of one element
//!   are one hidden part (counted once, named); a
//!   `noscript` element (scripts never run, so its content is what a reader sees; what the
//!   author hid inside it stays hidden); the targets the caller keeps (the in-page targets of
//!   links, so a skip link's target is kept); and the `html` and `body` elements, where a
//!   hiding rule is a script's anti-flicker pattern that would drop the whole page (such a
//!   page is flagged, see [`Hidden::page_root_hidden`]). `aria-hidden` and the
//!   visually-hidden clip pattern hide nothing from a reader and are not read. In a frameset
//!   page a `noframes` whose content the parser read again as HTML is content wherever it
//!   sits, also in `head`; one whose content stayed raw text (inside that content) is left
//!   out like content that is not content and counted in [`Hidden::noframes_raw`]. Raw text
//!   is never shown inside a `math` element either.
//!
//! A style sheet applies in its scope only: a sheet with `scope: None` to the document tree,
//! one with a shadow root to that shadow tree. Light children of a host are in the host's
//! tree, so a shadow root's sheet does not reach them, and a document sheet does not reach
//! into a shadow tree. A slot that takes light children does not show its own children (its
//! fallback): they are left out like content that is not content, never counted or named, as
//! a browser never renders them.
//!
//! An element whose sheet check stopped at a cap (`css_checks`, `css_keys`, or the page's
//! budget of sheet probes, `css_probes`) is kept, counted in [`Hidden::not_checked`] and
//! recorded in [`Hidden::cut`]: "hiding not checked", never "visible for sure". A cap is
//! recorded only when no other sheet decided the element.
//!
//! Below the depth cap (see `Caps::max_depth`) the tree is flat, and the walk reads each
//! lifted node's state from its parent in the page. A node lifted out of a shadow tree keeps
//! its scope ([`Tree::lifted_scope`]) and a light child of a flattened host its slot
//! ([`Tree::lifted_slot`]), so both read as above the cap. One thing is not kept there: the
//! math path is found on the flat tree, so a MediaWiki wrapper lifted below the cap is hidden
//! (counted and named, not silent).
//!
//! The walk visits every node reachable from the document once (shadow roots included,
//! template contents never) plus each shadow tree once more to find its slots, and charges
//! one work step per visit; the sheet checks are charged by the sheets.

use std::collections::{BTreeMap, BTreeSet};

use crate::tree::inline;
use crate::walk::assign;
use crate::{CapHit, NodeId, NodeKind, Ns, StyleSheet, Tree, inline_style_hides, record_at, work};

/// Characters of the first hidden passage kept for its name. Reason: the name only has to
/// let a reader find the passage in the page; 80 characters are about one line of text, and
/// the loss text stays short. A longer passage is cut and ends with "...".
const FIRST_TEXT_CHARS: usize = 80;

/// A style sheet with the tree it applies to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopedSheet {
    pub sheet: StyleSheet,
    /// The shadow root whose tree the sheet styles; `None` for the document.
    pub scope: Option<NodeId>,
    /// A sheet of a frameset page's `noframes` content (its `style` elements, which a
    /// browser that shows the frames never reads): it styles the nodes of that content only
    /// ([`Tree::from_noframes`]), together with the document's sheets. Its `scope` is `None`.
    pub noframes: bool,
}

/// The answer of [`hidden`] for one page.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hidden {
    /// One flag per node of the arena.
    marks: Vec<bool>,
    count: u32,
    with_text: u32,
    first_text: Option<String>,
    not_checked: u32,
    page_root: bool,
    checks: u64,
    cut: Vec<CapHit>,
    noframes_raw: u32,
    /// Parts with no plain text whose raw text holds markup (see [`Hidden::parts_with_markup`]).
    with_markup: u32,
}

impl Hidden {
    /// True when the node is left out: author-hidden, not content, or below such a node.
    /// Nodes the walk never reaches (template contents, nodes off the page) are false.
    pub fn is_hidden(&self, id: NodeId) -> bool {
        self.marks.get(id.0 as usize).copied().unwrap_or(false)
    }

    /// The text of the first author-hidden part that has text, in document order, with its
    /// white space folded and cut at 80 characters (then ending with "..."). Text of
    /// elements that are not content (a `script` inside the part) is never in it.
    pub fn first_hidden_text(&self) -> Option<String> {
        self.first_text.clone()
    }

    /// The author-hidden parts: each outermost author-hidden node once.
    pub fn count(&self) -> u32 {
        self.count
    }

    /// The author-hidden parts that hold text (not white space only, not the text of
    /// elements that are not content): at most [`Hidden::count`]. A part without text is an
    /// empty element, a picture or an icon sprite.
    pub fn parts_with_text(&self) -> u32 {
        self.with_text
    }

    /// Elements whose style sheet check stopped at a cap before it was complete. They are
    /// kept; the caller reports them as "hiding not checked".
    pub fn not_checked(&self) -> u32 {
        self.not_checked
    }

    /// True when a rule, an inline style or the `hidden` attribute would hide the `html` or
    /// `body` element (or a check of one stopped early). It is not applied; the caller counts
    /// the page once more among the unmatched hiding rules.
    pub fn page_root_hidden(&self) -> bool {
        self.page_root
    }

    /// `noframes` elements of a frameset page whose content was not read again as HTML (one
    /// inside the content of another; see [`Tree::holds_raw_text`]) and that hold more than
    /// white space. Left out like content that is not content: never shown, never named.
    pub fn noframes_raw(&self) -> u32 {
        self.noframes_raw
    }

    /// The author-hidden parts that hold no text but raw text with markup in it (a
    /// `noembed` with tags in it): their text is not read, so the part is not named, but it
    /// is not empty either.
    pub fn parts_with_markup(&self) -> u32 {
        self.with_markup
    }

    /// Keys looked up and rules tested in the style sheets, for the caller's work budget.
    pub fn checks(&self) -> u64 {
        self.checks
    }

    /// The caps reached, each recorded only for an element whose answer stayed incomplete:
    /// `css_checks` (`dropped` counts the elements), `css_keys` (`value` is the most keys one
    /// element had, `dropped` the keys not looked up, summed), `css_probes` (the page's
    /// budget of sheet probes, `Caps::max_nodes`; `dropped` counts the elements) and
    /// `stopped` (elements not probed after a stop of [`hidden_with`]; `dropped` counts them).
    pub fn cut(&self) -> &[CapHit] {
        &self.cut
    }
}

/// What a node is under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Under {
    Shown,
    /// Inside the author-hidden part with this number.
    Author(u32),
    /// Inside an element that is not content.
    Quiet,
}

/// Where a light child of a shadow host goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Slotted {
    /// Not a light child of a host with a shadow root.
    No,
    To(NodeId),
    Nowhere,
}

/// What a node passes to its children.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Inherit {
    under: Under,
    /// A path element above ignored its own hiding cue for a `math` below: children off the
    /// math path are hidden, as the part with this number (in `Walk::lazy`).
    pending: Option<usize>,
    in_math: bool,
    /// Inside an element whose content never shows as text ([`Tree::hides_text`]): every
    /// element below is not content, and so is every text but the raw text of the element
    /// itself (which the markup rule keeps from naming a part).
    text_off: bool,
}

struct Entry {
    id: NodeId,
    inherit: Inherit,
    scope: Option<NodeId>,
    slotted: Slotted,
}

/// The state of one walk besides the answer.
struct Walk {
    /// Part numbers of the pending cues, given when the first child off the path is found.
    lazy: Vec<Option<u32>>,
    /// Whether each part has text yet.
    texty: Vec<bool>,
    /// Whether each part has raw text with markup.
    markup: Vec<bool>,
    first_root: Option<u32>,
    first_len: usize,
    first_full: bool,
    /// Sheet probes so far, and the page's budget.
    probes: usize,
    budget: usize,
    /// `noframes` elements left out for their raw text, until text in them is found (then
    /// counted once in [`Hidden::noframes_raw`]).
    raw: BTreeSet<NodeId>,
}

impl Walk {
    fn new_part(&mut self, out: &mut Hidden) -> u32 {
        let r = out.count;
        out.count = out.count.saturating_add(1);
        self.texty.push(false);
        self.markup.push(false);
        r
    }

    fn pending_part(&mut self, slot: usize, out: &mut Hidden) -> u32 {
        if let Some(r) = self.lazy.get(slot).copied().flatten() {
            return r;
        }
        let r = self.new_part(out);
        if let Some(l) = self.lazy.get_mut(slot) {
            *l = Some(r);
        }
        r
    }

    /// Notes the text of part `r`: counts the part as one with text, and collects the name.
    fn text(&mut self, r: u32, t: &str, out: &mut Hidden) {
        if t.trim().is_empty() {
            return;
        }
        if let Some(seen) = self.texty.get_mut(r as usize)
            && !*seen
        {
            *seen = true;
            out.with_text = out.with_text.saturating_add(1);
        }
        if self.first_full || self.first_root.is_some_and(|f| f != r) {
            return;
        }
        let buf = out.first_text.get_or_insert_with(String::new);
        self.first_root = Some(r);
        for w in t.split_whitespace() {
            if self.first_len > 0 {
                buf.push(' ');
                self.first_len += 1;
            }
            buf.push_str(w);
            self.first_len += w.chars().count();
            if self.first_len > FIRST_TEXT_CHARS {
                self.first_full = true;
                return;
            }
        }
    }
}

/// Finds the nodes of `tree` that a browser does not show. `keep` gets the `id` of an
/// element (and the `name` of an `a`) that would be hidden; true keeps it. `read_body`
/// passes the `#fragment` targets of the page's links.
///
/// Callers pass one sheet per scope: the text of every `style` element and style sheet part
/// of one tree joined, read with one [`crate::style_sheet`] call (`read_body` and the shadow
/// root task do so). Each element is probed once per sheet of its scope, so separate sheets
/// multiply the cost; the page's budget of probes (`Caps::max_nodes`, see [`Hidden::cut`])
/// bounds a caller that does not join them.
pub fn hidden(tree: &Tree, sheets: &[ScopedSheet], keep: &dyn Fn(&str) -> bool) -> Hidden {
    hidden_with(tree, sheets, keep, &mut || true)
}

/// [`hidden`] with a stop: `tick` is asked before each element until it returns false. From
/// then on no element is probed against the style sheets: each element a sheet of its scope
/// would have been asked about is kept, counted in [`Hidden::not_checked`] and recorded as
/// `CapHit "stopped"` (`dropped` counts them). The rest of the check goes on (the `hidden`
/// attribute, inline styles, elements that are not content), so a script's text never shows
/// because of a stop; that part is linear in the nodes.
pub fn hidden_with(
    tree: &Tree,
    sheets: &[ScopedSheet],
    keep: &dyn Fn(&str) -> bool,
    tick: &mut dyn FnMut() -> bool,
) -> Hidden {
    let mut stopped = false;
    let mut out = Hidden {
        marks: vec![false; tree.len()],
        ..Hidden::default()
    };
    let exempt = math_exempt(tree);
    let frameset = frameset_page(tree);
    let mut by_scope: BTreeMap<Option<NodeId>, Vec<&StyleSheet>> = BTreeMap::new();
    let mut noframes_sheets: Vec<&StyleSheet> = Vec::new();
    for s in sheets {
        if s.noframes {
            noframes_sheets.push(&s.sheet);
        } else {
            by_scope.entry(s.scope).or_default().push(&s.sheet);
        }
    }
    let none: Vec<&StyleSheet> = Vec::new();
    // The nodes of a frameset page's `noframes` content take the document's sheets and the
    // content's own; every other node only the document's.
    let with_noframes: Vec<&StyleSheet> = by_scope
        .get(&None)
        .into_iter()
        .flatten()
        .chain(&noframes_sheets)
        .copied()
        .collect();
    // Reason for the budget: with one sheet per scope an element is probed once, and a page
    // has at most `Caps::max_nodes` nodes, so a caller that joins its sheets never reaches
    // it; past it, k separate sheets cost what one sheet costs for `max_nodes` elements
    // (each probe is bounded by `Caps::max_css_checks`). All sheets of a page are built with
    // the same caps; the smallest value is taken.
    let budget = sheets.iter().map(|s| s.sheet.limits().2).min().unwrap_or(0);
    let mut w = Walk {
        lazy: Vec::new(),
        texty: Vec::new(),
        markup: Vec::new(),
        first_root: None,
        first_len: 0,
        first_full: false,
        probes: 0,
        budget,
        raw: BTreeSet::new(),
    };
    // What each parent of lifted nodes passed down (see `Tree::lifted`).
    let mut lost: BTreeMap<NodeId, Inherit> = BTreeMap::new();
    // Slots that take light children (above the depth cap; below it `Tree::filled_slots`).
    let mut filled: BTreeSet<NodeId> = BTreeSet::new();
    let mut stack = vec![Entry {
        id: tree.document(),
        inherit: Inherit {
            under: Under::Shown,
            pending: None,
            in_math: false,
            text_off: false,
        },
        scope: None,
        slotted: Slotted::No,
    }];
    // Light children of a host waiting for their slot, in reverse document order.
    let mut waiting: BTreeMap<NodeId, Vec<Entry>> = BTreeMap::new();
    while let Some(Entry {
        id,
        inherit,
        scope,
        slotted,
    }) = stack.pop().or_else(|| {
        // A slot the walk never met (none is expected): its light children still get their
        // answer.
        let (_, light) = waiting.pop_first()?;
        stack.extend(light);
        stack.pop()
    }) {
        work::add(1);
        // A node the depth cap lifted takes the state its parent in the page passed down.
        let inherit = match tree.lifted.get(&id) {
            Some(from) => lost.get(from).copied().unwrap_or(inherit),
            None => inherit,
        };
        let Inherit {
            mut under,
            mut pending,
            mut in_math,
            text_off,
        } = inherit;
        // A node the depth cap lifted out of a shadow tree keeps that tree's sheets, and a
        // light child of a flattened host the slot that takes it.
        let scope = tree.lifted_scope(id).or(scope);
        let slotted = match tree.lifted_slot(id) {
            Some(Some(s)) => Slotted::To(s),
            Some(None) => Slotted::Nowhere,
            None => slotted,
        };
        let in_scope = if scope.is_none() && !noframes_sheets.is_empty() && tree.from_noframes(id) {
            &with_noframes
        } else {
            by_scope.get(&scope).unwrap_or(&none)
        };
        match tree.kind(id) {
            NodeKind::Element(e) => {
                if !stopped && !tick() {
                    stopped = true;
                }
                let html = e.ns == Ns::Html;
                if text_off {
                    // An element inside a script, a style, a form value or raw text (an XHTML
                    // `iframe` or `textarea` holds elements): never shown, never named.
                    under = Under::Quiet;
                }
                if under == Under::Quiet
                    && !text_off
                    && frameset
                    && html
                    && e.local == "noframes"
                    && tree.reread.contains(&id)
                {
                    // A frameset page's only readable content, also when it sits in `head`.
                    under = Under::Shown;
                }
                let raw_noframes =
                    frameset && html && e.local == "noframes" && !tree.reread.contains(&id);
                if under == Under::Shown && (raw_noframes || (in_math && tree.hides_text(id))) {
                    // A frameset page's `noframes` whose content stayed raw text, and content
                    // that never shows as text inside a formula (where nothing else hides):
                    // never shown, never named. The `noframes` is counted (by its text,
                    // below).
                    under = Under::Quiet;
                    if raw_noframes {
                        w.raw.insert(id);
                    }
                } else if under != Under::Quiet
                    && ((html && not_content(&e.local, tree, id))
                        || (e.ns == Ns::Svg && matches!(e.local.as_str(), "script" | "style")))
                {
                    under = Under::Quiet;
                } else if under == Under::Shown && !in_math {
                    let on_path = exempt[id.0 as usize];
                    if let (Some(slot), false) = (pending, on_path) {
                        under = Under::Author(w.pending_part(slot, &mut out));
                    } else {
                        let own = if html && e.local == "noscript" {
                            false
                        } else if html && matches!(e.local.as_str(), "html" | "body") {
                            if !out.page_root && !stopped {
                                out.page_root = page_root_hides(tree, id, in_scope);
                            }
                            false
                        } else {
                            hides(tree, id, frameset, slotted, &out).unwrap_or_else(|| {
                                if stopped {
                                    not_probed(in_scope, &mut out);
                                    false
                                } else {
                                    sheets_hide(tree, id, in_scope, &mut w, &mut out)
                                }
                            })
                        };
                        // A fragment names an element of the document tree only.
                        if own && (scope.is_some() || !kept(tree, id, keep)) {
                            if on_path {
                                // Shown for the math below; its other children are not.
                                if pending.is_none() {
                                    w.lazy.push(None);
                                    pending = Some(w.lazy.len() - 1);
                                }
                            } else {
                                under = Under::Author(w.new_part(&mut out));
                            }
                        }
                    }
                }
                if e.ns == Ns::MathMl && e.local == "math" {
                    in_math = true;
                    pending = None;
                }
                if under != Under::Shown {
                    out.marks[id.0 as usize] = true;
                }
                // The fallback of a slot that takes light children is never rendered.
                let fallback_off = (filled.contains(&id) || tree.filled_slots.contains(&id))
                    && crate::walk::is_slot(tree, id);
                let inherit = Inherit {
                    under: if fallback_off && under == Under::Shown {
                        Under::Quiet
                    } else {
                        under
                    },
                    pending,
                    in_math,
                    text_off: text_off || tree.hides_text(id),
                };
                if tree.lifted_parents.contains(&id) {
                    lost.insert(id, inherit);
                }
                // Light children of a host: the slot each goes to. Nodes the depth cap lifted
                // into the host (below one of its light children) are not light children.
                let light: Vec<NodeId> = match e.shadow {
                    Some(_) => tree
                        .children(id)
                        .iter()
                        .copied()
                        .filter(|&c| tree.lifted_from(c).is_none())
                        .collect(),
                    None => Vec::new(),
                };
                let to_slot: BTreeMap<NodeId, NodeId> = match e.shadow {
                    Some(root) => {
                        let a = assign(tree, &light, root);
                        filled.extend(a.slots.keys().copied());
                        a.slots
                            .into_iter()
                            .flat_map(|(s, kids)| kids.into_iter().map(move |k| (k, s)))
                            .collect()
                    }
                    None => BTreeMap::new(),
                };
                // In the order a browser renders: the shadow tree first, each slot followed by
                // the light children it takes (they wait in `waiting` for it), then the light
                // children no slot takes. A slot is decided before its light children.
                let mut taken: Vec<Entry> = Vec::new();
                for &c in tree.children(id).iter().rev() {
                    let slotted = match e.shadow {
                        None => Slotted::No,
                        Some(_) if tree.lifted_from(c).is_some() => Slotted::No,
                        Some(_) => match to_slot.get(&c) {
                            Some(&s) => Slotted::To(s),
                            None => Slotted::Nowhere,
                        },
                    };
                    let entry = Entry {
                        id: c,
                        inherit,
                        scope,
                        slotted,
                    };
                    if matches!(slotted, Slotted::To(_)) {
                        taken.push(entry);
                    } else {
                        stack.push(entry);
                    }
                }
                // `taken` is in reverse document order: each slot's list stays so.
                for entry in taken {
                    if let Slotted::To(s) = entry.slotted {
                        waiting.entry(s).or_default().push(entry);
                    }
                }
                if let Some(light) = waiting.remove(&id) {
                    stack.extend(light);
                }
                if let Some(root) = e.shadow {
                    stack.push(Entry {
                        id: root,
                        inherit,
                        scope: Some(root),
                        slotted: Slotted::No,
                    });
                }
            }
            NodeKind::Text(t) => {
                let raw = tree.raw_text(id);
                if text_off && !raw {
                    // The text of a script or style (an SVG one too), or of an element inside
                    // a form value or raw text: never shown, never named.
                    under = Under::Quiet;
                }
                if raw
                    && !t.trim().is_empty()
                    && let Some(p) = tree.lifted_from(id).or_else(|| tree.parent(id))
                    && w.raw.remove(&p)
                {
                    out.noframes_raw = out.noframes_raw.saturating_add(1);
                }
                if under == Under::Shown && !in_math {
                    let off = pending.is_some() || unslotted(slotted, &out);
                    if off && t.trim().is_empty() {
                        // White space a browser drops anyway: left out, not counted.
                        out.marks[id.0 as usize] = true;
                        continue;
                    }
                    if let Some(slot) = pending {
                        under = Under::Author(w.pending_part(slot, &mut out));
                    } else if off {
                        under = Under::Author(w.new_part(&mut out));
                    }
                }
                if under != Under::Shown {
                    out.marks[id.0 as usize] = true;
                }
                // Raw text with markup in it (tags as characters, a script's text among
                // them) never names a hidden part; raw text without a `<` or `&` is plain
                // words and may.
                let markup = raw && t.contains(['<', '&']);
                match (under, markup) {
                    (Under::Author(r), false) => w.text(r, t, &mut out),
                    (Under::Author(r), true) if !t.trim().is_empty() => {
                        if let Some(m) = w.markup.get_mut(r as usize) {
                            *m = true;
                        }
                    }
                    _ => {}
                }
            }
            NodeKind::Document => {
                if under != Under::Shown {
                    out.marks[id.0 as usize] = true;
                }
                for &c in tree.children(id).iter().rev() {
                    stack.push(Entry {
                        id: c,
                        inherit: Inherit {
                            under,
                            pending,
                            in_math,
                            text_off,
                        },
                        scope,
                        slotted: Slotted::No,
                    });
                }
            }
            NodeKind::Doctype { .. } | NodeKind::ProcessingInstruction { .. } => {
                if under != Under::Shown {
                    out.marks[id.0 as usize] = true;
                }
            }
        }
    }
    out.with_markup = w
        .markup
        .iter()
        .zip(&w.texty)
        .map(|(&m, &t)| u32::from(m && !t))
        .sum();
    if w.first_full
        && let Some(buf) = out.first_text.as_mut()
    {
        *buf = buf.chars().take(FIRST_TEXT_CHARS).collect::<String>() + "...";
    }
    out
}

/// An element the sheets of its scope were not asked about because the check stopped: kept,
/// counted as not checked and recorded as `stopped`.
fn not_probed(sheets: &[&StyleSheet], out: &mut Hidden) {
    if sheets.is_empty() {
        return;
    }
    out.not_checked = out.not_checked.saturating_add(1);
    record_at(&mut out.cut, "stopped", 0, 0, None, 0, 1, 0);
}

/// True when a light child is not shown: no slot takes it, or its slot is hidden.
fn unslotted(slotted: Slotted, out: &Hidden) -> bool {
    match slotted {
        Slotted::No => false,
        Slotted::Nowhere => true,
        Slotted::To(s) => out.is_hidden(s),
    }
}

/// Whether the element is hidden by its own cues or those of an ancestor, without style
/// sheets: the per-element rules of [`hidden`] ([`hides`], elements that are not content),
/// read up the ancestors, so the work is the depth of the element (and the bytes of the
/// `style` attributes on the way). As in [`hidden`], cues on `html` and `body` are not read
/// and `noscript` is shown. Not read here: style sheets, shadow slots, the math path and kept
/// targets.
pub(crate) fn hidden_by_own_cues(tree: &Tree, id: NodeId) -> bool {
    let frameset = frameset_page(tree);
    let none = Hidden::default();
    let mut at = Some(id);
    while let Some(n) = at {
        work::add(1);
        if let Some(e) = tree.element(n) {
            // An inline style is read in time linear in its bytes: counted so.
            work::add(tree.attr(n, "style").map_or(0, |v| v.len() as u64));
            let html = e.ns == Ns::Html;
            let read = !(html && matches!(e.local.as_str(), "html" | "body" | "noscript"));
            if read
                && ((html && not_content(&e.local, tree, n))
                    || hides(tree, n, frameset, Slotted::No, &none) == Some(true))
            {
                return true;
            }
        }
        at = tree.parent(n);
    }
    false
}

/// The element's own hiding cues apart from style sheets: `Some(true)` when one hides it,
/// `None` when only the sheets can tell.
fn hides(tree: &Tree, id: NodeId, frameset: bool, slotted: Slotted, out: &Hidden) -> Option<bool> {
    let e = tree.element(id)?;
    let html = e.ns == Ns::Html;
    let attr = |n: &str| {
        e.attrs
            .iter()
            .find(|(k, _)| k == n)
            .map(|(_, v)| v.as_str())
    };
    let hit = unslotted(slotted, out)
        || (html && attr("hidden").is_some_and(|v| !v.eq_ignore_ascii_case("until-found")))
        || attr("style").is_some_and(inline_style_hides)
        || (html
            && match e.local.as_str() {
                "dialog" => attr("open").is_none(),
                "noembed" => true,
                "noframes" => !frameset || !tree.reread.contains(&id),
                _ => false,
            });
    hit.then_some(true)
}

/// Asks the sheets of the element's scope, within the page's budget of probes. An
/// incomplete answer keeps the element and is counted; its caps are recorded only then.
fn sheets_hide(
    tree: &Tree,
    id: NodeId,
    sheets: &[&StyleSheet],
    w: &mut Walk,
    out: &mut Hidden,
) -> bool {
    let Some(e) = tree.element(id) else {
        return false;
    };
    if sheets.is_empty() {
        return false;
    }
    let attrs: Vec<(&str, &str)> = e
        .attrs
        .iter()
        .map(|(n, v)| (n.as_str(), v.as_str()))
        .collect();
    // The caps this element reached: (max_checks, max_keys, keys dropped), and the budget.
    let mut checks_cap: Option<usize> = None;
    let mut keys_cap: Option<(usize, u32)> = None;
    let mut over_budget = false;
    for s in sheets {
        if w.probes >= w.budget {
            over_budget = true;
            break;
        }
        w.probes += 1;
        let got = s.hides_counted(&e.local, &attrs, &mut out.checks);
        if got.hidden {
            return true;
        }
        let (max_keys, max_checks, _) = s.limits();
        if got.not_checked {
            checks_cap = Some(max_checks);
        }
        if got.keys_dropped > 0 {
            let dropped = keys_cap.map_or(0, |k| k.1).max(got.keys_dropped);
            keys_cap = Some((max_keys, dropped));
        }
    }
    if let Some(max) = checks_cap {
        record_at(
            &mut out.cut,
            "css_checks",
            max as u64 + 1,
            max as u64,
            None,
            0,
            1,
            0,
        );
    }
    if let Some((max, dropped)) = keys_cap {
        record_at(
            &mut out.cut,
            "css_keys",
            max as u64 + u64::from(dropped),
            max as u64,
            None,
            0,
            u64::from(dropped),
            0,
        );
    }
    if over_budget {
        record_at(
            &mut out.cut,
            "css_probes",
            w.budget as u64 + 1,
            w.budget as u64,
            None,
            0,
            1,
            0,
        );
    }
    if checks_cap.is_some() || keys_cap.is_some() || over_budget {
        out.not_checked = out.not_checked.saturating_add(1);
    }
    false
}

/// Whether any cue would hide the `html` or `body` element: the `hidden` attribute, an inline
/// style or a sheet rule (also a sheet check that stopped early).
fn page_root_hides(tree: &Tree, id: NodeId, sheets: &[&StyleSheet]) -> bool {
    let Some(e) = tree.element(id) else {
        return false;
    };
    let attr = |n: &str| {
        e.attrs
            .iter()
            .find(|(k, _)| k == n)
            .map(|(_, v)| v.as_str())
    };
    if attr("hidden").is_some_and(|v| !v.eq_ignore_ascii_case("until-found"))
        || attr("style").is_some_and(inline_style_hides)
    {
        return true;
    }
    let attrs: Vec<(&str, &str)> = e
        .attrs
        .iter()
        .map(|(n, v)| (n.as_str(), v.as_str()))
        .collect();
    sheets.iter().any(|s| {
        let got = s.hides_page_root(&e.local, &attrs);
        got.hidden || !got.complete()
    })
}

/// True when the caller keeps the element: its `id`, or the `name` of an `a`.
fn kept(tree: &Tree, id: NodeId, keep: &dyn Fn(&str) -> bool) -> bool {
    let Some(e) = tree.element(id) else {
        return false;
    };
    e.attrs
        .iter()
        .any(|(n, v)| (n == "id" || (n == "name" && e.ns == Ns::Html && e.local == "a")) && keep(v))
}

/// HTML elements that are not content.
fn not_content(local: &str, tree: &Tree, id: NodeId) -> bool {
    match local {
        // A `title` outside `head` is not shown either (a browser's own style sheet hides it).
        "head" | "script" | "style" | "template" | "title" | "param" | "datalist" | "area"
        | "rp" => true,
        "input" => tree
            .attr(id, "type")
            .is_some_and(|t| t.trim().eq_ignore_ascii_case("hidden")),
        _ => false,
    }
}

/// True when the root `html` element has a `frameset` child: there `noframes` is the only
/// readable content.
pub fn frameset_page(tree: &Tree) -> bool {
    let is = |id: NodeId, local: &str| {
        tree.element(id)
            .is_some_and(|e| e.ns == Ns::Html && e.local == local)
    };
    let doc = tree.children(tree.document());
    doc.iter()
        .filter(|&&h| is(h, "html"))
        .any(|&h| tree.children(h).iter().any(|&c| is(c, "frameset")))
        // At a depth cap of 1 the cap lifts the `frameset` out of `html`: it stands next to it.
        || doc
            .iter()
            .any(|&c| is(c, "frameset") && tree.lifted_from(c).is_some_and(|p| is(p, "html")))
}

/// Marks the math paths: each `math` element and its ancestors up to and including the
/// nearest block (an HTML element that does not stay inside a line), within the math
/// element's own tree.
fn math_exempt(tree: &Tree) -> Vec<bool> {
    let mut exempt = vec![false; tree.len()];
    let mut stack = vec![tree.document()];
    while let Some(n) = stack.pop() {
        work::add(1);
        let Some(e) = tree.element(n) else {
            stack.extend(tree.children(n).iter().rev());
            continue;
        };
        if e.ns == Ns::MathMl && e.local == "math" {
            // Its own content is never hidden; the walk handles it. Up to the block:
            let mut at = Some(n);
            while let Some(a) = at {
                if exempt[a.0 as usize] {
                    break;
                }
                work::add(1);
                let Some(ae) = tree.element(a) else { break };
                exempt[a.0 as usize] = true;
                if a != n && ae.ns == Ns::Html && !inline(ae) {
                    break;
                }
                at = tree.parent(a);
            }
            continue;
        }
        stack.extend(tree.children(n).iter().rev());
        stack.extend(e.shadow);
    }
    exempt
}
