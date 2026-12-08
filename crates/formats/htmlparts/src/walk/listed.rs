// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Scripts, data blocks, frames, templates and custom elements (spec 12.6 and 13): listed
//! or counted where they stand, never run, loaded or read as text.
//!
//! - `script`: a script when its type is a JavaScript type, `module` or empty (the HTML
//!   standard's steps to prepare a script element), listed with its `type`, its `src` and the
//!   size of its inline text; else a data block (`importmap` and `speculationrules` too),
//!   listed with its type, `id` and size. The inline text of either never leaves this module,
//!   except the text of an `application/ld+json` block, which goes to
//!   [`super::Walked::json_ld`] (published metadata, read later)
//! - Event handler attributes (`on` and a name) are counted on every element
//! - `template` is counted, its content never read (a template with `shadowrootmode` is a
//!   declarative shadow root, not counted)
//! - A custom element (a valid custom element name: a lowercase ASCII letter first, a
//!   hyphen, only characters the standard allows (PCENChar), none of the reserved SVG and
//!   MathML names) that holds no content in the file (no children, or white space only, and
//!   no shadow root) is counted by name. An empty element whose name looks like one but has
//!   another character is counted without its name
//! - Frames (`iframe`, `frame`, `portal`, `fencedframe`), `object` (one that is no picture),
//!   `embed` and `canvas` are listed with their address as written, `title` (else `name`),
//!   `width`, `height` and the length of an `iframe`'s `srcdoc`. Only shown ones are listed:
//!   a hidden frame is left out with the hidden content
//!
//! Scripts, handlers, templates and custom elements are counted whether hidden or not (a
//! script is never shown), also inside content the walk does not read (form controls, frame
//! content in XHTML, media fallback): [`Walker::list_unread`] visits those parts once.

use std::collections::BTreeMap;

use crate::{NodeId, NodeKind, Ns, Tree, work};

use super::Walker;

/// Distinct names of empty custom elements kept per page; an empty custom element with
/// another name past these is counted in [`super::WalkFacts::custom_names_over`]. Reason: a
/// page built by a framework uses a few dozen component names at most (a large Angular or
/// Lit page shows 20 to 40); 64 keeps them all, the loss names only the first few, and the
/// list stays small whatever the page.
pub const MAX_CUSTOM_NAMES: usize = 64;

/// Bytes of a custom element name kept; a longer name is counted in
/// [`super::WalkFacts::custom_names_over`], never cut (a cut name is a wrong name). Reason:
/// real component names are a prefix and one to three words (`mat-form-field`,
/// `cookie-consent-banner`), under 40 bytes; 128 keeps them all and bounds the list at 8 KiB.
pub const MAX_CUSTOM_NAME_BYTES: usize = 128;

/// What the page holds that is listed, not read as text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listed {
    /// An `audio` or `video` element (spec 12.5): its `src`, the `src` of its `source`
    /// children and of its `track` children, as written, and its `poster` (also read as a
    /// picture where the element stands). Its other content is fallback a browser shows
    /// only when it cannot play the media: not read.
    Media {
        kind: &'static str,
        src: Option<String>,
        sources: Vec<String>,
        tracks: Vec<String>,
        poster: Option<String>,
    },
    /// A `script` a browser would run (spec 13.1): its `type` as written without the white
    /// space around it (`None` when it has none or an empty one), its `src` as written, and
    /// the bytes of its inline text, which is not kept. When a cap or a stop of the parse cut
    /// the text, its size is not known: `inline_bytes` is `None` and `cut_by` names the cap
    /// (a [`crate::CapHit::cap`], or `"stopped"`).
    Script {
        media_type: Option<String>,
        src: Option<String>,
        inline_bytes: Option<u64>,
        cut_by: Option<&'static str>,
    },
    /// A `script` of another type (a data block, spec 13.1): its type (the `type` without the
    /// white space around it, or `text/` and its `language`), its `id` as written and the
    /// bytes of its text, which is not kept (`None`, with `cut_by`, as for a script).
    DataBlock {
        media_type: String,
        id: Option<String>,
        bytes: Option<u64>,
        cut_by: Option<&'static str>,
    },
    /// A frame or a plug-in (spec 12.6): `kind` is `iframe`, `frame`, `object`, `embed`,
    /// `canvas`, `portal` or `fencedframe`. `target` is its address as written (`src`, or
    /// `data` for an `object`; `None` for a `canvas`), `title` its `title` (else its `name`)
    /// with white space folded, `width` and `height` as written, and `srcdoc_bytes` the bytes
    /// of an `iframe`'s `srcdoc` document, which is not read.
    Frame {
        kind: &'static str,
        target: Option<String>,
        title: Option<String>,
        width: Option<String>,
        height: Option<String>,
        srcdoc_bytes: Option<u64>,
    },
}

