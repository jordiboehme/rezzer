// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The facts a page states about itself in its head (spec 6.1): the title, the languages, the
//! `meta` pairs, Open Graph and Twitter card pairs, the refresh, the head links, and the marks
//! of an RDFa author (spec 6.5). One pass over the document tree.
//!
//! Only the document tree is read: not a shadow tree (its `meta` and `link` say nothing about
//! the page), not template contents (not children), and not a frameset page's `noframes`
//! content, which a browser that shows the frames never reads ([`Tree::from_noframes`]). The
//! `base href` is read by the reader's own scan.
//!
//! Values are trimmed and their white space folded. A text value is cut at
//! [`Caps::max_value_chars`]; an address is never cut (a cut address is a wrong address): one
//! longer than [`Caps::max_link_bytes`] is left out. The `content` of a secret `meta` (a CSRF
//! token, a cookie) is never copied: it is stored as [`WITHHELD`].

use crate::tree::{NodeKind, Ns, Tree};
use crate::{Caps, work};

/// What a withheld value is stored as. No length is given.
pub const WITHHELD: &str = "value withheld";

/// `meta name` values whose `content` is a secret (any case): the CSRF tokens of Rails,
/// Laravel, Django and Express pages. A saved page keeps the token of the session it was saved
/// in.
pub(crate) const SECRET_NAMES: [&str; 3] = ["csrf-token", "csrf-param", "_csrf"];

/// `meta http-equiv` values whose `content` is a secret: a cookie of the session.
pub(crate) const SECRET_EQUIV: [&str; 1] = ["set-cookie"];

/// The prefixes of Open Graph properties (the Open Graph protocol: the `og:` names and the
/// object types `article`, `book`, `profile`, `music` and `video`).
const OPEN_GRAPH: [&str; 6] = ["og:", "article:", "book:", "profile:", "music:", "video:"];

/// `rel` words of links that only serve the browser (icons, fetch hints): counted, not listed.
const COUNTED_RELS: [&str; 9] = [
    "icon",
    "apple-touch-icon",
    "apple-touch-icon-precomposed",
    "mask-icon",
    "preload",
    "prefetch",
    "preconnect",
    "dns-prefetch",
    "modulepreload",
];

/// A `link` of the page as written: the address is not yet resolved.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeadLinkRaw {
    /// The `rel` as written, folded.
    pub rel: String,
    /// The `href` as written, trimmed. Never empty.
    pub href: String,
    /// The `type`.
    pub media_type: Option<String>,
    pub hreflang: Option<String>,
    pub title: Option<String>,
}

/// The facts of a page's head. Every list is in document order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Head {
    /// The text of the first HTML `title` element in `head`, white space folded as a browser
    /// folds it. `None` when there is none or it holds only white space.
    pub title: Option<String>,
    /// The `target` of the first `base` that has one.
    pub base_target: Option<String>,
    /// `lang` on the root `html` element.
    pub lang: Option<String>,
    /// `xml:lang` on the root element. It means something only when the page was parsed as
    /// XML.
    pub xml_lang: Option<String>,
    /// The tags of the first `meta http-equiv=Content-Language`, in its order.
    pub content_language: Vec<String>,
    /// The `meta name` and `meta http-equiv` pairs (name or http-equiv as written, content),
    /// apart from the Open Graph and Twitter ones and the refresh. A secret holds [`WITHHELD`].
    pub meta: Vec<(String, String)>,
    /// The Open Graph pairs (property as written, content): a `property` or `name` that starts
    /// with one of the Open Graph prefixes.
    pub open_graph: Vec<(String, String)>,
    /// The Twitter card pairs: a `name` or `property` that starts with `twitter:`.
    pub twitter: Vec<(String, String)>,
    /// The first `meta http-equiv=refresh` a browser follows: the seconds and the target as
    /// written (trimmed, quotes removed). `None` reloads the page.
    pub refresh: Option<(u32, Option<String>)>,
    /// The `link` elements with an `href` that are not style sheets (those are read for the
    /// hidden check) and not counted ones.
    pub links: Vec<HeadLinkRaw>,
    /// Links that only serve the browser: icons, preload, prefetch, preconnect, dns-prefetch,
    /// modulepreload.
    pub counted_links: u32,
    /// Elements with a `vocab` or `prefix` attribute: the marks of an RDFa author.
    pub rdfa_marks: u32,
    /// Secret `meta` values withheld (also those past the cap).
    pub withheld: u32,
    /// Entries past [`Caps::max_meta`] in any of the lists, left out.
    pub left_out: u32,
    /// Text values cut at [`Caps::max_value_chars`].
    pub cut_values: u32,
    /// Addresses longer than [`Caps::max_link_bytes`]: the link, value or refresh is left out.
    pub long_addresses: u32,
}

