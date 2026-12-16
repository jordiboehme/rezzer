// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Element ids and in-page links (spec 11.2, plan Q4).
//!
//! Only an id that an in-page link points at gets an anchor: `id:<anchor_prefix><id>`, as the
//! block's anchor or an `Inline::AnchorMark` at its place. The `id:` prefix keeps a page's ids
//! apart from Rezzer's own anchor names (`h:`, `fn:`, `field:`, `chrome:`, `p<n>`), which an
//! id may spell. The `name` of an `a` counts as an id. The first element with an id gets it,
//! as a browser scrolls to the first.
//!
//! The anchor never shows in the Markdown: the final pass writes each in-page link as the
//! fragment of the heading the target stands under (see [`crate::finish`]).

use std::collections::{BTreeMap, BTreeSet};

use htmlparts::{NodeId, Ns, Tree};
use rezzer_model::text::percent_decode;
use rezzer_model::{Anchor, LinkStats, LossReason, PageLink};

/// The most bytes of an id kept in its anchor; a longer id is cut at a character boundary
/// and numbered (`~1`, `~2`), so two long ids with the same start stay apart. Reason: a page
/// can give an id of a megabyte; the anchor is copied into the model JSON at its place, and
/// 200 bytes are far above any id written by hand or by a site generator (Wikipedia's
/// longest reference ids are about 60 bytes). The same cut applies to a fragment named in the
/// broken-link loss.
pub(crate) const MAX_ID_BYTES: usize = 200;

/// The broken fragments the loss names: enough to find the pattern, short enough to read.
pub(crate) const NAMED_BROKEN: usize = 5;

/// The fragment of a resolved address that points into the page itself: `Some("")` for the
/// page with no fragment, `None` for an address elsewhere. `base` is the page's own address,
/// read once, the one the address was resolved against; its text is the form a resolved
/// address has (see [`htmlparts::Base`]), so an in-page link under a base written as
/// `https:h/p` still matches. The addresses are compared as they are stored, without user
/// information, so `https://example.org/a` is the page whose base is
/// `https://u:pw@example.org/a`. A link that adds user information to the page's own address
/// counts as in-page too: every stored address drops user information, so it would be stored
/// as exactly the page's address plus a fragment, and calling it external would list the
/// page as a link to elsewhere. `without_userinfo` strips only inside the authority, so an
/// `@` in a path or query never makes another address match. The scan of the tree (which ids
/// stay shown) and the mapping (which links are in-page) both ask this, so they always agree.
/// The work is the length of `resolved`: the base is not read again.
pub(crate) fn page_fragment<'a>(
    resolved: &'a str,
    base: Option<&htmlparts::Base>,
) -> Option<&'a str> {
    let doc = resolved.split('#').next().unwrap_or("");
    let same = doc.is_empty()
        || base.is_some_and(|b| {
            doc == b.as_str()
                || ((b.has_login() || doc.contains('@'))
                    && htmlparts::without_userinfo(doc) == b.bare())
        });
    same.then(|| htmlparts::fragment(resolved).unwrap_or(""))
}

/// The most bytes of link text kept in a link list entry; a longer text is cut at a character
/// boundary and ends with `...`. Reason: the list says where a link goes and what it is
/// called, not the whole text behind it (the body keeps that); real link texts are a few
/// words, 200 bytes is a long sentence, and 100,000 entries then hold at most 20 MB of text.
pub(crate) const MAX_LINK_TEXT_BYTES: usize = 200;

/// The hosts the statistics name. Reason: the spec's own number (11.3): enough to see where a
/// page points, short enough for one line in the Overview.
pub(crate) const TOP_HOSTS: usize = 10;

/// The most different schemes the statistics keep: the first ones met, in page order (not the
/// most used: the map stays bounded as the page is read); links of later schemes are summed
/// under [`OTHER_SCHEMES`]. Reason: real pages use a handful (`https`, `http`, `mailto`, `tel`,
/// `javascript`, `data`, `ftp`); 32 is far above that and bounds what a page of 200,000
/// invented schemes puts into the facet.
pub(crate) const MAX_SCHEMES: usize = 32;

/// The longest scheme kept by name. Reason: registered schemes are under 40 bytes (the longest
/// reach about 36, `microsoft.windows.camera.multipicker`); 40 keeps them, and a longer one is
/// not a scheme worth a name and is summed under [`OTHER_SCHEMES`].
pub(crate) const MAX_SCHEME_BYTES: usize = 40;

