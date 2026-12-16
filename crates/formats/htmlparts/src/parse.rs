// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Chunked parsing of HTML text through html5ever into the capped [`Tree`].

use std::cell::{Cell, RefCell};

use html5ever::buffer_queue::BufferQueue;
use html5ever::interface::{ElementFlags, TreeSink};
use html5ever::tendril::StrTendril;
use html5ever::tokenizer::states::RawKind;
use html5ever::tokenizer::{
    EndTag, StartTag, Tag, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts,
};
use html5ever::tree_builder::{TreeBuilder, TreeBuilderOpts};
use html5ever::{LocalName, QualName, TokenizerResult, local_name, ns};

use crate::scan::{Scan, Stop, Switch};
use crate::sink::{COPY_STEPS_PER_BYTE, Handle, Sink};
use crate::tree::Tree;
use crate::{CapHit, Caps};

/// What the parse found besides the tree.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParseFacts {
    /// Comments in the source; their text is not kept.
    pub comments: u32,
    /// Parse errors html5ever reported.
    pub parse_errors: u32,
    /// The document is in quirks mode (no or an old doctype).
    pub quirks: bool,
    /// The doctype name as html5ever read it (lowercased), if there is one.
    pub doctype: Option<String>,
    /// The DOCTYPE's internal subset was dropped before parsing (by [`parse_page`], on both
    /// the XML and the HTML path): its entities are never expanded and its text reaches no
    /// tree.
    pub subset_dropped: bool,
    /// The caps that were reached, each once.
    pub cut: Vec<CapHit>,
    /// For a fragment ([`parse_fragment`]): whether the text closes every element it opens.
    /// `None` for a page.
    pub balanced: Option<bool>,
}

/// A parsed page.
#[derive(Debug, Clone)]
pub struct Parsed {
    pub tree: Tree,
    pub facts: ParseFacts,
    /// `tick` returned false: the text after the last chunk fed was not read.
    pub stopped: bool,
}

/// Largest piece handed to html5ever at once. Reason: its text buffers have u32 lengths, so a
/// piece must stay below 4 GiB whatever the caller sets.
pub(crate) const MAX_PIECE: usize = 1 << 30;

/// Work steps every page may spend on top of `max_work_per_byte` per byte. Reason: a page
/// starts with fixed work (implied `html`, `head` and `body`, the first scope checks) that a
/// short page cannot earn by its bytes: an empty page takes about 20 steps, a short page with
/// a title under 100. 64 Ki steps covers that with a wide margin and is below a millisecond
/// of work.
pub const WORK_ALLOWANCE: u64 = 1 << 16;

/// Elements one token may push on the stack besides the ones reconstruction reopens. Reason:
/// a table cell straight in a `table` pushes the implied `tbody` and `tr` and then itself, and
/// the first tag of a page pushes the implied `html` and `body` and then itself (3 each); one
/// more is spare. The debug check after every token holds it to this.
const IMPLIED_ELEMENTS: u64 = 4;

/// Adoption agency calls in one token. Reason: a formatting end tag calls it once, an `a` or
/// `nobr` start tag at most once; the second call is spare for a token that is processed again
/// in another insertion mode.
const ADOPTION_CALLS: u64 = 2;

/// Whole-list walks and shifts in one adoption agency call besides its inner loop. Reason: per
/// outer run (at most 8) about a dozen (finding the formatting element in the list and on the
/// stack, the scope check, the furthest block search, the insertion place, the bookmark
/// positions and shifts in the list, the removal and insertion on the stack): 8 x 13 = 104,
/// rounded up to 170 for the walks of the end tag it falls back to.
const ADOPTION_WALKS: u64 = 170;

/// Whole-list walks of one token outside the adoption agency and reconstruction. Reason: the
/// costliest rules (end tags that generate implied end tags, check scope, pop to an element
/// and reset the insertion mode) take about a dozen; 64 covers a token processed in two modes.
const OTHER_WALKS: u64 = 64;

/// Sink calls per counted html5ever step. Reason: a step of a scope walk asks the sink for the
/// node's name and compares it with a target node; the third call is spare.
const SINK_CALLS_PER_STEP: u64 = 3;

/// Sink steps per element made, besides its attribute bytes: the creation, the append, the
/// node reserve of the depth pass and a few name questions.
const STEPS_PER_ELEMENT: u64 = 16;

/// Counted html5ever steps per held-back piece of table text besides its two stack walks.
/// Reason: after the first piece reopened the list's elements, a piece's reconstruction stops
/// at its first check, which is one of the two walks; 2 is spare for the loop steps around it.
const PIECE_STEPS: u64 = 2;

/// Sink calls per held-back piece of table text besides those of its walks: the foster
/// parenting append and the append before the table it calls (2), and 2 spare.
const PIECE_SINK_STEPS: u64 = 4;

/// Pieces one token can add to the held-back table text. Reason: a character token is stored
/// whole in the "in table text" mode, except that a mode that splits off leading whitespace
/// (a `colgroup` in a table) stores the rest after the split as a second piece. The debug
/// check after every token holds it to this.
const PIECES_PER_TOKEN: u64 = 2;

/// Start tags are dropped once the stack is within the formatting list's length plus this of
/// [`Caps::max_open_elements`]. Reason: while start tags are dropped, a token can still push
/// the list's elements that are not open (reconstruction), up to 4 implied elements and one
/// void or raw text element; 1 is spare.
const DROP_MARGIN: usize = 6;

