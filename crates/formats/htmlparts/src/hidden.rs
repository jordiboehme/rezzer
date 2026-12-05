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
//!   text is named.
//! - Not content: `head`, `script`, `style`, `template`, `input type=hidden`, `param`,
//!   `datalist`, `area` and `rp`. Left out like hidden content, but never counted and never
//!   named, so a script's text (a session token) never reaches a loss text.
//! - Never hidden: a `math` element, everything inside it and its ancestors up to and
//!   including the nearest block (MediaWiki hides the MathML of every formula behind a
//!   picture; the display form wraps it in a hidden `div`, which is that block); a
//!   `noscript` element (scripts never run, so its content is what a reader sees; what the
//!   author hid inside it stays hidden); the targets the caller keeps (the in-page targets of
//!   links, so a skip link's target is kept); and the `html` and `body` elements, where a
//!   hiding rule is a script's anti-flicker pattern that would drop the whole page (such a
//!   page is flagged, see [`Hidden::page_root_hidden`]). `aria-hidden` and the
//!   visually-hidden clip pattern hide nothing from a reader and are not read.
//!
//! A style sheet applies in its scope only: a sheet with `scope: None` to the document tree,
//! one with a shadow root to that shadow tree. Light children of a host are in the host's
//! tree, so a shadow root's sheet does not reach them, and a document sheet does not reach
//! into a shadow tree.
//!
//! An element whose sheet check stopped at a cap (`css_checks`, `css_keys`) is kept, counted
//! in [`Hidden::not_checked`] and recorded in [`Hidden::cut`]: "hiding not checked", never
//! "visible for sure".
//!
//! The walk visits every node reachable from the document once (shadow roots included,
//! template contents never) plus each shadow tree once more to find its slots, and charges
//! one work step per visit; the sheet checks are charged by the sheets.

use std::collections::BTreeMap;

use crate::tree::inline;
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
}

/// The answer of [`hidden`] for one page.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hidden {
    /// One flag per node of the arena.
    marks: Vec<bool>,
    count: u32,
    first_text: Option<String>,
    not_checked: u32,
    page_root: bool,
    checks: u64,
    cut: Vec<CapHit>,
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

    /// Keys looked up and rules tested in the style sheets, for the caller's work budget.
    pub fn checks(&self) -> u64 {
        self.checks
    }

    /// The caps reached: `css_checks` (`dropped` counts the elements) and `css_keys` (`value`
    /// is the most keys one element had, `dropped` the keys not looked up, summed).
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

struct Entry {
    id: NodeId,
    under: Under,
    scope: Option<NodeId>,
    in_math: bool,
    slotted: Slotted,
}

/// Finds the nodes of `tree` that a browser does not show. `keep` gets the `id` of an
/// element (and the `name` of an `a`) that would be hidden; true keeps it. `read_body`
/// passes the `#fragment` targets of the page's links.
pub fn hidden(tree: &Tree, sheets: &[ScopedSheet], keep: &dyn Fn(&str) -> bool) -> Hidden {
    let mut out = Hidden {
        marks: vec![false; tree.len()],
        ..Hidden::default()
    };
    let exempt = math_exempt(tree);
    let frameset = frameset_page(tree);
    let mut by_scope: BTreeMap<Option<NodeId>, Vec<&StyleSheet>> = BTreeMap::new();
    for s in sheets {
        by_scope.entry(s.scope).or_default().push(&s.sheet);
    }
    let none: Vec<&StyleSheet> = Vec::new();
    let mut first_root: Option<u32> = None;
    let mut first_len = 0usize;
    let mut first_full = false;
    let mut stack = vec![Entry {
        id: tree.document(),
        under: Under::Shown,
        scope: None,
        in_math: false,
        slotted: Slotted::No,
    }];
    while let Some(Entry {
        id,
        mut under,
        scope,
        mut in_math,
        slotted,
    }) = stack.pop()
    {
        work::add(1);
        let in_scope = by_scope.get(&scope).unwrap_or(&none);
        match tree.kind(id) {
            NodeKind::Element(e) => {
                let html = e.ns == Ns::Html;
                if under != Under::Quiet && html && not_content(&e.local, tree, id) {
                    under = Under::Quiet;
                } else if under == Under::Shown {
                    let own = if in_math || exempt[id.0 as usize] || (html && e.local == "noscript")
                    {
                        false
                    } else if html && matches!(e.local.as_str(), "html" | "body") {
                        if !out.page_root {
                            out.page_root = page_root_hides(tree, id, in_scope);
                        }
                        false
                    } else {
                        hides(tree, id, frameset, slotted, &out)
                            .unwrap_or_else(|| sheets_hide(tree, id, in_scope, &mut out))
                    };
                    if own && !kept(tree, id, keep) {
                        under = Under::Author(out.count);
                        out.count = out.count.saturating_add(1);
                    }
                }
                if e.ns == Ns::MathMl && e.local == "math" {
                    in_math = true;
                }
                if under != Under::Shown {
                    out.marks[id.0 as usize] = true;
                }
                let assign = match e.shadow {
                    Some(root) => slots(tree, root),
                    None => BTreeMap::new(),
                };
                for &c in tree.children(id).iter().rev() {
                    let slotted = match e.shadow {
                        None => Slotted::No,
                        Some(_) => match assign.get(slot_name(tree, c)) {
                            Some(&s) => Slotted::To(s),
                            None => Slotted::Nowhere,
                        },
                    };
                    stack.push(Entry {
                        id: c,
                        under,
                        scope,
                        in_math,
                        slotted,
                    });
                }
                // The shadow tree comes first and is walked before the light children, so
                // their slots are decided when they are reached.
                if let Some(root) = e.shadow {
                    stack.push(Entry {
                        id: root,
                        under,
                        scope: Some(root),
                        in_math,
                        slotted: Slotted::No,
                    });
                }
            }
            NodeKind::Text(t) => {
                if under == Under::Shown && unslotted(slotted, &out) {
                    if t.trim().is_empty() {
                        // White space a browser drops anyway: left out, not counted.
                        out.marks[id.0 as usize] = true;
                        continue;
                    }
                    under = Under::Author(out.count);
                    out.count = out.count.saturating_add(1);
                }
                if under != Under::Shown {
                    out.marks[id.0 as usize] = true;
                }
                if let Under::Author(r) = under
                    && !first_full
                    && first_root.is_none_or(|f| f == r)
                {
                    for w in t.split_whitespace() {
                        if first_root.is_none() {
                            first_root = Some(r);
                            out.first_text = Some(String::new());
                        }
                        let Some(buf) = out.first_text.as_mut() else {
                            break;
                        };
                        if first_len > 0 {
                            buf.push(' ');
                            first_len += 1;
                        }
                        buf.push_str(w);
                        first_len += w.chars().count();
                        if first_len > FIRST_TEXT_CHARS {
                            first_full = true;
                            break;
                        }
                    }
                }
            }
            NodeKind::Document => {
                if under != Under::Shown {
                    out.marks[id.0 as usize] = true;
                }
                for &c in tree.children(id).iter().rev() {
                    stack.push(Entry {
                        id: c,
                        under,
                        scope,
                        in_math,
                        slotted: Slotted::No,
                    });
                }
            }
            NodeKind::Doctype { .. } | NodeKind::ProcessingInstruction => {
                if under != Under::Shown {
                    out.marks[id.0 as usize] = true;
                }
            }
        }
    }
    if first_full && let Some(buf) = out.first_text.as_mut() {
        *buf = buf.chars().take(FIRST_TEXT_CHARS).collect::<String>() + "...";
    }
    out
}

