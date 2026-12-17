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
use super::{HBlock, Listed, Walker};

/// What an inline SVG says about itself (spec 12.3, see the `svg` module).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SvgFacts {
    /// The text of its first `title` child.
    pub title: Option<String>,
    /// The text of its first `desc` child.
    pub desc: Option<String>,
    /// The text drawn in the picture, white space folded.
    pub text: Option<String>,
    /// The drawn text with its `a` links, in order (plain text runs and links).
    pub inlines: Vec<HInline>,
    /// The picture as a standalone SVG file; `None` when the page's total of SVG bytes
    /// (`Caps::max_svg_bytes`) was reached ([`SvgFacts::over_total`]) or when the picture is
    /// its one raster image (then [`HPicture::src`] is that image's address).
    pub markup: Option<String>,
    pub over_total: bool,
    /// The picture draws nothing the page holds (it is empty, or holds only references to
    /// shapes outside it, as an icon of a sprite sheet does): no markup.
    pub empty: bool,
    /// Addresses of other files its `use` elements name, as written: left out of the
    /// markup.
    pub refs: Vec<String>,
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

/// Why a picture is decoration, in the page's terms (spec 12.1, B7a): `alt` when its `alt`
/// is empty and it has no name of its own (`named`), `role` for `presentation` or `none`
/// not overridden ([`presentation_ignored`]), `aria-hidden` for `aria-hidden="true"` on the
/// picture itself.
pub(super) fn decorative_by(
    tree: &Tree,
    id: NodeId,
    empty_alt: bool,
    named: bool,
) -> Vec<&'static str> {
    let mut by = Vec::new();
    if empty_alt && !named {
        by.push("alt");
    }
    if matches!(
        first_role(tree, id).as_deref(),
        Some("presentation" | "none")
    ) && !presentation_ignored(tree, id)
    {
        by.push("role");
    }
    if tree
        .attr(id, "aria-hidden")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
    {
        by.push("aria-hidden");
    }
    by
}

/// True when an `object` shows a picture: its `type` is an image type, or it has no `type`
/// and its `data` is a `data:` URL of an image type (a browser reads such an object as the
/// picture; with any other type it is a frame or plug-in, listed as one).
fn image_object(tree: &Tree, id: NodeId) -> bool {
    let data = tree.attr(id, "data").map(str::trim).unwrap_or_default();
    if data.is_empty() {
        return false;
    }
    let image = |t: &str| {
        t.trim()
            .get(..6)
            .is_some_and(|h| h.eq_ignore_ascii_case("image/"))
    };
    match tree.attr(id, "type") {
        Some(t) => image(t),
        None => {
            super::svg::clean_scheme(data).as_deref() == Some("data")
                && data.split_once(':').is_some_and(|(_, rest)| image(rest))
        }
    }
}