/// The name under which links of schemes past the caps are counted. It holds a space, which no
/// scheme can.
pub(crate) const OTHER_SCHEMES: &str = "other schemes";

/// The link text of a list entry: white space collapsed, cut past [`MAX_LINK_TEXT_BYTES`].
pub(crate) fn list_text(text: &str) -> String {
    let t = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.len() <= MAX_LINK_TEXT_BYTES {
        return t;
    }
    let cut = t.floor_char_boundary(MAX_LINK_TEXT_BYTES);
    format!("{}...", &t[..cut])
}

/// What kind of link the mapping saw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// To the page itself (a fragment of it).
    InPage,
    /// A script address or a `data:` address, kept as text.
    Special,
    /// Any other.
    Other,
    /// To the page itself, but written in a caption or a summary, which the final pass does
    /// not visit: counted, never checked, no place.
    InPageTitle,
}

/// One link as the mapping saw it.
pub(crate) struct Seen<'a> {
    pub(crate) kind: Kind,
    /// The `href` as written.
    pub(crate) href: &'a str,
    /// The address resolved against the page's base, before the user information is removed.
    pub(crate) resolved: &'a str,
    pub(crate) text: &'a str,
    pub(crate) rel: &'a [String],
    /// The fragment of an in-page link.
    pub(crate) fragment: Option<&'a str>,
}

/// The link list and the statistics, built as the mapping meets the links.
pub(crate) struct LinkBook {
    max_links: usize,
    max_bytes: usize,
    max_internal: usize,
    /// The page's own address, read once, to read the written `href`s against.
    base: Option<htmlparts::Base>,
    /// In-page links met so far.
    in_page: usize,
    base_host: Option<String>,
    pub(crate) list: Vec<PageLink>,
    /// The fragment of each in-page entry of `list`, by its index.
    pub(crate) fragments: Vec<(usize, String)>,
    /// Links that are not in the list: over the entry cap, with an address over the byte cap,
    /// or past the list's address total.
    pub(crate) unlisted: u64,
    /// `Caps::max_address_bytes`: the most bytes of targets the list stores, each with
    /// [`crate::map::STORED_ADDRESS_COST`]. The body's own total does not bound the list: an
    /// in-page link keeps `#id` in the body but the page address and the fragment in its
    /// entry, and a link in a caption or summary keeps no address in the body at all, so
    /// under a long base each entry would copy the base with nothing counting it.
    max_addresses: usize,
    /// The bytes of the list's targets so far, each with its string cost.
    addresses: usize,
    /// True once an entry did not fit the total: no later entry is listed, so the list holds
    /// the links of the page up to a point.
    addresses_full: bool,
    /// Links left out of the list because of the address total (also counted in `unlisted`).
    pub(crate) over_total: u64,
    internal: u64,
    external: u64,
    schemes: BTreeMap<String, u64>,
    /// Links read as a path on the page's site that holds login-like text: counted internal,
    /// never listed, their target not stored.
    pub(crate) no_target: u64,
    /// Links whose address names an invalid host: never listed, counted nowhere else.
    pub(crate) bad_host: u64,
    /// Links whose scheme is over the caps.
    pub(crate) other_schemes: u64,
    hosts: BTreeMap<String, u64>,
}

impl LinkBook {
    pub(crate) fn new(caps: &htmlparts::Caps, base: Option<&htmlparts::Base>) -> Self {
        LinkBook {
            max_links: caps.max_links,
            max_bytes: caps.max_link_bytes,
            max_internal: caps.max_internal_links,
            in_page: 0,
            base_host: base.and_then(|b| htmlparts::host(&htmlparts::stored_href(b.as_str()))),
            list: Vec::new(),
            fragments: Vec::new(),
            unlisted: 0,
            max_addresses: caps.max_address_bytes,
            addresses: 0,
            addresses_full: false,
            over_total: 0,
            internal: 0,
            external: 0,
            schemes: BTreeMap::new(),
            no_target: 0,
            bad_host: 0,
            base: base.cloned(),
            other_schemes: 0,
            hosts: BTreeMap::new(),
        }
    }

