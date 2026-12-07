// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Page landmarks (spec 7.1): the regions that are page chrome (main content, banner,
//! navigation, footer, sidebar, search, dialog), found from elements and `role` attributes
//! with the scoping rules of HTML-AAM. A `section` or `form` with a name, and `role="region"`
//! or `role="form"`, are not chrome: they are read in place and are no landmark here.

use std::collections::BTreeMap;

use crate::hidden::{Hidden, hidden};
use crate::tree::{NodeId, NodeKind, Ns, Tree};
use crate::work;

/// Characters of a label read from `aria-labelledby`. Reason: a label names a region in one
/// line of a title; a longer text is cut and ends with "..." (the page's own text stays in
/// the region).
const LABEL_CHARS: usize = 200;

/// Targets of one `aria-labelledby` that are read. Reason: real labels name one to three
/// elements; the cap bounds the work of one attribute with a very long list of ids.
const LABEL_TARGETS: usize = 16;

/// The kind of a landmark.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LandmarkKind {
    Main,
    Banner,
    Navigation,
    ContentInfo,
    Complementary,
    Search,
    Dialog,
}

impl LandmarkKind {
    /// The kind in words, for the title of a region ("Navigation: Main menu").
    pub fn words(self) -> &'static str {
        match self {
            LandmarkKind::Main => "Main content",
            LandmarkKind::Banner => "Banner",
            LandmarkKind::Navigation => "Navigation",
            LandmarkKind::ContentInfo => "Footer",
            LandmarkKind::Complementary => "Sidebar",
            LandmarkKind::Search => "Search",
            LandmarkKind::Dialog => "Dialog",
        }
    }
}

/// What a role attribute decides.
enum Role {
    /// No known role: the element decides.
    None,
    /// A landmark role.
    Landmark(LandmarkKind),
    /// `region` or `form`: read in place.
    InPlace,
}

/// The first role token that Rezzer knows (the others are fallbacks, as in ARIA).
fn role(tree: &Tree, id: NodeId) -> Role {
    let Some(v) = tree.attr(id, "role") else {
        return Role::None;
    };
    for t in v.split_ascii_whitespace() {
        work::add(1);
        let k = match t.to_ascii_lowercase().as_str() {
            "main" => LandmarkKind::Main,
            "banner" => LandmarkKind::Banner,
            "navigation" => LandmarkKind::Navigation,
            "contentinfo" => LandmarkKind::ContentInfo,
            "complementary" => LandmarkKind::Complementary,
            "search" => LandmarkKind::Search,
            "dialog" | "alertdialog" => LandmarkKind::Dialog,
            "region" | "form" => return Role::InPlace,
            _ => continue,
        };
        return Role::Landmark(k);
    }
    Role::None
}

const MAIN: u8 = 1;
const ARTICLE: u8 = 2;
const SECTION: u8 = 4;
const ASIDE: u8 = 8;
const NAV: u8 = 16;

/// The flags an element sets for what is inside it.
fn flags_of(tree: &Tree, id: NodeId) -> u8 {
    let Some(e) = tree.element(id) else { return 0 };
    if e.ns != Ns::Html {
        return 0;
    }
    let by_element = match e.local.as_str() {
        "main" => MAIN,
        "article" => ARTICLE,
        "section" => SECTION,
        "aside" => ASIDE,
        "nav" => NAV,
        _ => 0,
    };
    let by_role = match role(tree, id) {
        Role::Landmark(LandmarkKind::Main) => MAIN,
        Role::Landmark(LandmarkKind::Navigation) => NAV,
        Role::Landmark(LandmarkKind::Complementary) => ASIDE,
        _ => 0,
    };
    let article = tree
        .attr(id, "role")
        .is_some_and(|r| r.split_ascii_whitespace().next() == Some("article"));
    by_element | by_role | if article { ARTICLE } else { 0 }
}

/// Landmark classification for the elements of one page, with its caches. Work is counted
/// in steps: the flags of the ancestors of each element are remembered, so the whole page
/// costs a number of steps linear in its nodes.
pub struct Landmarks<'a> {
    tree: &'a Tree,
    hidden: Option<&'a Hidden>,
    /// For a node: the flags of its strict ancestors.
    above: BTreeMap<NodeId, u8>,
    /// The first element with each id, read at the first `aria-labelledby`.
    ids: Option<BTreeMap<String, NodeId>>,
}

impl<'a> Landmarks<'a> {
    /// A classifier for `tree`; `hidden` is the page's hidden check (a hidden `main` is no
    /// landmark).
    pub fn new(tree: &'a Tree, hidden: &'a Hidden) -> Self {
        Self {
            tree,
            hidden: Some(hidden),
            above: BTreeMap::new(),
            ids: None,
        }
    }

    /// The flags of the ancestors of `id`, bounded by the depth of the tree and remembered.
    fn above(&mut self, id: NodeId) -> u8 {
        let mut chain = Vec::new();
        let mut at = id;
        let mut base = 0u8;
        loop {
            if let Some(&f) = self.above.get(&at) {
                base = f | flags_of(self.tree, at);
                break;
            }
            work::add(1);
            chain.push(at);
            match self.tree.parent(at) {
                Some(p) => at = p,
                None => break,
            }
        }
        // `chain` runs from `id` up to the first node with a remembered answer (or the root,
        // whose ancestors have no flags). Fill it from the top.
        for &n in chain.iter().rev() {
            self.above.insert(n, base);
            base |= flags_of(self.tree, n);
        }
        self.above.get(&id).copied().unwrap_or(0)
    }