/// The JavaScript MIME type essences of the HTML standard: a script whose type is one of
/// these (ASCII case-insensitive, whole) is run.
const JAVASCRIPT_TYPES: [&str; 16] = [
    "application/ecmascript",
    "application/javascript",
    "application/x-ecmascript",
    "application/x-javascript",
    "text/ecmascript",
    "text/javascript",
    "text/javascript1.0",
    "text/javascript1.1",
    "text/javascript1.2",
    "text/javascript1.3",
    "text/javascript1.4",
    "text/javascript1.5",
    "text/jscript",
    "text/livescript",
    "text/x-ecmascript",
    "text/x-javascript",
];

/// Names with a hyphen that are no valid custom element names (SVG and MathML names).
const RESERVED_NAMES: [&str; 8] = [
    "annotation-xml",
    "color-profile",
    "font-face",
    "font-face-src",
    "font-face-uri",
    "font-face-format",
    "font-face-name",
    "missing-glyph",
];

/// HTML white space (the standard's ASCII whitespace).
fn ascii_ws(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c')
}

/// What a `script` element is, by the HTML standard's steps to prepare a script element: the
/// type to list (`None` for a script with no or an empty `type`), and whether a browser runs
/// it. A `type` is trimmed of white space and compared whole: with parameters it is no
/// JavaScript type, so the script is a data block a browser never runs.
fn script_type(tree: &Tree, id: NodeId) -> (Option<String>, bool) {
    let ty = tree.attr(id, "type");
    let string = match (ty, tree.attr(id, "language")) {
        (Some(""), _) => return (None, true),
        (Some(t), _) => t.trim_matches(ascii_ws).to_owned(),
        (None, Some(l)) if !l.is_empty() => format!("text/{l}"),
        (None, _) => return (None, true),
    };
    let runs = string.eq_ignore_ascii_case("module")
        || JAVASCRIPT_TYPES
            .iter()
            .any(|j| string.eq_ignore_ascii_case(j));
    // A `language` only names the type: a script that runs lists the `type` attribute only.
    let listed = (ty.is_some() || !runs).then_some(string);
    (listed, runs)
}

/// True for an `application/ld+json` type, with or without parameters.
fn is_json_ld(media_type: &str) -> bool {
    media_type.split(';').next().is_some_and(|e| {
        e.trim_matches(ascii_ws)
            .eq_ignore_ascii_case("application/ld+json")
    })
}

/// What a name with a hyphen is in an HTML tree (names are lowercase there).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CustomName {
    /// A valid custom element name.
    Valid,
    /// A lowercase ASCII letter first and a hyphen, but a character the standard does not
    /// allow (not a PCENChar): no custom element.
    Invalid,
    /// No custom element name at all (no hyphen, not a lowercase letter first, or one of the
    /// reserved names, which are SVG and MathML names).
    No,
}

/// The HTML standard's valid custom element name: a lowercase ASCII letter, then PCENChar
/// characters with a hyphen among them, and none of the reserved SVG and MathML names.
fn custom_name(local: &str) -> CustomName {
    work::add(1 + local.len() as u64 / 64);
    if !(local.as_bytes().first().is_some_and(u8::is_ascii_lowercase) && local.contains('-'))
        || RESERVED_NAMES.contains(&local)
    {
        return CustomName::No;
    }
    if local.chars().skip(1).all(pcen_char) {
        CustomName::Valid
    } else {
        CustomName::Invalid
    }
}