/// The most counted work one token can add, from the lengths of html5ever's stack of open
/// elements, list of active formatting elements and held-back table text when the token
/// starts: `(parser, sink)`. Not included: 8 steps per attribute byte of the token itself, the
/// children the sink moves and its child scans (see [`parse_html`]).
fn token_bound(open: u64, formatting: u64, pending: u64, caps: &Caps) -> (u64, u64) {
    // A token adds at most one entry to the list (an element or a marker). The flush of the
    // held-back table text and the token itself may each reopen the list's elements, and the
    // token pushes at most the implied elements besides.
    let list = formatting.saturating_add(1);
    let stack = open
        .saturating_add(list.saturating_mul(2))
        .saturating_add(IMPLIED_ELEMENTS);
    // Every walk and every shift visits or moves at most this many entries.
    let walk = stack.saturating_add(list);
    // The adoption agency's inner loop removes a node from the stack in every step but at
    // most 4 per outer run (3 replaced, 1 found), so all 8 runs take at most `stack + 32`
    // steps, each a list walk and a shift in both lists (at most 2 walks).
    let adoption = ADOPTION_CALLS.saturating_mul(
        stack
            .saturating_add(32)
            .saturating_mul(2)
            .saturating_add(ADOPTION_WALKS)
            .saturating_mul(walk),
    );
    // Reconstruction, at most twice (the flush and the token): per entry one stack walk to see
    // if it is open, one for the insertion place of its new element and one step more.
    let reconstruct = list.saturating_mul(6).saturating_mul(walk);
    // The Noah's Ark check compares the new tag with every entry; a formatting tag carries at
    // most `max_formatting_attrs` attributes in `max_formatting_attr_bytes`, and html5ever
    // counts the attributes and name bytes once per sort round plus the value bytes.
    let attrs = caps.max_formatting_attrs as u64;
    let bytes = caps.max_formatting_attr_bytes as u64;
    let rounds = u64::from(u64::BITS - attrs.leading_zeros());
    let compare = attrs
        .saturating_add(bytes)
        .saturating_mul(1 + rounds)
        .saturating_add(bytes);
    let noahs_ark = list.saturating_mul(2).saturating_mul(compare);
    // The tokenizer's duplicate check of the token's own attributes.
    let tag = (caps.max_tag_attrs as u64).saturating_mul(caps.max_tag_attrs as u64) / 2;
    // The held-back table text, inserted by this token: per piece the reconstruction's check
    // of the last list entry and the foster parenting search, one stack walk each.
    let held = pending.saturating_mul(walk.saturating_mul(2).saturating_add(PIECE_STEPS));
    let parser = adoption
        .saturating_add(reconstruct)
        .saturating_add(OTHER_WALKS.saturating_mul(walk))
        .saturating_add(noahs_ark)
        .saturating_add(tag)
        .saturating_add(held);
    // Elements made: up to 4 per outer adoption run, one per reopened entry (twice), the
    // implied ones and the token's own. All but the last are formatting elements, whose
    // attributes the gate caps; the token's own attributes are not part of this bound.
    let made = ADOPTION_CALLS
        .saturating_mul(32)
        .saturating_add(list.saturating_mul(2))
        .saturating_add(IMPLIED_ELEMENTS);
    let per_element = STEPS_PER_ELEMENT
        .saturating_add(attrs)
        .saturating_add(COPY_STEPS_PER_BYTE.saturating_mul(bytes));
    let sink = SINK_CALLS_PER_STEP
        .saturating_mul(parser)
        .saturating_add(made.saturating_mul(per_element))
        .saturating_add(pending.saturating_mul(PIECE_SINK_STEPS));
    (parser, sink)
}

/// The most counted work one token can add once the gate has let it through, under `caps`:
/// the gate's check before each token keeps html5ever's stack of open elements within
/// [`Caps::max_open_elements`], its list of active formatting elements within
/// [`Caps::max_formatting_entries`] and its held-back table text within
/// [`Caps::max_pending_table_text`], so every walk and every shift in the token is bounded,
/// and so is the number of them. Not included, as they are not bounded by the caps: 8 steps per
/// attribute byte of the token itself, the children the sink moves to a new parent and its
/// child scans (see [`parse_html`]). With the default caps this is about 0.8 G steps, 0.32 G of
/// them for the held-back table text. It is a bound in steps, not in time.
pub fn token_work_bound(caps: &Caps) -> u64 {
    let (parser, sink) = token_bound(
        caps.max_open_elements as u64,
        caps.max_formatting_entries as u64,
        caps.max_pending_table_text as u64,
        caps,
    );
    parser.saturating_add(sink)
}

/// The elements html5ever keeps in its list of active formatting elements.
const FORMATTING: [&str; 14] = [
    "a", "b", "big", "code", "em", "font", "i", "nobr", "s", "small", "strike", "strong", "tt", "u",
];

/// Start tags that put a marker on the list of active formatting elements.
const MARKERS: [&str; 7] = [
    "applet", "caption", "marquee", "object", "td", "template", "th",
];

/// HTML elements that are never left open (void elements, and `frame`, `keygen`, `basefont`
/// and `bgsound`, which html5ever pops at once too).
const VOID: [&str; 18] = [
    "area", "base", "basefont", "bgsound", "br", "col", "embed", "frame", "hr", "img", "input",
    "keygen", "link", "meta", "param", "source", "track", "wbr",
];

/// Start tags whose content becomes live HTML when the tag is dropped: `template` content is
/// inert, and `svg` and `math` content is foreign markup (an SVG `style` is no raw text, and
/// `<![CDATA[` is a CDATA section). When the gate drops one, it skips the content up to the
/// matching end tag and counts the bytes as a named loss ([`crate::CapHit::skipped`]).
const CONTAINERS: [&str; 3] = ["math", "svg", "template"];

/// Open slots a kept `table` needs on top of [`DROP_MARGIN`]: its implied `tbody`, a `tr` and
/// a `td`. Reason: a table kept without room for them would drop its rows and cells, and its
/// cell text, then straight in the table, would be held back until the
/// [`Caps::max_pending_table_text`] cap stops the page. A table is kept with room for a cell
/// or dropped with its rows, whose text then flows into the current element.
const TABLE_SLOTS: usize = 3;

/// Parts of a table, dropped with a dropped `table`.
const TABLE_PARTS: [&str; 8] = [
    "caption", "colgroup", "tbody", "td", "tfoot", "th", "thead", "tr",
];

/// Start tags after which the tree builder may switch the tokenizer to raw text, RCDATA or
/// plaintext. They are never dropped: without its start tag, a script's code would be read
/// as markup and end up as text.
const SWITCHES: [&str; 9] = [
    "script",
    "style",
    "xmp",
    "iframe",
    "noembed",
    "noframes",
    "textarea",
    "title",
    "plaintext",
];

