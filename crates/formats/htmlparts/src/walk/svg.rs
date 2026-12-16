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
//! - The picture's bytes: the subtree serialised as a standalone SVG file by an allowlist
//!   ([`serialise`]): only SVG elements and attributes from fixed lists are written, so no
//!   script, event handler, outside address or style code reaches the file; what is left
//!   out is counted ([`Clean`]). Bytes of every serialised picture of a page are added up
//!   against `Caps::max_svg_bytes`; past it a picture keeps its facts and text, not its bytes.
//!   SVG files the page carries (`data:` URLs, parts) go through the same serialiser
//!   ([`crate::clean_svg`])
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

/// Elements that draw a shape or text where they stand (`use` only when its reference is kept,
/// `image` only when its address is kept). A drawing with none of these outside the
/// containers that are not drawn ([`not_drawn`]) draws nothing.
fn draws(local: &str) -> bool {
    matches!(
        local,
        "circle" | "ellipse" | "line" | "path" | "polygon" | "polyline" | "rect" | "text"
    )
}

/// Elements whose content is never drawn where it stands.
fn not_drawn(local: &str) -> bool {
    matches!(
        local,
        "defs" | "clipPath" | "mask" | "metadata" | "symbol" | "marker" | "pattern" | "filter"
    )
}

/// True when an element and its content are not drawn where they stand: a container of
/// [`not_drawn`], a `title` or `desc` (text for the alt and caption), or an element hidden by
/// an attribute ([`invisible`]). Both passes use it, so a link the first pass does not read
/// is counted by the serialiser.
fn undrawn(tree: &Tree, n: NodeId, local: &str) -> bool {
    not_drawn(local) || matches!(local, "title" | "desc") || invisible(tree, n)
}

/// True for an element that hides itself and its content by an attribute
/// (`display="none"`, `visibility="hidden"` or `"collapse"`). Style sheets are not read.
fn invisible(tree: &Tree, n: NodeId) -> bool {
    let is = |a: &str, v: &[&str]| {
        tree.attr(n, a)
            .is_some_and(|x| v.iter().any(|w| x.trim().eq_ignore_ascii_case(w)))
    };
    is("display", &["none"]) || is("visibility", &["hidden", "collapse"])
}

/// The SVG elements the serialiser writes (review ruling of B7c): drawing, structure, text,
/// gradients, patterns, markers, clips, masks, filter primitives and the animation of
/// geometry. Every other element (scripts, `style`, `foreignObject`, fonts, `handler`,
/// `listener`, unknown names) is left out with its content. Names are case sensitive, as SVG
/// names are.
fn listed_element(local: &str) -> bool {
    matches!(
        local,
        // Drawing.
        "circle" | "ellipse" | "line" | "path" | "polygon" | "polyline" | "rect" | "image"
            | "use"
            // Structure.
            | "svg" | "g" | "defs" | "symbol" | "title" | "desc" | "switch" | "a"
            // Text.
            | "text" | "tspan" | "textPath"
            // Paint servers, markers, clips and masks.
            | "linearGradient" | "radialGradient" | "stop" | "pattern" | "marker"
            | "clipPath" | "mask"
            // Filters.
            | "filter" | "feBlend" | "feColorMatrix" | "feComponentTransfer" | "feComposite"
            | "feConvolveMatrix" | "feDiffuseLighting" | "feDisplacementMap"
            | "feDistantLight" | "feDropShadow" | "feFlood" | "feFuncA" | "feFuncB"
            | "feFuncG" | "feFuncR" | "feGaussianBlur" | "feImage" | "feMerge"
            | "feMergeNode" | "feMorphology" | "feOffset" | "fePointLight"
            | "feSpecularLighting" | "feSpotLight" | "feTile" | "feTurbulence"
            // Animation of geometry (their target is checked, [`animated`]).
            | "set" | "animate" | "animateTransform" | "animateMotion" | "mpath"
    )
}

/// Elements that carry or start code: counted with the scripts when left out.
fn script_element(local: &str) -> bool {
    ["script", "handler", "listener"]
        .iter()
        .any(|w| local.eq_ignore_ascii_case(w))
}