impl Walker<'_> {
    /// An `audio` or `video` element: listed, its `poster` a picture where it stands. Its
    /// `source` and `track` children are read here; its other content is fallback, not
    /// read.
    pub(super) fn media(&mut self, id: NodeId, local: &'static str) {
        let tree = self.tree;
        let addr = |n: NodeId| {
            tree.attr(n, "src")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        let mut sources = Vec::new();
        let mut tracks = Vec::new();
        for &c in tree.children(id) {
            work::add(1);
            match tree.element(c) {
                Some(e) if e.ns == Ns::Html && e.local == "source" => sources.extend(addr(c)),
                Some(e) if e.ns == Ns::Html && e.local == "track" => tracks.extend(addr(c)),
                _ => {}
            }
        }
        let poster = tree
            .attr(id, "poster")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        self.listed.push(Listed::Media {
            kind: local,
            src: addr(id),
            sources,
            tracks,
            poster: poster.clone(),
        });
        if poster.is_some() || tree.data_url_cut(id, "poster").is_some() {
            self.picture_at(id, poster, Vec::new(), "poster", None);
        }
    }

    /// An `object` that shows a picture ([`image_object`]): the picture where it stands, its
    /// fallback content its alt text when it has no `aria-label` or `title`. False when the
    /// object shows no picture: its content is then read in place as fallback.
    pub(super) fn object_picture(&mut self, id: NodeId) -> bool {
        let tree = self.tree;
        if !image_object(tree, id) {
            return false;
        }
        // An address that can give no picture (a script or another scheme that names no
        // file): no picture, so the fallback is read in place as for any object.
        let data = tree.attr(id, "data").map(str::to_owned);
        if data.as_deref().is_some_and(|d| {
            !matches!(
                super::svg::clean_scheme(d).as_deref(),
                None | Some("http" | "https" | "file" | "data" | "cid")
            )
        }) {
            return false;
        }
        // The fallback's text, words kept apart at elements that break the line, as at any
        // depth; one guard for all of it, so what stood in a skipped element (a script,
        // raw text, a template) is skipped too, also where the cap lifted it out.
        let mut text = super::shadow::TextOut::new(usize::MAX);
        let mut guard = crate::tree::TextGuard::default();
        super::shadow::own_flat_text_into(tree, id, &mut text, &mut guard);
        // Below the depth cap the fallback stands after the object, lifted out of it: read in
        // the same order, as at any depth.
        // A slot's light children in it are not rendered (counted where the walk leaves them
        // out), nor what stands in them.
        let mut light = std::collections::BTreeSet::new();
        let lifted: Vec<NodeId> = self
            .lifted_content(id)
            .into_iter()
            .filter(|&c| {
                let out = matches!(tree.lifted_slot(c), Some(Some(_)))
                    || super::lifted_above(tree, c).is_some_and(|a| light.contains(&a));
                if out {
                    light.insert(c);
                }
                !out
            })
            .collect();
        for &c in &lifted {
            if tree.cap_breaks_words(c) {
                text.split();
            }
            let breaks = tree.element(c).is_some_and(crate::tree::breaks_words);
            if breaks {
                text.split();
            }
            // Every node goes through the guard in order, elements too: a skipped element
            // blocks what the cap lifted out of it.
            if guard.skip(tree, c) {
                continue;
            }
            if let NodeKind::Text(t) = tree.kind(c) {
                text.flat_node_text(tree, c, t);
            }
        }
        let fallback = text.finish().unwrap_or_default();
        let fallback = (!fallback.is_empty()).then_some(fallback);
        // The fallback is the alt text: its links and pictures are not read, counted.
        // What the cap lifted out of each element of the fallback, by that element.
        let mut under: std::collections::BTreeMap<NodeId, Vec<NodeId>> =
            std::collections::BTreeMap::new();
        for &c in &lifted {
            if let Some(a) = super::lifted_above(tree, c) {
                under.entry(a).or_default().push(c);
            }
        }
        let mut stack: Vec<NodeId> = tree.children(id).to_vec();
        stack.extend(under.remove(&id).unwrap_or_default());
        while let Some(n) = stack.pop() {
            crate::work::add(1);
            if let Some(e) = tree.element(n) {
                let part = match e.local.as_str() {
                    "a" | "area" => tree.attr(n, "href").is_some(),
                    "img" | "picture" | "svg" | "object" | "video" | "audio" | "embed" => true,
                    _ => false,
                };
                if part {
                    self.object_fallback_parts = self.object_fallback_parts.saturating_add(1);
                }
                if !matches!(
                    e.local.as_str(),
                    "picture" | "svg" | "object" | "video" | "audio"
                ) {
                    stack.extend(tree.children(n).iter().copied());
                    // Below the cap its children stand after it.
                    stack.extend(under.remove(&n).unwrap_or_default());
                }
            }
        }
        self.unread.insert(id, super::Unread::Read);
        self.picture_at(id, data, Vec::new(), "data", fallback);
        true
    }

    /// An `img` (or an `input type=image`, a picture that is a button) where it stands: a
    /// picture in the text, or counted in preformatted text,
    /// which holds text only.
    pub(super) fn picture(&mut self, id: NodeId) {
        let srcset = self
            .tree
            .attr(id, "srcset")
            .map(srcset_urls)
            .unwrap_or_default();
        let src = self.tree.attr(id, "src").map(str::to_owned);
        self.picture_at(id, src, srcset, "src", None);
    }

    /// A picture where `id` stands: its address `src` (else the first `srcset` candidate),
    /// read from the attribute `attr` (a `data:` URL the parser dropped there is noted), its
    /// alt text from `alt`, `aria-label`, `title`, else `fallback`; its other facts as for an
    /// `img`. A picture inside preformatted text is counted and left out.
    pub(super) fn picture_at(
        &mut self,
        id: NodeId,
        src: Option<String>,
        srcset: Vec<String>,
        attr: &str,
        fallback: Option<String>,
    ) {
        if self.mode() == super::Mode::Code {
            self.pictures_in_code = self.pictures_in_code.saturating_add(1);
            return;
        }
        let tree = self.tree;
        let src = src.or_else(|| srcset.first().cloned());
        let data_cut = if tree.attr(id, attr).is_none() {
            tree.data_url_cut(id, attr).cloned()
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
        .chain(fallback)
        .find(|a| !a.is_empty());
        // An empty `alt` says the picture is decoration, unless the picture has a name of
        // its own (`aria-label`, `aria-labelledby`; present counts, the safe side for a
        // picture that may need vision): then the later attributes name it.
        let named =
            tree.attr(id, "aria-label").is_some() || tree.attr(id, "aria-labelledby").is_some();
        let empty_alt = alt_attr.is_some_and(|a| collapse(a).is_empty());
        let alt = alt.filter(|_| !empty_alt || named);
        let decorative_by = decorative_by(tree, id, alt_attr.is_some_and(str::is_empty), named);
        let caption = self
            .described(id)
            .map(|t| Rc::from(vec![super::inline::plain(&t)]));
        let sources = if attr == "src" {
            self.sources_of(id)
        } else {
            Rc::default()
        };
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