    /// Counts one link and lists it when the caps allow. Every link counts once.
    pub(crate) fn add(&mut self, l: &Seen<'_>) {
        crate::work::add(1);
        // One normalized form for scheme, host and the stored address: login details gone,
        // `http:u@h/x` and `//u@h/x` shown as the authorities they are.
        let target = htmlparts::stored_href(l.resolved);
        let scheme = htmlparts::scheme(&target);
        if let Some(s) = &scheme {
            if s.len() <= MAX_SCHEME_BYTES
                && (self.schemes.len() < MAX_SCHEMES || self.schemes.contains_key(s))
            {
                let n = self.schemes.entry(s.clone()).or_insert(0);
                *n = n.saturating_add(1);
            } else {
                self.other_schemes = self.other_schemes.saturating_add(1);
            }
        }
        match l.kind {
            Kind::Special => {}
            Kind::InPage | Kind::InPageTitle => {
                self.internal = self.internal.saturating_add(1);
                if l.kind == Kind::InPage {
                    self.in_page = self.in_page.saturating_add(1);
                }
            }
            Kind::Other => {
                // A scheme-relative address (no base) still names its host.
                let host = match &scheme {
                    Some(_) => htmlparts::host(&target),
                    None if target.starts_with("//") => htmlparts::host(&format!("https:{target}")),
                    None => None,
                };
                match (&scheme, host) {
                    (_, Some(h)) if Some(&h) == self.base_host.as_ref() => {
                        self.internal = self.internal.saturating_add(1);
                    }
                    (_, Some(h)) => {
                        self.external = self.external.saturating_add(1);
                        let n = self.hosts.entry(h).or_insert(0);
                        *n = n.saturating_add(1);
                    }
                    // No scheme and no host: a relative address on a page with no base, the
                    // same site.
                    (None, None) => self.internal = self.internal.saturating_add(1),
                    // `mailto:`, `tel:` and the like: counted by scheme only.
                    (Some(_), None) => {}
                }
            }
        }
        let href = htmlparts::stored_written_href_with(self.base.as_ref(), l.href);
        if self.list.len() >= self.max_links
            || href.len() > self.max_bytes
            || target.len() > self.max_bytes
        {
            self.unlisted = self.unlisted.saturating_add(1);
            return;
        }
        if !self.store_address(target.len()) {
            self.unlisted = self.unlisted.saturating_add(1);
            self.over_total = self.over_total.saturating_add(1);
            return;
        }
        // A link past the check cap was not looked up: it has no place, whatever its fragment
        // gave for the links before it.
        if let (Kind::InPage, Some(f)) = (l.kind, l.fragment)
            && self.in_page <= self.max_internal
        {
            self.fragments.push((self.list.len(), f.to_string()));
        }
        self.list.push(PageLink {
            href,
            target,
            text: list_text(l.text),
            rel: l.rel.to_vec(),
            anchor: None,
        });
    }

    /// Adds a target of `len` bytes, and its string cost, to the list's total; false (and
    /// nothing added) when it would pass the total, and for every later target.
    fn store_address(&mut self, len: usize) -> bool {
        if self.addresses_full {
            return false;
        }
        match self
            .addresses
            .checked_add(len.saturating_add(crate::map::STORED_ADDRESS_COST))
        {
            Some(t) if t <= self.max_addresses => {
                self.addresses = t;
                true
            }
            _ => {
                self.addresses_full = true;
                false
            }
        }
    }

    /// Counts a link whose target is not stored: a path with login text counts internal, an
    /// invalid host counts nowhere but in its own loss.
    pub(crate) fn no_target(&mut self, why: htmlparts::Unusable) {
        match why {
            htmlparts::Unusable::LoginInPath => {
                self.no_target = self.no_target.saturating_add(1);
                self.internal = self.internal.saturating_add(1);
            }
            htmlparts::Unusable::BadHost => self.bad_host = self.bad_host.saturating_add(1),
        }
    }

    /// The counts by scheme sorted by name, then the links of schemes over the caps.
    fn by_scheme(&self) -> Vec<(String, u64)> {
        let mut v: Vec<(String, u64)> = self.schemes.iter().map(|(s, n)| (s.clone(), *n)).collect();
        if self.other_schemes > 0 {
            v.push((OTHER_SCHEMES.to_string(), self.other_schemes));
        }
        v
    }