/// Parses `text` as an HTML document (scripting off, so `noscript` holds markup; declarative
/// shadow roots kept; a frameset page's `noframes` content read as HTML in place of its raw
/// text, within the node cap and the page's work allowance) into a tree within `caps`. The text is fed in pieces of about
/// `caps.chunk_bytes`, cut at a character boundary; `tick` is called between two pieces, and
/// when it returns false nothing more is fed: the tree built so far is returned (the parser
/// still closes its open elements) with `stopped` set.
///
/// Work bound. The work is counted in two places: the sink counts its calls (and 8 steps per
/// attribute byte it copies), and html5ever counts the elements it visits in walks over its
/// stack of open elements and its list of active formatting elements (markers included), the
/// entries it moves in them, and the attributes and attribute bytes it compares, through the
/// work counter of the vendored html5ever (`vendor/html5ever/VENDORED.md`). Before each token
/// reaches the tree builder, the gate checks four things: the stack is at most
/// [`Caps::max_open_elements`] long, the list at most [`Caps::max_formatting_entries`], the
/// pieces of table text html5ever holds back at most [`Caps::max_pending_table_text`], and
/// the counted work at most `max_work_per_byte` times the bytes fed so far plus
/// [`WORK_ALLOWANCE`]. When one fails, no further token reaches the tree builder, nothing
/// more is fed, the tree is frozen as it is and the failed check is recorded as a
/// [`CapHit`] (`"open_elements"`, `"formatting_entries"`, `"pending_table_text"` or
/// `"work"`) with the byte offset where the loss begins and the bytes from there to the end.
///
/// Near the list caps the gate drops start tags instead, so the page goes on: once the stack
/// is within the list's length plus 6 of its cap, every start tag but those of void elements
/// and of elements whose content the tokenizer reads as raw text (`script`, `style`, `title`,
/// `textarea` and the like) is dropped; once the list is full, the start tags that add to it
/// (formatting elements and the marker elements `td`, `th`, `caption`, `object`, `applet`,
/// `marquee` and `template`) are dropped. Text, comments and end tags still reach the tree
/// builder, so the text after the cap flows into the current element, as the depth cap puts
/// it. A `table` is dropped 3 slots earlier, so a kept table has room for its `tbody`, a row
/// and a cell; the parts of a dropped table (rows, cells, sections) are dropped with it. A dropped `template`, `svg` or `math` takes its content with it up to the
/// matching end tag (counted as `skipped` bytes), as that content would otherwise be read as
/// live HTML. An end tag whose name is that of the last dropped start tag still open in the
/// gate's count is dropped with it; other end tags pass and may close an element that was
/// kept.
/// The [`CapHit`] names the first dropped tag's offset and the number of dropped tags. While
/// start tags are dropped, a list can grow only by reopened formatting elements and implied
/// elements, so the hard caps above are a backstop and the bound below holds unchanged.
///
/// Proven bound: the count stays at most `max_work_per_byte * bytes + WORK_ALLOWANCE` plus
/// the work of the one token in progress when the gate closes plus the tokenizer's checks
/// for the rest of the piece. The token's work is:
/// - at most [`token_work_bound`]`(caps)`, a function of the three list caps and the
///   formatting attribute caps alone. The token starts with a stack of at most O =
///   `max_open_elements`, a list of at most F = `max_formatting_entries` entries and at most
///   P = `max_pending_table_text` held-back pieces of table text. Inside it, the list grows by
///   at most one entry, and the stack by at most twice the list's elements (reconstruction,
///   once while the held-back text is inserted and once for the token) and 4 implied
///   elements: S = O + 2(F + 1) + 4, and every walk and every shift touches at most
///   W = S + F + 1 entries. The costliest part is the adoption agency: at most 2 calls of 8
///   runs, whose inner loops together take at most S + 32 steps (each step but 4 per run
///   removes a node), each step a list walk and two shifts, plus 170 other walks per call.
///   Reconstruction adds 6 walks per entry, other rules 64 walks, the Noah's Ark check one
///   comparison of two tags per entry, and the tokenizer's duplicate check
///   `max_tag_attrs`^2 / 2. The deferred term: html5ever stores the text of a table in its
///   "in table text" mode without work, at most 2 pieces per token, and the next other token
///   inserts all of them. Each piece goes through reconstruction, which after the first piece
///   stops at one walk (the first piece reopened every element and the stack only grows while
///   the pieces are inserted), and through foster parenting, one more walk: 2W + 2 per piece.
///   So html5ever's part is at most
///   2 * (2 * S + 234) * W + (6 * (F + 1) + 64) * W + 2 * (F + 1) * C + `max_tag_attrs`^2 / 2
///   plus P * (2 * W + 2), with C = (A + B) * (1 + ceil(log2(A + 1))) + B the count for one
///   side of a comparison (A = [`Caps::max_formatting_attrs`], B =
///   [`Caps::max_formatting_attr_bytes`]): quadratic in the caps, but a constant for a page.
///   The sink adds at most 3 calls per counted step, 4 calls per held-back piece and at most
///   `16 + max_formatting_attrs + 8 * max_formatting_attr_bytes` steps per element it makes,
///   for at most 2 * 32 + 2(F + 1) + 4 elements. With the default caps this is about 0.8 G
///   steps. A debug check after every token holds each token to this bound for the lengths
///   it started with, so every test and the fuzz target check it;
/// - plus 8 steps per attribute byte of the token itself (bytes already fed, so at most 1/8
///   of what they added to the allowance);
/// - plus the children the sink moves to a new parent (`reparent_children`, adoption agency
///   step 16): the children of a special element go to a new formatting element and never
///   back, so each child moved was put under the special element by an earlier counted
///   append. The moves of the whole parse are at most its counted appends, which the gate
///   kept within the allowance;
/// - plus the sink's child scans (it looks for a node among its parent's children from the
///   end, where the parser works). These are bounded by the length of that child list, not
///   by the caps; the moved nodes are the current or recently made nodes, found at or near
///   the end.
///
/// The bound is in counted steps. Every counted step is constant real work: a walk step, a
/// moved entry, or one attribute or byte compared. No worst case in time is claimed. Measured
/// 2026-11-24 in a release build: the adoption agency at a full stack (4,087 elements) took
/// 1.4 ms with its whole page; a 1 MB page that inserts 8,192 held-back pieces under 4,000
/// elements took 72 ms, and pages of the same shape that the cap stops before the insertion
/// took 52 to 56 ms.
///
/// The tokenizer's checks for the rest of the piece are at most `max_tag_attrs` per
/// attribute, because the byte pre-scan (the `scan` module) stops the page before a tag with
/// more attributes. The pre-scan is needed for that alone: the tokenizer compares each
/// attribute with all earlier ones of the same tag before the tag reaches the gate, so one
/// tag with k attributes would cost k * k / 2 steps that no check between tokens could stop.
/// Memory: the attribute bytes in the tree are at most 1/8 of the count; text is copied once.
pub fn parse_html(text: &str, caps: &Caps, tick: &mut dyn FnMut() -> bool) -> Parsed {
    parse_html_within(text, caps, tick, u64::MAX, Mode::Page { noframes: true }).0
}

/// Parses `text` as a fragment whose context is a `body` element, as the HTML fragment parsing
/// algorithm does (scripting off): an HTML block of a Markdown file (spec 23). The tree's
/// document holds one `html` root with the fragment's nodes straight under it (no `head`, no
/// `body`). The gate, the caps and the work bound are those of [`parse_html`]; a frameset's
/// `noframes` content is not read again.
///
/// [`ParseFacts::balanced`] says whether the text closes every element it opens, counted on
/// the tags as written, before the tree builder (which closes and reopens elements on its
/// own):
/// - a void element (`br`, `img` ...) and a self-closing tag inside `svg` or `math` open
///   nothing; HTML ignores the slash on any other tag, so `<div/>` opens a `div`
/// - an end tag closes the element it names. Elements whose end tag HTML lets a writer leave
///   out (`p`, `li`, `dt`, `dd`, `tr`, `td`, `th`, the table sections, `option`, `optgroup`
///   and the ruby parts) are closed on the way by an end tag of an element around them, and by
///   a start tag of their own kind (`<li>a<li>b</ul>`). Any other element still open there, or
///   an end tag that names no open element (`</details>` alone), makes the text unbalanced
/// - an element still open at the end of the text makes it unbalanced, whatever its kind:
///   that is the opening half of a block that Markdown split (`<details>`, a blank line,
///   Markdown, `</details>`)
/// - more open elements than [`Caps::max_open_elements`], any cap reached ([`ParseFacts::cut`])
///   or a stop of `tick` make it unbalanced: the tree is not the whole text, and the caller's
///   fallback (the source as code) is
pub fn parse_fragment(text: &str, caps: &Caps, tick: &mut dyn FnMut() -> bool) -> Parsed {
    let (mut parsed, _) = parse_html_within(text, caps, tick, u64::MAX, Mode::Fragment);
    if parsed.stopped || !parsed.facts.cut.is_empty() {
        parsed.facts.balanced = Some(false);
    }
    parsed
}

