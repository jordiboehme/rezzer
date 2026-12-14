// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Formulas (spec 12.4): a `math` element is read as one formula where it stands.
//!
//! - The TeX: the text of an `annotation` whose `encoding` is `application/x-tex`, else an
//!   `alttext` that looks like TeX ([`looks_like_tex`]). MediaWiki's `{\displaystyle ...}` and
//!   `{\textstyle ...}` wrappers are removed when their braces hold the whole formula
//! - The characters: the text of the formula with `annotation` and `annotation-xml` left out,
//!   white space folded; the adapter writes them as code when there is no TeX
//! - Display: `display="block"`. A display formula in flow is an [`HBlock::Math`]; in a place
//!   that holds one line (a heading, a caption, a table cell) it is an inline formula; in
//!   preformatted text it is its TeX (else its characters) as text
//! - The fallback picture (Rezzer's call 33): an `img` whose `alt` equals the TeX as written
//!   (trimmed) and that is the next element after the `math`, or the next element after the
//!   element that wraps the `math` (MediaWiki's hidden wrapper), is the formula's picture: it
//!   is not read as a picture, its address is the formula's `fallback`. Equal text is the
//!   positive evidence; only those two places are looked at, so the work per formula is
//!   constant. A wrapper holds nothing but the `math` (white space aside) and is hidden, a
//!   `span` or a `div`: the picture after a paragraph that holds a formula is a picture
//! - `altimg` (spec 12.4): with TeX it is the formula's fallback (when no `img` is); without
//!   TeX it is a picture after the formula's characters, read as an `img` `src`
//! - Links inside a formula (an `a`, a MathML `href`) are counted, their text stays in the
//!   characters
//! - Ids on the formula and inside it mark its place, so in-page links to them land

use crate::{NodeId, NodeKind, Ns, work};

use super::inline::{HInline, collapse};
use super::{HBlock, Mode, Walker};

/// True when an `alttext` looks like TeX: a control word (`\frac`), or a superscript,
/// subscript or group mark (`^`, `_`, `{`). Plain words (`x squared`) and plain sums
/// (`x+y`) are text for a screen reader, not TeX, so they give no TeX.
pub(crate) fn looks_like_tex(s: &str) -> bool {
    let b = s.as_bytes();
    b.iter().any(|c| matches!(c, b'^' | b'_' | b'{'))
        || b.windows(2)
            .any(|w| w[0] == b'\\' && w[1].is_ascii_alphabetic())
}

/// The TeX without a MediaWiki `{\displaystyle ...}` or `{\textstyle ...}` wrapper. The
/// wrapper is removed only when its opening brace closes at the very end (so
/// `{\displaystyle a}{b}` keeps both groups); an escaped brace (`\{`) does not count.
pub(crate) fn strip_style_wrapper(tex: &str) -> String {
    let t = tex.trim();
    for word in ["{\\displaystyle", "{\\textstyle"] {
        let Some(rest) = t.strip_prefix(word) else {
            continue;
        };
        // A control word ends at the first non-letter.
        if rest.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
            continue;
        }
        if closes_at_end(t) {
            return rest[..rest.len() - 1].trim().to_owned();
        }
    }
    t.to_owned()
}