    /// The statistics; `broken` and `first` come from the final pass, which decides what is
    /// broken.
    pub(crate) fn stats(&self, broken: u64, first: &[String]) -> LinkStats {
        let mut hosts: Vec<(String, u64)> =
            self.hosts.iter().map(|(h, n)| (h.clone(), *n)).collect();
        hosts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        hosts.truncate(TOP_HOSTS);
        LinkStats {
            internal: self.internal,
            external: self.external,
            broken,
            broken_first: first.to_vec(),
            by_scheme: self.by_scheme(),
            top_hosts: hosts,
        }
    }
}

/// The part of a fragment that names an element: the text before a fragment directive
/// (`:~:`, as in the text fragment `#:~:text=word`), which a browser removes before it looks
/// for the element.
pub(crate) fn element_part(fragment: &str) -> &str {
    fragment
        .split_once(":~:")
        .map_or(fragment, |(element, _)| element)
}

/// `s` with each control character as `_`, cut to [`MAX_ID_BYTES`] at a character boundary;
/// true when it was cut.
pub(crate) fn clean_id(s: &str) -> (String, bool) {
    let cut = s.len() > MAX_ID_BYTES;
    let kept = &s[..s.floor_char_boundary(MAX_ID_BYTES)];
    let text = kept
        .chars()
        .map(|c| if c.is_control() { '_' } else { c })
        .collect();
    (text, cut)
}

/// The ids that the page's in-page links point at, and the anchors given to them.
#[derive(Debug, Default)]
pub(crate) struct IdTargets {
    /// The element parts of the in-page link fragments, as written and percent-decoded.
    wanted: BTreeSet<String>,
    /// The values of `wanted` that name an element in the tree (an id, or the name of an `a`).
    present: BTreeMap<String, NodeId>,
    /// `anchor_prefix`, after `id:`.
    prefix: String,
    /// Id as written -> its anchor, for the first element with that id.
    by_id: BTreeMap<String, Anchor>,
    /// Anchor names given, in this body and before it in the document ([`Self::reserve`]).
    used: BTreeSet<String>,
    /// The next number per anchor name that clashed or was cut, so numbering never probes a
    /// name twice.
    next: BTreeMap<String, u32>,
    /// The elements whose heading before them stands in a section that does not hold them
    /// (see [`crate::page::Scan::astray`]).
    astray: BTreeSet<NodeId>,
}

impl IdTargets {
    pub(crate) fn new(
        wanted: BTreeSet<String>,
        present: BTreeMap<String, NodeId>,
        prefix: &str,
    ) -> Self {
        IdTargets {
            wanted,
            present,
            prefix: prefix.to_string(),
            ..IdTargets::default()
        }
    }

    /// Takes the elements whose heading before them names another section.
    pub(crate) fn set_astray(&mut self, astray: BTreeSet<NodeId>) {
        self.astray = astray;
    }

    /// True when the element a fragment names stands where the heading before it names
    /// another section: a link to it does not land on that heading.
    pub(crate) fn is_astray(&self, element: &str) -> bool {
        self.node_of(element)
            .is_some_and(|n| self.astray.contains(&n))
    }

    /// Takes the anchor names other bodies of the document gave (the caller's
    /// [`crate::BodyState::anchors`]): no anchor of this body takes one of them.
    pub(crate) fn reserve(&mut self, taken: BTreeSet<String>) {
        // Called before any claim: the set moves in, so a document of many bodies does not
        // copy it once per body.
        debug_assert!(self.used.is_empty());
        self.used = taken;
    }

    /// True when the anchor name is given, in this body or before it.
    pub(crate) fn is_used(&self, name: &str) -> bool {
        self.used.contains(name)
    }

    /// Notes an anchor name given outside the id claims (a table's `table:<n>`).
    pub(crate) fn mark_used(&mut self, name: String) {
        self.used.insert(name);
    }

    /// Gives back every anchor name given, for the caller's [`crate::BodyState::anchors`].
    pub(crate) fn take_used(&mut self) -> BTreeSet<String> {
        std::mem::take(&mut self.used)
    }

    /// The anchor of the element with this id, when a link points at it and no element
    /// before it had the same id; `None` otherwise (its id is dropped).
    pub(crate) fn claim(&mut self, id: &str) -> Option<Anchor> {
        if !self.wanted.contains(id) || self.by_id.contains_key(id) {
            return None;
        }
        crate::work::add(1);
        let (text, cut) = clean_id(id);
        let base = format!("id:{}{text}", self.prefix);
        let mut name = base.clone();
        if cut || self.used.contains(&name) {
            // A cut id is always numbered, so it never takes the name of a whole id.
            let n = self.next.entry(base.clone()).or_insert(1);
            loop {
                name = format!("{base}~{n}");
                *n += 1;
                if !self.used.contains(&name) {
                    break;
                }
            }
        }
        self.used.insert(name.clone());
        let anchor = Anchor(name);
        self.by_id.insert(id.to_string(), anchor.clone());
        Some(anchor)
    }

