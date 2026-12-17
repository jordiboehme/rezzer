// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Inline content of the neutral walk.
//!
//! White space folds as HTML renders it: a run of white space is one space, none at the start
//! of a paragraph or after a line break, and a space between two runs with different marks
//! takes only the marks both sides share (so `<b>a</b> b` keeps the space outside the strong
//! run and `x <a>y</a>` keeps it outside the link).
//!
//! Marks: `em`, `i`, `var`, `cite`, `dfn` are emphasis; `strong`, `b`, `mark` strong; `s`,
//! `strike`, `del` strike; `code`, `kbd`, `samp` inline code. Every other inline element (old
//! presentational ones such as `font`, `big`, `small`, `tt`, `blink` included) gives its
//! content; `wbr` gives nothing.
//!
//! Elements that act on their content keep a range of the paragraph from where they start:
//! `a href` (a link), `sub` and `sup`, `rt` (the reading of a ruby), `abbr title`, `time
//! datetime` and `data value`, `meter` and `progress`. A block boundary inside such an element
//! (a `div` inside a link) ends the paragraph: a link is closed there and opened again after
//! it, so each part keeps its target. A container opened inside a link (a heading inside a
//! card link) gets its own part of the link. A link opened inside a link (only XHTML can nest
//! them) ends the outer one where it starts, and the outer one goes on after it.
//!
//! An `abbr`, `time`, `data`, `meter` or `progress` split by a block decides once on all of its
//! text: the full form at its first part with text, the value after its last part with text.
//!
//! Inside `pre` the text is kept exactly, except what changes its meaning: `sub` and `sup` by
//! the same rule as in flow (so `10<sup>6</sup>` never reads 106), a ruby reading in
//! parentheses, and the quotation marks of `q`.
//!
//! Ids never cross a block: an id with no content after it goes into the empty id slot of the
//! block that starts right after it (not a heading's), else into a paragraph of its own.
//!
//! Below the depth cap the tree is flat, so an inline element there has no children: the walk
//! finds where it ends from the parent each lifted node had in the page (`Tree::lifted`), and
//! keeps it open across its flat siblings until a node outside it comes.

use std::collections::BTreeSet;

use super::Walker;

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
    /// `href` is the attribute as written, not resolved; `title` is the `title` attribute;
    /// `rel` holds the words of the `rel` attribute, lowercased, each once, in order (at most
    /// [`MAX_REL_WORDS`]).
    Link {
        href: String,
        title: Option<String>,
        rel: Vec<String>,
        inlines: Vec<HInline>,
        /// The page marks the link as a note reference or a back link (see the `notes`
        /// module); `None` for every other link.
        note: Option<super::NoteMark>,
    },
    /// A picture where it stands (boxed: it holds many facts, text runs are the common item).
    Picture(Box<super::HPicture>),
    /// An element id (or an `a name`) starts here.
    Id(String),
    /// A formula in the line (see [`super::HBlock::Math`] for the fields). `display` is true
    /// for a display formula in a place that holds only a line (a heading, a caption, a cell).
    Math {
        latex: Option<String>,
        text: String,
        display: bool,
        fallback: Option<String>,
    },
    /// A form control where it stands: its facts are in [`crate::Forms::controls`] at this
    /// index. It shows no text here: option lists and values are not written into the text
    /// (spec 10.3), a button's own text follows it.
    Control(super::ControlRef),
}

/// The marks of a run of text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Marks {
    em: bool,
    strong: bool,
    strike: bool,
    code: bool,
}

impl Marks {
    /// The marks both have.
    fn and(self, o: Marks) -> Marks {
        Marks {
            em: self.em && o.em,
            strong: self.strong && o.strong,
            strike: self.strike && o.strike,
            code: self.code && o.code,
        }
    }

    fn of(item: &HInline) -> Option<Marks> {
        match item {
            HInline::Text {
                em,
                strong,
                strike,
                code,
                ..
            } => Some(Marks {
                em: *em,
                strong: *strong,
                strike: *strike,
                code: *code,
            }),
            _ => None,
        }
    }

