// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The neutral walk: the shown content of a [`Tree`] as blocks, in document order, with no
//! dependency on Rezzer's model.
//!
//! The walk is iterative (an explicit stack, no recursion), visits each node reachable from
//! the document at most once, charges one work step per node and asks `tick` before each one.
//! A node the hidden check marks is never shown: hidden content is counted by [`Hidden`] and
//! its count and first text are passed on in [`WalkFacts`].
//!
//! Inline content collects into the paragraph of the nearest open block container. An element
//! that breaks the line closes that paragraph and opens a new one after it, so a block inside
//! a paragraph splits it in place. Unknown and custom elements give their content, inline as
//! a browser shows them.
//!
//! Not read here yet, and never shown as text: `svg` and `math` (pictures and formulas,
//! B7c), `select` and `textarea` (form values, C2a), each counted in
//! [`WalkFacts::not_read`]; `iframe` content (raw markup a browser never shows); and shadow
//! trees. `noframes` content in a frameset page is raw text: text without markup is shown,
//! text with markup is left out and counted in [`WalkFacts::raw_markup`] until it is read
//! again as HTML.
//!
//! Below the depth cap (see `Caps::max_depth`) the tree is flat: runs of text that sat in
//! different elements become neighbours, and a run after a line-breaking element starts with
//! a line break the cap kept. The walk drops that break and decides itself: it collects the
//! line-breaking elements that ended before each flat node ([`Tree::cap_break`]) across the
//! runs it leaves out, and when one of them is shown it reads a block boundary before the
//! next shown run (in `pre`, one line break, never doubled and never leading the block). So
//! the page reads as it does above the cap.

use std::collections::BTreeMap;

use crate::{Caps, Hidden, NodeId, NodeKind, Ns, Tree, work};

/// A piece of inline content.
#[derive(Debug, Clone, PartialEq)]
pub enum HInline {
    Text {
        text: String,
        em: bool,
        strong: bool,
        strike: bool,
        code: bool,
    },
    /// A line break inside a block.
    Break,
}

/// A block of shown content.
#[derive(Debug, Clone, PartialEq)]
pub enum HBlock {
    Heading {
        level: u8,
        inlines: Vec<HInline>,
        id: Option<String>,
    },
    /// `role` is `Some("address")` for the first paragraph of an `address` element (one in
    /// the address itself, not in a list or quote inside it).
    Paragraph {
        inlines: Vec<HInline>,
        role: Option<&'static str>,
        id: Option<String>,
    },
    /// Lists, `menu`, and `dl` as "term: definition" items. Every `li` is an item, an empty
    /// one too, so the numbers hold. `numbers` is `None` when an ordered list counts up from
    /// `start` (1 when `None`); else it holds each item's number, from `reversed`, a `value` on
    /// an item, or a `start` below 0. Always `None` for unordered lists.
    List {
        ordered: bool,
        start: Option<u32>,
        numbers: Option<Vec<i64>>,
        items: Vec<Vec<HBlock>>,
        id: Option<String>,
    },
    /// `cite` is the attribute as written, not resolved.
    Quote {
        blocks: Vec<HBlock>,
        cite: Option<String>,
        id: Option<String>,
    },
    /// `pre`: the text exactly as shown, highlight spans unwrapped.
    Code {
        lang: Option<String>,
        text: String,
        id: Option<String>,
    },
    Rule,
    Details {
        summary: Vec<HInline>,
        open: bool,
        blocks: Vec<HBlock>,
        id: Option<String>,
    },
    Figure {
        blocks: Vec<HBlock>,
        caption: Vec<HInline>,
        id: Option<String>,
    },
    /// An `aside` inside the main content.
    Aside {
        blocks: Vec<HBlock>,
        id: Option<String>,
    },
}

/// A form control, by its number in the forms read before the walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlRef(pub u32);

/// The form controls of a page by node, filled before the walk.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ControlMap(pub BTreeMap<NodeId, ControlRef>);

/// How the walk reads a page.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WalkOptions {}

/// The answer of [`walk`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Walked {
    pub blocks: Vec<HBlock>,
    pub facts: WalkFacts,
}

