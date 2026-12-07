// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Pictures (spec 12.1): the facts of an `img` where it stands in the text. An `input` of
//! type `image` is a picture too (its `src` and `alt`).
//!
//! - The address: `src`; else the first `srcset` candidate. In a `picture` the `img` inside
//!   it is the picture; the `srcset` candidates of its `source` elements are listed as
//!   alternatives, not read. `data-src` and the other `data-*` lazy loading attributes are a
//!   site convention, not HTML: not read
//! - Alt text: `alt`, else `aria-label`, else `title`, white space folded; an empty one is no
//!   alt text
//! - Caption: the `figcaption` of the enclosing `figure` (given when the figure ends, as it
//!   may come after the picture), else the text of the elements `aria-describedby` names
//! - Decorative: `alt=""`, `role="presentation"` or `"none"`, or `aria-hidden="true"` on the
//!   picture itself
//! - `width` and `height` as written (a 1 by 1 tracking pixel is told by them later)
//!
//! The walk decides nothing more: where the bytes come from and whether the picture needs
//! vision is the adapter's part.

use std::rc::Rc;

use crate::tree::DataCut;
use crate::{NodeId, NodeKind, Ns, Tree, work};

use super::inline::{HInline, collapse};
use super::{HBlock, Walker};

/// What an inline SVG says about itself (filled by the SVG reading, spec 12.3).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SvgFacts {
    pub title: Option<String>,
    pub desc: Option<String>,
    /// The text drawn in the picture.
    pub text: Option<String>,
}

/// A picture where it stands in the text. Addresses are as written, not resolved.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HPicture {
    /// `src`, else the first `srcset` candidate.
    pub src: Option<String>,
    /// The addresses of the `srcset` candidates, in order.
    pub srcset: Vec<String>,
    /// The addresses of the `srcset` candidates of the `source` elements of the enclosing
    /// `picture`, in order. Held once per `picture` and shared by every `img` in it.
    pub sources: Rc<[String]>,
    pub alt: Option<String>,
    /// The `title` attribute, white space folded; an empty one is none.
    pub title: Option<String>,
    /// A figure's caption is held once and shared by every picture of the figure.
    pub caption: Option<Rc<[HInline]>>,
    pub decorative: bool,
    /// Why it is decorative, in the page's terms: `alt`, `role`, `aria-hidden`.
    pub decorative_by: Vec<&'static str>,
    pub width: Option<String>,
    pub height: Option<String>,
    pub svg: Option<SvgFacts>,
    /// The `src` was a `data:` URL over `Caps::max_data_url_bytes`: the parser dropped it.
    /// `src` is then the first `srcset` candidate, else `None`, and the picture stays marked.
    pub data_cut: Option<DataCut>,
}

/// The addresses of the candidates of a `srcset` value, by the HTML standard's parsing of
/// a source set: an address is a run of characters up to white space, trailing commas cut
/// off; its descriptors run to the next comma outside parentheses. An address may hold
/// commas (a `data:` URL does). One pass over the value.
pub(super) fn srcset_urls(value: &str) -> Vec<String> {
    let ws = |c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c');
    let mut out = Vec::new();
    let mut rest = value;
    loop {
        work::add(1);
        rest = rest.trim_start_matches(|c: char| ws(c) || c == ',');
        if rest.is_empty() {
            return out;
        }
        let end = rest.find(ws).unwrap_or(rest.len());
        let (url, after) = rest.split_at(end);
        rest = after;
        let trimmed = url.trim_end_matches(',');
        if trimmed.len() != url.len() {
            // The commas ended the candidate: no descriptors.
            if !trimmed.is_empty() {
                out.push(trimmed.to_owned());
            }
            continue;
        }
        out.push(url.to_owned());
        // The descriptors, up to a comma outside parentheses.
        let mut depth = 0u32;
        let mut cut = rest.len();
        for (i, c) in rest.char_indices() {
            match c {
                '(' => depth = depth.saturating_add(1),
                ')' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => {
                    cut = i + 1;
                    break;
                }
                _ => {}
            }
        }
        work::add(cut as u64 / 64);
        rest = &rest[cut..];
    }
}