/// Reads the head facts of a page (see the module documentation).
pub fn head(tree: &Tree, caps: &Caps) -> Head {
    let mut out = Head::default();
    let mut refresh_seen = false;
    let mut content_language_seen = false;
    let mut stack: Vec<_> = tree
        .children(tree.document())
        .iter()
        .rev()
        .copied()
        .collect();
    let root = tree
        .children(tree.document())
        .iter()
        .copied()
        .find(|&c| tree.element(c).is_some());
    if let Some(root) = root {
        if tree
            .element(root)
            .is_some_and(|e| e.ns == Ns::Html && e.local == "html")
        {
            out.lang = tree.attr(root, "lang").and_then(text);
        }
        out.xml_lang = tree.attr(root, "xml:lang").and_then(text);
    }
    while let Some(id) = stack.pop() {
        work::add(1);
        stack.extend(tree.children(id).iter().rev().copied());
        let NodeKind::Element(e) = tree.kind(id) else {
            continue;
        };
        if tree.attr(id, "vocab").is_some() || tree.attr(id, "prefix").is_some() {
            out.rdfa_marks = out.rdfa_marks.saturating_add(1);
        }
        // A node the depth cap lifted out of a shadow tree is still of that tree: no page fact.
        if e.ns != Ns::Html || tree.from_noframes(id) || tree.lifted_from_shadow(id) {
            continue;
        }
        match e.local.as_str() {
            "title" if out.title.is_none() => {
                let in_head = tree
                    .parent(id)
                    .and_then(|p| tree.element(p))
                    .is_some_and(|p| p.ns == Ns::Html && p.local == "head");
                if in_head {
                    let mut raw = String::new();
                    for &c in tree.children(id) {
                        if let NodeKind::Text(t) = tree.kind(c) {
                            work::add(t.len() as u64 / 64 + 1);
                            raw.push_str(t);
                        }
                    }
                    let title = text(&raw).map(|t| out.cut(t, caps));
                    out.title = title;
                }
            }
            "base" if out.base_target.is_none() => {
                let target = tree
                    .attr(id, "target")
                    .and_then(text)
                    .map(|t| out.cut(t, caps));
                out.base_target = target;
            }
            "meta" => out.meta_element(
                tree,
                id,
                caps,
                &mut refresh_seen,
                &mut content_language_seen,
            ),
            "link" => out.link_element(tree, id, caps),
            _ => {}
        }
    }
    out
}

impl Head {
    fn meta_element(
        &mut self,
        tree: &Tree,
        id: crate::NodeId,
        caps: &Caps,
        refresh_seen: &mut bool,
        content_language_seen: &mut bool,
    ) {
        let name = tree
            .attr(id, "name")
            .map(str::trim)
            .filter(|n| !n.is_empty());
        let equiv = tree
            .attr(id, "http-equiv")
            .map(str::trim)
            .filter(|n| !n.is_empty());
        let property = tree
            .attr(id, "property")
            .map(str::trim)
            .filter(|n| !n.is_empty());
        // A secret first, before its content is looked at.
        let secret = name.filter(|n| SECRET_NAMES.iter().any(|s| n.eq_ignore_ascii_case(s)));
        let secret =
            secret.or(equiv.filter(|n| SECRET_EQUIV.iter().any(|s| n.eq_ignore_ascii_case(s))));
        if let Some(key) = secret {
            self.withheld = self.withheld.saturating_add(1);
            self.push_meta(Kind::Meta, key, WITHHELD.to_string(), caps);
            return;
        }
        let Some(content) = tree.attr(id, "content") else {
            return;
        };
        let starts = |n: &str, p: &str| n.get(..p.len()).is_some_and(|h| h.eq_ignore_ascii_case(p));
        let og = |n: &&str| OPEN_GRAPH.iter().any(|p| starts(n, p));
        let tw = |n: &&str| starts(n, "twitter:");
        let (kind, key) = if let Some(k) = property.filter(og).or(name.filter(og)) {
            (Kind::OpenGraph, k)
        } else if let Some(k) = name.filter(tw).or(property.filter(tw)) {
            (Kind::Twitter, k)
        } else if let Some(k) = name {
            (Kind::Meta, k)
        } else if let Some(k) = equiv {
            if k.eq_ignore_ascii_case("refresh") {
                if !*refresh_seen {
                    *refresh_seen = true;
                    self.refresh = refresh(content).and_then(|r| match r.1 {
                        Some(t) if stored_len(&t) > caps.max_link_bytes => {
                            self.long_addresses = self.long_addresses.saturating_add(1);
                            None
                        }
                        _ => Some(r),
                    });
                }
                return;
            }
            // The first one that names a tag counts; its tags are a list like the others,
            // capped at `max_meta`.
            if k.eq_ignore_ascii_case("content-language") && !*content_language_seen {
                for tag in content.split(',').map(str::trim).filter(|t| !t.is_empty()) {
                    work::add(1);
                    *content_language_seen = true;
                    if self.content_language.len() >= caps.max_meta {
                        self.left_out = self.left_out.saturating_add(1);
                    } else {
                        self.content_language.push(tag.to_owned());
                    }
                }
            }
            (Kind::Meta, k)
        } else {
            // A `property` outside Open Graph is RDFa (spec 6.5), an `itemprop` microdata.
            return;
        };
        work::add(content.len() as u64 / 64 + 1);
        // Trimmed as a browser trims an address: characters up to the space, C0 controls too.
        let raw = content.trim_matches(|c: char| c <= ' ');
        if raw.is_empty() {
            return;
        }
        // An address is stored as an `href` is, from the value as written (a `data:` payload
        // is read in place, never copied): never folded and never cut.
        let value = if address_key(key) || address_form(raw) {
            let stored = crate::stored_href(raw);
            if stored.len() > caps.max_link_bytes {
                self.long_addresses = self.long_addresses.saturating_add(1);
                return;
            }
            stored
        } else {
            match text(raw) {
                Some(v) => self.cut(v, caps),
                None => return,
            }
        };
        self.push_meta(kind, key, value, caps);
    }