/// Facts the walk found besides the blocks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WalkFacts {
    /// The text of the first hidden part with text ([`Hidden::first_hidden_text`]).
    pub hidden_first: Option<String>,
    /// The hidden parts left out ([`Hidden::count`]).
    pub hidden: u32,
    /// Runs of `noframes` text in a frameset page that hold markup (a `<` or a `&`): left out,
    /// never shown with their tags, until they are read again as HTML.
    pub raw_markup: u32,
    /// Shown `svg`, `math`, `select` and `textarea` elements left out because later parts of
    /// the walk read them (pictures and formulas, form controls).
    pub not_read: u32,
    /// `tick` returned false: the walk stopped, and the blocks hold what was read before.
    pub stopped: bool,
}

/// HTML elements that break the line: each closes the open paragraph where it starts and
/// where it ends. Every other element (inline, unknown or custom) gives its content in line,
/// as a browser shows it.
const BLOCKS: [&str; 54] = [
    "address",
    "article",
    "aside",
    "blockquote",
    "body",
    "caption",
    "center",
    "dd",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "frameset",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "hr",
    "html",
    "legend",
    "li",
    "listing",
    "main",
    "menu",
    "nav",
    "noframes",
    "ol",
    "optgroup",
    "p",
    "plaintext",
    "pre",
    "search",
    "section",
    "summary",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "ul",
    "xmp",
];

fn is_block(local: &str) -> bool {
    BLOCKS.contains(&local)
}

/// HTML elements whose content later tasks read (form controls, C2a); left out and counted.
fn not_read(local: &str) -> bool {
    matches!(local, "select" | "textarea")
}

/// An integer by the HTML rules for parsing integers: leading white space, an optional sign,
/// then digits; anything after the digits is ignored. `None` without a digit or past `i64`.
fn parse_int(v: &str) -> Option<i64> {
    let v = v.trim_start_matches([' ', '\t', '\n', '\r', '\x0c']);
    let (neg, rest) = match v.as_bytes().first() {
        Some(b'-') => (true, &v[1..]),
        Some(b'+') => (false, &v[1..]),
        _ => (false, v),
    };
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let n: i64 = rest[..digits].parse().ok()?;
    Some(if neg { -n } else { n })
}

/// The number of each item of an ordered list, by the HTML rules: from `start` (else 1, or
/// the item count when reversed), each `li value` setting its item's number, counting down
/// when reversed. `None` when that is plain counting up from `start`.
fn item_numbers(start: Option<i64>, reversed: bool, values: &[Option<i64>]) -> Option<Vec<i64>> {
    let plain_start = start.is_none_or(|s| u32::try_from(s).is_ok());
    if !reversed && plain_start && values.iter().all(Option::is_none) {
        return None;
    }
    let count = i64::try_from(values.len()).unwrap_or(i64::MAX);
    let mut next = start.unwrap_or(if reversed { count } else { 1 });
    Some(
        values
            .iter()
            .map(|v| {
                let n = v.unwrap_or(next);
                next = if reversed {
                    n.saturating_sub(1)
                } else {
                    n.saturating_add(1)
                };
                n
            })
            .collect(),
    )
}

/// One dt-group of a `dl`: its terms and its definitions.
#[derive(Default)]
struct Group {
    terms: Vec<Vec<HInline>>,
    defs: Vec<Vec<HBlock>>,
}

enum Kind {
    Root,
    Quote {
        cite: Option<String>,
        id: Option<String>,
    },
    Aside {
        id: Option<String>,
    },
    Figure {
        id: Option<String>,
        caption: Option<Vec<HInline>>,
    },
    Details {
        id: Option<String>,
        open: bool,
        summary: Option<Vec<HInline>>,
    },
    List {
        ordered: bool,
        /// The `start` attribute as an integer.
        start: Option<i64>,
        reversed: bool,
        id: Option<String>,
        items: Vec<Vec<HBlock>>,
        /// The `value` of each item's `li`.
        values: Vec<Option<i64>>,
        /// Content before the first item: it goes before the list.
        before: Vec<HBlock>,
    },
    Item {
        value: Option<i64>,
    },
    Dl {
        id: Option<String>,
        groups: Vec<Group>,
    },
    Dd,
    // Inline only: blocks inside are read in line.
    Heading {
        level: u8,
        id: Option<String>,
    },
    Caption,
    Summary,
    Dt,
    // Raw text.
    Code {
        lang: Option<String>,
        id: Option<String>,
        text: String,
        /// A line-breaking element started or ended since the last text.
        brk: bool,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Flow,
    Inline,
    Code,
}

/// The paragraph being collected.
#[derive(Default)]
struct Inl {
    items: Vec<HInline>,
    /// White space was seen after the last content.
    space: bool,
    /// The id of the `p` it belongs to.
    id: Option<String>,
}

struct Frame {
    /// The element that opened it.
    node: Option<NodeId>,
    kind: Kind,
    blocks: Vec<HBlock>,
    inl: Inl,
}

impl Frame {
    fn mode(&self) -> Mode {
        match self.kind {
            Kind::Heading { .. } | Kind::Caption | Kind::Summary | Kind::Dt => Mode::Inline,
            Kind::Code { .. } => Mode::Code,
            _ => Mode::Flow,
        }
    }