/// The non-abstract roles of WAI-ARIA 1.2 and the graphics roles (WAI-ARIA Graphics
/// Module), sorted: a role list is read from its first token that is one of them.
const ARIA_ROLES: &[&str] = &[
    "alert",
    "alertdialog",
    "application",
    "article",
    "banner",
    "blockquote",
    "button",
    "caption",
    "cell",
    "checkbox",
    "code",
    "columnheader",
    "combobox",
    "complementary",
    "contentinfo",
    "definition",
    "deletion",
    "dialog",
    "directory",
    "document",
    "emphasis",
    "feed",
    "figure",
    "form",
    "generic",
    "graphics-document",
    "graphics-object",
    "graphics-symbol",
    "grid",
    "gridcell",
    "group",
    "heading",
    "img",
    "insertion",
    "link",
    "list",
    "listbox",
    "listitem",
    "log",
    "main",
    "marquee",
    "math",
    "menu",
    "menubar",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "meter",
    "navigation",
    "none",
    "note",
    "option",
    "paragraph",
    "presentation",
    "progressbar",
    "radio",
    "radiogroup",
    "region",
    "row",
    "rowgroup",
    "rowheader",
    "scrollbar",
    "search",
    "searchbox",
    "separator",
    "slider",
    "spinbutton",
    "status",
    "strong",
    "subscript",
    "superscript",
    "switch",
    "tab",
    "table",
    "tablist",
    "tabpanel",
    "term",
    "textbox",
    "time",
    "timer",
    "toolbar",
    "tooltip",
    "tree",
    "treegrid",
    "treeitem",
];

/// The role of an element: the first token of its `role` attribute that is an ARIA role
/// (WAI-ARIA 1.2, "role" attribute: unknown tokens are skipped).
fn first_role(tree: &Tree, id: NodeId) -> Option<String> {
    tree.attr(id, "role")?
        .split_ascii_whitespace()
        .map(str::to_ascii_lowercase)
        .find(|t| {
            work::add(1);
            ARIA_ROLES.binary_search(&t.as_str()).is_ok()
        })
}

/// True when the `presentation` or `none` role of an element is ignored: it is named or
/// described (a global ARIA property) or focusable (WAI-ARIA 1.2, "Presentational Roles
/// Conflict Resolution"). The attribute counts when present, also empty: the safe side for
/// a picture that may need vision.
fn presentation_ignored(tree: &Tree, id: NodeId) -> bool {
    [
        "aria-label",
        "aria-labelledby",
        "aria-describedby",
        "aria-description",
        "aria-details",
        "tabindex",
    ]
    .iter()
    .any(|a| tree.attr(id, a).is_some())
}

/// The `source` elements of a `picture` before its first `img`: their `srcset` addresses.
/// One pass over the children, the copied bytes counted. Every `img` of the `picture` gets
/// this list, also a later `img` with a `source` before it: a `picture` has one `img` and a
/// browser shows the first, so no source a browser uses is lost.
fn picture_sources(tree: &Tree, picture: NodeId) -> Rc<[String]> {
    let mut out = Vec::new();
    for &c in tree.children(picture) {
        work::add(1);
        let NodeKind::Element(e) = tree.kind(c) else {
            continue;
        };
        if e.ns != Ns::Html {
            continue;
        }
        if e.local == "img" {
            break;
        }
        if e.local == "source"
            && let Some(v) = tree.attr(c, "srcset")
        {
            work::add(v.len() as u64 / 64);
            out.extend(srcset_urls(v));
        }
    }
    out.into()
}

