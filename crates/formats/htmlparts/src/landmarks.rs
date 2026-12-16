// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Page landmarks (spec 7.1): the regions that are page chrome (main content, banner,
//! navigation, footer, sidebar, search, dialog), found from elements and `role` attributes
//! with the scoping rules of HTML-AAM. A `section` or `form` with a name, and `role="region"`
//! or `role="form"`, are not chrome: they are read in place and are no landmark here.
//!
//! A `role` attribute is read as ARIA reads it: the first token that is a valid role decides,
//! landmark or not (`<nav role="presentation">` is no landmark); unknown tokens are
//! fallbacks. `none` and `presentation` are ignored on an element with a global naming or
//! describing attribute (ARIA's conflict rule), so the element decides.

use std::collections::BTreeMap;
use std::rc::Rc;

use crate::hidden::{Hidden, hidden_by_own_cues};
use crate::page_ids::PageIds;
use crate::tree::{NodeId, NodeKind, Ns, Tree};
use crate::work;

/// Characters of a label after white space is folded. Reason: a label names a region in one
/// line of a title; a longer text is cut and ends with "..." (the page's own text stays in
/// the region).
#[doc(hidden)]
pub const LABEL_CHARS: usize = 200;

/// Targets of one `aria-labelledby` that are read. Reason: real labels name one to three
/// elements; the cap bounds the work of one attribute with a very long list of ids.
#[doc(hidden)]
pub const LABEL_TARGETS: usize = 16;

/// Work for the text of one label target (or one `aria-label`): one unit per node visited
/// and per byte of text scanned. Reason: a label of [`LABEL_CHARS`] characters, with the
/// markup and indentation around its words, fits well inside it; past it the target holds
/// white space or empty elements, which give no label text. It bounds the work of each target
/// whatever the target holds; the label then ends with "...".
#[doc(hidden)]
pub const LABEL_READ: usize = 4096;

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
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    /// No valid role: the element decides.
    None,
    /// A landmark role.
    Landmark(LandmarkKind),
    /// `article`: scopes header and footer.
    Article,
    /// `region`: read in place; scopes header, footer and aside as a `section` does.
    Region,
    /// Any other valid role (`form`, `none`, `list`, `note`, `doc-toc` ...): no landmark.
    Other,
}

/// The valid ARIA roles (ARIA 1.2 and 1.3) that are no landmark and get no own handling
/// here. Abstract roles are not in it: authors may not use them, so they are fallbacks like
/// unknown tokens.
const OTHER_ROLES: [&str; 77] = [
    "alert",
    "application",
    "blockquote",
    "button",
    "caption",
    "cell",
    "checkbox",
    "code",
    "columnheader",
    "combobox",
    "comment",
    "definition",
    "deletion",
    "directory",
    "document",
    "emphasis",
    "feed",
    "figure",
    "form",
    "generic",
    "grid",
    "gridcell",
    "group",
    "heading",
    "image",
    "img",
    "insertion",
    "link",
    "list",
    "listbox",
    "listitem",
    "log",
    "mark",
    "marquee",
    "math",
    "menu",
    "menubar",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "meter",
    "none",
    "note",
    "option",
    "paragraph",
    "presentation",
    "progressbar",
    "radio",
    "radiogroup",
    "row",
    "rowgroup",
    "rowheader",
    "scrollbar",
    "searchbox",
    "sectionfooter",
    "sectionheader",
    "separator",
    "slider",
    "spinbutton",
    "status",
    "strong",
    "subscript",
    "suggestion",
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
];

/// The landmark a role token names.
fn landmark_role(t: &str) -> Option<LandmarkKind> {
    let is = |n: &str| t.eq_ignore_ascii_case(n);
    Some(if is("main") {
        LandmarkKind::Main
    } else if is("banner") {
        LandmarkKind::Banner
    } else if is("navigation") {
        LandmarkKind::Navigation
    } else if is("contentinfo") {
        LandmarkKind::ContentInfo
    } else if is("complementary") {
        LandmarkKind::Complementary
    } else if is("search") {
        LandmarkKind::Search
    } else if is("dialog") || is("alertdialog") {
        LandmarkKind::Dialog
    } else {
        return None;
    })
}