/// What [`parse_html_within`] parses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// A page; with `noframes`, a frameset page's `noframes` content is read as HTML.
    Page { noframes: bool },
    /// A fragment with a `body` element as its context.
    Fragment,
}

/// Elements whose end tag HTML lets a writer leave out, by kind: a start tag of the same kind
/// closes an open one (see [`parse_fragment`]).
fn optional_end(name: &str) -> Option<&'static str> {
    Some(match name {
        "p" => "p",
        "li" => "li",
        "dt" | "dd" => "dt",
        "tr" => "tr",
        "td" | "th" => "td",
        "thead" | "tbody" | "tfoot" => "tbody",
        "option" => "option",
        "optgroup" => "optgroup",
        "rb" | "rt" | "rtc" | "rp" => "rt",
        _ => return None,
    })
}

/// The tags of a fragment as written, for [`ParseFacts::balanced`] (see [`parse_fragment`]).
#[derive(Debug, Default)]
struct Balance {
    /// The elements open, innermost last.
    open: Vec<LocalName>,
    /// Open `svg` and `math` elements: inside them a self-closing tag opens nothing.
    foreign: u32,
    /// An end tag named no open element, or the open elements passed the cap.
    broken: bool,
    /// [`Caps::max_open_elements`].
    max: usize,
}

impl Balance {
    /// Takes one token. Constant work per token over the text: every element is pushed once
    /// and popped at most once, and a run of open elements of the optional-end kinds holds at
    /// most one element per kind.
    fn token(&mut self, token: &Token) {
        let Token::TagToken(tag) = token else {
            return;
        };
        if self.broken {
            return;
        }
        let name = &*tag.name;
        if tag.kind == StartTag {
            if VOID.contains(&name) {
                return;
            }
            let foreign = matches!(name, "svg" | "math");
            if tag.self_closing && (self.foreign > 0 || foreign) {
                return;
            }
            if let Some(kind) = optional_end(name) {
                // An open element of the same kind in the run of optional-end elements on top
                // is closed, with what stands above it.
                let run = self
                    .open
                    .iter()
                    .rev()
                    .take_while(|n| optional_end(n).is_some())
                    .position(|n| optional_end(n) == Some(kind));
                if let Some(k) = run {
                    for _ in 0..=k {
                        self.pop();
                    }
                }
            }
            if self.open.len() >= self.max {
                self.broken = true;
                return;
            }
            if foreign {
                self.foreign += 1;
            }
            self.open.push(tag.name.clone());
            return;
        }
        while let Some(top) = self.open.last() {
            if *top == tag.name {
                self.pop();
                return;
            }
            if optional_end(top).is_none() {
                break;
            }
            self.pop();
        }
        self.broken = true;
    }

    fn pop(&mut self) {
        if let Some(n) = self.open.pop()
            && matches!(&*n, "svg" | "math")
        {
            self.foreign -= 1;
        }
    }

    /// True when every element opened was closed.
    fn whole(&self) -> bool {
        !self.broken && self.open.is_empty()
    }
}

/// [`parse_html`] with a ceiling on the work of the whole parse on top of the per-byte
/// allowance: the work allowed after `b` bytes is the smaller of `max_work_per_byte * b +`
/// [`WORK_ALLOWANCE`] and `ceiling`. The fallback after an XML read passes what the page's
/// allowance has left, so both parses together stay within one allowance. A page parse with
/// `noframes` reads a frameset page's `noframes` content as HTML ([`read_noframes`]) within
/// what the page's allowance has left; a fragment parse never does. Returns the parse and the work it spent (counted as the gate
/// counts it, the `noframes` content included).
fn parse_html_within(
    text: &str,
    caps: &Caps,
    tick: &mut dyn FnMut() -> bool,
    ceiling: u64,
    mode: Mode,
) -> (Parsed, u64) {
    let opts = TreeBuilderOpts {
        scripting_enabled: false,
        iframe_srcdoc: false,
        ..TreeBuilderOpts::default()
    };
    let sink = Sink::new(caps);
    let builder = match mode {
        Mode::Page { .. } => TreeBuilder::new(sink, opts),
        Mode::Fragment => {
            // The context element is made in the tree but never put in it: the walk starts at
            // the document, whose one child is the fragment's `html` root.
            let context = sink.create_element(
                QualName::new(None, ns!(html), local_name!("body")),
                Vec::new(),
                ElementFlags::default(),
            );
            TreeBuilder::new_for_fragment(sink, context, None, opts)
        }
    };
    let tokenizer_opts = match mode {
        Mode::Fragment => TokenizerOpts {
            initial_state: Some(builder.tokenizer_state_for_context_elem(false)),
            ..TokenizerOpts::default()
        },
        Mode::Page { .. } => TokenizerOpts::default(),
    };
    let gate = Gate {
        builder,
        balance: (mode == Mode::Fragment).then(|| {
            RefCell::new(Balance {
                max: caps.max_open_elements,
                ..Balance::default()
            })
        }),
        parser_start: html5ever::work_steps(),
        allowed: Cell::new(WORK_ALLOWANCE.min(ceiling)),
        closed: Cell::new(false),
        switch: Cell::new(Switch::Data),
        caps: caps.clone(),
        queue: BufferQueue::default(),
        piece_end: Cell::new(0),
        text_len: text.len() as u64,
        token_end: Cell::new(0),
        pending_from: Cell::new(None),
        dropped: RefCell::new(Vec::new()),
        skip: Cell::new(None),
        tables: RefCell::new(Vec::new()),
    };
    let tokenizer = Tokenizer::new(gate, tokenizer_opts);
    let bytes = text.as_bytes();
    let mut scan = Scan::new(caps.max_tag_attrs as u64);
    let step = caps.chunk_bytes.clamp(1, MAX_PIECE);
    let mut fed = 0usize;
    let mut stopped = false;
    'pieces: while fed < text.len() {
        let limit = fed + piece_end(&text[fed..], step);
        while fed < limit {
            let (to, stop) = scan.advance(bytes, limit);
            // A tag or `<!` may have started in the piece fed before.
            let to = to.max(fed);
            let gate = &tokenizer.sink;
            gate.allowed.set(
                caps.max_work_per_byte
                    .saturating_mul(to as u64)
                    .saturating_add(WORK_ALLOWANCE)
                    .min(ceiling),
            );
            gate.piece_end.set(to);
            feed(&tokenizer, &text[fed..to]);
            fed = to;
            if gate.closed.get() {
                break 'pieces;
            }
            match stop {
                Stop::Limit => {}
                Stop::Switch => scan.switch(gate.switch.replace(Switch::Data)),
                Stop::Cdata => {
                    scan.cdata(gate.adjusted_current_node_present_but_not_in_html_namespace());
                }
                Stop::TooMany { attrs } => {
                    gate.builder.sink.cut_open("tag_attrs");
                    gate.builder.sink.cut_at(
                        "tag_attrs",
                        attrs,
                        caps.max_tag_attrs as u64,
                        to as u64,
                        (text.len() - to) as u64,
                        0,
                        0,
                    );
                    break 'pieces;
                }
            }
        }
        if fed < text.len() && !tick() {
            stopped = true;
            tokenizer.sink.builder.sink.cut_open("stopped");
            break;
        }
    }
    tokenizer.end();
    // The page's whole allowance: the per-byte allowance for all its bytes, under the ceiling.
    let allowance = caps
        .max_work_per_byte
        .saturating_mul(text.len() as u64)
        .saturating_add(WORK_ALLOWANCE)
        .min(ceiling);
    let mut used = tokenizer.sink.spent();
    let balanced = tokenizer
        .sink
        .balance
        .as_ref()
        .map(|b| b.borrow().whole() && !tokenizer.sink.closed.get());
    let noframes = mode == Mode::Page { noframes: true };
    let (tree, mut facts) = tokenizer.sink.builder.sink.finish_with(|tree, facts| {
        if noframes {
            let mut read = NoframesRead {
                caps,
                tick,
                stopped,
                allowance,
                used: &mut used,
            };
            if read_noframes(tree, facts, &mut read) {
                stopped = true;
            }
        }
    });
    facts.balanced = balanced;
    (
        Parsed {
            tree,
            facts,
            stopped,
        },
        used,
    )
}