/// PCENChar of the HTML standard: the characters allowed in a custom element name after its
/// first letter.
fn pcen_char(c: char) -> bool {
    matches!(c,
        '-' | '.' | '0'..='9' | '_' | 'a'..='z' | '\u{B7}'
        | '\u{C0}'..='\u{D6}' | '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{37D}'
        | '\u{37F}'..='\u{1FFF}' | '\u{200C}'..='\u{200D}' | '\u{203F}'..='\u{2040}'
        | '\u{2070}'..='\u{218F}' | '\u{2C00}'..='\u{2FEF}' | '\u{3001}'..='\u{D7FF}'
        | '\u{F900}'..='\u{FDCF}' | '\u{FDF0}'..='\u{FFFD}' | '\u{10000}'..='\u{EFFFF}')
}

/// An attribute as written, or `None` when it is not there.
fn attr(tree: &Tree, id: NodeId, name: &str) -> Option<String> {
    tree.attr(id, name).map(|v| {
        work::add(1 + v.len() as u64 / 64);
        v.to_owned()
    })
}

/// What [`Walker::list_any`] counts, besides the listed entries.
#[derive(Debug, Default)]
pub(super) struct Counts {
    pub(super) handlers: u32,
    pub(super) templates: u32,
    pub(super) custom: BTreeMap<String, u32>,
    pub(super) custom_over: u32,
    pub(super) custom_invalid: u32,
    pub(super) json_ld: Vec<String>,
}