/// The role the `role` attribute gives: the first valid token.
fn role(tree: &Tree, id: NodeId) -> Role {
    let Some(v) = tree.attr(id, "role") else {
        return Role::None;
    };
    for t in v.split_ascii_whitespace() {
        work::add(1);
        if let Some(k) = landmark_role(t) {
            return Role::Landmark(k);
        }
        if t.eq_ignore_ascii_case("article") {
            return Role::Article;
        }
        if t.eq_ignore_ascii_case("region") {
            return Role::Region;
        }
        if t.eq_ignore_ascii_case("none") || t.eq_ignore_ascii_case("presentation") {
            // ARIA's conflict rule, as for tables: a global naming or describing attribute
            // makes a browser ignore the role, and the element decides.
            let named = ["aria-label", "aria-labelledby", "aria-describedby"]
                .iter()
                .any(|a| tree.attr(id, a).is_some());
            return if named { Role::None } else { Role::Other };
        }
        let b = t.as_bytes();
        let prefixed = |p: &[u8]| b.len() > p.len() && b[..p.len()].eq_ignore_ascii_case(p);
        if prefixed(b"doc-")
            || prefixed(b"graphics-")
            || OTHER_ROLES.iter().any(|r| t.eq_ignore_ascii_case(r))
        {
            return Role::Other;
        }
    }
    Role::None
}

/// The first valid token of an element's `role` attribute (a landmark, a DPUB `doc-` or
/// graphics role, or any other ARIA role), as ARIA reads it: unknown tokens are skipped.
pub(crate) fn first_role(tree: &Tree, id: NodeId) -> Option<&str> {
    let v = tree.attr(id, "role")?;
    v.split_ascii_whitespace().find(|t| {
        work::add(1);
        let b = t.as_bytes();
        let prefixed = |p: &[u8]| b.len() > p.len() && b[..p.len()].eq_ignore_ascii_case(p);
        landmark_role(t).is_some()
            || ["article", "region", "none", "presentation"]
                .iter()
                .any(|r| t.eq_ignore_ascii_case(r))
            || prefixed(b"doc-")
            || prefixed(b"graphics-")
            || OTHER_ROLES.iter().any(|r| t.eq_ignore_ascii_case(r))
    })
}

const MAIN: u8 = 1;
const ARTICLE: u8 = 2;
const SECTION: u8 = 4;
const ASIDE: u8 = 8;
const NAV: u8 = 16;

/// The flags an element sets for what is inside it, by its name and by its role.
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
        Role::Article => ARTICLE,
        Role::Region => SECTION,
        _ => 0,
    };
    by_element | by_role
}

/// How a `main` is checked for being hidden.
#[derive(Clone, Copy)]
enum HiddenBy<'a> {
    /// The page's hidden check.
    Page(&'a Hidden),
    /// The element's own cues and those of its ancestors, without style sheets.
    OwnCues,
}

/// A label being read, white space folded.
struct Fold {
    out: String,
    /// Characters in `out`.
    chars: usize,
    /// White space came after the last character.
    space: bool,
    /// The text went on past what was read.
    cut: bool,
}

impl Fold {
    fn new() -> Fold {
        Fold {
            out: String::new(),
            chars: 0,
            space: false,
            cut: false,
        }
    }

    /// The words before and after this point are kept apart.
    fn split(&mut self) {
        self.space = !self.out.is_empty();
    }