/// What [`read_noframes`] reads within: the page's caps, its `tick`, whether the page's parse
/// stopped, the page's whole work allowance and the work spent so far (the page's parse, then
/// each content parse added).
struct NoframesRead<'a, 'b> {
    caps: &'a Caps,
    tick: &'a mut dyn FnMut() -> bool,
    stopped: bool,
    allowance: u64,
    used: &'b mut u64,
}

/// Hands one piece to the tokenizer and lets it run until the piece is used up, as
/// html5ever's own driver does (a `Script` result only pauses for a script runner, and
/// Rezzer runs none). The queue lives in the gate, so the gate can tell how far the tokenizer
/// has read.
fn feed(tokenizer: &Tokenizer<Gate>, piece: &str) {
    if piece.is_empty() {
        return;
    }
    let queue = &tokenizer.sink.queue;
    queue.push_back(StrTendril::from_slice(piece));
    while !matches!(tokenizer.feed(queue), TokenizerResult::Done) {}
}

/// What the debug check of one token's work needs from the token's start.
#[cfg(debug_assertions)]
struct TokenStart {
    parser: u64,
    sink: u64,
    open: u64,
    formatting: u64,
    pending: u64,
    /// Bytes of the token's own attributes, plus one per attribute.
    own: u64,
}

/// Passes tokens to html5ever's tree builder while the work stays within the cap, and caps
/// the attributes of formatting tags.
struct Gate {
    builder: TreeBuilder<Handle, Sink>,
    /// The tags as written, for a fragment ([`parse_fragment`]).
    balance: Option<RefCell<Balance>>,
    /// html5ever's work counter when this parse began (it counts per thread).
    parser_start: u64,
    /// The work allowed for the bytes fed so far.
    allowed: Cell<u64>,
    /// A cap stopped the reading (work or a list): tokens are dropped.
    closed: Cell<bool>,
    /// What the tree builder answered to the last start tag, for the pre-scan.
    switch: Cell<Switch>,
    caps: Caps,
    /// The tokenizer's input: what is left of the piece being fed.
    queue: BufferQueue,
    /// The offset in the text where the piece being fed ends.
    piece_end: Cell<usize>,
    text_len: u64,
    /// About where the last token ended: the offset the tokenizer had read to.
    token_end: Cell<u64>,
    /// About where the held-back table text began, while there is some.
    pending_from: Cell<Option<u64>>,
    /// Names of the start tags dropped near a list cap and not closed yet, for their end tags.
    dropped: RefCell<Vec<LocalName>>,
    /// The dropped container whose content is being skipped.
    skip: Cell<Option<Skip>>,
    /// Where dropped `table` names sit in `dropped`, oldest first.
    tables: RefCell<Vec<usize>>,
}

/// A dropped container whose content is skipped (see [`CONTAINERS`]).
struct Skip {
    name: LocalName,
    /// Open start tags of the same name, the container's own included.
    depth: u32,
    /// Where the container's start tag began.
    from: u64,
    /// The cap that dropped it.
    cap: &'static str,
    /// `svg` or `math`: their content is foreign, so no tag in it switches the tokenizer and
    /// `<![CDATA[` starts a CDATA section.
    foreign: bool,
    /// Inside a skipped `template`: the `svg` or `math` open in it, with its nesting count;
    /// its content is foreign too.
    inner: Option<(LocalName, u32)>,
}

impl Gate {
    /// The work of this parse so far: the sink's count and html5ever's.
    fn spent(&self) -> u64 {
        let parser = html5ever::work_steps().wrapping_sub(self.parser_start);
        self.builder.sink.spent().saturating_add(parser)
    }

    /// The offset in the text the tokenizer has read to: the end of the piece less what is
    /// left in the queue. The tokenizer holds a few characters of a token in progress, so this
    /// is exact to about one token. Constant work: the queue holds the rest of one piece in at
    /// most a few buffers.
    fn offset(&self) -> u64 {
        read_to(&self.queue, self.piece_end.get())
    }

    /// Closes the gate: no further token reaches the tree builder and the tree is frozen. The
    /// loss begins at `at`, the start of the token that was not let through, or earlier where
    /// table text that html5ever held back began (it is lost too).
    fn close(&self, cap: &'static str, value: u64, max: u64, at: u64) {
        let at = match self.pending_from.get() {
            Some(from) if self.builder.pending_table_text_len() > 0 => from.min(at),
            _ => at,
        };
        self.closed.set(true);
        self.builder
            .sink
            .stop(cap, value, max, at, self.text_len.saturating_sub(at));
    }

    /// The first of html5ever's lists that is longer than its cap, with its length and cap.
    /// Checked before every token, so a token starts with every list within its cap.
    fn list_over(&self) -> Option<(&'static str, u64, u64)> {
        let lists = [
            (
                "open_elements",
                self.builder.open_elements_len(),
                self.caps.max_open_elements,
            ),
            (
                "formatting_entries",
                self.builder.active_formatting_len(),
                self.caps.max_formatting_entries,
            ),
            (
                "pending_table_text",
                self.builder.pending_table_text_len(),
                self.caps.max_pending_table_text,
            ),
        ];
        lists
            .into_iter()
            .find(|&(_, len, cap)| len > cap)
            .map(|(name, len, cap)| (name, len as u64, cap as u64))
    }