    /// The first element in the tree the element part of a fragment names, as written or
    /// percent-decoded, whether or not the read reached it.
    pub(crate) fn node_of(&self, element: &str) -> Option<NodeId> {
        self.present.get(element).copied().or_else(|| {
            element
                .contains('%')
                .then(|| self.present.get(&percent_decode(element)).copied())
                .flatten()
        })
    }

    /// The anchor an element part of a fragment names: by the id as written, else
    /// percent-decoded (the order a browser looks in).
    pub(crate) fn find(&self, element: &str) -> Option<&Anchor> {
        self.by_id.get(element).or_else(|| {
            element
                .contains('%')
                .then(|| self.by_id.get(&percent_decode(element)))
                .flatten()
        })
    }
}

/// Why the read left out an element that a link points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Cause {
    /// A limit or a stop cut the content.
    Limit,
    /// The element is hidden, or not content (it is inside such an element).
    Hidden,
    /// The element is in `select` or `textarea`, which are not read yet.
    NotRead,
    /// The element is inside a frame (`iframe` content in XHTML), which is never loaded or
    /// read.
    Frame,
    /// None of these is known.
    Unknown,
}

/// The cause when `node` or an element around it is one the walk does not read: `select` or
/// `textarea` (not read yet), or an `iframe` (its content is never read); the nearest such
/// element decides. `memo` keeps the answer for every node on a path it walked, so each node
/// is looked at once however many links ask.
fn in_unread(
    tree: &Tree,
    node: NodeId,
    memo: &mut BTreeMap<NodeId, Option<Cause>>,
) -> Option<Cause> {
    let mut path = Vec::new();
    let mut at = Some(node);
    let mut answer = None;
    while let Some(n) = at {
        crate::work::add(1);
        if let Some(&known) = memo.get(&n) {
            answer = known;
            break;
        }
        path.push(n);
        let unread =
            tree.element(n)
                .filter(|e| e.ns == Ns::Html)
                .and_then(|e| match e.local.as_str() {
                    "select" | "textarea" => Some(Cause::NotRead),
                    "iframe" => Some(Cause::Frame),
                    _ => None,
                });
        if unread.is_some() {
            answer = unread;
            break;
        }
        at = tree.parent(n);
    }
    for n in path {
        memo.insert(n, answer);
    }
    answer
}

/// The losses of the in-page links whose target the read left out: one Info loss per cause,
/// each naming it. A target is hidden when the hidden check left it out; not read yet when it
/// is inside `select` or `textarea`; inside a frame when it is inside an `iframe`; cut by a
/// limit when a limit or stop cut the
/// read (and always when the element limit dropped a target the mapping had claimed); else the
/// cause is not known and the loss says only that the read left it out.
pub(crate) fn left_out_losses(
    facts: &crate::finish::LinkFacts,
    tree: &Tree,
    hidden: &htmlparts::Hidden,
    l: &mut crate::losses::Losses,
) {
    let mut counts: BTreeMap<Cause, u32> = BTreeMap::new();
    let mut add = |c: Cause, n: u32| {
        let e = counts.entry(c).or_insert(0);
        *e = e.saturating_add(n);
    };
    if facts.left_limit > 0 {
        add(Cause::Limit, facts.left_limit);
    }
    let mut memo = BTreeMap::new();
    let limited = l.limit_cut();
    for (&node, &n) in &facts.left_at {
        // The reader's own cause first: content inside an element that is not read (a
        // frame's XHTML content) is also not content to the hidden check.
        let cause = if let Some(c) = in_unread(tree, node, &mut memo) {
            c
        } else if hidden.is_hidden(node) {
            Cause::Hidden
        } else if limited {
            Cause::Limit
        } else {
            Cause::Unknown
        };
        add(cause, n);
    }
    for (cause, n) in counts {
        let (what, why) = match cause {
            Cause::Limit => ("content a limit left out", LossReason::Limit),
            Cause::Hidden => ("hidden content, which is left out", LossReason::Unsupported),
            Cause::NotRead => (
                "content not read yet (select, textarea)",
                LossReason::NotImplemented,
            ),
            Cause::Frame => (
                "content inside frames, which is not loaded",
                LossReason::NotImplemented,
            ),
            Cause::Unknown => ("content the read left out", LossReason::Uncertain),
        };
        l.info(
            crate::losses::LINKS,
            format!(
                "{} at {what}; {} text is kept",
                crate::plural::count(n, "in-page link points", "in-page links point"),
                crate::plural::its(n)
            ),
            why,
        );
    }
}