    /// Adds text, white space folded, until the label holds [`LABEL_CHARS`] characters or
    /// `max` bytes were scanned; returns the bytes scanned (one work step each).
    fn add(&mut self, s: &str, max: usize) -> usize {
        let mut used = 0usize;
        for c in s.chars() {
            if self.cut {
                break;
            }
            if used >= max {
                self.cut = true;
                break;
            }
            used += c.len_utf8();
            if c.is_whitespace() {
                self.space = !self.out.is_empty();
                continue;
            }
            let need = 1 + usize::from(self.space);
            if self.chars + need > LABEL_CHARS {
                self.cut = true;
                break;
            }
            if self.space {
                self.out.push(' ');
                self.space = false;
            }
            self.out.push(c);
            self.chars += need;
        }
        work::add(used as u64);
        used
    }

    /// The label, `None` when it holds no text.
    fn finish(self) -> Option<String> {
        if self.out.is_empty() {
            None
        } else if self.cut {
            Some(format!("{}...", self.out))
        } else {
            Some(self.out)
        }
    }
}

/// The text of a label target (what never shows as text left out, see
/// [`crate::tree::TextGuard`]) and whether it was cut, within
/// [`LABEL_READ`] units of work: children are taken one at a time, so a node with many
/// children costs only what is read of it (a shadow host costs the assignment of its light
/// children too). Read in the flat tree ([`crate::walk::Flat`]).
fn target_text(tree: &Tree, id: NodeId, flat: &mut crate::walk::Flat) -> (String, bool) {
    let mut f = Fold::new();
    let mut budget = LABEL_READ;
    // Scripts, styles and raw text are never label text.
    // Form values are never name text: not what holds them, not a target inside one.
    if crate::tree::TextGuard::inside_values(tree, id) {
        return (String::new(), false);
    }
    let mut guard = crate::tree::TextGuard::for_names();
    // The children as a browser renders them: a host's shadow tree with its slots filled.
    flat.prime(tree, id);
    // Each entry: the rendered children of a node being read, the next one to read, and
    // whether the node keeps the words before and after it apart.
    let mut stack: Vec<(std::borrow::Cow<'_, [NodeId]>, usize, bool)> = Vec::new();
    let mut at = Some(id);
    loop {
        let Some(n) = at.take() else {
            let Some((kids, next, breaks)) = stack.last_mut() else {
                break;
            };
            match kids.get(*next) {
                Some(&c) => {
                    *next += 1;
                    at = Some(c);
                }
                None => {
                    if *breaks {
                        f.split();
                    }
                    stack.pop();
                }
            }
            continue;
        };
        if budget == 0 {
            f.cut = true;
            break;
        }
        budget -= 1;
        work::add(1);
        // Words stay apart where an element that breaks the line starts or ends, also where
        // the depth cap flattened it (it ended right before `n` in the page).
        let breaks = n != id && tree.element(n).is_some_and(crate::tree::breaks_words);
        if breaks || tree.cap_breaks_words(n) {
            f.split();
        }
        if guard.skip(tree, n) {
            continue;
        }
        match tree.kind(n) {
            NodeKind::Text(t) => {
                // The line break the depth cap put at the start of a run is not its text.
                let t = if tree.cap_newline(n) {
                    t.strip_prefix('\n').unwrap_or(t)
                } else {
                    t
                };
                budget -= f.add(t, budget);
                if f.cut {
                    break;
                }
            }
            _ => stack.push((flat.children(tree, n).shown, 0, breaks)),
        }
    }
    (f.out, f.cut)
}

/// Landmark classification for the elements of one page, with its caches. Work is counted
/// in steps: the flags of each element and its ancestors are remembered (each element's
/// `role` is read once), and the text of each label target is read once, so the whole page
/// costs steps linear in its size.
pub struct Landmarks<'a> {
    tree: &'a Tree,
    hidden: HiddenBy<'a>,
    /// For a node: the flags of the node and its ancestors.
    within: BTreeMap<NodeId, u8>,
    /// The labels read so far.
    names: Names<'a>,
}