    fn text(self, text: String) -> HInline {
        HInline::Text {
            text,
            em: self.em,
            strong: self.strong,
            strike: self.strike,
            code: self.code,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Mark {
    Em,
    Strong,
    Strike,
    Code,
}

/// How many elements of each mark are open: the marks of new text, in one step each.
#[derive(Debug, Default)]
pub(super) struct MarkCount([u32; 4]);

impl MarkCount {
    pub(super) fn marks(&self) -> Marks {
        Marks {
            em: self.0[0] > 0,
            strong: self.0[1] > 0,
            strike: self.0[2] > 0,
            code: self.0[3] > 0,
        }
    }

    fn change(&mut self, m: Mark, open: bool) {
        let n = &mut self.0[m as usize];
        *n = if open {
            n.saturating_add(1)
        } else {
            n.saturating_sub(1)
        };
    }
}

/// The most `rel` words kept per link. Reason: real links carry up to five (`nofollow noopener
/// noreferrer ugc`); 16 is three times that and bounds what a hostile page copies per link.
pub const MAX_REL_WORDS: usize = 16;

/// The longest `rel` word kept; a longer one is dropped. Reason: link types are short
/// registered words (the longest in use, `privacy-policy` or `shortlink`, are under 20 bytes);
/// 64 is three times that. Without a cap, a hostile page copies an attribute-sized word into
/// every link's list entry.
pub const MAX_REL_WORD_BYTES: usize = 64;

/// The words of a `rel` attribute: lowercased, each once, in order, at most [`MAX_REL_WORDS`].
fn rel_words(rel: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in rel.unwrap_or("").split_ascii_whitespace() {
        if out.len() == MAX_REL_WORDS {
            break;
        }
        if w.len() > MAX_REL_WORD_BYTES {
            continue;
        }
        let w = w.to_ascii_lowercase();
        if !out.contains(&w) {
            out.push(w);
        }
    }
    out
}

/// What an open inline element does with its content.
#[derive(Debug)]
pub(super) enum OpenKind {
    Mark(Mark),
    Link {
        href: String,
        title: Option<String>,
        rel: Vec<String>,
        /// Its accessible name (the text of its `aria-labelledby` targets, else `aria-label`,
        /// else `title`): the text it shows when nothing in it shows anything; without one it
        /// shows its address.
        name: Option<String>,
        /// The name is the link's own (`aria-labelledby` or `aria-label`), not its `title`: it
        /// wins over the alt text of an inline SVG in it, which is written outside the line.
        own: bool,
        note: Option<super::NoteMark>,
    },
    Sub,
    Sup,
    /// The reading of a ruby: in parentheses after its base.
    Rt,
    Abbr {
        title: String,
    },
    /// `time datetime` and `data value`. `in_cell`: a `data` inside a table cell, whose
    /// value is the cell's sort key in a data table and text in a layout table: it is
    /// written marked, and its table decides (the `layout` module).
    Value {
        value: String,
        in_cell: bool,
    },
    /// `meter` and `progress`: "value of max" when they hold no text.
    Meter {
        fallback: Option<String>,
    },
    /// `q`: quotation marks around it.
    Quote,
    /// `button`: a box in the line, so the words on both sides stay apart (see
    /// [`Inl::edge`]); its text is read in place.
    Box,
    /// `rp` in a ruby: not shown.
    Skip,
    /// `sub` or `sup` inside `pre`: the code text from byte `start` is raised or lowered by
    /// the same rule as in flow.
    CodeShift {
        start: usize,
        sup: bool,
    },
    /// `rt` (or `rtc` text) inside `pre`: the reading from byte `start` in parentheses.
    CodeParen {
        start: usize,
    },
    /// `q` inside `pre`.
    CodeQuote,
}

impl OpenKind {
    /// Keeps a range of the paragraph (see [`Inl::starts`]).
    fn ranged(&self) -> bool {
        matches!(
            self,
            OpenKind::Link { .. }
                | OpenKind::Sub
                | OpenKind::Sup
                | OpenKind::Rt
                | OpenKind::Abbr { .. }
                | OpenKind::Value { .. }
                | OpenKind::Meter { .. }
        )
    }

    /// Keeps a part of the code text of `pre`.
    fn code_ranged(&self) -> bool {
        matches!(
            self,
            OpenKind::CodeShift { .. } | OpenKind::CodeParen { .. }
        )
    }

    /// Changes its content where the paragraph ends, not only at its own end: a container
    /// opened inside it gets a range of its own.
    fn wraps(&self) -> bool {
        matches!(
            self,
            OpenKind::Link { .. } | OpenKind::Sub | OpenKind::Sup | OpenKind::Rt
        )
    }
}

/// An open inline element.
#[derive(Debug)]
pub(super) struct Open {
    pub(super) kind: OpenKind,
    /// Below the depth cap: its depth below the flat parent; it ends at the first later node
    /// that is not deeper. `None` above the cap, where its end is a step of the walk.
    pub(super) vdepth: Option<u32>,
    /// A link ended where a link inside it started; it goes on after that one.
    suspended: bool,
    /// For `time`, `data`, `meter` and `progress` split by a block: the text of the parts
    /// before the current one, so the value is decided once on all of it.
    parts: String,
    /// For an `abbr`: its full form was decided at an earlier part with text.
    decided: bool,
    /// For a link: an earlier part (before a block split it) showed something.
    showed: bool,
    /// For a link: white space before it was waiting when it opened.
    space_at_open: bool,
    /// For `time` and `data`: where the last part with text ended, a paragraph emitted by
    /// that container (its index and its emit count then).
    tail: Option<(usize, u32)>,
}

impl Open {
    fn new(kind: OpenKind, vdepth: Option<u32>) -> Open {
        Open {
            kind,
            vdepth,
            suspended: false,
            parts: String::new(),
            decided: false,
            showed: false,
            space_at_open: false,
            tail: None,
        }
    }
}

/// The paragraph being collected.
#[derive(Default)]
pub(super) struct Inl {
    pub(super) items: Vec<HInline>,
    /// White space was seen after the last content, with the marks it had.
    pub(super) space: bool,
    pub(super) space_marks: Marks,
    /// Content was added since the start or the last line break.
    pub(super) started: bool,
    /// A box in the line (a button, a gauge) ended here, with the marks in force: the next
    /// text starts apart from it when it starts with a letter or digit (see
    /// [`Inl::edge_after`]).
    pub(super) edge: Option<Marks>,
    /// The last character of the page's own text in the line is a letter or digit. Values
    /// the walk adds (a `data` value, a gauge's fallback) do not count: when they are written
    /// depends on the container, and a box must read the same in a cell and outside it.
    pub(super) word_end: bool,
    /// The id of the `p` it belongs to.
    pub(super) id: Option<String>,
    /// The open ranged elements with a part here: their index in the walker's open stack and
    /// the first item of their part. The first items never go down along the list; text is
    /// never joined across the last one.
    pub(super) starts: Vec<(usize, usize)>,
}

/// Whether an item of a link's content shows text in the link: not an id, not a table value
/// mark, and not a picture without alt text (its `alt`, `aria-label` or SVG `title`). The
/// drawn text of an SVG does not count: the picture is written outside the line, so the link
/// would show nothing of it.
fn shows_text(i: &HInline) -> bool {
    match i {
        // A line break shows no text, nor does a control (its value is not in the line).
        HInline::Id(_) | HInline::Break | HInline::Control(_) => false,
        HInline::Picture(p) => {
            let some = |t: &Option<String>| t.as_deref().is_some_and(|t| !t.trim().is_empty());
            some(&p.alt) || p.svg.as_ref().is_some_and(|s| some(&s.title))
        }
        i => !super::layout::is_mark(i),
    }
}

/// An inline SVG picture: its alt text is written with the picture, outside the line.
fn is_svg(i: &HInline) -> bool {
    matches!(i, HInline::Picture(p) if p.svg.is_some())
}

pub(super) fn ws(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c')
}

/// White space folded and trimmed.
pub(super) fn collapse(s: &str) -> String {
    s.split(ws)
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether two texts say the same, for a comparison only (a sort key or a value against the
/// shown text, an `abbr` against its full form): every Unicode white space run, the no-break
/// space included, counts as one space, and the ends are trimmed. A no-break space changes
/// where a line may break, not what the text says; a page puts one after a flag or between a
/// number and its unit. The written text keeps it: [`collapse`] folds only HTML white space.
pub(super) fn same_text(a: &str, b: &str) -> bool {
    a.split(char::is_whitespace)
        .filter(|w| !w.is_empty())
        .eq(b.split(char::is_whitespace).filter(|w| !w.is_empty()))
}

impl Inl {
    /// Whether the last item that is not an id or a control's place is text ending in a
    /// space.
    fn ends_in_space(&self) -> bool {
        self.items
            .iter()
            .rev()
            .find(|i| !matches!(i, HInline::Id(_) | HInline::Control(_)))
            .is_some_and(|i| matches!(i, HInline::Text { text, .. } if text.ends_with(' ')))
    }

    fn seal(&self) -> usize {
        self.starts.last().map_or(0, |s| s.1)
    }

    /// Adds text with these marks, joining it to the last item when that has the same marks
    /// and is not before the last open range.
    pub(super) fn push_text(&mut self, s: &str, m: Marks) {
        if s.is_empty() {
            return;
        }
        self.edge = None;
        let seal = self.seal();
        let n = self.items.len();
        if n > seal
            && Marks::of(&self.items[n - 1]) == Some(m)
            && let Some(HInline::Text { text, .. }) = self.items.last_mut()
        {
            text.push_str(s);
        } else {
            self.items.push(m.text(s.to_owned()));
        }
        self.started = true;
    }

    /// Adds an item (text joins as in [`Inl::push_text`]).
    pub(super) fn push(&mut self, item: HInline) {
        match item {
            HInline::Text { ref text, .. } => {
                if let Some(m) = Marks::of(&item) {
                    self.push_text(text, m);
                }
            }
            HInline::Break => {
                self.items.push(HInline::Break);
                self.started = false;
                self.space = false;
                self.edge = None;
                self.word_end = false;
            }
            // A control's place shows nothing, as an id: white space after it at the start of
            // a line is not written.
            HInline::Id(_) | HInline::Control(_) => self.items.push(item),
            HInline::Link { .. } | HInline::Picture(_) | HInline::Math { .. } => {
                self.items.push(item);
                self.started = true;
            }
        }
    }

    /// Adds text with its white space folded as HTML renders it.
    pub(super) fn fold(&mut self, t: &str, m: Marks) {
        let mut run = String::new();
        let mut gap = false;
        for c in t.chars() {
            if ws(c) {
                if !run.is_empty() {
                    gap = true;
                } else if self.started {
                    self.space_marks = if self.space {
                        self.space_marks.and(m)
                    } else {
                        m
                    };
                    self.space = true;
                }
            } else {
                self.word_end = c.is_alphanumeric();
                if run.is_empty()
                    && let Some(em) = self.edge.take()
                    && !self.space
                    && c.is_alphanumeric()
                {
                    self.space = true;
                    self.space_marks = em;
                }
                if gap {
                    run.push(' ');
                    gap = false;
                } else if run.is_empty() && self.space {
                    self.resolve_space(m);
                }
                run.push(c);
            }
        }
        self.push_text(&run, m);
        if gap {
            self.space = true;
            self.space_marks = m;
        }
    }

    /// Adds text that is not from the page (a quotation mark, a value), after the pending
    /// white space.
    pub(super) fn literal(&mut self, s: &str, m: Marks) {
        if self.space {
            self.resolve_space(m);
        }
        self.push_text(s, m);
    }

    /// Adds an item that is not from the page, after the pending white space (`m`: the marks
    /// of its text).
    pub(super) fn literal_item(&mut self, item: HInline, m: Marks) {
        if self.space {
            self.resolve_space(m);
        }
        self.push(item);
    }

    /// Writes the pending space before content with marks `m`: into the last text when the
    /// marks fit, else as its own text before every range that has no content yet.
    fn resolve_space(&mut self, m: Marks) {
        self.space = false;
        let mut want = self.space_marks.and(m);
        // The last item that is not an id or a control's place (they mark a place, they hold
        // no text).
        let last = self
            .items
            .iter()
            .rposition(|i| !matches!(i, HInline::Id(_) | HInline::Control(_)));
        if let Some(l) = last
            && let Some(lm) = Marks::of(&self.items[l])
        {
            want = want.and(lm);
            if lm == want
                && let HInline::Text { text, .. } = &mut self.items[l]
            {
                text.push(' ');
                return;
            }
        }
        // After a marked `data` value (the `layout` module): the space goes right after it,
        // where the value's text ends in flow, and stays when a data table drops the value.
        if let Some(l) = last
            && super::layout::is_mark(&self.items[l])
            && let HInline::Link { inlines, .. } = &self.items[l]
            && let Some(lm) = inlines.last().and_then(Marks::of)
            && lm == want.and(lm)
        {
            let lm = want.and(lm);
            crate::work::add(self.starts.len() as u64);
            for s in &mut self.starts {
                if s.1 > l {
                    s.1 += 1;
                }
            }
            self.items.insert(l + 1, lm.text(" ".to_owned()));
            return;
        }
        let n = self.items.len();
        for s in &mut self.starts {
            if s.1 == n {
                s.1 += 1;
            }
        }
        self.items.push(want.text(" ".to_owned()));
    }

    /// A line-breaking element inside an inline-only container: a space where it stood.
    pub(super) fn separate(&mut self) {
        if self.started {
            self.space = true;
            self.space_marks = Marks::default();
        }
    }

    /// The start of a box in the line (a button, a gauge): a browser draws it with a border
    /// and padding, so a word right before it stays apart from what it shows. A space waits
    /// when the page's text before it ends with a letter or digit and no white space waits
    /// already; after punctuation, as in `(<meter>`, none. `m` are the marks in force, so the
    /// space keeps the marks of the text around it.
    pub(super) fn edge_before(&mut self, m: Marks) {
        if self.started && !self.space && self.word_end {
            self.space = true;
            self.space_marks = m;
        }
    }

    /// The end of a box in the line: the next text starts apart from it when it starts with a
    /// letter or digit and no white space comes first (`Go</button>back` reads `Go back`,
    /// `Go</button>.` reads `Go.`).
    pub(super) fn edge_after(&mut self, m: Marks) {
        if self.started && !self.space {
            self.edge = Some(m);
        }
    }

    /// Takes the paragraph; every open range starts again at its beginning.
    pub(super) fn take(&mut self) -> Vec<HInline> {
        self.space = false;
        self.edge = None;
        self.word_end = false;
        self.started = false;
        for s in &mut self.starts {
            s.1 = 0;
        }
        std::mem::take(&mut self.items)
    }
}

/// The text of inline content (links included).
pub(super) fn text_of(items: &[HInline]) -> String {
    let mut out = String::new();
    for i in items {
        match i {
            HInline::Text { text, .. } => out.push_str(text),
            HInline::Link { inlines, .. } => {
                for j in inlines {
                    if let HInline::Text { text, .. } = j {
                        out.push_str(text);
                    }
                }
            }
            HInline::Break => out.push(' '),
            HInline::Math { latex, text, .. } => out.push_str(latex.as_deref().unwrap_or(text)),
            HInline::Id(_) | HInline::Picture(_) | HInline::Control(_) => {}
        }
    }
    out
}

/// Characters with a superscript form in Unicode's superscripts (digits, `+ - = ( )`, `i`,
/// `n`). The phonetic modifier letters are not used: they are letters of their own, not raised
/// forms, and fonts draw them unlike the others.
fn sup_char(c: char) -> Option<char> {
    Some(match c {
        '0' => '\u{2070}',
        '1' => '\u{b9}',
        '2' => '\u{b2}',
        '3' => '\u{b3}',
        '4'..='9' => char::from_u32(0x2074 + (c as u32 - '4' as u32))?,
        '+' => '\u{207a}',
        '-' | '\u{2212}' => '\u{207b}',
        '=' => '\u{207c}',
        '(' => '\u{207d}',
        ')' => '\u{207e}',
        'i' => '\u{2071}',
        'n' => '\u{207f}',
        _ => return None,
    })
}

/// Characters with a subscript form in Unicode's subscripts (digits, `+ - = ( )` and the
/// letters a, e, o, x, schwa, h, k, l, m, n, p, s, t).
fn sub_char(c: char) -> Option<char> {
    Some(match c {
        '0'..='9' => char::from_u32(0x2080 + (c as u32 - '0' as u32))?,
        '+' => '\u{208a}',
        '-' | '\u{2212}' => '\u{208b}',
        '=' => '\u{208c}',
        '(' => '\u{208d}',
        ')' => '\u{208e}',
        'a' => '\u{2090}',
        'e' => '\u{2091}',
        'o' => '\u{2092}',
        'x' => '\u{2093}',
        '\u{259}' => '\u{2094}',
        'h' => '\u{2095}',
        'k' => '\u{2096}',
        'l' => '\u{2097}',
        'm' => '\u{2098}',
        'n' => '\u{2099}',
        'p' => '\u{209a}',
        's' => '\u{209b}',
        't' => '\u{209c}',
        _ => return None,
    })
}

/// The content in raised or lowered characters, when every character has one; else `None`
/// (a partial mapping is never used).
fn shifted(content: &[HInline], map: fn(char) -> Option<char>) -> Option<Vec<HInline>> {
    let mut out = Vec::with_capacity(content.len());
    for i in content {
        match i {
            HInline::Text { text, .. } => {
                let m = Marks::of(i)?;
                let t: Option<String> = text.chars().map(map).collect();
                out.push(m.text(t?));
            }
            HInline::Id(_) => out.push(i.clone()),
            // A marked `data` value in a table cell is not raised: a data table drops it,
            // and the visible text decides the form as without it.
            HInline::Link { .. } if super::layout::is_mark(i) => out.push(i.clone()),
            HInline::Break
            | HInline::Link { .. }
            | HInline::Picture(_)
            | HInline::Math { .. }
            | HInline::Control(_) => {
                return None;
            }
        }
    }
    Some(out)
}

/// True when a number is a valid floating-point number by the HTML rules (an optional `-`,
/// digits with an optional fraction, an optional exponent).
fn html_float(s: &str) -> bool {
    let b = s.strip_prefix('-').unwrap_or(s).as_bytes();
    let mut i = 0;
    let digits = |i: &mut usize| {
        let from = *i;
        while *i < b.len() && b[*i].is_ascii_digit() {
            *i += 1;
        }
        *i - from
    };
    let int = digits(&mut i);
    let mut frac = 0;
    if i < b.len() && b[i] == b'.' {
        i += 1;
        frac = digits(&mut i);
        if frac == 0 {
            return false;
        }
    }
    if int == 0 && frac == 0 {
        return false;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        if digits(&mut i) == 0 {
            return false;
        }
    }
    i == b.len()
}

/// "value of max" for a `meter` or `progress` without text: the attributes as written when
/// they are numbers (not clamped, `min` not read), else the defaults of the HTML standard
/// (`max` 1; `meter` value 0). A `progress` without a value is indeterminate: `None`.
pub(super) fn meter_fallback(
    meter: bool,
    value: Option<&str>,
    max: Option<&str>,
) -> Option<String> {
    let value = value.map(str::trim).filter(|v| html_float(v));
    let value = match (value, meter) {
        (Some(v), _) => v,
        (None, true) => "0",
        (None, false) => return None,
    };
    let max = max.map(str::trim).filter(|v| html_float(v)).unwrap_or("1");
    Some(format!("{value} of {max}"))
}

/// Merges `items` into a list, joining text with the same marks.
pub(super) fn append(items: &mut Vec<HInline>, inl: HInline) {
    if let (Some(a), Some(b)) = (items.last().and_then(Marks::of), Marks::of(&inl))
        && a == b
        && let (Some(HInline::Text { text, .. }), HInline::Text { text: more, .. }) =
            (items.last_mut(), &inl)
    {
        text.push_str(more);
        return;
    }
    items.push(inl);
}

pub(super) fn plain(text: &str) -> HInline {
    Marks::default().text(text.to_owned())
}

/// Drops line breaks before the first content and after the last (ids stay where they are).
pub(super) fn trimmed(items: Vec<HInline>) -> Vec<HInline> {
    let content = |i: &HInline| !matches!(i, HInline::Break | HInline::Id(_));
    let first = items.iter().position(content);
    let last = items.iter().rposition(content);
    items
        .into_iter()
        .enumerate()
        .filter(|(n, i)| {
            !matches!(i, HInline::Break)
                || matches!((first, last), (Some(f), Some(l)) if *n > f && *n < l)
        })
        .map(|(_, i)| i)
        .collect()
}

/// Open inline elements of the walk: the open stack, the marks and the `abbr` first uses.
#[derive(Default)]
pub(super) struct Inlines {
    pub(super) opens: Vec<Open>,
    pub(super) marks: MarkCount,
    /// Open `rp` elements: their content is not shown.
    pub(super) skip: u32,
    /// Open ranged elements, held below `Caps::max_depth`.
    pub(super) ranged: u32,
    /// The innermost open link, and the links it ended (XHTML nesting).
    pub(super) link: Option<usize>,
    pub(super) suspended: Vec<usize>,
    /// The most ranged elements open at once: `Caps::max_depth`.
    pub(super) max_ranged: u32,
    /// The `abbr` text and full form pairs whose full form was shown in this walk (R36).
    pub(super) abbrs: BTreeSet<(String, String)>,
}

impl Walker<'_> {
    /// Opens what an inline element does; returns false when it does nothing.
    pub(super) fn open_inline(
        &mut self,
        id: crate::NodeId,
        local: &str,
        vdepth: Option<u32>,
    ) -> bool {
        let tree = self.tree;
        let attr = |n: &str| tree.attr(id, n);
        let kind = match local {
            "em" | "i" | "var" | "cite" | "dfn" => OpenKind::Mark(Mark::Em),
            "strong" | "b" | "mark" => OpenKind::Mark(Mark::Strong),
            "s" | "strike" | "del" => OpenKind::Mark(Mark::Strike),
            "code" | "kbd" | "samp" => OpenKind::Mark(Mark::Code),
            "a" => match attr("href") {
                Some(href) => {
                    let title = attr("title").map(collapse).filter(|t| !t.is_empty());
                    // A link that shows nothing (an icon link drawn by its style sheet) shows
                    // its accessible name, else its address: never nothing. Decided at its end
                    // by what the walk saw in it, so the depth cap and block splits do not
                    // change it. The name by accname: the `aria-labelledby` text, else
                    // `aria-label`, else `title`.
                    let own = self.link_name(id);
                    OpenKind::Link {
                        href: href.to_owned(),
                        title: title.clone(),
                        rel: rel_words(attr("rel")),
                        own: own.is_some(),
                        name: own.or(title),
                        note: super::notes::link_mark(tree, id),
                    }
                }
                None => return false,
            },
            "sub" => OpenKind::Sub,
            "sup" => OpenKind::Sup,
            // A reading inside an `rtc` is part of the rtc's reading.
            "rt" if self.page_parent_is(id, &["rtc"]) => return false,
            "rt" | "rtc" => OpenKind::Rt,
            "rp" if self.page_parent_is(id, &["ruby", "rtc"]) => OpenKind::Skip,
            "abbr" => match attr("title").map(collapse).filter(|t| !t.is_empty()) {
                Some(title) => OpenKind::Abbr { title },
                None => return false,
            },
            "time" | "data" => {
                let name = if local == "time" { "datetime" } else { "value" };
                match attr(name).map(collapse).filter(|v| !v.is_empty()) {
                    Some(value) => {
                        let in_cell = local == "data" && self.data_in_cell(&value);
                        OpenKind::Value { value, in_cell }
                    }
                    None => return false,
                }
            }
            "meter" | "progress" => OpenKind::Meter {
                fallback: meter_fallback(local == "meter", attr("value"), attr("max")),
            },
            "q" => OpenKind::Quote,
            "button" => OpenKind::Box,
            _ => return false,
        };
        if kind.ranged() {
            // Held below the depth cap: past it, an element gives its content only (the cap
            // is reported as a loss by the parser).
            if self.inl_state.ranged >= self.inl_state.max_ranged {
                return false;
            }
            self.inl_state.ranged += 1;
        }
        let idx = self.inl_state.opens.len();
        let marks = self.inl_state.marks.marks();
        match &kind {
            OpenKind::Mark(m) => self.inl_state.marks.change(*m, true),
            OpenKind::Skip => self.inl_state.skip += 1,
            OpenKind::Quote => self.top().inl.literal("\"", marks),
            OpenKind::Link { .. } => {
                if let Some(outer) = self.inl_state.link {
                    self.suspend(outer);
                    self.inl_state.opens[outer].suspended = true;
                    self.inl_state.suspended.push(outer);
                }
                self.inl_state.link = Some(idx);
            }
            _ => {}
        }
        // A button or gauge is a box with edges: a word before it stays apart from its text.
        if matches!(kind, OpenKind::Box | OpenKind::Meter { .. }) {
            self.top().inl.edge_before(marks);
        }
        let space_at_open = self.top().inl.space;
        if kind.ranged() {
            let inl = &mut self.top().inl;
            let n = inl.items.len();
            inl.starts.push((idx, n));
        }
        let mut open = Open::new(kind, vdepth);
        open.space_at_open = space_at_open;
        self.inl_state.opens.push(open);
        true
    }

    /// The own name of a link: the text of its `aria-labelledby` targets, else its
    /// `aria-label` (see [`crate::landmarks::Names`]: the ids are read once, each target's
    /// text once, and a reference is never followed further).
    fn link_name(&mut self, id: crate::NodeId) -> Option<String> {
        let tree = self.tree;
        if tree.attr(id, "aria-labelledby").is_some() {
            let ids = self.page_ids();
            let names = self
                .names
                .get_or_insert_with(|| crate::landmarks::Names::new(tree));
            names.share_ids(&ids);
            if let Some(n) = names.labelledby(id) {
                return Some(n);
            }
        }
        tree.attr(id, "aria-label")
            .map(collapse)
            .filter(|t| !t.is_empty())
    }

    /// True when the element's parent in the page (the depth cap may have lifted it) is one
    /// of these HTML elements.
    fn page_parent_is(&self, id: crate::NodeId, names: &[&str]) -> bool {
        let tree = self.tree;
        let parent = tree.lifted.get(&id).copied().or_else(|| tree.parent(id));
        parent
            .and_then(|p| tree.element(p))
            .is_some_and(|e| e.ns == crate::Ns::Html && names.contains(&e.local.as_str()))
    }

    /// Opens what an inline element does inside `pre`: `sub` and `sup` raise or lower the
    /// code text by the rule of flow text, a ruby reading goes in parentheses, `q` gives its
    /// quotation marks. Every other element gives its text exactly.
    pub(super) fn open_code_inline(
        &mut self,
        id: crate::NodeId,
        local: &str,
        vdepth: Option<u32>,
    ) -> bool {
        let kind = match local {
            "sub" | "sup" => OpenKind::CodeShift {
                start: 0,
                sup: local == "sup",
            },
            "rt" if !self.page_parent_is(id, &["rtc"]) => OpenKind::CodeParen { start: 0 },
            "rtc" => OpenKind::CodeParen { start: 0 },
            "q" => OpenKind::CodeQuote,
            _ => return false,
        };
        if kind.code_ranged() {
            if self.inl_state.ranged >= self.inl_state.max_ranged {
                return false;
            }
            self.inl_state.ranged += 1;
        }
        self.code_settle();
        let len = self.code_len();
        let kind = match kind {
            OpenKind::CodeShift { sup, .. } => OpenKind::CodeShift { start: len, sup },
            OpenKind::CodeParen { .. } => OpenKind::CodeParen { start: len },
            k => {
                self.code_text("\"");
                k
            }
        };
        self.inl_state.opens.push(Open::new(kind, vdepth));
        true
    }

    /// Ends a `pre` inline element (see [`Walker::open_code_inline`]).
    fn close_code_inline(&mut self, kind: &OpenKind) {
        let start = match kind {
            OpenKind::CodeQuote => {
                self.code_text("\"");
                return;
            }
            OpenKind::CodeShift { start, .. } | OpenKind::CodeParen { start } => *start,
            _ => return,
        };
        self.inl_state.ranged = self.inl_state.ranged.saturating_sub(1);
        let Some(part) = self.code_split(start) else {
            return;
        };
        if part.is_empty() {
            return;
        }
        let out = match kind {
            OpenKind::CodeShift { sup, .. } => {
                let map = if *sup { sup_char } else { sub_char };
                match part.chars().map(map).collect::<Option<String>>() {
                    Some(raised) => raised,
                    None => format!("{}({part})", if *sup { '^' } else { '_' }),
                }
            }
            _ => format!("({part})"),
        };
        self.code_text(&out);
    }

    /// Ends the top open inline element.
    pub(super) fn close_inline(&mut self) {
        let Some(open) = self.inl_state.opens.pop() else {
            return;
        };
        let idx = self.inl_state.opens.len();
        let marks = self.inl_state.marks.marks();
        match &open.kind {
            OpenKind::Mark(m) => self.inl_state.marks.change(*m, false),
            OpenKind::Skip => self.inl_state.skip = self.inl_state.skip.saturating_sub(1),
            OpenKind::Quote => self.top().inl.literal("\"", marks),
            OpenKind::CodeShift { .. } | OpenKind::CodeParen { .. } | OpenKind::CodeQuote => {
                self.close_code_inline(&open.kind);
                return;
            }
            // A word after a button stays apart from its text.
            OpenKind::Box => self.top().inl.edge_after(marks),
            _ => {}
        }
        if !open.kind.ranged() {
            return;
        }
        let mut open = open;
        self.inl_state.ranged = self.inl_state.ranged.saturating_sub(1);
        let last = self.frames.len() - 1;
        let pos = self.frames[last]
            .inl
            .starts
            .iter()
            .rposition(|s| s.0 == idx);
        if let Some(j) = pos {
            // Ranges that started after it end here as at a block boundary, then go on.
            let later = self.cut(j + 1);
            let (_, start) = self.frames[last].inl.starts.remove(j);
            self.finish(&mut open, start, true);
            self.resume(later);
        }
        // A word after a gauge stays apart from its value.
        if matches!(open.kind, OpenKind::Meter { .. }) {
            self.top().inl.edge_after(marks);
        }
        if matches!(open.kind, OpenKind::Link { .. }) && self.inl_state.link == Some(idx) {
            self.inl_state.link = self.inl_state.suspended.pop();
            if let Some(outer) = self.inl_state.link {
                self.inl_state.opens[outer].suspended = false;
                let inl = &mut self.top().inl;
                let n = inl.items.len();
                inl.starts.push((outer, n));
            }
        }
    }

    /// A block boundary in the top container: every open range ends its part there (a link
    /// is closed, raised text converted) and starts again after it.
    pub(super) fn boundary(&mut self) {
        let later = self.cut_parts(0, true);
        self.resume(later);
    }

    fn cut(&mut self, from: usize) -> Vec<usize> {
        self.cut_parts(from, false)
    }

    /// Ends the parts of the ranges from position `from` of the top container's list, inner
    /// first, and takes them off the list. `para_end`: the paragraph ends right after (a
    /// block boundary), so a part with text is the last item of the next emitted paragraph.
    fn cut_parts(&mut self, from: usize, para_end: bool) -> Vec<usize> {
        let last = self.frames.len() - 1;
        let mut taken = Vec::new();
        while self.frames[last].inl.starts.len() > from {
            let Some((idx, start)) = self.frames[last].inl.starts.pop() else {
                break;
            };
            if idx < self.inl_state.opens.len() {
                let mut open = std::mem::replace(
                    &mut self.inl_state.opens[idx],
                    Open::new(OpenKind::Skip, None),
                );
                let had_text = self.finish(&mut open, start, false);
                if para_end && had_text && matches!(open.kind, OpenKind::Value { .. }) {
                    open.tail = Some((last, self.frames[last].emitted.saturating_add(1)));
                }
                self.inl_state.opens[idx] = open;
            }
            taken.push(idx);
        }
        taken.reverse();
        taken
    }

    /// Puts ranges taken by [`Walker::cut`] back, starting at the end of the paragraph.
    fn resume(&mut self, idxs: Vec<usize>) {
        let inl = &mut self.top().inl;
        let n = inl.items.len();
        inl.starts.extend(idxs.into_iter().map(|i| (i, n)));
    }

    /// Ends the outer link where a link inside it starts (XHTML only).
    fn suspend(&mut self, outer: usize) {
        let last = self.frames.len() - 1;
        if let Some(j) = self.frames[last]
            .inl
            .starts
            .iter()
            .rposition(|s| s.0 == outer)
        {
            let mut later = self.cut(j);
            later.retain(|&i| i != outer);
            self.resume(later);
        }
    }

    /// Applies what an element does to its part of the top paragraph, from item `start`;
    /// returns whether the part had text. A link, raised text and a reading act on each part.
    /// An `abbr`, `time`, `data`, `meter` or `progress` split by a block decides once: the
    /// full form at its first part with text, the value after its last part with text and only
    /// when all of its text differs, "value of max" only when no part had text.
    fn finish(&mut self, open: &mut Open, start: usize, end: bool) -> bool {
        let marks = self.inl_state.marks.marks();
        let last = self.frames.len() - 1;
        let start = start.min(self.frames[last].inl.items.len());
        let text = collapse(&text_of(&self.frames[last].inl.items[start..]));
        let had_text = !text.is_empty();
        if !open.kind.wraps() {
            if end {
                // Its range is closed: join its text to the text before it again.
                let content = self.frames[last].inl.items.split_off(start);
                let inl = &mut self.frames[last].inl;
                for i in content {
                    inl.push(i);
                }
            }
            match &open.kind {
                OpenKind::Abbr { title } if !open.decided && (had_text || end) => {
                    open.decided = true;
                    self.abbr_full_form(title, &text, marks);
                }
                OpenKind::Value { .. } | OpenKind::Meter { .. } => {
                    if had_text {
                        if !open.parts.is_empty() {
                            open.parts.push(' ');
                        }
                        open.parts.push_str(&text);
                    }
                    if end {
                        self.add_value(open, had_text, marks);
                    }
                }
                _ => {}
            }
            return had_text;
        }
        let showed_before = open.showed;
        let space_at_open = open.space_at_open;
        let mut showed_now = false;
        let kind = &open.kind;
        match kind {
            OpenKind::Link {
                href,
                title,
                rel,
                name,
                own,
                note,
            } => {
                let mut content = self.frames[last].inl.items.split_off(start);
                let empty = !content.iter().any(|i| !matches!(i, HInline::Id(_)));
                // A table value mark (a cell's `data` value, written or not when the table
                // is built) shows nothing of the link's own, nor does a picture with no text
                // (an icon: an SVG or an image with no alt), a line break or a control. An
                // inline SVG's alt text is written outside the line: the link's own name wins
                // over it.
                showed_now = content
                    .iter()
                    .any(|i| shows_text(i) && !(*own && is_svg(i)));
                // A link element that holds nothing to show gives its name at its end, when
                // no part of it showed anything (a link split by a block, or one whose content
                // the depth cap put beside it in the tree).
                let mut named = false;
                if !showed_now && !showed_before && end {
                    let shown = name.clone().unwrap_or_else(|| collapse(href));
                    // An empty address (`href=""`) gives no text: the link reads as before.
                    if !shown.is_empty() {
                        if name.is_none() {
                            self.nameless_links = self.nameless_links.saturating_add(1);
                            if content.iter().any(|i| matches!(i, HInline::Picture(_))) {
                                self.nameless_picture_links =
                                    self.nameless_picture_links.saturating_add(1);
                            }
                        }
                        // The name takes the place of what the link held: a line break in it
                        // would split the name from the text before it.
                        content.retain(|i| !matches!(i, HInline::Break));
                        content.push(plain(&shown));
                        named = true;
                    }
                }
                let inl = &mut self.frames[last].inl;
                // White space was the link's only content: it stood between the words on both
                // sides, so the name keeps a space on both sides ("x<a> </a>y" reads
                // "x [name](u) y", never "x[name](u)y", which would join the words).
                let only_space = named && empty && inl.space && !space_at_open;
                // The name stands where the link's text would: the white space before the
                // link is written before it, as the first text of a link writes it. When a
                // picture in the link already wrote it, the space now pending was seen inside
                // the link after it and stays pending, for the text after the link.
                if named && inl.space && !inl.ends_in_space() {
                    inl.resolve_space(Marks::default());
                }
                if !empty || named {
                    inl.push(HInline::Link {
                        href: href.clone(),
                        title: title.clone(),
                        rel: rel.clone(),
                        inlines: content,
                        note: note.clone(),
                    });
                    if only_space {
                        inl.space = true;
                        inl.space_marks = Marks::default();
                    }
                } else {
                    for i in content {
                        inl.push(i);
                    }
                }
            }
            OpenKind::Sub | OpenKind::Sup | OpenKind::Rt => {
                let content = self.frames[last].inl.items.split_off(start);
                let inl = &mut self.frames[last].inl;
                if !content.iter().any(|i| !matches!(i, HInline::Id(_))) {
                    for i in content {
                        inl.push(i);
                    }
                    return had_text;
                }
                let (map, open): (fn(char) -> Option<char>, &str) = match kind {
                    OpenKind::Sub => (sub_char, "_("),
                    OpenKind::Sup => (sup_char, "^("),
                    _ => (|_| None, "("),
                };
                if let Some(raised) = shifted(&content, map) {
                    for i in raised {
                        inl.push(i);
                    }
                } else {
                    inl.push_text(open, marks);
                    for i in content {
                        inl.push(i);
                    }
                    inl.push_text(")", marks);
                }
            }
            _ => {}
        }
        if showed_now {
            open.showed = true;
        }
        had_text
    }

    /// The full form of an `abbr` whose (first) part reads `text`, at its first use.
    fn abbr_full_form(&mut self, title: &str, text: &str, marks: Marks) {
        if !text.is_empty()
            && !same_text(text, title)
            && self
                .inl_state
                .abbrs
                .insert((text.to_owned(), title.to_owned()))
        {
            let last = self.frames.len() - 1;
            self.frames[last]
                .inl
                .push_text(&format!(" ({title})"), marks);
        }
    }

    /// At the end of a `time`, `data`, `meter` or `progress` whose parts read `open.parts`
    /// (`last_text`: its last part had text): the value when it differs, "value of max".
    fn add_value(&mut self, open: &Open, last_text: bool, marks: Marks) {
        let last = self.frames.len() - 1;
        match &open.kind {
            OpenKind::Value { value, in_cell } => {
                // Inside a table cell the text goes into a marked link its table resolves.
                let wrap = |item: HInline| {
                    if *in_cell {
                        super::layout::value_mark(item)
                    } else {
                        item
                    }
                };
                if open.parts.is_empty() {
                    if *in_cell {
                        self.values_made = self.values_made.saturating_add(1);
                    }
                    self.frames[last]
                        .inl
                        .literal_item(wrap(marks.text(value.clone())), marks);
                    return;
                }
                if same_text(&open.parts, value) {
                    return;
                }
                if *in_cell {
                    self.values_made = self.values_made.saturating_add(1);
                }
                let more = wrap(marks.text(format!(" ({value})")));
                // After the last part with text: the paragraph it ended, when that is still
                // the last block of its container.
                if !last_text
                    && let Some((f, n)) = open.tail
                    && f == last
                    && self.frames[f].emitted == n
                    && let Some(inlines) = self.frames[f].last_paragraph()
                {
                    append(inlines, more);
                    return;
                }
                self.frames[last].inl.push(more);
            }
            OpenKind::Meter { fallback: Some(f) } if open.parts.is_empty() => {
                self.frames[last].inl.literal(f, marks);
            }
            _ => {}
        }
    }

    /// The open ranges a container opened now takes a part of: links, raised text and ruby
    /// readings, each from the container's first item.
    pub(super) fn inherited_starts(&self) -> Vec<(usize, usize)> {
        self.inl_state
            .opens
            .iter()
            .enumerate()
            .filter(|(_, o)| o.kind.wraps() && !o.suspended)
            .map(|(i, _)| (i, 0))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_floats() {
        for ok in ["0", "0.5", "-3", "1e5", "2.5E-3", ".5"] {
            assert!(html_float(ok), "{ok}");
        }
        for bad in ["", "-", "1.", "+1", "inf", "NaN", "1e", "1 ", "x"] {
            assert!(!html_float(bad), "{bad}");
        }
    }

    #[test]
    fn trimmed_keeps_ids_and_inner_breaks() {
        let id = || HInline::Id("a".into());
        assert_eq!(
            trimmed(vec![
                id(),
                HInline::Break,
                plain("x"),
                HInline::Break,
                plain("y"),
                HInline::Break,
                id()
            ]),
            vec![id(), plain("x"), HInline::Break, plain("y"), id()]
        );
    }
}