    /// Adds a finished block: a list puts it into its last item (before the first item, it
    /// goes before the list), a `dl` into its last definition (content outside `li`, `dt` and
    /// `dd` stays with what came before it).
    fn emit(&mut self, b: HBlock) {
        match &mut self.kind {
            Kind::List { items, before, .. } => match items.last_mut() {
                Some(item) => item.push(b),
                None => before.push(b),
            },
            Kind::Dl { groups, .. } => match groups.last_mut() {
                Some(g) => match g.defs.last_mut() {
                    Some(d) => d.push(b),
                    None => g.defs.push(vec![b]),
                },
                None => groups.push(Group {
                    terms: Vec::new(),
                    defs: vec![vec![b]],
                }),
            },
            _ => self.blocks.push(b),
        }
    }
}

#[derive(Clone, Copy)]
enum Close {
    Frame,
    /// End of a line-breaking element in flow.
    Flush,
    /// End of a `p`: its id does not pass to later text.
    Para,
    Address,
    /// End of a line-breaking element inside an inline-only container.
    Separate,
    /// End of a line-breaking element inside `pre`.
    CodeBreak,
}

enum Step {
    Enter(NodeId),
    Exit(Close),
}

struct Walker<'a> {
    tree: &'a Tree,
    frames: Vec<Frame>,
    hidden: &'a Hidden,
    /// Open `address` elements: the number of open containers where each started, and
    /// whether its first paragraph was given its role.
    address: Vec<(usize, bool)>,
    raw_markup: u32,
    not_read: u32,
    /// Below the depth cap: the flat parent and the line-breaking elements that ended since
    /// the last shown run of text in it ([`Tree::cap_break`]), hidden runs between included.
    pending: Option<(Option<NodeId>, Vec<NodeId>)>,
}

/// Walks the shown content of `tree` into blocks. `controls`, `opts` and `caps` are read by
/// later parts of the walk (form controls, landmark regions, tables). `tick` is asked before
/// each node; when it returns false the walk stops and returns the blocks read so far, every
/// open container closed with what it holds ([`WalkFacts::stopped`]).
pub fn walk(
    tree: &Tree,
    hidden: &Hidden,
    controls: &ControlMap,
    opts: &WalkOptions,
    caps: &Caps,
    tick: &mut dyn FnMut() -> bool,
) -> Walked {
    let _ = (controls, opts, caps);
    let mut w = Walker {
        tree,
        frames: vec![Frame {
            node: None,
            kind: Kind::Root,
            blocks: Vec::new(),
            inl: Inl::default(),
        }],
        hidden,
        address: Vec::new(),
        raw_markup: 0,
        not_read: 0,
        pending: None,
    };
    let mut stopped = false;
    let mut stack: Vec<Step> = tree
        .children(tree.document())
        .iter()
        .rev()
        .map(|&c| Step::Enter(c))
        .collect();
    while let Some(step) = stack.pop() {
        let id = match step {
            Step::Exit(close) => {
                w.close(close);
                continue;
            }
            Step::Enter(id) => id,
        };
        if !tick() {
            stopped = true;
            break;
        }
        work::add(1);
        w.collect_breaks(id);
        match tree.kind(id) {
            NodeKind::Text(t) => {
                if !hidden.is_hidden(id) {
                    w.text(id, t);
                }
            }
            NodeKind::Element(e) => {
                if hidden.is_hidden(id) {
                    // Not shown. Its children are hidden too, except a frameset page's
                    // `noframes` in `head`, which the hidden check shows.
                    stack.extend(tree.children(id).iter().rev().map(|&c| Step::Enter(c)));
                    continue;
                }
                if e.ns == Ns::Svg || e.ns == Ns::MathMl || (e.ns == Ns::Html && not_read(&e.local))
                {
                    // Pictures and formulas (B7c) and form controls (C2a) are read by later
                    // parts of the walk; until then they are counted, never silent. Each of
                    // these tasks removes its part of this skip and of the count.
                    w.not_read = w.not_read.saturating_add(1);
                    continue;
                }
                if e.ns == Ns::Html && e.local == "iframe" {
                    // Its content is raw markup a browser never shows (the frame is listed by
                    // B8a).
                    continue;
                }
                let local = if e.ns == Ns::Html {
                    e.local.as_str()
                } else {
                    ""
                };
                if let Some(close) = w.enter(id, local) {
                    stack.push(Step::Exit(close));
                }
                stack.extend(tree.children(id).iter().rev().map(|&c| Step::Enter(c)));
            }
            NodeKind::Document | NodeKind::Doctype { .. } | NodeKind::ProcessingInstruction => {}
        }
    }
    while w.frames.len() > 1 {
        w.close_frame();
    }
    w.flush();
    let root = w.frames.pop().map(|f| f.blocks).unwrap_or_default();
    Walked {
        blocks: root,
        facts: WalkFacts {
            hidden_first: hidden.first_hidden_text(),
            hidden: hidden.count(),
            raw_markup: w.raw_markup,
            not_read: w.not_read,
            stopped,
        },
    }
}