/// Reads accessible names (accname 1.2) for the elements of one page: the text of the
/// `aria-labelledby` targets, `aria-label`, and the text of a `label` element. Shared by the
/// landmarks, the links of the walk and the form controls. Bounded: the page's ids are read
/// once into an index, at most [`LABEL_TARGETS`] targets of one attribute are looked up, the
/// text of each element is read once (at most [`LABEL_READ`] units of work) and remembered,
/// and a name is cut at [`LABEL_CHARS`] characters. A target's own `aria-labelledby` is never
/// followed, so a reference to the element itself or a cycle of references cannot loop.
pub(crate) struct Names<'a> {
    tree: &'a Tree,
    /// The page's ids, read at the first `aria-labelledby` (or given by the caller).
    ids: Option<Rc<PageIds>>,
    /// The folded text of each element read so far, and whether it was cut.
    texts: BTreeMap<NodeId, (String, bool)>,
    /// The flat tree label targets are read in, each host assigned once.
    flat: crate::walk::Flat,
}

impl<'a> Names<'a> {
    pub(crate) fn new(tree: &'a Tree) -> Self {
        Self {
            tree,
            ids: None,
            texts: BTreeMap::new(),
            flat: crate::walk::Flat::shared(),
        }
    }

    /// Uses the page's ids the caller already read, unless it has its own.
    pub(crate) fn share_ids(&mut self, ids: &Rc<PageIds>) {
        if self.ids.is_none() {
            self.ids = Some(Rc::clone(ids));
        }
    }

    /// The page's ids, read at the first call.
    pub(crate) fn ids(&mut self) -> Rc<PageIds> {
        let tree = self.tree;
        Rc::clone(self.ids.get_or_insert_with(|| Rc::new(PageIds::new(tree))))
    }

    /// The text of the `aria-labelledby` targets of `id`, white space folded, joined with a
    /// space; `None` when it has none or they hold no text. An id with no element gives
    /// nothing, never a guess; the first element with an id in the element's tree is its
    /// target.
    pub(crate) fn labelledby(&mut self, id: NodeId) -> Option<String> {
        let tree = self.tree;
        let refs = tree.attr(id, "aria-labelledby")?;
        let ids = self.ids();
        // An id names an element of the tree the labelled element is in.
        let root = tree.tree_root(id);
        let mut l = Fold::new();
        for r in refs.split_ascii_whitespace().take(LABEL_TARGETS) {
            work::add(1);
            let Some(target) = ids.get(root, r) else {
                continue;
            };
            let flat = &mut self.flat;
            let (text, cut) = self
                .texts
                .entry(target)
                .or_insert_with(|| target_text(tree, target, flat));
            if text.is_empty() && !*cut {
                continue;
            }
            l.space = !l.out.is_empty();
            l.add(text, usize::MAX);
            l.cut |= *cut;
            if l.cut {
                break;
            }
        }
        l.finish()
    }

    /// The `aria-label` of `id`, white space folded and cut; `None` when it holds no text.
    pub(crate) fn aria_label(&self, id: NodeId) -> Option<String> {
        self.attr_text(id, "aria-label")
    }

    /// An attribute read as a name (`aria-label`, `placeholder`, `title`): white space
    /// folded, cut at [`LABEL_CHARS`]; `None` when it holds no text.
    pub(crate) fn attr_text(&self, id: NodeId, name: &str) -> Option<String> {
        let mut l = Fold::new();
        l.add(self.tree.attr(id, name)?, LABEL_READ);
        l.finish()
    }

    /// The text of an element (a `label`, a `legend`, a button), read as a label target is:
    /// what never shows as text is left out, white space folded, cut at [`LABEL_CHARS`].
    pub(crate) fn text(&mut self, id: NodeId) -> Option<String> {
        let tree = self.tree;
        let flat = &mut self.flat;
        let (text, cut) = self
            .texts
            .entry(id)
            .or_insert_with(|| target_text(tree, id, flat));
        let mut l = Fold::new();
        l.add(text, usize::MAX);
        l.cut |= *cut;
        l.finish()
    }
}

