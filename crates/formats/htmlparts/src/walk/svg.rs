// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Inline SVG (spec 12.3): an `svg` element in the page is a picture where it stands.
//!
//! - Alt text: `aria-label`, else the text of its first `title` child. Caption: the text of
//!   its first `desc` child, else the `aria-describedby` text (an enclosing figure's caption
//!   comes first, as for every picture). Decorative, `width` and `height` as for an `img`
//! - The text drawn in the picture (`text`, `tspan`, `textPath`) is kept, its `a` links as
//!   links, for the adapter's "Text in the picture: ..." paragraph. Titles, descriptions,
//!   styles, scripts and `foreignObject` content are not drawn text
//! - The picture's bytes: the subtree serialised as a standalone SVG file (see [`Clean`] for
//!   what is left out). Bytes of every serialised picture of a page are added up against
//!   `Caps::max_svg_bytes`; past it a picture keeps its facts and text, not its bytes
//! - An `svg` that draws only one raster `image` is that picture (its address read as an
//!   `img` `src`); other `image` elements are pictures of their own after the drawing, their
//!   addresses left out of its bytes
//! - `foreignObject` content is HTML: the walk reads it in place, after the picture
//! - Ids on the svg and inside it mark its place, so in-page links to them land

use std::collections::HashSet;
use std::rc::Rc;

use crate::{NodeId, NodeKind, Ns, Tree, work};

use super::inline::{HInline, collapse, plain};
use super::media::{HPicture, SvgFacts};
use super::{Mode, Walker};

const SVG_NS: &str = "http://www.w3.org/2000/svg";
const XLINK_NS: &str = "http://www.w3.org/1999/xlink";

/// Elements that draw nothing themselves: a drawing that holds only these and one `image`
/// is that image.
fn draws_nothing(local: &str) -> bool {
    matches!(
        local,
        "svg" | "g" | "a" | "title" | "desc" | "metadata" | "defs" | "clipPath" | "mask" | "style"
    )
}

/// Elements whose content is never drawn where it stands.
fn not_drawn(local: &str) -> bool {
    matches!(
        local,
        "defs" | "clipPath" | "mask" | "metadata" | "symbol" | "marker" | "pattern"
    )
}

/// SVG animation elements: one that animates an address or a handler can run a script.
fn animation(local: &str) -> bool {
    matches!(
        local,
        "set" | "animate" | "animateMotion" | "animateTransform" | "animateColor" | "discard"
    )
}

/// The scheme of an address as a URL parser reads it: leading controls and spaces skipped,
/// tab and line breaks removed anywhere, lower case.
pub(crate) fn clean_scheme(v: &str) -> Option<String> {
    let mut out = String::new();
    for c in v
        .trim_start_matches(|c: char| c <= ' ')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
    {
        if c == ':' {
            out.push(':');
            return crate::scheme(&out);
        }
        // A character no scheme holds ends the look: there is no scheme.
        if !(c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
            return None;
        }
        out.push(c);
    }
    None
}

/// True for an address that runs a script.
pub(crate) fn script_scheme(v: &str) -> bool {
    matches!(
        clean_scheme(v).as_deref(),
        Some("javascript" | "vbscript" | "livescript")
    )
}

/// True when style text can run code or load another file: a script address, an old
/// script expression or binding, an `@import`, or a CSS escape (`\6a`), which could spell any
/// of these. Comments, white space and quotes are taken out first, as they can split a word.
fn unsafe_css(css: &str) -> bool {
    let b = css.as_bytes();
    if b.windows(2)
        .any(|w| w[0] == b'\\' && w[1].is_ascii_hexdigit())
    {
        return true;
    }
    let mut squeezed = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(i) = rest.find("/*") {
        squeezed.push_str(&rest[..i]);
        rest = rest[i + 2..]
            .find("*/")
            .map_or("", |j| &rest[i + 2 + j + 2..]);
    }
    squeezed.push_str(rest);
    work::add(css.len() as u64 / 64);
    let s: String = squeezed
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '\\' | '"' | '\'') && *c > ' ')
        .flat_map(char::to_lowercase)
        .collect();
    [
        "javascript:",
        "vbscript:",
        "livescript:",
        "expression(",
        "@import",
        "-moz-binding",
        "behavior:",
    ]
    .iter()
    .any(|w| s.contains(w))
}