    fn push_meta(&mut self, kind: Kind, key: &str, value: String, caps: &Caps) {
        let list = match kind {
            Kind::Meta => &mut self.meta,
            Kind::OpenGraph => &mut self.open_graph,
            Kind::Twitter => &mut self.twitter,
        };
        if list.len() >= caps.max_meta {
            self.left_out = self.left_out.saturating_add(1);
            return;
        }
        let key = fold(key);
        list.push((key, value));
    }

    fn link_element(&mut self, tree: &Tree, id: crate::NodeId, caps: &Caps) {
        let Some(rel) = tree.attr(id, "rel").and_then(text) else {
            return;
        };
        let Some(href) = tree
            .attr(id, "href")
            .map(|h| h.trim_matches(|c: char| c.is_ascii_whitespace()))
            .filter(|h| !h.is_empty())
        else {
            return;
        };
        work::add(rel.len() as u64 / 64 + 1);
        let mut counted = false;
        for word in rel.split(' ') {
            // A style sheet is read for the hidden check and listed there (spec 14).
            if word.eq_ignore_ascii_case("stylesheet") {
                return;
            }
            counted |= COUNTED_RELS.iter().any(|r| word.eq_ignore_ascii_case(r));
        }
        if counted {
            self.counted_links = self.counted_links.saturating_add(1);
            return;
        }
        if stored_len(href) > caps.max_link_bytes {
            self.long_addresses = self.long_addresses.saturating_add(1);
            return;
        }
        if self.links.len() >= caps.max_meta {
            self.left_out = self.left_out.saturating_add(1);
            return;
        }
        let mut attr = |name: &str| {
            tree.attr(id, name)
                .and_then(text)
                .map(|v| self.cut(v, caps))
        };
        let media_type = attr("type");
        let hreflang = attr("hreflang");
        let title = attr("title");
        let rel = self.cut(rel, caps);
        self.links.push(HeadLinkRaw {
            rel,
            href: href.to_string(),
            media_type,
            hreflang,
            title,
        });
    }

    /// A text value cut at [`Caps::max_value_chars`] characters, counted when cut.
    fn cut(&mut self, value: String, caps: &Caps) -> String {
        match value.char_indices().nth(caps.max_value_chars) {
            Some((at, _)) => {
                self.cut_values = self.cut_values.saturating_add(1);
                let mut v = value;
                v.truncate(at);
                v
            }
            None => value,
        }
    }
}

/// Which list a `meta` pair goes to.
#[derive(Clone, Copy)]
enum Kind {
    Meta,
    OpenGraph,
    Twitter,
}

/// White space stripped and collapsed (HTML "strip and collapse ASCII whitespace"); `None`
/// when nothing is left.
fn text(raw: &str) -> Option<String> {
    let folded = fold(raw);
    (!folded.is_empty()).then_some(folded)
}