/// Geometry and paint attributes an animation may change: the only values of
/// `attributeName` kept (an animation of anything else, such as `style`, `class` or an
/// address, is left out).
fn animated(name: &str) -> bool {
    matches!(
        name,
        "x" | "y"
            | "x1"
            | "y1"
            | "x2"
            | "y2"
            | "cx"
            | "cy"
            | "r"
            | "rx"
            | "ry"
            | "fx"
            | "fy"
            | "fr"
            | "width"
            | "height"
            | "d"
            | "points"
            | "transform"
            | "gradientTransform"
            | "patternTransform"
            | "viewBox"
            | "offset"
            | "dx"
            | "dy"
            | "rotate"
            | "startOffset"
            | "pathLength"
            | "opacity"
            | "fill"
            | "fill-opacity"
            | "fill-rule"
            | "stroke"
            | "stroke-width"
            | "stroke-opacity"
            | "stroke-dasharray"
            | "stroke-dashoffset"
            | "stroke-linecap"
            | "stroke-linejoin"
            | "stop-color"
            | "stop-opacity"
            | "flood-color"
            | "flood-opacity"
            | "lighting-color"
            | "color"
            | "display"
            | "visibility"
            | "font-size"
            | "stdDeviation"
    )
}

/// The attributes the serialiser writes (without a prefix; `xlink:href`, `xml:space` and
/// `xml:lang` are the only prefixed ones): geometry, presentation, paint servers, markers,
/// clips, masks, filters and animation timing. Not `style`, `class`, event handlers,
/// `xml:base` or any other name.
fn listed_attr(name: &str) -> bool {
    animated(name)
        || matches!(
            name,
            "id" | "lang" | "href" | "preserveAspectRatio" | "version" | "pathLength"
                | "lengthAdjust" | "textLength" | "method" | "spacing" | "side" | "path"
                // Paint servers, markers, clips, masks.
                | "gradientUnits" | "spreadMethod" | "patternUnits" | "patternContentUnits"
                | "markerUnits" | "markerWidth" | "markerHeight" | "refX" | "refY" | "orient"
                | "clipPathUnits" | "maskUnits" | "maskContentUnits" | "clip-path"
                | "clip-rule" | "mask" | "marker-start" | "marker-mid" | "marker-end"
                // Presentation.
                | "stroke-miterlimit" | "overflow" | "font-family" | "font-weight"
                | "font-style" | "font-variant" | "font-stretch" | "text-anchor"
                | "dominant-baseline" | "alignment-baseline" | "baseline-shift"
                | "letter-spacing" | "word-spacing" | "text-decoration" | "writing-mode"
                | "direction" | "unicode-bidi" | "paint-order" | "vector-effect"
                | "shape-rendering" | "text-rendering" | "image-rendering"
                | "color-interpolation" | "color-interpolation-filters" | "transform-origin"
                | "clip" | "isolation" | "mix-blend-mode"
                // Filters.
                | "filter" | "filterUnits" | "primitiveUnits" | "in" | "in2" | "result"
                | "mode" | "type" | "values" | "operator" | "k1" | "k2" | "k3" | "k4"
                | "order" | "kernelMatrix" | "divisor" | "bias" | "targetX" | "targetY"
                | "edgeMode" | "preserveAlpha" | "surfaceScale" | "diffuseConstant"
                | "specularConstant" | "specularExponent" | "kernelUnitLength" | "scale"
                | "xChannelSelector" | "yChannelSelector" | "radius" | "baseFrequency"
                | "numOctaves" | "seed" | "stitchTiles" | "azimuth" | "elevation" | "z"
                | "pointsAtX" | "pointsAtY" | "pointsAtZ" | "limitingConeAngle"
                | "tableValues" | "slope" | "intercept" | "amplitude" | "exponent"
                // Animation.
                | "attributeName" | "attributeType" | "from" | "to" | "by" | "begin"
                | "dur" | "end" | "min" | "max" | "restart" | "repeatCount" | "repeatDur"
                | "calcMode" | "keyTimes" | "keySplines" | "keyPoints" | "additive"
                | "accumulate" | "origin"
        )
}