/// True for a name the serialiser may write: an XML name of ASCII letters, digits, `-`, `_`
/// and `.`, starting with a letter or `_`.
fn safe_name(n: &str) -> bool {
    let b = n.as_bytes();
    b.first()
        .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
}

/// True for an attribute naming an address (`href`, `xlink:href`).
fn href_name(n: &str) -> bool {
    n == "href" || n.ends_with(":href")
}

/// The address an element names (`href`, else `xlink:href` or another prefixed `href`).
fn href_of(tree: &Tree, id: NodeId) -> Option<&str> {
    tree.attr(id, "href").or_else(|| {
        tree.element(id)?
            .attrs
            .iter()
            .find(|(n, _)| n.ends_with(":href"))
            .map(|(_, v)| v.as_str())
    })
}

fn escape(out: &mut String, s: &str, attr: bool) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attr => out.push_str("&quot;"),
            // Characters XML does not allow are left out of the file.
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
}

/// What the serialiser left out, for the losses.
#[derive(Default)]
pub(super) struct Clean {
    /// Scripts, event handlers, script addresses, animations of an address or a handler,
    /// and style code that loads other files or may run code.
    pub(super) scripts: u32,
    /// In-page `use` references to shapes outside the `svg`, and `data:` references of a
    /// `use` or other element (no `image`, no `a`): left out of the bytes.
    pub(super) refs_out: u32,
    /// An element that draws was kept: a shape, text, or a `use` whose reference was kept,
    /// outside `defs` and the other containers that are not drawn where they stand.
    pub(super) drawn: bool,
}

/// What the first pass over an `svg` finds.
#[derive(Default)]
struct Facts {
    ids: Vec<String>,
    id_set: HashSet<String>,
    title: Option<String>,
    desc: Option<String>,
    inlines: Vec<HInline>,
    images: Vec<NodeId>,
    foreign: Vec<NodeId>,
    drawn: bool,
    /// Links with a script address: their text stays plain, the link is dropped.
    script_links: u32,
}

enum Step {
    Enter(NodeId, bool, bool),
    /// End of a link: its index in the inlines and its element.
    EndLink(usize, NodeId),
}