impl Walker<'_> {
    /// An `img` (or an `input type=image`, a picture that is a button) where it stands: a
    /// picture in the text, or counted in preformatted text,
    /// which holds text only.
    pub(super) fn picture(&mut self, id: NodeId) {
        if self.mode() == super::Mode::Code {
            self.pictures_in_code = self.pictures_in_code.saturating_add(1);
            return;
        }
        let tree = self.tree;
        let srcset = tree.attr(id, "srcset").map(srcset_urls).unwrap_or_default();
        let src = tree
            .attr(id, "src")
            .map(str::to_owned)
            .or_else(|| srcset.first().cloned());
        let data_cut = if tree.attr(id, "src").is_none() {
            tree.data_url_cut(id, "src").cloned()
        } else {
            None
        };
        let alt_attr = tree.attr(id, "alt");
        let alt = [
            alt_attr,
            tree.attr(id, "aria-label"),
            tree.attr(id, "title"),
        ]
        .into_iter()
        .flatten()
        .map(collapse)
        .find(|a| !a.is_empty());
        // An empty `alt` says the picture is decoration, unless the picture has a name of
        // its own (`aria-label`, `aria-labelledby`; present counts, the safe side for a
        // picture that may need vision): then the later attributes name it.
        let named =
            tree.attr(id, "aria-label").is_some() || tree.attr(id, "aria-labelledby").is_some();
        let empty_alt = alt_attr.is_some_and(|a| collapse(a).is_empty());
        let alt = alt.filter(|_| !empty_alt || named);
        let mut decorative_by = Vec::new();
        if alt_attr.is_some_and(str::is_empty) && !named {
            decorative_by.push("alt");
        }
        if matches!(
            first_role(tree, id).as_deref(),
            Some("presentation" | "none")
        ) && !presentation_ignored(tree, id)
        {
            decorative_by.push("role");
        }
        if tree
            .attr(id, "aria-hidden")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
        {
            decorative_by.push("aria-hidden");
        }
        let caption = self
            .described(id)
            .map(|t| Rc::from(vec![super::inline::plain(&t)]));
        let sources = self.sources_of(id);
        let p = HPicture {
            src,
            srcset,
            sources,
            alt,
            title: tree
                .attr(id, "title")
                .map(collapse)
                .filter(|t| !t.is_empty()),
            caption,
            decorative: !decorative_by.is_empty(),
            decorative_by,
            width: tree.attr(id, "width").map(str::to_owned),
            height: tree.attr(id, "height").map(str::to_owned),
            svg: None,
            data_cut,
        };
        let marks = self.inl_state.marks.marks();
        self.top()
            .inl
            .literal_item(HInline::Picture(Box::new(p)), marks);
    }

    /// The sources of the `picture` the `img` stands in, read at its first `img` and shared.
    fn sources_of(&mut self, img: NodeId) -> Rc<[String]> {
        let tree = self.tree;
        let Some(parent) = tree.parent(img) else {
            return Rc::default();
        };
        match tree.element(parent) {
            Some(e) if e.ns == Ns::Html && e.local == "picture" => {}
            _ => return Rc::default(),
        }
        // Kept for every `picture` met: a `picture` nested between the imgs of another
        // does not make the outer list read again.
        Rc::clone(
            self.picture_sources
                .entry(parent)
                .or_insert_with(|| picture_sources(tree, parent)),
        )
    }
}

/// Gives a figure's caption to the pictures directly in it (in its paragraphs, links looked
/// into) that have no caption of their own from it: each picture of the figure shares it.
/// Nested figures keep their own.
pub(super) fn caption_pictures(blocks: &mut [HBlock], caption: &[HInline]) {
    if caption.is_empty() {
        return;
    }
    let mut shared: Option<Rc<[HInline]>> = None;
    let mut stack: Vec<&mut Vec<HInline>> = Vec::new();
    for b in blocks.iter_mut() {
        work::add(1);
        if let HBlock::Paragraph { inlines, .. } = b {
            stack.push(inlines);
        }
    }
    while let Some(list) = stack.pop() {
        for i in list.iter_mut() {
            work::add(1);
            match i {
                HInline::Picture(p) => {
                    // Copied once per figure, the bytes counted; then shared.
                    let c = shared.get_or_insert_with(|| {
                        let bytes: usize = caption
                            .iter()
                            .map(|i| match i {
                                HInline::Text { text, .. } => text.len(),
                                _ => 1,
                            })
                            .sum();
                        work::add(caption.len() as u64 + bytes as u64 / 64);
                        Rc::from(caption)
                    });
                    p.caption = Some(Rc::clone(c));
                }
                HInline::Link { inlines, .. } => stack.push(inlines),
                _ => {}
            }
        }
    }
}