/// True when a light child is not shown: no slot takes it, or its slot is hidden.
fn unslotted(slotted: Slotted, out: &Hidden) -> bool {
    match slotted {
        Slotted::No => false,
        Slotted::Nowhere => true,
        Slotted::To(s) => out.is_hidden(s),
    }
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
                "noframes" => !frameset,
                _ => false,
            });
    hit.then_some(true)
}

/// Asks the sheets of the element's scope. An incomplete answer keeps the element and is
/// counted.
fn sheets_hide(tree: &Tree, id: NodeId, sheets: &[&StyleSheet], out: &mut Hidden) -> bool {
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
    let mut incomplete = false;
    for s in sheets {
        let got = s.hides_counted(&e.local, &attrs, &mut out.checks);
        if got.hidden {
            return true;
        }
        let (max_keys, max_checks) = s.limits();
        if got.not_checked {
            incomplete = true;
            record_at(
                &mut out.cut,
                "css_checks",
                max_checks as u64 + 1,
                max_checks as u64,
                None,
                0,
                1,
                0,
            );
        }
        if got.keys_dropped > 0 {
            incomplete = true;
            record_at(
                &mut out.cut,
                "css_keys",
                max_keys as u64 + u64::from(got.keys_dropped),
                max_keys as u64,
                None,
                0,
                u64::from(got.keys_dropped),
                0,
            );
        }
    }
    if incomplete {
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
        "head" | "script" | "style" | "template" | "param" | "datalist" | "area" | "rp" => true,
        "input" => tree
            .attr(id, "type")
            .is_some_and(|t| t.trim().eq_ignore_ascii_case("hidden")),
        _ => false,
    }
}

/// The `slot` a light child asks for: an element's `slot` attribute, else the unnamed slot.
fn slot_name(tree: &Tree, id: NodeId) -> &str {
    match tree.kind(id) {
        NodeKind::Element(_) => tree.attr(id, "slot").unwrap_or(""),
        _ => "",
    }
}

/// The `slot` elements of a shadow tree by name, the first of each name. Nested shadow
/// roots and template contents are other trees and are not entered.
fn slots(tree: &Tree, root: NodeId) -> BTreeMap<&str, NodeId> {
    let mut found = BTreeMap::new();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        work::add(1);
        if let Some(e) = tree.element(n)
            && e.ns == Ns::Html
            && e.local == "slot"
        {
            found.entry(tree.attr(n, "name").unwrap_or("")).or_insert(n);
        }
        stack.extend(tree.children(n).iter().rev());
    }
    found
}

/// True when the root `html` element has a `frameset` child: there `noframes` is the only
/// readable content.
fn frameset_page(tree: &Tree) -> bool {
    let is = |id: NodeId, local: &str| {
        tree.element(id)
            .is_some_and(|e| e.ns == Ns::Html && e.local == local)
    };
    tree.children(tree.document())
        .iter()
        .filter(|&&h| is(h, "html"))
        .any(|&h| tree.children(h).iter().any(|&c| is(c, "frameset")))
}

/// Marks each `math` element and its ancestors up to and including the nearest block (an
/// HTML element that does not stay inside a line), within the math element's own tree.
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