impl Walker<'_> {
    /// An `svg` element where it stands. Returns the `foreignObject` elements whose content
    /// the walk reads next, in place; `None` when `tick` stopped the walk.
    pub(super) fn svg(
        &mut self,
        id: NodeId,
        tick: &mut dyn FnMut() -> bool,
    ) -> Option<Vec<NodeId>> {
        if self.mode() == Mode::Code {
            self.pictures_in_code = self.pictures_in_code.saturating_add(1);
            return Some(Vec::new());
        }
        let tree = self.tree;
        let f = self.svg_facts(id, tick)?;
        self.svg_scripts = self.svg_scripts.saturating_add(f.script_links);
        for v in &f.ids {
            self.top().inl.push(HInline::Id(v.clone()));
        }
        let alt = tree
            .attr(id, "aria-label")
            .map(collapse)
            .filter(|a| !a.is_empty())
            .or_else(|| f.title.clone());
        let named = alt.is_some() || tree.attr(id, "aria-labelledby").is_some();
        let decorative_by = super::media::decorative_by(tree, id, false, named);
        let caption = f
            .desc
            .clone()
            .or_else(|| self.described(id))
            .map(|t| Rc::from(vec![plain(&t)]));
        let text = {
            let t = collapse(&inline_text(&f.inlines));
            (!t.is_empty()).then_some(t)
        };
        let mut facts = SvgFacts {
            title: f.title.clone(),
            desc: f.desc.clone(),
            text,
            inlines: f.inlines,
            markup: None,
            over_total: false,
            empty: false,
            refs: Vec::new(),
        };
        // One raster image and nothing drawn: the picture is that image.
        let single = (!f.drawn && f.images.len() == 1)
            .then(|| href_of(tree, f.images[0]).map(str::to_owned))
            .flatten();
        let images = if single.is_some() {
            Vec::new()
        } else {
            let mut clean = Clean::default();
            match self.serialise(id, &f.id_set, &mut facts.refs, &mut clean, tick)? {
                // A picture that draws nothing the page holds (empty, or only references to
                // shapes outside it) is no picture to look at: no bytes.
                Some(_) if !clean.drawn => facts.empty = true,
                Some(m) => {
                    self.svg_bytes = self.svg_bytes.saturating_add(m.len());
                    facts.markup = Some(m);
                }
                None => facts.over_total = true,
            }
            self.svg_scripts = self.svg_scripts.saturating_add(clean.scripts);
            self.svg_refs_out = self.svg_refs_out.saturating_add(clean.refs_out);
            f.images
        };
        let decorative = !decorative_by.is_empty();
        let p = HPicture {
            src: single,
            alt,
            caption,
            decorative,
            decorative_by: decorative_by.clone(),
            width: tree.attr(id, "width").map(str::to_owned),
            height: tree.attr(id, "height").map(str::to_owned),
            svg: Some(facts),
            ..HPicture::default()
        };
        let marks = self.inl_state.marks.marks();
        self.top()
            .inl
            .literal_item(HInline::Picture(Box::new(p)), marks);
        // The other raster images: pictures of their own after the drawing.
        for img in images {
            let Some(src) = href_of(tree, img).filter(|h| !h.trim().is_empty()) else {
                continue;
            };
            let alt = tree
                .attr(img, "aria-label")
                .map(collapse)
                .filter(|a| !a.is_empty());
            let p = HPicture {
                src: Some(src.to_owned()),
                alt,
                decorative,
                decorative_by: decorative_by.clone(),
                width: tree.attr(img, "width").map(str::to_owned),
                height: tree.attr(img, "height").map(str::to_owned),
                data_cut: tree
                    .data_url_cut(img, "href")
                    .or_else(|| tree.data_url_cut(img, "xlink:href"))
                    .cloned(),
                ..HPicture::default()
            };
            self.top()
                .inl
                .literal_item(HInline::Picture(Box::new(p)), marks);
        }
        Some(f.foreign)
    }

    /// The first pass: ids, title, description, drawn text with its links, images,
    /// `foreignObject` elements, and whether anything besides images is drawn.
    fn svg_facts(&mut self, root: NodeId, tick: &mut dyn FnMut() -> bool) -> Option<Facts> {
        let tree = self.tree;
        let hidden = self.hidden;
        let mut f = Facts::default();
        // The text of the current run and of the link being read.
        let mut text = String::new();
        let mut stack = vec![Step::Enter(root, false, false)];
        while let Some(step) = stack.pop() {
            let (n, in_text, in_defs) = match step {
                Step::Enter(n, t, d) => (n, t, d),
                Step::EndLink(at, a) => {
                    // The link's text is what was read since it started.
                    let t = collapse(&std::mem::take(&mut text));
                    if let Some(HInline::Link { href, inlines, .. }) = f.inlines.get_mut(at)
                        && let Some(t) = link_text(tree, a, href, t)
                    {
                        inlines.push(plain(&t));
                    }
                    continue;
                }
            };
            if n != root && !tick() {
                return None;
            }
            work::add(1);
            match tree.kind(n) {
                NodeKind::Text(t) => {
                    if in_text && !hidden.is_hidden(n) {
                        text.push_str(t);
                    }
                }
                NodeKind::Element(e) => {
                    if let Some(v) = tree.attr(n, "id").filter(|v| !v.is_empty()) {
                        f.ids.push(v.to_owned());
                        f.id_set.insert(v.to_owned());
                    }
                    let local = e.local.as_str();
                    let svg = e.ns == Ns::Svg;
                    if local == "script" || (svg && local == "style") {
                        continue;
                    }
                    if svg && local == "foreignObject" {
                        f.foreign.push(n);
                        f.drawn = true;
                        continue;
                    }
                    if svg && matches!(local, "title" | "desc") {
                        if tree.parent(n) == Some(root) {
                            let t = collapse(&super::table::node_text(tree, n));
                            let slot = if local == "title" {
                                &mut f.title
                            } else {
                                &mut f.desc
                            };
                            if slot.is_none() && !t.is_empty() {
                                *slot = Some(t);
                            }
                        }
                        continue;
                    }
                    let defs = in_defs || (svg && not_drawn(local));
                    if svg && local == "image" && !defs {
                        f.images.push(n);
                    } else if svg && !defs && !draws_nothing(local) {
                        f.drawn = true;
                    }
                    let is_text = in_text || (svg && local == "text");
                    if svg
                        && local == "a"
                        && !defs
                        && let Some(href) = href_of(tree, n).filter(|h| {
                            let script = script_scheme(h);
                            f.script_links += u32::from(script);
                            !script
                        })
                    {
                        // Text before the link is its own run.
                        let before = collapse(&std::mem::take(&mut text));
                        push_run(&mut f.inlines, &before);
                        if !f.inlines.is_empty() {
                            f.inlines.push(plain(" "));
                        }
                        f.inlines.push(HInline::Link {
                            href: href.to_owned(),
                            title: None,
                            rel: Vec::new(),
                            inlines: Vec::new(),
                        });
                        stack.push(Step::EndLink(f.inlines.len() - 1, n));
                    }
                    // A `text` element, or a `tspan` placed on its own, starts a new run.
                    let run = local == "text"
                        || (local == "tspan"
                            && ["x", "y", "dy"].iter().any(|a| tree.attr(n, a).is_some()));
                    if is_text && svg && run && !text.is_empty() && !text.ends_with(' ') {
                        text.push(' ');
                    }
                    stack.extend(
                        tree.children(n)
                            .iter()
                            .rev()
                            .map(|&c| Step::Enter(c, is_text, defs)),
                    );
                }
                _ => {}
            }
        }
        push_run(&mut f.inlines, &collapse(&text));
        Some(f)
    }

    /// The second pass: the subtree as a standalone SVG file, without what can run code or
    /// load other files ([`Clean`]); external `use` addresses go into `refs`. `None` inside
    /// when the page's total of SVG bytes would be passed; `None` outside when `tick`
    /// stopped the walk.
    fn serialise(
        &mut self,
        root: NodeId,
        ids: &HashSet<String>,
        refs: &mut Vec<String>,
        clean: &mut Clean,
        tick: &mut dyn FnMut() -> bool,
    ) -> Option<Option<String>> {
        enum S<'t> {
            /// A node, and whether it stands in a container that is not drawn in place.
            Enter(NodeId, bool),
            Exit(&'t str),
        }
        let tree = self.tree;
        let room = self.max_svg_bytes.saturating_sub(self.svg_bytes);
        let mut out = String::new();
        let mut stack = vec![S::Enter(root, false)];
        while let Some(s) = stack.pop() {
            if out.len() > room {
                return Some(None);
            }
            let n = match s {
                S::Exit(name) => {
                    out.push_str("</");
                    out.push_str(name);
                    out.push('>');
                    continue;
                }
                S::Enter(n, d) => (n, d),
            };
            let (n, in_defs) = n;
            if n != root && !tick() {
                return None;
            }
            work::add(1);
            let e = match tree.kind(n) {
                NodeKind::Text(t) => {
                    work::add(t.len() as u64 / 64);
                    escape(&mut out, t, false);
                    continue;
                }
                NodeKind::Element(e) => e,
                _ => continue,
            };
            let local = e.local.as_str();
            if local == "script" {
                clean.scripts = clean.scripts.saturating_add(1);
                continue;
            }
            if e.ns != Ns::Svg {
                // Not SVG (HTML in a title, or another vocabulary): its text only.
                stack.extend(tree.children(n).iter().rev().map(|&c| S::Enter(c, in_defs)));
                continue;
            }
            if local == "foreignObject" || !safe_name(local) {
                // HTML is read in place; a name XML cannot hold is left out.
                continue;
            }
            if animation(local)
                && tree.attr(n, "attributeName").is_some_and(|a| {
                    let a = a.trim().to_ascii_lowercase();
                    let a = a.rsplit(':').next().unwrap_or("");
                    a == "href" || a.starts_with("on")
                })
            {
                clean.scripts = clean.scripts.saturating_add(1);
                continue;
            }
            if local == "style" && unsafe_css(&super::table::node_text(tree, n)) {
                clean.scripts = clean.scripts.saturating_add(1);
                continue;
            }
            out.push('<');
            out.push_str(local);
            if n == root {
                out.push_str(" xmlns=\"");
                out.push_str(SVG_NS);
                out.push_str("\" xmlns:xlink=\"");
                out.push_str(XLINK_NS);
                out.push('"');
            }
            // A `use` draws only when its reference is kept.
            let mut kept_ref = false;
            for (name, value) in &e.attrs {
                work::add(1 + (name.len() + value.len()) as u64 / 64);
                let lower = name.to_ascii_lowercase();
                if lower.starts_with("on") {
                    clean.scripts = clean.scripts.saturating_add(1);
                    continue;
                }
                if lower == "xmlns" || lower.starts_with("xmlns:") {
                    continue;
                }
                let attr_ok = match name.split_once(':') {
                    Some((p, l)) => matches!(p, "xlink" | "xml") && safe_name(l),
                    None => safe_name(name),
                };
                if !attr_ok {
                    continue;
                }
                if script_scheme(value) {
                    // A link's script address is counted with its link (the first pass).
                    if !(local == "a" && href_name(&lower)) {
                        clean.scripts = clean.scripts.saturating_add(1);
                    }
                    continue;
                }
                if lower == "style" && unsafe_css(value) {
                    clean.scripts = clean.scripts.saturating_add(1);
                    continue;
                }
                if href_name(&lower) {
                    match local {
                        // A raster image is a picture of its own.
                        "image" => continue,
                        "a" => {
                            // A `data:` link is listed with the links, not kept.
                            if clean_scheme(value).as_deref() == Some("data") {
                                continue;
                            }
                        }
                        _ => {
                            let v = value.trim();
                            if let Some(target) = v.strip_prefix('#') {
                                if !ids.contains(target) {
                                    clean.refs_out = clean.refs_out.saturating_add(1);
                                    continue;
                                }
                                kept_ref = true;
                            } else if clean_scheme(v).as_deref() == Some("data") {
                                clean.refs_out = clean.refs_out.saturating_add(1);
                                continue;
                            } else {
                                if !v.is_empty() {
                                    refs.push(v.to_owned());
                                }
                                continue;
                            }
                        }
                    }
                }
                out.push(' ');
                out.push_str(name);
                out.push_str("=\"");
                escape(&mut out, value, true);
                out.push('"');
            }
            out.push('>');
            let defs = in_defs || not_drawn(local);
            if !defs && !draws_nothing(local) && (local != "use" || kept_ref) {
                clean.drawn = true;
            }
            stack.push(S::Exit(local));
            stack.extend(tree.children(n).iter().rev().map(|&c| S::Enter(c, defs)));
        }
        if out.len() > room {
            return Some(None);
        }
        work::add(out.len() as u64 / 64);
        Some(Some(out))
    }
}