    /// Drops a start tag near a list cap, and the end tag of the last dropped start tag. True
    /// when the token is dropped; `at` is where it starts.
    fn drop_tag(&self, token: &Token, at: u64) -> bool {
        let Token::TagToken(tag) = token else {
            return false;
        };
        let name = &*tag.name;
        if tag.kind == EndTag {
            let mut dropped = self.dropped.borrow_mut();
            if dropped.last().is_some_and(|d| *d == tag.name) {
                dropped.pop();
                let mut tables = self.tables.borrow_mut();
                if tables.last().is_some_and(|&i| i >= dropped.len()) {
                    tables.pop();
                }
                return true;
            }
            return false;
        }
        if VOID.contains(&name) || SWITCHES.contains(&name) {
            return false;
        }
        let open = self.builder.open_elements_len();
        let list = self.builder.active_formatting_len();
        // Back below the point where a table is kept: dropped tables left open are stale, and
        // the parts of a table kept from here on must not be dropped as theirs. Only the table
        // and table-part names go; other dropped names stay, so their end tags are still
        // dropped and do not close kept elements. The names after the oldest stale table are
        // looked at once: a later clear starts at a table dropped after them. So this is
        // constant work per token over the page.
        if open
            .saturating_add(list)
            .saturating_add(DROP_MARGIN + TABLE_SLOTS)
            <= self.caps.max_open_elements
        {
            let mut tables = self.tables.borrow_mut();
            if let Some(&first) = tables.first() {
                let mut dropped = self.dropped.borrow_mut();
                let kept: Vec<LocalName> = dropped
                    .drain(first..)
                    .filter(|d| &**d != "table" && !TABLE_PARTS.contains(&&**d))
                    .collect();
                dropped.extend(kept);
                tables.clear();
            }
        }
        let margin = if name == "table" {
            DROP_MARGIN + TABLE_SLOTS
        } else {
            DROP_MARGIN
        };
        // The parts of a dropped table go with it: html5ever ignores them outside a table, and
        // dropped, their end tags match and are dropped too, instead of each walking the stack.
        let in_dropped_table = TABLE_PARTS.contains(&name)
            && self
                .dropped
                .borrow()
                .last()
                .is_some_and(|d| &**d == "table" || TABLE_PARTS.contains(&&**d));
        let (cap, value, max) = if in_dropped_table
            || open.saturating_add(list).saturating_add(margin) > self.caps.max_open_elements
        {
            ("open_elements", open, self.caps.max_open_elements)
        } else if list >= self.caps.max_formatting_entries
            && (FORMATTING.contains(&name) || MARKERS.contains(&name))
        {
            ("formatting_entries", list, self.caps.max_formatting_entries)
        } else {
            return false;
        };
        self.builder
            .sink
            .cut_at(cap, value as u64, max as u64, at, 0, 1, 0);
        // HTML ignores the self-closing flag on a `template` (it is not void): `<template/>`
        // opens one.
        if tag.self_closing && name != "template" {
            return true;
        }
        if CONTAINERS.contains(&name) {
            self.skip.set(Some(Skip {
                name: tag.name.clone(),
                depth: 1,
                from: at,
                cap,
                foreign: name != "template",
                inner: None,
            }));
        } else {
            let mut dropped = self.dropped.borrow_mut();
            if name == "table" {
                self.tables.borrow_mut().push(dropped.len());
            }
            dropped.push(tag.name.clone());
        }
        true
    }

    /// Skips the content of a dropped container (see [`CONTAINERS`]) up to its matching end
    /// tag: the answer for a token inside it, or `None` when no container is being skipped or
    /// the token is the end of the text (then the skip ends and the token goes on). Constant
    /// work per token: one name comparison and a counter.
    fn skip_token(&self, token: &Token, at: u64) -> Option<TokenSinkResult<Handle>> {
        let mut skip = self.skip.take()?;
        match token {
            Token::TagToken(tag) if tag.name == skip.name => {
                if tag.kind == StartTag {
                    // A `template` opens even when written self-closing.
                    if !tag.self_closing || !skip.foreign {
                        skip.depth += 1;
                    }
                } else {
                    skip.depth -= 1;
                    // html5ever ends a template at its end tag even from inside foreign
                    // content, so the end tag is matched whatever `inner` says.
                    if skip.depth == 0 {
                        let end = self.token_end.get();
                        self.end_skip(&skip, end);
                        return Some(TokenSinkResult::Continue);
                    }
                }
            }
            // `svg` and `math` inside a skipped `template`: their content is foreign, as for a
            // skipped `svg` or `math`, so nothing in it switches the tokenizer and `<![CDATA[`
            // starts a CDATA section. Their nesting is counted by the outer name.
            Token::TagToken(tag) if !skip.foreign && skip.inner.is_some() => {
                if let Some((name, depth)) = &mut skip.inner
                    && tag.name == *name
                {
                    if tag.kind == StartTag {
                        if !tag.self_closing {
                            *depth += 1;
                        }
                    } else {
                        *depth -= 1;
                        if *depth == 0 {
                            skip.inner = None;
                        }
                    }
                }
            }
            Token::TagToken(tag)
                if !skip.foreign
                    && tag.kind == StartTag
                    && !tag.self_closing
                    && matches!(&*tag.name, "svg" | "math") =>
            {
                skip.inner = Some((tag.name.clone(), 1));
            }
            // Raw text tags in a skipped `template` still switch the tokenizer, as html5ever
            // would, so markup inside a skipped script stays raw text and is skipped as such.
            Token::TagToken(tag) if tag.kind == StartTag && !skip.foreign => {
                let (switch, result) = match &*tag.name {
                    "script" => (
                        Switch::Script,
                        TokenSinkResult::RawData(RawKind::ScriptData),
                    ),
                    "style" | "xmp" | "iframe" | "noembed" | "noframes" => {
                        (Switch::Raw, TokenSinkResult::RawData(RawKind::Rawtext))
                    }
                    "textarea" | "title" => {
                        (Switch::Raw, TokenSinkResult::RawData(RawKind::Rcdata))
                    }
                    "plaintext" => (Switch::Plaintext, TokenSinkResult::Plaintext),
                    _ => (Switch::Data, TokenSinkResult::Continue),
                };
                self.switch.set(switch);
                self.skip.set(Some(skip));
                return Some(result);
            }
            Token::EOFToken => {
                self.end_skip(&skip, at);
                return None;
            }
            _ => {}
        }
        self.skip.set(Some(skip));
        Some(TokenSinkResult::Continue)
    }

    /// Records the bytes a skip took, from its container's start tag to `end`.
    fn end_skip(&self, skip: &Skip, end: u64) {
        let max = match skip.cap {
            "open_elements" => self.caps.max_open_elements,
            _ => self.caps.max_formatting_entries,
        };
        self.builder.sink.cut_at(
            skip.cap,
            0,
            max as u64,
            skip.from,
            0,
            0,
            end.saturating_sub(skip.from),
        );
    }

    /// The counters and list lengths when a token starts, and the bytes of its own attributes.
    #[cfg(debug_assertions)]
    fn token_start(&self, token: &Token) -> TokenStart {
        let own = match token {
            Token::TagToken(tag) => tag
                .attrs
                .iter()
                .map(|a| (a.name.local.len() + a.value.len() + 1) as u64)
                .sum(),
            _ => 0,
        };
        TokenStart {
            parser: html5ever::work_steps(),
            sink: self.builder.sink.call_steps(),
            open: self.builder.open_elements_len() as u64,
            formatting: self.builder.active_formatting_len() as u64,
            pending: self.builder.pending_table_text_len() as u64,
            own,
        }
    }