/// True when the brace that opens `s` (its first byte) is closed by its last byte.
fn closes_at_end(s: &str) -> bool {
    let b = s.as_bytes();
    let mut depth = 0u32;
    let mut i = 0;
    while i < b.len() {
        work::add(1);
        match b[i] {
            b'\\' => i += 1,
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return i == b.len() - 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    false
}

/// What one pass over a `math` element finds.
#[derive(Default)]
struct Found {
    ids: Vec<String>,
    text: String,
    tex: Option<String>,
}

impl Walker<'_> {
    /// A `math` element where it stands; its subtree is read here, a tick per node. False when
    /// `tick` stopped the walk.
    pub(super) fn math(&mut self, id: NodeId, tick: &mut dyn FnMut() -> bool) -> bool {
        let tree = self.tree;
        let mut f = Found::default();
        // Scripts, styles and raw text inside the formula (in an `mtext`, an HTML integration
        // point) are never its text; scripts, handlers and templates there are listed and
        // counted as elsewhere.
        let mut guard = crate::tree::TextGuard::default();
        let mut stack = vec![id];
        let mut hosts: Vec<NodeId> = Vec::new();
        while let Some(n) = stack.pop() {
            if n != id && !tick() {
                return false;
            }
            work::add(1);
            if n != id {
                self.list_any(n);
            }
            if guard.skip(tree, n) {
                continue;
            }
            // Below the depth cap the formula's nodes are flat: what stood in a node the
            // formula does not read (an annotation, a slot's fallback) is left out, and so is
            // a host's light child no slot takes, as above the cap.
            if n != id {
                if let Some(p) = super::lifted_above(tree, n)
                    && self.unread.contains_key(&p)
                {
                    self.left_lifted(n, p, true);
                    continue;
                }
                let fallback = tree.lifted_slot(n).is_none()
                    && tree
                        .lifted
                        .get(&n)
                        .is_some_and(|s| tree.filled_slots.contains(s));
                let unslotted = tree.lifted_slot(n) == Some(None);
                if fallback || unslotted {
                    self.left_out_child(n, unslotted);
                    continue;
                }
            }
            match tree.kind(n) {
                NodeKind::Text(t) => f.text.push_str(t),
                NodeKind::Element(e) => {
                    if let Some(v) = tree.attr(n, "id").filter(|v| !v.is_empty()) {
                        f.ids.push(v.to_owned());
                    }
                    if tree.attr(n, "href").is_some_and(|h| !h.trim().is_empty()) {
                        self.math_links = self.math_links.saturating_add(1);
                    }
                    let annotation = e.ns == Ns::MathMl
                        && matches!(e.local.as_str(), "annotation" | "annotation-xml");
                    if annotation {
                        let mut kind = super::Unread::Lost;
                        if f.tex.is_none()
                            && e.local == "annotation"
                            && tree
                                .attr(n, "encoding")
                                .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/x-tex"))
                        {
                            // Below the depth cap its own text stands after it, lifted
                            // out of it; text that stood in an element in it is not its
                            // text, at any depth.
                            let mut tex = raw_text(tree, n);
                            for c in self.lifted_content(n) {
                                if tree.lifted_from(c) == Some(n)
                                    && let NodeKind::Text(t) = tree.kind(c)
                                {
                                    tex.push_str(own_run(tree, c, t));
                                }
                            }
                            f.tex = Some(tex);
                            kind = super::Unread::Read;
                        }
                        // Not read as the formula's text; what it holds is counted.
                        self.list_unread(n);
                        self.unread.insert(n, kind);
                        continue;
                    }
                    // In the flat tree: a host inside an `mtext` shows its shadow tree, a
                    // filled slot its light children. What is not rendered is not the
                    // formula's text; its scripts and handlers are listed.
                    // Below the depth cap the fallback of a slot filled here stands after it
                    // (lifted out of it): left out with the slot's own children.
                    if self.composed.fills(n) && tree.lifted_parents.contains(&n) {
                        self.unread.insert(n, super::Unread::Named);
                    }
                    let kids = self.composed.children(tree, n);
                    let host = e.shadow.is_some();
                    for &c in kids.left.iter() {
                        self.left_out_child(c, host);
                    }
                    if tree.filled_slots.contains(&n) {
                        // Below the depth cap a filled slot holds its light children and its
                        // own fallback side by side: the fallback is not shown.
                        for &c in kids.shown.iter().rev() {
                            if tree.lifted_slot(c).is_some() {
                                stack.push(c);
                            } else {
                                self.left_out_child(c, false);
                            }
                        }
                    } else {
                        stack.extend(kids.shown.iter().rev().copied());
                    }
                    if e.shadow.is_some() {
                        hosts.push(n);
                    }
                }
                _ => {}
            }
        }
        // Slots of a host here that the read never met (inside an annotation).
        for h in hosts {
            self.drain_slotted(h);
        }
        let alttext = tree
            .attr(id, "alttext")
            .map(str::trim)
            .filter(|a| !a.is_empty() && looks_like_tex(a));
        let raw = f
            .tex
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .or(alttext)
            .map(str::to_owned);
        let latex = raw.as_deref().map(strip_style_wrapper);
        let display = tree
            .attr(id, "display")
            .is_some_and(|d| d.trim().eq_ignore_ascii_case("block"));
        let altimg = tree
            .attr(id, "altimg")
            .filter(|a| !a.trim().is_empty())
            .map(str::to_owned);
        let fallback = raw
            .as_deref()
            .and_then(|r| self.fallback_of(id, r))
            .or_else(|| raw.as_ref().and(altimg.clone()));
        // Without TeX the `altimg` is a picture after the characters.
        let picture = if raw.is_none() { altimg } else { None };
        let text = collapse(&f.text);
        for v in f.ids {
            self.top().inl.push(HInline::Id(v));
        }
        match self.mode() {
            Mode::Code => {
                let t = latex.clone().unwrap_or(text);
                self.code_text(&t);
            }
            Mode::Flow if display && self.open_cells == 0 => {
                // The text and ids before it end their paragraph: the formula stands after
                // them.
                self.flush_end();
                self.top().emit(HBlock::Math {
                    latex,
                    text,
                    display,
                    fallback,
                });
            }
            _ => {
                let marks = self.inl_state.marks.marks();
                self.top().inl.literal_item(
                    HInline::Math {
                        latex,
                        text,
                        display,
                        fallback,
                    },
                    marks,
                );
            }
        }
        if let Some(src) = picture {
            let alt = tree.attr(id, "alttext").map(str::to_owned);
            self.picture_at(id, Some(src), Vec::new(), "altimg", alt);
        }
        true
    }

    /// The fallback picture of a formula whose TeX as written is `raw` (see the module): its
    /// address as written, else an empty address. The picture is left out of the walk.
    fn fallback_of(&mut self, math: NodeId, raw: &str) -> Option<String> {
        let tree = self.tree;
        let mut places = vec![self.next_element(math)];
        if let Some(p) = tree.parent(math)
            && let Some(e) = tree.element(p)
            && (matches!(e.local.as_str(), "span" | "div") || self.hidden.is_hidden(p))
            && tree.children(p).iter().all(|&c| {
                work::add(1);
                c == math || matches!(tree.kind(c), NodeKind::Text(t) if t.trim_ascii().is_empty())
            })
        {
            places.push(self.next_element(p));
        }
        for img in places.into_iter().flatten() {
            let Some(e) = tree.element(img) else {
                continue;
            };
            if e.ns != Ns::Html || e.local != "img" {
                continue;
            }
            if tree.attr(img, "alt").map(str::trim) == Some(raw) {
                self.fallbacks.insert(img);
                return Some(tree.attr(img, "src").unwrap_or_default().to_owned());
            }
        }
        None
    }
}

/// The text of an element as written (an `annotation`: its text children only, as MathML
/// gives it). Where the depth cap flattened what stood in it into its children, text that
/// stood in an element in it is not its own.
fn raw_text(tree: &crate::Tree, n: NodeId) -> String {
    let mut out = String::new();
    for &c in tree.children(n) {
        work::add(1);
        if tree.lifted_from(c).is_none()
            && let NodeKind::Text(t) = tree.kind(c)
        {
            out.push_str(own_run(tree, c, t));
        }
    }
    out
}

/// A run of an element's own text: the line break the depth cap put at its start (for an
/// element that ended before it) is not part of it.
fn own_run<'t>(tree: &crate::Tree, c: NodeId, t: &'t str) -> &'t str {
    if tree.cap_newline(c) {
        t.strip_prefix('\n').unwrap_or(t)
    } else {
        t
    }
}

impl Walker<'_> {
    /// The next element after `n` among its siblings, white space text between skipped;
    /// `None` when other text or nothing comes first. Adjacent text is one node, so at most
    /// one node is skipped. The place of each child is read once per parent
    /// ([`Walker::sibling_at`]), so a paragraph of many formulas costs linear work.
    fn next_element(&mut self, n: NodeId) -> Option<NodeId> {
        let tree = self.tree;
        let p = tree.parent(n)?;
        if self.indexed.insert(p) {
            for (i, &c) in tree.children(p).iter().enumerate() {
                work::add(1);
                self.sibling_at.insert(c, i);
            }
        }
        let at = *self.sibling_at.get(&n)?;
        for &c in &tree.children(p)[at + 1..] {
            work::add(1);
            match tree.kind(c) {
                NodeKind::Text(t) if t.trim_ascii().is_empty() => {}
                NodeKind::Element(_) => return Some(c),
                _ => return None,
            }
        }
        None
    }
}