/// The text of an SVG link: the text read inside it, else its `aria-label`, else its
/// address as written, unless that is a script or `data:` address, which is never written
/// as text (the link then shows nothing and the adapter counts it).
fn link_text(tree: &Tree, a: NodeId, href: &str, read: String) -> Option<String> {
    if !read.is_empty() {
        return Some(read);
    }
    if let Some(l) = tree
        .attr(a, "aria-label")
        .map(collapse)
        .filter(|l| !l.is_empty())
    {
        return Some(l);
    }
    let h = href.trim();
    let hides = script_scheme(h) || clean_scheme(h).as_deref() == Some("data");
    (!h.is_empty() && !hides).then(|| h.to_owned())
}

/// Adds a run of drawn text, a space before it when something comes before.
fn push_run(list: &mut Vec<HInline>, run: &str) {
    if run.is_empty() {
        return;
    }
    if list.is_empty() {
        list.push(plain(run));
    } else {
        list.push(plain(&format!(" {run}")));
    }
}

/// The plain text of the drawn text and its links, runs joined with a space.
fn inline_text(list: &[HInline]) -> String {
    let mut out = String::new();
    for i in list {
        work::add(1);
        let t = match i {
            HInline::Text { text, .. } => text.as_str(),
            HInline::Link { inlines, .. } => match inlines.first() {
                Some(HInline::Text { text, .. }) => text.as_str(),
                _ => "",
            },
            _ => "",
        };
        if !t.is_empty() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(t);
        }
    }
    out
}