/// A fragment as the broken-link loss names it: `#`, control characters as `_`, cut with
/// `...` past [`MAX_ID_BYTES`].
pub(crate) fn named(fragment: &str) -> String {
    let (text, cut) = clean_id(fragment);
    if cut {
        format!("#{text}...")
    } else {
        format!("#{text}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn targets(ids: &[&str]) -> IdTargets {
        let all: BTreeSet<String> = ids.iter().map(|s| s.to_string()).collect();
        let present = all.iter().map(|s| (s.clone(), NodeId(0))).collect();
        IdTargets::new(all, present, "")
    }

    #[test]
    fn ids_are_cut_at_the_limit_both_ways() {
        let at = "a".repeat(MAX_ID_BYTES);
        let over = "a".repeat(MAX_ID_BYTES + 1);
        let mut t = targets(&[&at, &over]);
        assert_eq!(t.claim(&at), Some(Anchor(format!("id:{at}"))));
        // Cut to the same text as the whole id: numbered, so the two stay apart.
        assert_eq!(t.claim(&over), Some(Anchor(format!("id:{at}~1"))));
        assert_eq!(clean_id(&at), (at.clone(), false));
        assert_eq!(clean_id(&over), (at, true));
    }

    #[test]
    fn a_cut_falls_on_a_character_boundary() {
        let id = format!("{}é", "a".repeat(MAX_ID_BYTES - 1));
        let (text, cut) = clean_id(&id);
        assert!(cut);
        assert_eq!(text, "a".repeat(MAX_ID_BYTES - 1));
    }

    #[test]
    fn ids_that_clean_to_the_same_name_stay_apart() {
        let mut t = targets(&["a\u{1}", "a\u{2}", "a_", "a_~1"]);
        assert_eq!(t.claim("a\u{1}").unwrap().0, "id:a_");
        assert_eq!(t.claim("a\u{2}").unwrap().0, "id:a_~1");
        assert_eq!(t.claim("a_").unwrap().0, "id:a_~2");
        assert_eq!(t.claim("a_~1").unwrap().0, "id:a_~1~1");
        // Links find each by the id as written.
        assert_eq!(t.find("a\u{2}").unwrap().0, "id:a_~1");
    }

    #[test]
    fn only_wanted_ids_and_only_the_first_element_get_an_anchor() {
        let mut t = targets(&["x"]);
        assert_eq!(t.claim("y"), None);
        assert!(t.claim("x").is_some());
        assert_eq!(t.claim("x"), None);
    }

    #[test]
    fn fragments_are_found_as_written_then_decoded() {
        let mut t = targets(&["a b", "c%20d"]);
        t.claim("a b");
        t.claim("c%20d");
        assert_eq!(t.find("a%20b").unwrap().0, "id:a b");
        assert_eq!(t.find("c%20d").unwrap().0, "id:c%20d");
        assert_eq!(t.find("zz"), None);
    }

    #[test]
    fn link_text_is_cut_at_the_limit_both_ways() {
        let at = "a".repeat(MAX_LINK_TEXT_BYTES);
        assert_eq!(list_text(&at), at);
        let over = "a".repeat(MAX_LINK_TEXT_BYTES + 1);
        assert_eq!(list_text(&over), format!("{at}..."));
        assert_eq!(list_text(" a \n b "), "a b");
        let wide = format!("{}é", "a".repeat(MAX_LINK_TEXT_BYTES - 1));
        assert_eq!(
            list_text(&wide),
            format!("{}...", "a".repeat(MAX_LINK_TEXT_BYTES - 1))
        );
    }

    #[test]
    fn the_element_part_ends_at_a_directive() {
        assert_eq!(element_part(":~:text=a"), "");
        assert_eq!(element_part("x:~:text=a"), "x");
        assert_eq!(element_part("x"), "x");
    }
}