fn fold(raw: &str) -> String {
    work::add(raw.len() as u64 / 64);
    let mut out = String::with_capacity(raw.len());
    for word in raw.split(|c: char| c.is_ascii_whitespace()) {
        if word.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

/// Open Graph and Twitter card keys whose value is an address by the protocols that define
/// them: always stored as an address, white space or not (any case).
const ADDRESS_KEYS: [&str; 15] = [
    "og:url",
    "og:image",
    "og:image:url",
    "og:image:secure_url",
    "og:video",
    "og:video:url",
    "og:video:secure_url",
    "og:audio",
    "og:audio:url",
    "og:audio:secure_url",
    "twitter:url",
    "twitter:image",
    "twitter:image:src",
    "twitter:player",
    "twitter:player:stream",
];

/// True for a key whose value is an address (see [`ADDRESS_KEYS`]).
fn address_key(key: &str) -> bool {
    ADDRESS_KEYS.iter().any(|k| key.eq_ignore_ascii_case(k))
}

/// True for a text value that has the form of an address, white space or not: it starts with
/// `scheme://`, with `data:` and a header up to a comma (no white space in the header), or
/// with a script scheme (`javascript:`, `vbscript:`, `livescript:`) not followed by white
/// space. "JavaScript: the good parts" and "data: the new oil, they say" stay text; an address
/// inside a sentence is text too.
///
/// The value is read as a browser reads an address (and as [`crate::stored_href`] stores it):
/// leading and trailing characters up to the space (C0 controls included) are stripped and
/// tabs and line breaks inside are ignored, so neither hides the scheme. Nothing is copied:
/// the scheme is read up to [`MAX_SCHEME_CHARS`] characters, a `data:` header up to its comma.
/// Shared by the head reader and the readers that decide what is a name (authors).
pub fn address_form(value: &str) -> bool {
    work::add(1);
    let t = value.trim_matches(|c: char| c <= ' ');
    let mut chars = t.chars().filter(|c| !matches!(c, '\t' | '\n' | '\r'));
    let mut scheme = String::new();
    loop {
        match chars.next() {
            Some(':') => break,
            Some(c) if scheme.len() < MAX_SCHEME_CHARS => scheme.push(c.to_ascii_lowercase()),
            _ => return false,
        }
    }
    let scheme_ok = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    if !scheme_ok {
        return false;
    }
    let mut rest = chars.peekable();
    match scheme.as_str() {
        "data" => {
            // The header runs to the first comma; white space in it means words, not a header.
            for c in rest {
                if c == ',' {
                    return true;
                }
                if c.is_ascii_whitespace() {
                    return false;
                }
            }
            false
        }
        "javascript" | "vbscript" | "livescript" => {
            rest.peek().is_none_or(|c| !c.is_ascii_whitespace())
        }
        _ => rest.next() == Some('/') && rest.next() == Some('/'),
    }
}

/// The longest scheme [`address_form`] looks for. Reason: the schemes it acts on are at most
/// 10 characters (`livescript`), and any `scheme://` a page uses is far shorter than 32; a
/// longer run before the first colon is text.
const MAX_SCHEME_CHARS: usize = 32;

/// The length of an address in its stored form, without copying it: a `data:` address is
/// stored short (its header and size, see [`crate::stored_href`]) and is measured that way, any
/// other address as written.
fn stored_len(href: &str) -> usize {
    let t = href.trim_start_matches(|c: char| c <= ' ');
    if t.get(..5).is_some_and(|h| h.eq_ignore_ascii_case("data:")) {
        crate::stored_href(href).len()
    } else {
        href.len()
    }
}

/// A `meta http-equiv=refresh` content as a browser reads it (HTML "shared declarative refresh
/// steps"): the whole seconds, then after `;`, `,` or white space an optional `url=` and the
/// target, quotes removed. `None` for content a browser does not follow.
pub(crate) fn refresh(content: &str) -> Option<(u32, Option<String>)> {
    let s = content.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 && !s.starts_with('.') {
        return None;
    }
    let seconds = if digits == 0 {
        0
    } else {
        s[..digits].parse::<u32>().unwrap_or(u32::MAX)
    };
    let rest = s[digits..].trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
    if rest.is_empty() {
        return Some((seconds, None));
    }
    if !rest.starts_with([';', ',']) && !rest.starts_with(|c: char| c.is_ascii_whitespace()) {
        return None;
    }
    let ws = |c: char| c.is_ascii_whitespace();
    let mut rest = rest.trim_start_matches(ws);
    if let Some(r) = rest.strip_prefix([';', ',']) {
        rest = r.trim_start_matches(ws);
    }
    if rest.is_empty() {
        return Some((seconds, None));
    }
    // An optional `url`, white space, `=`, white space.
    if rest.len() >= 3 && rest[..3].eq_ignore_ascii_case("url") {
        let after = rest[3..].trim_start_matches(ws);
        if let Some(a) = after.strip_prefix('=') {
            rest = a.trim_start_matches(ws);
        }
    }
    let target = match rest.chars().next() {
        Some(q @ ('\'' | '"')) => {
            let inner = &rest[1..];
            inner.split(q).next().unwrap_or(inner)
        }
        _ => rest,
    };
    let target = target.trim_matches(|c: char| c.is_ascii_whitespace());
    Some((seconds, (!target.is_empty()).then(|| target.to_string())))
}