impl Walker<'_> {
    /// Lists or counts what an element is whether shown or not: a `script`, a `template`, an
    /// empty custom element and its event handler attributes. HTML elements only (the SVG
    /// serialiser counts its own).
    pub(super) fn list_any(&mut self, id: NodeId) {
        let tree = self.tree;
        let Some(e) = tree.element(id) else {
            return;
        };
        if e.ns != Ns::Html {
            return;
        }
        for (name, _) in &e.attrs {
            work::add(1);
            let n = name.as_bytes();
            if n.len() > 2 && n[..2].eq_ignore_ascii_case(b"on") {
                self.counts.handlers = self.counts.handlers.saturating_add(1);
            }
        }
        match e.local.as_str() {
            "script" => self.script(id),
            "template" => {
                let shadow = tree.attr(id, "shadowrootmode").is_some_and(|m| {
                    m.eq_ignore_ascii_case("open") || m.eq_ignore_ascii_case("closed")
                });
                if !shadow {
                    self.counts.templates = self.counts.templates.saturating_add(1);
                }
            }
            local if e.shadow.is_some() || !local.contains('-') => {}
            local if custom_name(local) == CustomName::No || !self.holds_nothing(id) => {}
            local if custom_name(local) == CustomName::Invalid => {
                // Counted, the name never kept: it may hold controls or direction marks.
                self.counts.custom_invalid = self.counts.custom_invalid.saturating_add(1);
            }
            local => {
                let over = self.counts.custom.len() >= MAX_CUSTOM_NAMES
                    && !self.counts.custom.contains_key(local);
                if local.len() > MAX_CUSTOM_NAME_BYTES || over {
                    self.counts.custom_over = self.counts.custom_over.saturating_add(1);
                } else {
                    work::add(1 + local.len() as u64 / 64);
                    let n = self.counts.custom.entry(local.to_owned()).or_insert(0);
                    *n = n.saturating_add(1);
                }
            }
        }
    }

    /// True when an element holds no content in the file: no children, or text of white space
    /// only. Below the depth cap its content may stand after it, lifted: then it holds some.
    fn holds_nothing(&self, id: NodeId) -> bool {
        let tree = self.tree;
        if tree.lifted_parents.contains(&id) {
            return false;
        }
        tree.children(id).iter().all(|&c| {
            work::add(1);
            matches!(tree.kind(c), NodeKind::Text(t) if t.chars().all(ascii_ws))
        })
    }

    /// The text of a `script` (its text children, or below the depth cap the text the cap
    /// lifted out of it right after it). Its bytes are counted as it is read: the text itself
    /// is kept only when `keep` is set.
    fn script_text(&mut self, id: NodeId, keep: bool) -> (u64, Option<String>) {
        let tree = self.tree;
        let mut bytes = 0u64;
        let mut text = keep.then(String::new);
        let mut add = |n: NodeId, t: &str| {
            let t = if tree.cap_newline(n) {
                t.strip_prefix('\n').unwrap_or(t)
            } else {
                t
            };
            work::add(1 + t.len() as u64 / 64);
            bytes = bytes.saturating_add(t.len() as u64);
            if let Some(s) = text.as_mut() {
                s.push_str(t);
            }
        };
        for &c in tree.children(id) {
            if let NodeKind::Text(t) = tree.kind(c) {
                add(c, t);
            }
        }
        if tree.lifted_parents.contains(&id)
            && let Some(p) = tree.parent(id)
        {
            if self.indexed.insert(p) {
                for (i, &c) in tree.children(p).iter().enumerate() {
                    work::add(1);
                    self.sibling_at.insert(c, i);
                }
            }
            if let Some(&at) = self.sibling_at.get(&id) {
                for &c in &tree.children(p)[at + 1..] {
                    if tree.lifted_from(c) != Some(id) {
                        break;
                    }
                    if let NodeKind::Text(t) = tree.kind(c) {
                        add(c, t);
                    }
                }
            }
        }
        (bytes, text)
    }

    /// A `script`: listed as a script or a data block; an `application/ld+json` block's text
    /// goes to the JSON-LD list.
    fn script(&mut self, id: NodeId) {
        let tree = self.tree;
        let (media_type, runs) = script_type(tree, id);
        // The parse cut its text: what is there is no size.
        let cut_by = tree.text_cut(id);
        if runs {
            let (inline_bytes, _) = self.script_text(id, false);
            self.listed.push(Listed::Script {
                media_type,
                src: attr(tree, id, "src"),
                inline_bytes: cut_by.is_none().then_some(inline_bytes),
                cut_by,
            });
            return;
        }
        let media_type = media_type.unwrap_or_default();
        // A cut JSON-LD block is no JSON: not read.
        let ld = is_json_ld(&media_type) && cut_by.is_none();
        let (bytes, text) = self.script_text(id, ld);
        if let Some(t) = text {
            self.counts.json_ld.push(t);
        }
        self.listed.push(Listed::DataBlock {
            media_type,
            id: attr(tree, id, "id"),
            bytes: cut_by.is_none().then_some(bytes),
            cut_by,
        });
    }

    /// A shown frame, plug-in or `canvas` where it stands: listed. `kind` is the element's
    /// name.
    pub(super) fn frame(&mut self, id: NodeId, kind: &'static str) {
        let tree = self.tree;
        let target = match kind {
            "canvas" => None,
            "object" => attr(tree, id, "data"),
            _ => attr(tree, id, "src"),
        };
        let title = ["title", "name"]
            .iter()
            .filter_map(|a| tree.attr(id, a))
            .map(|t| {
                work::add(1 + t.len() as u64 / 64);
                super::inline::collapse(t)
            })
            .find(|t| !t.is_empty());
        let srcdoc_bytes = (kind == "iframe")
            .then(|| tree.attr(id, "srcdoc").map(|s| s.len() as u64))
            .flatten();
        self.listed.push(Listed::Frame {
            kind,
            target,
            title,
            width: attr(tree, id, "width"),
            height: attr(tree, id, "height"),
            srcdoc_bytes,
        });
    }

    /// The content of an element the walk does not read (a form control, frame content in
    /// XHTML, media fallback, an `object` picture's fallback): its scripts, templates,
    /// handlers and custom elements are counted all the same. Each node is visited once,
    /// template contents and shadow trees never.
    pub(super) fn list_unread(&mut self, id: NodeId) {
        let tree = self.tree;
        let mut stack: Vec<NodeId> = tree.children(id).iter().rev().copied().collect();
        while let Some(n) = stack.pop() {
            work::add(1);
            if tree.element(n).is_some() {
                self.list_any(n);
                stack.extend(tree.children(n).iter().rev().copied());
            }
        }
    }
}