/// The CSS functions a written value may call (review ruling of B7c, fix round 2): colours
/// and the transform functions; `url` only with a place in the file ([`value_ok`]). Any other
/// function (`image-set`, `image`, `cross-fade`, `src`, `var`, `attr` ...) can name another
/// file or is not needed to draw.
const FUNCTIONS: &[&str] = &[
    "url",
    "rgb",
    "rgba",
    "hsl",
    "hsla",
    "matrix",
    "translate",
    "translatex",
    "translatey",
    "scale",
    "scalex",
    "scaley",
    "rotate",
    "skewx",
    "skewy",
];

/// True when an attribute value may be written: no quote (no quoted string survives), no
/// backslash (an escape can spell any name), and every function it calls is in
/// [`FUNCTIONS`], a `url(...)` only naming a place in the same file (`url(#id)`).
fn value_ok(value: &str) -> bool {
    // One pass over the bytes: a byte is looked at once (a `url(...)` is skipped to its `)`),
    // and each byte looked at is one step of work.
    let b = value.as_bytes();
    let mut i = 0;
    // Where the run of name characters before `i` starts.
    let mut name_from = 0;
    let ok = loop {
        let Some(&c) = b.get(i) else {
            break true;
        };
        match c {
            b'\\' | b'\'' | b'"' => break false,
            b'(' => {
                let name = value[name_from..i].to_ascii_lowercase();
                if !FUNCTIONS.contains(&name.as_str()) {
                    break false;
                }
                if name == "url" {
                    let end = b[i..]
                        .iter()
                        .position(|&x| x == b')')
                        .map_or(b.len(), |k| i + k);
                    let inner = value[i + 1..end].trim_matches(|c: char| c.is_ascii_whitespace());
                    if !inner.starts_with('#') || inner.contains(['\\', '\'', '"']) {
                        break false;
                    }
                    i = end;
                }
                name_from = i + 1;
            }
            c if c.is_ascii_alphanumeric() || c == b'-' || c == b'_' => {}
            _ => name_from = i + 1,
        }
        i += 1;
    };
    work::add(i.min(b.len()) as u64 + 1);
    ok
}

/// True for a `data:` URL of a raster picture type, which a picture file may hold.
fn raster_data(value: &str) -> bool {
    if clean_scheme(value).as_deref() != Some("data") {
        return false;
    }
    let after = value
        .trim_start_matches(|c: char| c <= ' ')
        .get(5..)
        .unwrap_or("")
        .trim_start()
        .to_ascii_lowercase();
    [
        "image/png",
        "image/jpeg",
        "image/gif",
        "image/webp",
        "image/avif",
        "image/bmp",
    ]
    .iter()
    .any(|t| after.starts_with(t) && after[t.len()..].starts_with([';', ',']))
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

/// A Unicode noncharacter: U+FDD0 to U+FDEF and the last two code points of each plane.
fn noncharacter(c: char) -> bool {
    let u = c as u32;
    (0xfdd0..=0xfdef).contains(&u) || u & 0xfffe == 0xfffe
}

/// Escapes `s` onto `out`; false, with `out` past `room`, as soon as it passes `room` (so a
/// huge text is never escaped whole first).
fn escape(out: &mut String, s: &str, attr: bool, room: usize) -> bool {
    for c in s.chars() {
        if out.len() > room {
            return false;
        }
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attr => out.push_str("&quot;"),
            // Characters XML does not allow are left out of the file; noncharacters (U+FFFE,
            // U+FFFF and the others) become U+FFFD, as an XML reader refuses some of them.
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c if noncharacter(c) => out.push('\u{fffd}'),
            c => out.push(c),
        }
    }
    out.len() <= room
}

