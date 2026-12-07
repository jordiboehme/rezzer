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
use rezzer_model::{Anchor, LossReason};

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
/// the one the address was resolved against. The addresses are compared as they are stored,
/// without user information, so `https://example.org/a` is the page whose base is
/// `https://u:pw@example.org/a`. A link that adds user information to the page's own address
/// counts as in-page too: every stored address drops user information, so it would be stored
/// as exactly the page's address plus a fragment, and calling it external would list the
/// page as a link to elsewhere. `without_userinfo` strips only inside the authority, so an
/// `@` in a path or query never makes another address match. The scan of the tree (which ids
/// stay shown) and the mapping (which links are in-page) both ask this, so they always agree.
pub(crate) fn page_fragment<'a>(resolved: &'a str, base: Option<&str>) -> Option<&'a str> {
    let same = htmlparts::same_document(resolved, base)
        || base.is_some_and(|b| {
            (b.contains('@') || resolved.contains('@'))
                && htmlparts::same_document(
                    &htmlparts::without_userinfo(resolved),
                    Some(&htmlparts::without_userinfo(b)),
                )
        });
    same.then(|| htmlparts::fragment(resolved).unwrap_or(""))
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
    /// Anchor names given.
    used: BTreeSet<String>,
    /// The next number per anchor name that clashed or was cut, so numbering never probes a
    /// name twice.
    next: BTreeMap<String, u32>,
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
    /// The element is in `svg`, `math`, `select` or `textarea`, which are not read yet.
    NotRead,
    /// None of these is known.
    Unknown,
}

/// True when `node` or an element around it is one the walk does not read yet (`svg`, `math`,
/// `select`, `textarea`). `memo` keeps the answer for every node on a path it walked, so each
/// node is looked at once however many links ask.
fn in_unread(tree: &Tree, node: NodeId, memo: &mut BTreeMap<NodeId, bool>) -> bool {
    let mut path = Vec::new();
    let mut at = Some(node);
    let mut answer = false;
    while let Some(n) = at {
        crate::work::add(1);
        if let Some(&known) = memo.get(&n) {
            answer = known;
            break;
        }
        path.push(n);
        let unread = tree.element(n).is_some_and(|e| match e.ns {
            Ns::Svg | Ns::MathMl => true,
            Ns::Html => matches!(e.local.as_str(), "svg" | "math" | "select" | "textarea"),
            Ns::Other(_) => false,
        });
        if unread {
            answer = true;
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
/// is inside `svg`, `math`, `select` or `textarea`; cut by a limit when a limit or stop cut the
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
        let cause = if hidden.is_hidden(node) {
            Cause::Hidden
        } else if in_unread(tree, node, &mut memo) {
            Cause::NotRead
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
                "content not read yet (svg, math, select, textarea)",
                LossReason::NotImplemented,
            ),
            Cause::Unknown => ("content the read left out", LossReason::Uncertain),
        };
        l.info(
            crate::losses::LINKS,
            format!("{n} in-page links point at {what}; their text is kept"),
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
    fn the_element_part_ends_at_a_directive() {
        assert_eq!(element_part(":~:text=a"), "");
        assert_eq!(element_part("x:~:text=a"), "x");
        assert_eq!(element_part("x"), "x");
    }
}