    /// Checks that one token's counted work stayed within [`token_bound`] for the lengths it
    /// started with, and that it held back at most [`PIECES_PER_TOKEN`] pieces of table text.
    /// Every test and the fuzz target run this check after every token.
    #[cfg(debug_assertions)]
    fn check_token(&self, start: TokenStart) {
        let (parser, sink) = token_bound(start.open, start.formatting, start.pending, &self.caps);
        let did = html5ever::work_steps().wrapping_sub(start.parser);
        assert!(
            did <= parser,
            "one token took {did} html5ever steps, over its bound {parser} (stack {}, list {}, \
             held back {})",
            start.open,
            start.formatting,
            start.pending
        );
        let own = start.own.saturating_mul(COPY_STEPS_PER_BYTE + 1);
        let sank = self.builder.sink.call_steps().wrapping_sub(start.sink);
        assert!(
            sank <= sink.saturating_add(own),
            "one token took {sank} sink steps, over its bound {sink} + {own} (stack {}, list {}, \
             held back {})",
            start.open,
            start.formatting,
            start.pending
        );
        let pending = self.builder.pending_table_text_len() as u64;
        assert!(
            pending <= start.pending + PIECES_PER_TOKEN,
            "one token held back {} pieces of table text",
            pending - start.pending
        );
    }

    /// Keeps the first attributes of a formatting start tag within the count and byte caps.
    fn cap_formatting(&self, tag: &mut Tag) {
        let count = tag.attrs.len();
        let total: usize = tag
            .attrs
            .iter()
            .map(|a| a.name.local.len() + a.value.len())
            .sum();
        let (mut kept, mut bytes, mut over_count, mut over_bytes) = (0usize, 0usize, false, false);
        tag.attrs.retain(|a| {
            let b = a.name.local.len() + a.value.len();
            if kept >= self.caps.max_formatting_attrs {
                over_count = true;
                return false;
            }
            if bytes + b > self.caps.max_formatting_attr_bytes {
                over_bytes = true;
                return false;
            }
            kept += 1;
            bytes += b;
            true
        });
        let sink = &self.builder.sink;
        if over_count {
            sink.cut(
                "formatting_attrs",
                count as u64,
                self.caps.max_formatting_attrs as u64,
            );
        }
        if over_bytes {
            sink.cut(
                "formatting_attr_bytes",
                total as u64,
                self.caps.max_formatting_attr_bytes as u64,
            );
        }
    }
}

impl TokenSink for Gate {
    type Handle = Handle;

    fn process_token(&self, token: Token, line_number: u64) -> TokenSinkResult<Handle> {
        if self.closed.get() {
            return TokenSinkResult::Continue;
        }
        // The tags as written, before the gate drops any.
        if let Some(b) = &self.balance {
            b.borrow_mut().token(&token);
        }
        // The token began where the one before it ended.
        let at = self.token_end.get();
        self.token_end.set(self.offset());
        if let Some(result) = self.skip_token(&token, at) {
            return result;
        }
        let mut token = token;
        let mut start = false;
        let mut noframes = false;
        if let Token::TagToken(tag) = &mut token {
            debug_assert!(
                tag.attrs.len() <= self.caps.max_tag_attrs,
                "the pre-scan counted fewer attributes than the tokenizer"
            );
            start = tag.kind == StartTag;
            noframes = start && &*tag.name == "noframes";
            if start && FORMATTING.contains(&&*tag.name) {
                self.cap_formatting(tag);
            }
        }
        if let Some((cap, value, max)) = self.list_over() {
            self.close(cap, value, max, at);
            return TokenSinkResult::Continue;
        }
        let spent = self.spent();
        if spent > self.allowed.get() {
            self.close("work", spent, self.allowed.get(), at);
            return TokenSinkResult::Continue;
        }
        if self.drop_tag(&token, at) {
            return TokenSinkResult::Continue;
        }
        #[cfg(debug_assertions)]
        let before = self.token_start(&token);
        let result = self.builder.process_token(token, line_number);
        #[cfg(debug_assertions)]
        self.check_token(before);
        if self.builder.pending_table_text_len() == 0 {
            self.pending_from.set(None);
        } else if self.pending_from.get().is_none() {
            self.pending_from.set(Some(at));
        }
        if noframes && matches!(result, TokenSinkResult::RawData(_)) {
            // Its raw text starts where this start tag ends.
            self.builder.sink.raw_start(self.token_end.get());
        }
        if start {
            self.switch.set(match &result {
                TokenSinkResult::RawData(RawKind::ScriptData | RawKind::ScriptDataEscaped(_)) => {
                    Switch::Script
                }
                TokenSinkResult::RawData(_) => Switch::Raw,
                TokenSinkResult::Plaintext => Switch::Plaintext,
                _ => Switch::Data,
            });
        }
        result
    }

    fn end(&self) {
        if self.closed.get() {
            return;
        }
        // The last token may have grown a list past its cap; the end walks both lists.
        if let Some((cap, value, max)) = self.list_over() {
            self.close(cap, value, max, self.token_end.get());
            return;
        }
        self.builder.end();
    }

    fn adjusted_current_node_present_but_not_in_html_namespace(&self) -> bool {
        if self.closed.get() {
            return false;
        }
        // Inside a skipped `svg` or `math`, as html5ever would read it.
        let skip = self.skip.take();
        let foreign = skip.as_ref().map(|s| s.foreign || s.inner.is_some());
        self.skip.set(skip);
        foreign.unwrap_or_else(|| {
            self.builder
                .adjusted_current_node_present_but_not_in_html_namespace()
        })
    }
}

