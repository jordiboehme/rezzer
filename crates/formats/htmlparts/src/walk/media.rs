// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Pictures (spec 12.1): the facts of an `img` where it stands in the text.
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
    /// `picture`, in order.
    pub sources: Vec<String>,
    pub alt: Option<String>,
    pub caption: Option<Vec<HInline>>,
    pub decorative: bool,
    pub width: Option<String>,
    pub height: Option<String>,
    pub svg: Option<SvgFacts>,
    /// The `src` was a `data:` URL over `Caps::max_data_url_bytes`: the parser dropped it
    /// (and `src` is `None`), the picture stays marked.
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

fn attr_is(tree: &Tree, id: NodeId, name: &str, word: &str) -> bool {
    tree.attr(id, name)
        .is_some_and(|v| v.trim().eq_ignore_ascii_case(word))
}

/// The `source` elements before the `img` in its `picture` parent: their `srcset` addresses.
fn picture_sources(tree: &Tree, img: NodeId) -> Vec<String> {
    let Some(parent) = tree.parent(img) else {
        return Vec::new();
    };
    match tree.element(parent) {
        Some(e) if e.ns == Ns::Html && e.local == "picture" => {}
        _ => return Vec::new(),
    }
    let mut out = Vec::new();
    for &c in tree.children(parent) {
        work::add(1);
        if c == img {
            break;
        }
        if let NodeKind::Element(e) = tree.kind(c)
            && e.ns == Ns::Html
            && e.local == "source"
            && let Some(v) = tree.attr(c, "srcset")
        {
            out.extend(srcset_urls(v));
        }
    }
    out
}

impl Walker<'_> {
    /// An `img` where it stands: a picture in the text, or counted in preformatted text,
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
        .find(|a| !a.is_empty())
        // An empty `alt` says the picture is decoration: the later attributes do not
        // name it.
        .filter(|_| alt_attr.is_none_or(|a| !collapse(a).is_empty()));
        let decorative = alt_attr.is_some_and(|a| a.is_empty())
            || attr_is(tree, id, "role", "presentation")
            || attr_is(tree, id, "role", "none")
            || attr_is(tree, id, "aria-hidden", "true");
        let caption = self.described(id).map(|t| vec![super::inline::plain(&t)]);
        let p = HPicture {
            src,
            srcset,
            sources: picture_sources(tree, id),
            alt,
            caption,
            decorative,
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
}

/// Gives a figure's caption to the pictures directly in it (in its paragraphs, links looked
/// into) that have no caption of their own from it: each picture of the figure shares it.
/// Nested figures keep their own.
pub(super) fn caption_pictures(blocks: &mut [HBlock], caption: &[HInline]) {
    if caption.is_empty() {
        return;
    }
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
                HInline::Picture(p) => p.caption = Some(caption.to_vec()),
                HInline::Link { inlines, .. } => stack.push(inlines),
                _ => {}
            }
        }
    }
}