/// What the serialiser left out, for the losses.
#[derive(Default)]
pub(crate) struct Clean {
    /// Scripts, event handlers, script addresses, animations of an address or a handler,
    /// and style code that may run code or load another file.
    pub(crate) scripts: u32,
    /// In-page `use` references to shapes outside the `svg`, `data:` references of a `use`,
    /// and (in a file the page carries) addresses of pictures outside it: left out.
    pub(crate) refs_out: u32,
    /// Other elements and attributes not on the lists (style sheets, `style` and `class`
    /// attributes, `url()` values naming other files, unknown names, `xml:base`).
    pub(crate) left_out: u32,
    /// An element that draws was kept (see [`draws`]).
    pub(crate) drawn: bool,
}

/// What the serialiser is writing.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    /// An `svg` in the page: its `image` elements are pictures of their own, its links are
    /// read as links in the drawn text, its outside `use` addresses are listed, its
    /// `foreignObject` content is read in place.
    Page,
    /// An SVG file the page carries: nothing of it is read elsewhere, so whatever is left out
    /// is counted; a raster `data:` picture in it is kept.
    File,
}

/// The ids of the elements under `root`.
pub(crate) fn ids_under(tree: &Tree, root: NodeId) -> HashSet<String> {
    let mut ids = HashSet::new();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        work::add(1);
        if let Some(v) = tree.attr(n, "id").filter(|v| !v.is_empty()) {
            ids.insert(v.to_owned());
        }
        stack.extend(tree.children(n).iter().copied());
    }
    ids
}

/// The address an element names (`href`, else `xlink:href` or another prefixed `href`).
fn href_of(tree: &Tree, id: NodeId) -> Option<&str> {
    let e = tree.element(id)?;
    e.attrs
        .iter()
        .find(|(n, _)| n == "href")
        .or_else(|| e.attrs.iter().find(|(n, _)| n.ends_with(":href")))
        .map(|(_, v)| v.as_str())
}

/// The name of the address attribute the first pass reads on an element (`href`, else the
/// first prefixed `href`).
fn href_attr(tree: &Tree, id: NodeId) -> Option<&str> {
    let e = tree.element(id)?;
    e.attrs
        .iter()
        .find(|(n, _)| n == "href")
        .or_else(|| e.attrs.iter().find(|(n, _)| n.ends_with(":href")))
        .map(|(n, _)| n.as_str())
}