/// Reads the content of a frameset page's `noframes` elements as HTML (spec 12.6): the HTML
/// parser reads a `noframes` element's content as raw text, but in a frameset page it is the
/// only content a reader without frames sees, so it is the page's content. Each `noframes`
/// whose children are all text (as the HTML parser leaves them; an XHTML `noframes` holds
/// elements and its text is text) gets that text parsed as a page of its own and put in place
/// of it ([`Tree::graft`]), before the depth cap holds the tree. Nothing of the raw text stays
/// (markup is never shown as text). A content parse never reads `noframes` again, so the read
/// does not nest: a `noframes` inside the content stays raw text, which the hidden check
/// leaves out and counts ([`crate::Hidden::noframes_raw`]).
///
/// Bounds: the content parse gets the room the page's tree has left under `Caps::max_nodes`
/// (a hit is recorded as the page's `"nodes"` cap: the content is an in-order prefix), what
/// the page's work allowance has left after the page's parse and the content parses before it
/// (so a frameset page spends at most one allowance in all), and no depth cap of its own: the
/// page's depth cap holds the grafted content with the rest. The other cap hits of the
/// content parse are recorded at their place in the page: the offset where the `noframes`
/// text starts plus the hit's offset in that text (at most the true offset: the parser reads
/// a CR LF as one character), with no unread bytes at the page's end (the page itself was read
/// to its end); a `"work"` hit counts the steps of the whole page. `tick` is asked before each
/// content parse and between its pieces; after a stop the remaining `noframes` elements are
/// left empty, as all are when the page's parse was stopped. Returns true when `tick` stopped
/// it.
fn read_noframes(tree: &mut Tree, facts: &mut ParseFacts, r: &mut NoframesRead<'_, '_>) -> bool {
    if !crate::hidden::frameset_page(tree) {
        return false;
    }
    let mut found = Vec::new();
    let mut stack = vec![tree.document()];
    while let Some(n) = stack.pop() {
        crate::work::add(1);
        let raw = tree.element(n).is_some_and(|e| {
            e.ns == crate::Ns::Html
                && e.local == "noframes"
                && tree
                    .children(n)
                    .iter()
                    .all(|&c| matches!(tree.kind(c), crate::NodeKind::Text(_)))
        });
        if raw {
            found.push(n);
        } else {
            // Template contents and shadow roots are not entered: inert, or not this
            // tree's.
            stack.extend(tree.children(n).iter().rev().copied());
        }
    }
    let caps = r.caps;
    let max_nodes = caps.max_nodes.min(u32::MAX as usize);
    let mut stopped = r.stopped;
    for nf in found {
        let mut text = String::new();
        for &c in tree.children(nf) {
            if let crate::NodeKind::Text(t) = tree.kind(c) {
                crate::work::add(1 + t.len() as u64 / 64);
                text.push_str(t);
            }
        }
        if stopped || text.is_empty() {
            tree.graft(nf, Tree::new());
            continue;
        }
        if !(r.tick)() {
            stopped = true;
            tree.graft(nf, Tree::new());
            continue;
        }
        // The content's own document node is not copied.
        let room = max_nodes.saturating_sub(tree.len());
        let sub_caps = Caps {
            max_nodes: room.saturating_add(1),
            max_depth: u32::MAX,
            ..caps.clone()
        };
        let before = *r.used;
        let ceiling = r.allowance.saturating_sub(before);
        let (sub, spent) = parse_html_within(
            &text,
            &sub_caps,
            &mut *r.tick,
            ceiling,
            Mode::Page { noframes: false },
        );
        *r.used = before.saturating_add(spent);
        stopped |= sub.stopped;
        facts.comments = facts.comments.saturating_add(sub.facts.comments);
        facts.parse_errors = facts.parse_errors.saturating_add(sub.facts.parse_errors);
        let start = tree.raw_starts.get(&nf).copied();
        for hit in &sub.facts.cut {
            if hit.cap == "nodes" {
                // What the whole page would have made: the page's tree and the content's
                // nodes besides its document.
                let asked = (tree.len() as u64).saturating_add(hit.value.saturating_sub(1));
                crate::record(&mut facts.cut, "nodes", asked, max_nodes as u64);
            } else {
                let (value, max) = if hit.cap == "work" {
                    (
                        before.saturating_add(hit.value),
                        before.saturating_add(hit.max),
                    )
                } else {
                    (hit.value, hit.max)
                };
                let at = hit.at.and_then(|a| start.map(|s| s.saturating_add(a)));
                crate::record_at(
                    &mut facts.cut,
                    hit.cap,
                    value,
                    max,
                    at,
                    0,
                    hit.dropped,
                    hit.skipped,
                );
            }
        }
        tree.graft(nf, sub.tree);
    }
    stopped
}

/// The parser that built a page's tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParserUsed {
    /// html5ever.
    Html,
    /// xml5ever, on a well-formed XHTML page.
    Xml,
    /// xml5ever stopped at an XML error and the page was read again with html5ever, whose
    /// tree is used. `errors` counts the errors up to and in the token that stopped the XML
    /// read. The read stops at the first one, so this is at most one per prefix lookup and
    /// per namespace declaration of that token and one for its end tag:
    /// `2 * max_tag_attrs + 2`.
    XmlThenHtml { errors: u32 },
}

impl ParserUsed {
    /// `html`, `xml` or `xml-then-html`.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Html => "html",
            Self::Xml => "xml",
            Self::XmlThenHtml { .. } => "xml-then-html",
        }
    }
}

/// Parses a page with the parser spec 4.3 chooses: xml5ever when `xml` (see
/// [`crate::wants_xml`]), html5ever otherwise, and html5ever again when the XML read stops at
/// an XML error (a parse error, a prefix over [`Caps::max_xml_prefix_bytes`], or elements
/// still open at the end of the text). Before either parser, the DOCTYPE's internal subset is
/// blanked (its bytes become spaces, so offsets into the text stay the same) and
/// [`ParseFacts::subset_dropped`] set: no entity of it is expanded and none of its text
/// reaches the tree.
///
/// Both parses share one work budget, the allowance of [`parse_html`] for the page: the
/// fallback keeps its per-byte allowance but may not spend more than what the XML read left
/// of the whole page's allowance, so a page cannot double its allowance by failing the XML
/// read. On the HTML path, a frameset page's `noframes` text is parsed once more within what
/// the same allowance has left (see [`parse_html`]). A cap or a stopped `tick` during the XML
/// read is no XML error: its tree is kept.
pub fn parse_page(
    text: &str,
    xml: bool,
    caps: &Caps,
    tick: &mut dyn FnMut() -> bool,
) -> (Parsed, ParserUsed) {
    let prolog = crate::prolog::prolog(text);
    let blanked = crate::prolog::without_subset(text, &prolog);
    let dropped = blanked.is_some();
    let text = blanked.as_deref().unwrap_or(text);
    if !xml {
        let mut parsed = parse_html(text, caps, tick);
        parsed.facts.subset_dropped = dropped;
        return (parsed, ParserUsed::Html);
    }
    let run = crate::xml::parse_xml(text, caps, tick);
    let Some(errors) = run.errors else {
        let mut parsed = run.parsed;
        parsed.facts.subset_dropped = dropped;
        return (parsed, ParserUsed::Xml);
    };
    let page = caps
        .max_work_per_byte
        .saturating_mul(text.len() as u64)
        .saturating_add(WORK_ALLOWANCE);
    let (mut parsed, _) = parse_html_within(
        text,
        caps,
        tick,
        page.saturating_sub(run.spent),
        Mode::Page { noframes: true },
    );
    parsed.facts.subset_dropped = dropped;
    if let Some(hit) = run.prefix_hit {
        crate::record_at(
            &mut parsed.facts.cut,
            hit.cap,
            hit.value,
            hit.max,
            hit.at,
            hit.unread,
            hit.dropped,
            hit.skipped,
        );
    }
    (parsed, ParserUsed::XmlThenHtml { errors })
}

/// The offset in the text a tokenizer has read to: `piece_end` less what is left in its
/// queue. Constant work: the queue holds the rest of one piece in at most a few buffers.
pub(crate) fn read_to(queue: &BufferQueue, piece_end: usize) -> u64 {
    let mut rest = Vec::new();
    while let Some(buf) = queue.pop_front() {
        rest.push(buf);
    }
    let left: usize = rest.iter().map(|b| b.len()).sum();
    for buf in rest.into_iter().rev() {
        queue.push_front(buf);
    }
    piece_end.saturating_sub(left) as u64
}

/// The end of the next piece: `step` bytes moved back to a character boundary, or forward to
/// the end of the first character when that is longer than `step`.
pub(crate) fn piece_end(s: &str, step: usize) -> usize {
    if s.len() <= step {
        return s.len();
    }
    let mut end = step;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    if end == 0 {
        end = step;
        while !s.is_char_boundary(end) {
            end += 1;
        }
    }
    end
}