fn id_attr(tree: &Tree, id: NodeId) -> Option<String> {
    tree.attr(id, "id")
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}

/// The name after `language-` in a class attribute.
fn language(class: Option<&str>) -> Option<String> {
    class?
        .split_ascii_whitespace()
        .find_map(|w| w.strip_prefix("language-"))
        .filter(|n| !n.is_empty())
        .map(str::to_owned)
}

/// Appends an inline, joining it to the last one when both are text with the same marks.
fn append(items: &mut Vec<HInline>, inl: HInline) {
    if let (
        Some(HInline::Text {
            text,
            em,
            strong,
            strike,
            code,
        }),
        HInline::Text {
            text: more,
            em: e2,
            strong: s2,
            strike: k2,
            code: c2,
        },
    ) = (items.last_mut(), &inl)
        && (*em, *strong, *strike, *code) == (*e2, *s2, *k2, *c2)
    {
        text.push_str(more);
        return;
    }
    items.push(inl);
}

fn plain(text: &str) -> HInline {
    HInline::Text {
        text: text.to_owned(),
        em: false,
        strong: false,
        strike: false,
        code: false,
    }
}

/// Drops line breaks at both ends.
fn trimmed(mut items: Vec<HInline>) -> Vec<HInline> {
    while matches!(items.last(), Some(HInline::Break)) {
        items.pop();
    }
    let lead = items
        .iter()
        .take_while(|i| matches!(i, HInline::Break))
        .count();
    items.drain(..lead);
    items
}