/// Writes the subtree at `root` as a standalone SVG file by the allowlist: SVG elements of
/// [`listed_element`] and attributes of [`listed_attr`] only, values with `url()` only
/// when they name a place in the file, addresses only as `#id` of an element in the file
/// (`ids`) or a raster `data:` picture of a file's `image`. What is left out is counted in
/// `clean`; outside `use` addresses of a page's svg go into `refs`. `None` inside past
/// `room` bytes; `None` outside when `tick` stopped.
#[allow(clippy::too_many_arguments)]
pub(crate) fn serialise(
    tree: &Tree,
    root: NodeId,
    ids: &HashSet<String>,
    room: usize,
    source: Source,
    refs: &mut Vec<String>,
    clean: &mut Clean,
    tick: &mut dyn FnMut() -> bool,
) -> Option<Option<String>> {
    enum S<'t> {
        /// A node, and whether it stands in a container that is not drawn in place.
        Enter(NodeId, bool),
        Exit(&'t str),
    }
    let file = source == Source::File;
    let mut out = String::new();
    let mut guard = crate::tree::TextGuard::default();
    let mut dropped: std::collections::BTreeSet<NodeId> = std::collections::BTreeSet::new();
    let mut stack = vec![S::Enter(root, false)];
    while let Some(s) = stack.pop() {
        if out.len() > room {
            return Some(None);
        }
        let (n, in_defs) = match s {
            S::Exit(name) => {
                out.push_str("</");
                out.push_str(name);
                out.push('>');
                continue;
            }
            S::Enter(n, d) => (n, d),
        };
        if n != root && !tick() {
            return None;
        }
        work::add(1);
        // Text of a script, a style or raw text (also lifted out of its element below the
        // depth cap) is never written.
        let skipped = guard.skip(tree, n);
        // Below the depth cap the content of an element the file leaves out (an HTML or
        // unknown element) stands after it: left out with it.
        let outside = tree.lifted_from(n).is_some_and(|p| {
            dropped.contains(&p)
                || tree
                    .element(p)
                    .is_none_or(|e| !(e.ns == Ns::Svg && listed_element(&e.local)))
        });
        if outside {
            if tree.lifted_parents.contains(&n) {
                dropped.insert(n);
            }
            if tree.element(n).is_some() {
                clean.left_out = clean.left_out.saturating_add(1);
            }
            continue;
        }
        if skipped && !tree.hides_text(n) {
            if tree.element(n).is_some() {
                clean.left_out = clean.left_out.saturating_add(1);
            }
            continue;
        }
        let e = match tree.kind(n) {
            NodeKind::Text(t) => {
                work::add(t.len() as u64 / 64);
                if !escape(&mut out, t, false, room) {
                    return Some(None);
                }
                continue;
            }
            NodeKind::Element(e) => e,
            // A style sheet the file asks for is left out, counted; comments and other
            // processing instructions are not written.
            NodeKind::ProcessingInstruction { target } => {
                if target.eq_ignore_ascii_case("xml-stylesheet") {
                    clean.left_out = clean.left_out.saturating_add(1);
                }
                continue;
            }
            _ => continue,
        };
        let local = e.local.as_str();
        if script_element(local) {
            clean.scripts = clean.scripts.saturating_add(1);
            continue;
        }
        if e.ns == Ns::Svg && local == "foreignObject" {
            // HTML: read in place for a page's svg; a file's is not read anywhere.
            clean.left_out = clean.left_out.saturating_add(u32::from(file));
            continue;
        }
        if e.ns == Ns::Svg && local == "image" && !file {
            // A raster image of a page's svg is a picture of its own.
            continue;
        }
        if e.ns != Ns::Svg || !listed_element(local) {
            // A style sheet that may run code counts with the scripts; it is read from its
            // own text only (an element inside it is no style sheet).
            let code = e.ns == Ns::Svg && local == "style" && unsafe_css(&own_text(tree, n));
            if code {
                clean.scripts = clean.scripts.saturating_add(1);
            } else {
                clean.left_out = clean.left_out.saturating_add(1);
            }
            continue;
        }
        if matches!(local, "set" | "animate" | "animateTransform") {
            let target = tree.attr(n, "attributeName").map(str::trim).unwrap_or("");
            let last = target.rsplit(':').next().unwrap_or("").to_ascii_lowercase();
            if last == "href" || last.starts_with("on") {
                clean.scripts = clean.scripts.saturating_add(1);
                continue;
            }
            if !animated(target) {
                let code = ["to", "from", "by", "values"]
                    .iter()
                    .any(|a| tree.attr(n, a).is_some_and(unsafe_css));
                if code {
                    clean.scripts = clean.scripts.saturating_add(1);
                } else {
                    clean.left_out = clean.left_out.saturating_add(1);
                }
                continue;
            }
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
        let defs = in_defs || undrawn(tree, n, local);
        // A page's link is read by the first pass, which counts its one script address; the
        // first pass reads no link in a container that is not drawn.
        let link_href = (!file && local == "a" && !defs)
            .then(|| href_attr(tree, n))
            .flatten();
        // A `use` or `image` draws only when its address is kept.
        let mut kept_ref = false;
        for (name, value) in &e.attrs {
            work::add(1 + (name.len() + value.len()) as u64 / 64);
            let last = name.rsplit(':').next().unwrap_or("");
            if last.to_ascii_lowercase().starts_with("on") {
                clean.scripts = clean.scripts.saturating_add(1);
                continue;
            }
            // `xmlns`, `xmlns:x`, and `:xmlns` (the HTML parser's form of `xmlns`).
            if last == "xmlns" || name.starts_with("xmlns:") {
                // The file's own namespaces are written on its root.
                continue;
            }
            let href = name == "href" || name == "xlink:href";
            let listed = match name.split_once(':') {
                Some(_) => href || matches!(name.as_str(), "xml:space" | "xml:lang"),
                None => listed_attr(name),
            };
            if script_scheme(value) {
                if link_href != Some(name.as_str()) {
                    clean.scripts = clean.scripts.saturating_add(1);
                }
                continue;
            }
            if !listed || (!href && !value_ok(value)) {
                if unsafe_css(value) {
                    clean.scripts = clean.scripts.saturating_add(1);
                } else {
                    clean.left_out = clean.left_out.saturating_add(1);
                }
                continue;
            }
            // An address is trimmed as a URL parser trims it (C0 controls and space only) and
            // written trimmed.
            let v = value.trim_matches(|c: char| c <= ' ');
            if href {
                let place = v.strip_prefix('#');
                let keep = match (local, place) {
                    (_, Some(id)) => local != "image" && ids.contains(id),
                    ("image" | "feImage", None) => file && raster_data(v),
                    _ => false,
                };
                if !keep {
                    match (local, place) {
                        // Links of a page's svg are read as links; its images are pictures.
                        // A page's link the first pass read is a link in the drawn text.
                        ("a", _) if !file && !defs => {}
                        ("a", _) => clean.left_out = clean.left_out.saturating_add(1),
                        (_, Some(_)) => clean.refs_out = clean.refs_out.saturating_add(1),
                        (_, None) if clean_scheme(v).as_deref() == Some("data") || file => {
                            clean.refs_out = clean.refs_out.saturating_add(1);
                        }
                        (_, None) => {
                            if !v.is_empty() {
                                refs.push(v.to_owned());
                            }
                        }
                    }
                    continue;
                }
                kept_ref = true;
            }
            out.push(' ');
            out.push_str(name);
            out.push_str("=\"");
            if !escape(&mut out, if href { v } else { value }, true, room) {
                return Some(None);
            }
            out.push('"');
        }
        out.push('>');
        if !defs && (draws(local) || (matches!(local, "use" | "image") && kept_ref)) {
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

/// The text children of an element (a style sheet's own text).
fn own_text(tree: &Tree, n: NodeId) -> String {
    let mut out = String::new();
    for &c in tree.children(n) {
        work::add(1);
        if let NodeKind::Text(t) = tree.kind(c) {
            out.push_str(t);
        }
    }
    out
}

/// What the first pass over an `svg` finds.
#[derive(Default)]
struct Facts {
    ids: Vec<String>,
    id_set: HashSet<String>,
    title: Option<String>,
    desc: Option<String>,
    inlines: Vec<HInline>,
    /// Every `image`, and how many stand outside the containers that are not drawn.
    images: Vec<NodeId>,
    loose_images: usize,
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
        // One raster image and nothing else drawn: the picture is that image.
        let single_image = (!f.drawn && f.images.len() == 1 && f.loose_images == 1)
            .then(|| f.images[0])
            .filter(|&i| href_of(tree, i).is_some_and(|h| !h.trim().is_empty()));
        // The bytes are written also for that image's svg, so what they leave out is
        // counted; then they are not kept.
        let room = self.max_svg_bytes.saturating_sub(self.svg_bytes);
        let mut clean = Clean::default();
        let written = serialise(
            tree,
            id,
            &f.id_set,
            if single_image.is_some() {
                usize::MAX
            } else {
                room
            },
            Source::Page,
            &mut facts.refs,
            &mut clean,
            tick,
        )?;
        self.svg_scripts = self.svg_scripts.saturating_add(clean.scripts);
        self.svg_refs_out = self.svg_refs_out.saturating_add(clean.refs_out);
        self.svg_left_out = self.svg_left_out.saturating_add(clean.left_out);
        let single = single_image.and_then(|i| href_of(tree, i).map(str::to_owned));
        let images = if single.is_some() {
            Vec::new()
        } else {
            match written {
                // A picture that draws nothing the page holds (empty, only images, or only
                // references to shapes outside it) is no picture to look at: no bytes.
                Some(_) if !clean.drawn => facts.empty = true,
                Some(m) => {
                    self.svg_bytes = self.svg_bytes.saturating_add(m.len());
                    facts.markup = Some(m);
                }
                None => facts.over_total = true,
            }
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
        // The other raster images: pictures of their own after the drawing. An image whose
        // `data:` URL the parser dropped for its size is a picture with that noted.
        for img in images {
            let src = href_of(tree, img)
                .filter(|h| !h.trim().is_empty())
                .map(str::to_owned);
            let data_cut = tree
                .data_url_cut(img, "href")
                .or_else(|| tree.data_url_cut(img, "xlink:href"))
                .cloned();
            if src.is_none() && data_cut.is_none() {
                continue;
            }
            let alt = tree
                .attr(img, "aria-label")
                .map(collapse)
                .filter(|a| !a.is_empty());
            let p = HPicture {
                src,
                alt,
                decorative,
                decorative_by: decorative_by.clone(),
                width: tree.attr(img, "width").map(str::to_owned),
                height: tree.attr(img, "height").map(str::to_owned),
                data_cut,
                ..HPicture::default()
            };
            self.top()
                .inl
                .literal_item(HInline::Picture(Box::new(p)), marks);
        }
        Some(f.foreign)
    }

    /// The first pass: ids, title, description, drawn text with its links, images,
    /// `foreignObject` elements, and whether anything besides images is drawn. Text inside
    /// the containers that are not drawn ([`not_drawn`]) or under an element hidden by an
    /// attribute ([`invisible`]) is not drawn text. Text drawn only through a `use` is not
    /// read (a later step).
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
                    match link_text(tree, a, t) {
                        Some(t) => {
                            if let Some(HInline::Link { inlines, .. }) = f.inlines.get_mut(at) {
                                inlines.push(plain(&t));
                            }
                        }
                        // A link that shows no text adds no drawn text (the space before it
                        // goes too).
                        None => {
                            f.inlines[at] = plain("");
                            if at > 0 {
                                f.inlines[at - 1] = plain("");
                            }
                        }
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
                    // Drawn text is the text of SVG text content elements only: an element
                    // a `text` holds that is none (an HTML or unknown one) draws nothing.
                    let drawn = tree
                        .lifted_from(n)
                        .or_else(|| tree.parent(n))
                        .and_then(|p| tree.element(p))
                        .is_some_and(|e| {
                            e.ns == Ns::Svg
                                && matches!(e.local.as_str(), "text" | "tspan" | "textPath" | "a")
                        });
                    if in_text && !in_defs && drawn && !hidden.is_hidden(n) {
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
                    if script_element(local) || (svg && local == "style") {
                        continue;
                    }
                    if svg && local == "foreignObject" {
                        f.foreign.push(n);
                        f.drawn = true;
                        continue;
                    }
                    if svg && matches!(local, "title" | "desc") {
                        if tree.parent(n) == Some(root) {
                            let t = collapse(&super::shadow::own_flat_text(tree, n));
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
                    let defs = in_defs || (svg && undrawn(tree, n, local));
                    if svg && local == "image" {
                        f.images.push(n);
                        f.loose_images += usize::from(!defs);
                    } else if svg && !defs && (draws(local) || local == "use") {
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
                            note: None,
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
        f.inlines
            .retain(|i| !matches!(i, HInline::Text { text, .. } if text.is_empty()));
        Some(f)
    }
}

/// The text of an SVG link: the text read inside it, else its `aria-label`; `None` when it
/// shows none (its address is never written as drawn text).
fn link_text(tree: &Tree, a: NodeId, read: String) -> Option<String> {
    if !read.is_empty() {
        return Some(read);
    }
    tree.attr(a, "aria-label")
        .map(collapse)
        .filter(|l| !l.is_empty())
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

/// An SVG file the page carries (a `data:` URL or a part), cleaned by the allowlist.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SvgFile {
    /// The file as Rezzer writes it; `None` when it does not parse, draws nothing, or the
    /// read was stopped.
    pub markup: Option<String>,
    /// The bytes are not well-formed XML with an `svg` root in the SVG namespace (a browser
    /// draws such a file in no picture either).
    pub unreadable: bool,
    /// The file draws nothing (see [`SvgFacts::empty`]).
    pub empty: bool,
    /// `tick` stopped the read.
    pub stopped: bool,
    /// The written file would pass `Caps::max_svg_bytes`: not written.
    pub over_room: bool,
    /// A read cap of the XML parser cut the file (its name, as in [`crate::CapHit::cap`]):
    /// not written, as part of the file is missing.
    pub cap: Option<&'static str>,
    /// What was left out, as for an inline SVG ([`crate::WalkFacts::svg_scripts`] and the
    /// fields after it).
    pub scripts: u32,
    pub refs_out: u32,
    pub left_out: u32,
}

/// Reads SVG bytes (UTF-8, an optional byte order mark) with the XML parser under `caps` and
/// writes them again by the same allowlist as an inline SVG, so the asset holds no script,
/// event handler, outside address or style code. Raster `data:` pictures inside are kept;
/// what else is left out is counted.
pub fn clean_svg(bytes: &[u8], caps: &crate::Caps, tick: &mut dyn FnMut() -> bool) -> SvgFile {
    let mut out = SvgFile::default();
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let Ok(text) = std::str::from_utf8(bytes) else {
        out.unreadable = true;
        return out;
    };
    let run = crate::xml::parse_xml(text, caps, tick);
    if run.parsed.stopped {
        out.stopped = true;
        return out;
    }
    if let Some(hit) = run.prefix_hit.as_ref().or(run.parsed.facts.cut.first()) {
        out.cap = Some(hit.cap);
        return out;
    }
    if run.errors.is_some() {
        out.unreadable = true;
        return out;
    }
    let tree = &run.parsed.tree;
    // A style sheet the file asks for before its root is left out, counted.
    let mut clean = Clean::default();
    for &c in tree.children(tree.document()) {
        if let NodeKind::ProcessingInstruction { target } = tree.kind(c)
            && target.eq_ignore_ascii_case("xml-stylesheet")
        {
            clean.left_out = clean.left_out.saturating_add(1);
        }
    }
    let root = tree
        .children(tree.document())
        .iter()
        .copied()
        .find(|&c| tree.element(c).is_some());
    let Some(root) = root.filter(|&r| {
        tree.element(r)
            .is_some_and(|e| e.ns == Ns::Svg && e.local == "svg")
    }) else {
        out.unreadable = true;
        return out;
    };
    let ids = ids_under(tree, root);
    let mut refs = Vec::new();
    let Some(written) = serialise(
        tree,
        root,
        &ids,
        caps.max_svg_bytes,
        Source::File,
        &mut refs,
        &mut clean,
        tick,
    ) else {
        out.stopped = true;
        return out;
    };
    out.scripts = clean.scripts;
    out.refs_out = clean.refs_out;
    out.left_out = clean.left_out;
    match written {
        None => out.over_room = true,
        Some(_) if !clean.drawn => out.empty = true,
        Some(m) => out.markup = Some(m),
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The work steps of one value check.
    fn steps(value: &str) -> u64 {
        let before = crate::work_steps().expect("counted in test builds");
        value_ok(value);
        crate::work_steps().expect("counted in test builds") - before
    }

    #[test]
    fn a_value_is_checked_in_linear_work_counted_per_byte() {
        // `url(#` with no closing parenthesis, the shape that made the check quadratic.
        for k in [20_000usize, 40_000] {
            let v = "url(#".repeat(k);
            let s = steps(&v);
            // Every byte scanned is counted, and a byte is scanned a bounded number of times.
            assert!(s >= v.len() as u64, "{s} steps for {} bytes", v.len());
            assert!(s <= 4 * v.len() as u64, "{s} steps for {} bytes", v.len());
        }
        let (a, b) = (
            steps(&"url(#".repeat(20_000)),
            steps(&"url(#".repeat(40_000)),
        );
        assert!(b <= a * 2 + a / 10, "{a} -> {b}");
    }
}
