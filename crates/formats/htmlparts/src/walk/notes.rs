// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Notes marked by the page (spec 15): DPUB-ARIA roles and EPUB `epub:type` words. Class
//! names never count: Wikipedia's `class="reference"` is a link, not a note.
//!
//! - a note reference: `role="doc-noteref"` or `epub:type="noteref"` on a link
//! - a back link: `role="doc-backlink"` or `epub:type="backlink"` on a link
//! - a note: `role="doc-footnote"` or `"doc-endnote"`, or `epub:type` `footnote`, `endnote`
//!   or `rearnote`; and every `li` of a list inside an endnote list (`role="doc-endnotes"`,
//!   `epub:type` `endnotes`, `rearnotes` or `footnotes`)
//!
//! The role is the first valid token of `role` (ARIA skips unknown tokens); `epub:type` is a
//! list of words, any of which counts. The walk only marks what the page says; the reader
//! decides which notes become footnotes, because a reference may point forward.

use crate::landmarks::first_role;
use crate::{NodeId, Ns, Tree, work};

/// What a link is besides a link, by the page's marks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteMark {
    /// A note reference; `id` is the link element's own id, which back links point at.
    Ref { id: Option<String> },
    /// A back link from a note to its reference.
    Back,
}

/// The most levels above a list that are searched for the endnote list mark, the list itself
/// first. Reason: pandoc and Standard Ebooks put the list straight in the `doc-endnotes`
/// section (one level up), and the role may be on the list itself (level 0); 3 keeps a wrapper
/// or two between them and bounds the climb per list.
pub const ENDNOTES_CLIMB: usize = 3;

/// True when the `epub:type` words of the element hold one of `words`.
fn epub_type(tree: &Tree, id: NodeId, words: &[&str]) -> bool {
    tree.attr(id, "epub:type").is_some_and(|v| {
        v.split_ascii_whitespace().any(|t| {
            work::add(1);
            words.iter().any(|w| t.eq_ignore_ascii_case(w))
        })
    })
}

/// True when the first valid `role` token is one of `roles`.
fn role_is(tree: &Tree, id: NodeId, roles: &[&str]) -> bool {
    first_role(tree, id).is_some_and(|r| roles.iter().any(|x| r.eq_ignore_ascii_case(x)))
}

/// The note mark of a link element.
pub(super) fn link_mark(tree: &Tree, id: NodeId) -> Option<NoteMark> {
    if role_is(tree, id, &["doc-noteref"]) || epub_type(tree, id, &["noteref"]) {
        let own = tree
            .attr(id, "id")
            .filter(|v| !v.is_empty())
            .map(str::to_owned);
        return Some(NoteMark::Ref { id: own });
    }
    (role_is(tree, id, &["doc-backlink"]) || epub_type(tree, id, &["backlink"]))
        .then_some(NoteMark::Back)
}

/// True when the element is marked as a note itself.
pub(super) fn is_note(tree: &Tree, id: NodeId) -> bool {
    role_is(tree, id, &["doc-footnote", "doc-endnote"])
        || epub_type(tree, id, &["footnote", "endnote", "rearnote"])
}

/// True when the element is marked as a list of notes.
fn is_endnotes(tree: &Tree, id: NodeId) -> bool {
    role_is(tree, id, &["doc-endnotes"])
        || epub_type(tree, id, &["endnotes", "rearnotes", "footnotes"])
}

/// True when the list element stands in an endnote list: it or one of the
/// [`ENDNOTES_CLIMB`] elements above it is marked, with no list item between (a list inside
/// a note is not one more endnote list).
pub(super) fn list_in_endnotes(tree: &Tree, list: NodeId) -> bool {
    let mut at = list;
    for level in 0..=ENDNOTES_CLIMB {
        work::add(1);
        let Some(e) = tree.element(at) else {
            return false;
        };
        if e.ns != Ns::Html {
            return false;
        }
        if level > 0 && e.local == "li" {
            return false;
        }
        if is_endnotes(tree, at) {
            return true;
        }
        match tree.parent(at) {
            Some(p) => at = p,
            None => return false,
        }
    }
    false
}