impl<'a> Landmarks<'a> {
    /// A classifier for `tree`; `hidden` is the page's hidden check (a hidden `main` is no
    /// landmark).
    pub fn new(tree: &'a Tree, hidden: &'a Hidden) -> Self {
        Self::with(tree, HiddenBy::Page(hidden))
    }

    fn with(tree: &'a Tree, hidden: HiddenBy<'a>) -> Self {
        Self {
            tree,
            hidden,
            within: BTreeMap::new(),
            names: Names::new(tree),
        }
    }

    /// Uses the page's ids the caller already read, unless it has its own.
    pub(crate) fn share_ids(&mut self, ids: &Rc<PageIds>) {
        self.names.share_ids(ids);
    }

    /// The flags of `id` and its ancestors, remembered for each of them.
    fn within(&mut self, id: NodeId) -> u8 {
        let mut chain = Vec::new();
        let mut at = Some(id);
        let mut base = 0u8;
        while let Some(n) = at {
            if let Some(&f) = self.within.get(&n) {
                base = f;
                break;
            }
            work::add(1);
            chain.push(n);
            at = self.tree.parent(n);
        }
        // `chain` runs from `id` up to the first node with a remembered answer (or the root).
        // Fill it from the top.
        for &n in chain.iter().rev() {
            base |= flags_of(self.tree, n);
            self.within.insert(n, base);
        }
        base
    }

    /// The flags of the ancestors of `id`.
    fn above(&mut self, id: NodeId) -> u8 {
        self.tree.parent(id).map_or(0, |p| self.within(p))
    }

    /// The kind of landmark the element is, with its label; `None` for anything else.
    pub fn classify(&mut self, id: NodeId) -> Option<(LandmarkKind, Option<String>)> {
        let kind = self.kind(id)?;
        Some((kind, self.label(id)))
    }

    /// The kind of landmark the element is, without its label.
    pub fn kind(&mut self, id: NodeId) -> Option<LandmarkKind> {
        work::add(1);
        let kind = self.kind_by_rules(id)?;
        let hidden = kind == LandmarkKind::Main
            && match self.hidden {
                HiddenBy::Page(h) => h.is_hidden(id),
                HiddenBy::OwnCues => hidden_by_own_cues(self.tree, id),
            };
        (!hidden).then_some(kind)
    }

    fn kind_by_rules(&mut self, id: NodeId) -> Option<LandmarkKind> {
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
            Role::Landmark(k) => Some(k),
            Role::None => None,
            Role::Article | Role::Region | Role::Other => return None,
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
        // Scoping. A header or footer by its element is the page's only when no sectioning
        // element (or role) is around it; an `aside` or `role="complementary"` only outside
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

    /// The label by the accessible name computation (accname 1.2): the text of the
    /// `aria-labelledby` targets, else `aria-label`. White space is folded; an id with no
    /// element gives nothing, never a guess; the first element with an id is its target.
    pub(crate) fn label(&mut self, id: NodeId) -> Option<String> {
        self.names
            .labelledby(id)
            .or_else(|| self.names.aria_label(id))
    }
}

/// The landmark kind of an element and its label, by spec 7.1; `None` when it is none.
/// A hidden `main` is no landmark; here that means its own cues and those of its ancestors
/// (the `hidden` attribute, an inline style, a closed `dialog` ...), not the page's style
/// sheets: use [`Landmarks`] with the page's hidden check for those. Not applied here
/// either: shadow slots (a light child no slot takes), the math path (a block shown for a
/// formula inside it) and the targets a caller keeps; the walk's [`Landmarks`] with the
/// page's [`Hidden`] applies them. The work is the depth of
/// the element, plus one read of the page's ids when it has `aria-labelledby`; for many
/// elements of one page use [`Landmarks`], which remembers what it reads.
pub fn landmark(tree: &Tree, id: NodeId) -> Option<(LandmarkKind, Option<String>)> {
    Landmarks::with(tree, HiddenBy::OwnCues).classify(id)
}