impl Walker<'_> {
    fn top(&mut self) -> &mut Frame {
        let last = self.frames.len() - 1;
        &mut self.frames[last]
    }

    fn mode(&self) -> Mode {
        self.frames.last().map_or(Mode::Flow, Frame::mode)
    }

    /// Ends the open paragraph of the top container (flow containers only).
    fn flush(&mut self) {
        let depth = self.frames.len();
        let first = matches!(self.address.last(), Some(&(d, false)) if d == depth);
        let f = self.top();
        if f.mode() != Mode::Flow {
            return;
        }
        f.inl.space = false;
        let inlines = trimmed(std::mem::take(&mut f.inl.items));
        if inlines.is_empty() {
            return;
        }
        let id = f.inl.id.take();
        let role = first.then_some("address");
        f.emit(HBlock::Paragraph { inlines, role, id });
        if first && let Some(a) = self.address.last_mut() {
            a.1 = true;
        }
    }

    /// A line-breaking element inside an inline-only container: a space where it stood.
    fn separate(&mut self) {
        let inl = &mut self.top().inl;
        if !inl.items.is_empty() && !matches!(inl.items.last(), Some(HInline::Break)) {
            inl.space = true;
        }
    }

    fn code_break(&mut self) {
        if let Kind::Code { brk, .. } = &mut self.top().kind {
            *brk = true;
        }
    }

    fn line_break(&mut self) {
        let f = self.top();
        if let Kind::Code { text, brk, .. } = &mut f.kind {
            text.push('\n');
            *brk = false;
        } else {
            f.inl.items.push(HInline::Break);
            f.inl.space = false;
        }
    }

    fn push_frame(&mut self, node: NodeId, kind: Kind) -> Option<Close> {
        self.flush();
        self.frames.push(Frame {
            node: Some(node),
            kind,
            blocks: Vec::new(),
            inl: Inl::default(),
        });
        Some(Close::Frame)
    }

    /// Opens what the element starts; returns what its end does.
    fn enter(&mut self, id: NodeId, local: &str) -> Option<Close> {
        let tree = self.tree;
        match self.mode() {
            Mode::Code => match local {
                "br" => {
                    self.line_break();
                    None
                }
                l if is_block(l) => {
                    self.code_break();
                    Some(Close::CodeBreak)
                }
                _ => None,
            },
            Mode::Inline => match local {
                "br" => {
                    self.line_break();
                    None
                }
                l if is_block(l) => {
                    self.separate();
                    Some(Close::Separate)
                }
                _ => None,
            },
            Mode::Flow => {
                let parent = tree.parent(id);
                let top = self.frames.last().map(|f| (&f.kind, f.node));
                match local {
                    "br" => {
                        self.line_break();
                        None
                    }
                    "hr" => {
                        self.flush();
                        self.top().emit(HBlock::Rule);
                        None
                    }
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        let level = local.as_bytes()[1] - b'0';
                        self.push_frame(
                            id,
                            Kind::Heading {
                                level,
                                id: id_attr(tree, id),
                            },
                        )
                    }
                    "p" => {
                        self.flush();
                        self.top().inl.id = id_attr(tree, id);
                        Some(Close::Para)
                    }
                    "pre" | "xmp" | "listing" | "plaintext" => {
                        // The language: a `language-` class on a `code` child, else on `pre`.
                        let from_code = tree.children(id).iter().find_map(|&c| {
                            let e = tree.element(c)?;
                            (e.ns == Ns::Html && e.local == "code")
                                .then(|| language(tree.attr(c, "class")))
                                .flatten()
                        });
                        let lang = from_code.or_else(|| language(tree.attr(id, "class")));
                        self.push_frame(
                            id,
                            Kind::Code {
                                lang,
                                id: id_attr(tree, id),
                                text: String::new(),
                                brk: false,
                            },
                        )
                    }
                    "ul" | "ol" | "menu" | "dir" => {
                        let ordered = local == "ol";
                        self.push_frame(
                            id,
                            Kind::List {
                                ordered,
                                start: ordered
                                    .then(|| tree.attr(id, "start").and_then(parse_int))
                                    .flatten(),
                                reversed: ordered && tree.attr(id, "reversed").is_some(),
                                id: id_attr(tree, id),
                                items: Vec::new(),
                                values: Vec::new(),
                                before: Vec::new(),
                            },
                        )
                    }
                    "li" if matches!(top, Some((Kind::List { .. }, _))) => {
                        let value = tree.attr(id, "value").and_then(parse_int);
                        self.push_frame(id, Kind::Item { value })
                    }
                    "dl" => self.push_frame(
                        id,
                        Kind::Dl {
                            id: id_attr(tree, id),
                            groups: Vec::new(),
                        },
                    ),
                    "dt" if matches!(top, Some((Kind::Dl { .. }, _))) => {
                        self.push_frame(id, Kind::Dt)
                    }
                    "dd" if matches!(top, Some((Kind::Dl { .. }, _))) => {
                        self.push_frame(id, Kind::Dd)
                    }
                    "blockquote" => self.push_frame(
                        id,
                        Kind::Quote {
                            cite: tree.attr(id, "cite").map(str::to_owned),
                            id: id_attr(tree, id),
                        },
                    ),
                    "aside" => self.push_frame(
                        id,
                        Kind::Aside {
                            id: id_attr(tree, id),
                        },
                    ),
                    "figure" => self.push_frame(
                        id,
                        Kind::Figure {
                            id: id_attr(tree, id),
                            caption: None,
                        },
                    ),
                    "figcaption" if matches!(top, Some((Kind::Figure { caption: None, .. }, n)) if n == parent) => {
                        self.push_frame(id, Kind::Caption)
                    }
                    "details" => self.push_frame(
                        id,
                        Kind::Details {
                            id: id_attr(tree, id),
                            open: tree.attr(id, "open").is_some(),
                            summary: None,
                        },
                    ),
                    "summary" if matches!(top, Some((Kind::Details { summary: None, .. }, n)) if n == parent) => {
                        self.push_frame(id, Kind::Summary)
                    }
                    "address" => {
                        self.flush();
                        self.address.push((self.frames.len(), false));
                        Some(Close::Address)
                    }
                    l if is_block(l) => {
                        self.flush();
                        Some(Close::Flush)
                    }
                    _ => None,
                }
            }
        }
    }

    fn close(&mut self, close: Close) {
        match close {
            Close::Frame => self.close_frame(),
            Close::Flush => self.flush(),
            Close::Para => {
                self.flush();
                self.top().inl.id = None;
            }
            Close::Address => {
                self.flush();
                self.address.pop();
            }
            Close::Separate => self.separate(),
            Close::CodeBreak => self.code_break(),
        }
    }

    /// Ends the top container and hands its block to the one below.
    fn close_frame(&mut self) {
        self.flush();
        let Some(f) = self.frames.pop() else {
            return;
        };
        let inlines = trimmed(f.inl.items);
        let blocks = f.blocks;
        let parent = self.top();
        match f.kind {
            Kind::Root => {}
            Kind::Heading { level, id } => {
                if !inlines.is_empty() {
                    parent.emit(HBlock::Heading { level, inlines, id });
                }
            }
            Kind::Caption => {
                if let Kind::Figure { caption, .. } = &mut parent.kind {
                    *caption = Some(inlines);
                }
            }
            Kind::Summary => {
                if let Kind::Details { summary, .. } = &mut parent.kind {
                    *summary = Some(inlines);
                }
            }
            Kind::Dt => {
                if let Kind::Dl { groups, .. } = &mut parent.kind
                    && !inlines.is_empty()
                {
                    match groups.last_mut() {
                        Some(g) if g.defs.is_empty() => g.terms.push(inlines),
                        _ => groups.push(Group {
                            terms: vec![inlines],
                            defs: Vec::new(),
                        }),
                    }
                }
            }
            Kind::Dd => {
                if let Kind::Dl { groups, .. } = &mut parent.kind
                    && !blocks.is_empty()
                {
                    match groups.last_mut() {
                        Some(g) => g.defs.push(blocks),
                        None => groups.push(Group {
                            terms: Vec::new(),
                            defs: vec![blocks],
                        }),
                    }
                }
            }
            Kind::Item { value } => {
                // An empty item is kept: it still takes its number.
                if let Kind::List { items, values, .. } = &mut parent.kind {
                    items.push(blocks);
                    values.push(value);
                }
            }
            Kind::List {
                ordered,
                start,
                reversed,
                id,
                items,
                values,
                before,
            } => {
                for b in before {
                    parent.emit(b);
                }
                if !items.is_empty() {
                    let numbers = if ordered {
                        item_numbers(start, reversed, &values)
                    } else {
                        None
                    };
                    parent.emit(HBlock::List {
                        ordered,
                        start: start.and_then(|s| u32::try_from(s).ok()),
                        numbers,
                        items,
                        id,
                    });
                }
            }
            Kind::Dl { id, groups } => {
                let items: Vec<Vec<HBlock>> = groups.into_iter().filter_map(dl_item).collect();
                if !items.is_empty() {
                    parent.emit(HBlock::List {
                        ordered: false,
                        start: None,
                        numbers: None,
                        items,
                        id,
                    });
                }
            }
            Kind::Quote { cite, id } => {
                if !blocks.is_empty() {
                    parent.emit(HBlock::Quote { blocks, cite, id });
                }
            }
            Kind::Aside { id } => {
                if !blocks.is_empty() {
                    parent.emit(HBlock::Aside { blocks, id });
                }
            }
            Kind::Figure { id, caption } => {
                let caption = caption.unwrap_or_default();
                if !blocks.is_empty() || !caption.is_empty() {
                    parent.emit(HBlock::Figure {
                        blocks,
                        caption,
                        id,
                    });
                }
            }
            Kind::Details { id, open, summary } => {
                let summary = summary.unwrap_or_default();
                if !blocks.is_empty() || !summary.is_empty() {
                    parent.emit(HBlock::Details {
                        summary,
                        open,
                        blocks,
                        id,
                    });
                }
            }
            Kind::Code { lang, id, text, .. } => {
                // A `pre` with no shown text (also one the depth cap lifted without its
                // content) gives no block.
                if !text.trim().is_empty() {
                    parent.emit(HBlock::Code { lang, text, id });
                }
            }
        }
    }

    /// A shown text node.
    fn text(&mut self, id: NodeId, t: &str) {
        let tree = self.tree;
        // `noframes` (and `noembed`) content is raw text: shown only when it holds no markup.
        if let Some(e) = tree.parent(id).and_then(|p| tree.element(p))
            && e.ns == Ns::Html
            && matches!(e.local.as_str(), "noframes" | "noembed")
            && t.contains(['<', '&'])
        {
            self.raw_markup = self.raw_markup.saturating_add(1);
            return;
        }
        // Below the depth cap: the line break the cap added is replaced by the walk's own
        // decision. A line breaks before this run when one of the line-breaking elements that
        // ended since the last shown run is shown; when all of them are hidden, a browser
        // shows no break there.
        let mut t = t;
        if tree.cap_newline(id) {
            t = t.strip_prefix('\n').unwrap_or(t);
        }
        let marker = self
            .pending
            .take()
            .is_some_and(|(_, by)| by.iter().any(|&e| !self.hidden.is_hidden(e)));
        match self.mode() {
            Mode::Code => {
                if let Kind::Code { text, brk, .. } = &mut self.top().kind {
                    // One line break, not leading the block and never doubled.
                    *brk |= marker;
                    let s = t;
                    if s.is_empty() {
                        return;
                    }
                    if *brk && !text.is_empty() && !text.ends_with('\n') && !s.starts_with('\n') {
                        text.push('\n');
                    }
                    *brk = false;
                    text.push_str(s);
                }
            }
            Mode::Inline => {
                if marker {
                    self.separate();
                }
                self.fold(t);
            }
            Mode::Flow => {
                if marker {
                    self.flush();
                }
                self.fold(t);
            }
        }
    }

    /// Collects the line-breaking elements the depth cap recorded before `id`, across the
    /// runs the walk leaves out, until the next shown run of the same flat parent.
    fn collect_breaks(&mut self, id: NodeId) {
        let parent = self.tree.parent(id);
        if self.pending.as_ref().is_some_and(|(p, _)| *p != parent) {
            self.pending = None;
        }
        if let Some(by) = self.tree.cap_break(id) {
            self.pending
                .get_or_insert_with(|| (parent, Vec::new()))
                .1
                .extend_from_slice(by);
        }
    }

    /// Adds text with its white space folded as HTML renders it: runs of white space become
    /// one space, none at the start of a paragraph or after a line break.
    fn fold(&mut self, t: &str) {
        let inl = &mut self.top().inl;
        let mut run = String::new();
        for c in t.chars() {
            if matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c') {
                let started = !run.is_empty()
                    || (!inl.items.is_empty() && !matches!(inl.items.last(), Some(HInline::Break)));
                if started {
                    inl.space = true;
                }
            } else {
                if inl.space {
                    run.push(' ');
                    inl.space = false;
                }
                run.push(c);
            }
        }
        if !run.is_empty() {
            append(&mut inl.items, plain(&run));
        }
    }
}

/// One item of a `dl`: "term: definition", the later definitions as further blocks.
fn dl_item(g: Group) -> Option<Vec<HBlock>> {
    let mut term: Vec<HInline> = Vec::new();
    for (i, t) in g.terms.into_iter().enumerate() {
        if i > 0 {
            append(&mut term, plain(", "));
        }
        for inl in t {
            append(&mut term, inl);
        }
    }
    let mut blocks: Vec<HBlock> = g.defs.into_iter().flatten().collect();
    if term.is_empty() {
        return (!blocks.is_empty()).then_some(blocks);
    }
    match blocks.first_mut() {
        Some(HBlock::Paragraph { inlines, .. }) => {
            append(&mut term, plain(": "));
            for inl in std::mem::take(inlines) {
                append(&mut term, inl);
            }
            *inlines = term;
        }
        Some(_) => {
            append(&mut term, plain(":"));
            blocks.insert(
                0,
                HBlock::Paragraph {
                    inlines: term,
                    role: None,
                    id: None,
                },
            );
        }
        None => blocks.push(HBlock::Paragraph {
            inlines: term,
            role: None,
            id: None,
        }),
    }
    Some(blocks)
}