    /// The kind of landmark the element is, with its label; `None` for anything else.
    pub fn classify(&mut self, id: NodeId) -> Option<(LandmarkKind, Option<String>)> {
        work::add(1);
        let kind = self.kind(id)?;
        if kind == LandmarkKind::Main && self.hidden.is_some_and(|h| h.is_hidden(id)) {
            return None;
        }
        Some((kind, self.label(id)))
    }

    fn kind(&mut self, id: NodeId) -> Option<LandmarkKind> {
        let tree = self.tree;
        let e = tree.element(id)?;
        if e.ns != Ns::Html {
            return None;
        }
        let local = e.local.as_str();
        // A `dialog` is a landmark only when open: a closed one is not shown.
        if local == "dialog" && tree.attr(id, "open").is_none() {
            return None;
        }
        let from_role = match role(tree, id) {
            Role::InPlace => return None,
            Role::Landmark(k) => Some(k),
            Role::None => None,
        };
        let k = match (from_role, local) {
            (Some(k), _) => k,
            (None, "main") => LandmarkKind::Main,
            (None, "nav") => LandmarkKind::Navigation,
            (None, "search") => LandmarkKind::Search,
            (None, "dialog") => LandmarkKind::Dialog,
            (None, "header") => LandmarkKind::Banner,
            (None, "footer") => LandmarkKind::ContentInfo,
            (None, "aside") => LandmarkKind::Complementary,
            (None, _) => return None,
        };
        // Scoping. A header or footer by its element is the page's only when its nearest
        // sectioning ancestor is `body`; an `aside` or `role="complementary"` only outside
        // main, article and section. An explicit banner or contentinfo role is taken as
        // written.
        let by_element = from_role.is_none();
        match k {
            LandmarkKind::Banner | LandmarkKind::ContentInfo if by_element => {
                (self.above(id) & (ARTICLE | ASIDE | MAIN | NAV | SECTION) == 0).then_some(k)
            }
            LandmarkKind::Complementary => {
                (self.above(id) & (MAIN | ARTICLE | SECTION) == 0).then_some(k)
            }
            _ => Some(k),
        }
    }

    /// `aria-label`, else the text of the `aria-labelledby` targets; an id with no element
    /// gives nothing, never a guess.
    fn label(&mut self, id: NodeId) -> Option<String> {
        let tree = self.tree;
        if let Some(l) = tree.attr(id, "aria-label") {
            let l = fold(l);
            if !l.is_empty() {
                return Some(l);
            }
        }
        let refs = tree.attr(id, "aria-labelledby")?;
        let ids = self.ids.get_or_insert_with(|| ids_of(tree));
        let mut out = String::new();
        let mut chars = 0usize;
        for r in refs.split_ascii_whitespace().take(LABEL_TARGETS) {
            work::add(1);
            let Some(&target) = ids.get(r) else { continue };
            if !read_text(tree, target, &mut out, &mut chars) {
                break;
            }
        }
        let l = fold(&out);
        if l.is_empty() {
            return None;
        }
        if chars >= LABEL_CHARS {
            let cut: String = l.chars().take(LABEL_CHARS).collect();
            return Some(format!("{}...", cut.trim_end()));
        }
        Some(l)
    }
}

/// The landmark kind of an element and its label, by spec 7.1; `None` when it is none.
/// A hidden `main` is no landmark; here that means the `hidden` attribute or an inline style
/// (the page's style sheets are not known to this call: use [`Landmarks`] with the page's
/// hidden check for those). For many elements of one page use [`Landmarks`], which
/// remembers what it reads.
pub fn landmark(tree: &Tree, id: NodeId) -> Option<(LandmarkKind, Option<String>)> {
    let mut l = Landmarks {
        tree,
        hidden: None,
        above: BTreeMap::new(),
        ids: None,
    };
    let (k, label) = l.classify(id)?;
    if k == LandmarkKind::Main && hidden(tree, &[], &|_| false).is_hidden(id) {
        return None;
    }
    Some((k, label))
}

/// Text with white space folded to single spaces and trimmed.
fn fold(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The first element with each non-empty id, in document order.
fn ids_of(tree: &Tree) -> BTreeMap<String, NodeId> {
    let mut ids = BTreeMap::new();
    let mut stack = vec![tree.document()];
    while let Some(n) = stack.pop() {
        work::add(1);
        if tree.element(n).is_some()
            && let Some(v) = tree.attr(n, "id").filter(|v| !v.is_empty())
        {
            ids.entry(v.to_owned()).or_insert(n);
        }
        stack.extend(tree.children(n).iter().rev().copied());
    }
    ids
}

/// Appends the text of `id` (scripts and styles left out) and a space; false once `chars`
/// reached the label cap.
fn read_text(tree: &Tree, id: NodeId, out: &mut String, chars: &mut usize) -> bool {
    let mut stack = vec![id];
    while let Some(n) = stack.pop() {
        work::add(1);
        match tree.kind(n) {
            NodeKind::Text(t) => {
                out.push_str(t);
                *chars += t.chars().count();
                if *chars >= LABEL_CHARS {
                    return false;
                }
            }
            NodeKind::Element(e)
                if e.ns == Ns::Html && matches!(e.local.as_str(), "script" | "style") => {}
            _ => stack.extend(tree.children(n).iter().rev().copied()),
        }
    }
    out.push(' ');
    true
}
