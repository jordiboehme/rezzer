// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Chunked parsing of HTML text through html5ever into the capped [`Tree`].

use std::cell::Cell;

use html5ever::TokenizerResult;
use html5ever::buffer_queue::BufferQueue;
use html5ever::tendril::StrTendril;
use html5ever::tokenizer::states::RawKind;
use html5ever::tokenizer::{
    StartTag, Tag, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts,
};
use html5ever::tree_builder::{TreeBuilder, TreeBuilderOpts, TreeSink};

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
    /// An internal DTD subset was dropped before parsing (XHTML only; false here).
    pub subset_dropped: bool,
    /// The caps that were reached, each once.
    pub cut: Vec<CapHit>,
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
const MAX_PIECE: usize = 1 << 30;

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

/// The most counted work one token can add, from the lengths of html5ever's stack of open
/// elements and list of active formatting elements when the token starts: `(parser, sink)`.
/// Not included: 8 steps per attribute byte of the token itself, the children the sink moves
/// and its child scans (see [`parse_html`]).
fn token_bound(open: u64, formatting: u64, caps: &Caps) -> (u64, u64) {
    // A token adds at most one entry to the list (an element or a marker) and pushes at most
    // the list's elements (reconstruction) plus the implied ones on the stack.
    let list = formatting.saturating_add(1);
    let stack = open.saturating_add(list).saturating_add(IMPLIED_ELEMENTS);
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
    // Reconstruction: per entry one stack walk to see if it is open, one for the insertion
    // place of its new element and one step more.
    let reconstruct = list.saturating_mul(3).saturating_mul(walk);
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
    let parser = adoption
        .saturating_add(reconstruct)
        .saturating_add(OTHER_WALKS.saturating_mul(walk))
        .saturating_add(noahs_ark)
        .saturating_add(tag);
    // Elements made: up to 4 per outer adoption run, one per reopened entry, the implied ones
    // and the token's own. All but the last are formatting elements, whose attributes the gate
    // caps; the token's own attributes are not part of this bound.
    let made = ADOPTION_CALLS
        .saturating_mul(32)
        .saturating_add(list)
        .saturating_add(IMPLIED_ELEMENTS);
    let per_element = STEPS_PER_ELEMENT
        .saturating_add(attrs)
        .saturating_add(COPY_STEPS_PER_BYTE.saturating_mul(bytes));
    let sink = SINK_CALLS_PER_STEP
        .saturating_mul(parser)
        .saturating_add(made.saturating_mul(per_element));
    (parser, sink)
}

/// The most counted work one token can add once the gate has let it through, under `caps`:
/// the gate's check before each token keeps html5ever's stack of open elements within
/// [`Caps::max_open_elements`] and its list of active formatting elements within
/// [`Caps::max_formatting_entries`], so every walk and every shift in the token is bounded,
/// and so is the number of them. Not included, as they are not bounded by the caps: 8 steps per
/// attribute byte of the token itself, the children the sink moves to a new parent and its
/// child scans (see [`parse_html`]). With the default caps this is about 0.4 G steps: a few
/// hundred milliseconds at the very worst, once per page, as the gate closes right after.
pub fn token_work_bound(caps: &Caps) -> u64 {
    let (parser, sink) = token_bound(
        caps.max_open_elements as u64,
        caps.max_formatting_entries as u64,
        caps,
    );
    parser.saturating_add(sink)
}

/// The elements html5ever keeps in its list of active formatting elements.
const FORMATTING: [&str; 14] = [
    "a", "b", "big", "code", "em", "font", "i", "nobr", "s", "small", "strike", "strong", "tt", "u",
];

/// Parses `text` as an HTML document (scripting off, so `noscript` holds markup; declarative
/// shadow roots kept) into a tree within `caps`. The text is fed in pieces of about
/// `caps.chunk_bytes`, cut at a character boundary; `tick` is called between two pieces, and
/// when it returns false nothing more is fed: the tree built so far is returned (the parser
/// still closes its open elements) with `stopped` set.
///
/// Work bound. The work is counted in two places: the sink counts its calls (and 8 steps per
/// attribute byte it copies), and html5ever counts the elements it visits in walks over its
/// stack of open elements and its list of active formatting elements (markers included), the
/// entries it moves in them, and the attributes and attribute bytes it compares, through the
/// work counter of the vendored html5ever (`vendor/html5ever/VENDORED.md`). Before each token
/// reaches the tree builder, the gate checks three things: the stack is at most
/// [`Caps::max_open_elements`] long, the list at most [`Caps::max_formatting_entries`], and
/// the counted work at most `max_work_per_byte` times the bytes fed so far plus
/// [`WORK_ALLOWANCE`]. When one fails, no further token reaches the tree builder, nothing
/// more is fed, the tree is frozen as it is and the failed check is recorded as a
/// [`CapHit`] (`"open_elements"`, `"formatting_entries"` or `"work"`).
///
/// Proven bound: the count stays at most `max_work_per_byte * bytes + WORK_ALLOWANCE` plus
/// the work of the one token in progress when the gate closes plus the tokenizer's checks
/// for the rest of the piece. The token's work is:
/// - at most [`token_work_bound`]`(caps)`, a function of the two list caps and the
///   formatting attribute caps alone. The token starts with a stack of at most O =
///   `max_open_elements` and a list of at most F = `max_formatting_entries` entries; inside
///   it, the list grows by at most one entry and the stack by at most the list's elements
///   (reconstruction) and 4 implied elements, so every walk and every shift touches at most
///   W = O + 2F + 6 entries. The costliest part is the adoption agency: at most 2 calls of 8
///   runs, whose inner loops together take at most S + 32 steps (S = O + F + 5, the stack:
///   each step but 4 per run removes a node), each step a list walk and two shifts, plus 170
///   other walks per call. Reconstruction adds 3 walks per entry, other rules 64 walks, the
///   Noah's Ark check one comparison of two tags per entry, and the tokenizer's duplicate
///   check `max_tag_attrs`^2 / 2. So html5ever's part is at most
///   2 * (2 * S + 234) * W + (3 * (F + 1) + 64) * W + 2 * (F + 1) * C + `max_tag_attrs`^2 / 2,
///   with C = (A + B) * (1 + ceil(log2(A + 1))) + B the count for one side of a comparison
///   (A = [`Caps::max_formatting_attrs`], B = [`Caps::max_formatting_attr_bytes`]):
///   quadratic in the caps, but a constant for a page. The sink adds at most 3 calls per counted step and at most
///   `16 + max_formatting_attrs + 8 * max_formatting_attr_bytes` steps per element it makes,
///   for at most 2 * 32 + F + 5 elements. With the default caps this is about 0.42 G steps;
///   the adoption probe at the full stack (4,096 elements) goes 3.1 M over. A debug check
///   after every token holds each token to this bound for the lengths it started with, so
///   every test and the fuzz target check it.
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
/// The tokenizer's checks for the rest of the piece are at most `max_tag_attrs` per
/// attribute, because the byte pre-scan ([`crate::scan`]) stops the page before a tag with
/// more attributes. The pre-scan is needed for that alone: the tokenizer compares each
/// attribute with all earlier ones of the same tag before the tag reaches the gate, so one
/// tag with k attributes would cost k * k / 2 steps that no check between tokens could stop.
/// Every counted step is constant real work: a walk step, a moved entry, or one attribute or
/// byte compared. Memory: the attribute bytes in the tree are at most 1/8 of the count; text
/// is copied once.
pub fn parse_html(text: &str, caps: &Caps, tick: &mut dyn FnMut() -> bool) -> Parsed {
    let opts = TreeBuilderOpts {
        scripting_enabled: false,
        iframe_srcdoc: false,
        ..TreeBuilderOpts::default()
    };
    let gate = Gate {
        builder: TreeBuilder::new(Sink::new(caps), opts),
        parser_start: html5ever::work_steps(),
        allowed: Cell::new(WORK_ALLOWANCE),
        closed: Cell::new(false),
        switch: Cell::new(Switch::Data),
        caps: caps.clone(),
    };
    let tokenizer = Tokenizer::new(gate, TokenizerOpts::default());
    let queue = BufferQueue::default();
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
                    .saturating_add(WORK_ALLOWANCE),
            );
            feed(&tokenizer, &queue, &text[fed..to]);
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
                    gate.builder
                        .sink
                        .cut("tag_attrs", attrs, caps.max_tag_attrs as u64);
                    break 'pieces;
                }
            }
        }
        if fed < text.len() && !tick() {
            stopped = true;
            break;
        }
    }
    tokenizer.end();
    let (tree, facts) = tokenizer.sink.builder.sink.finish();
    Parsed {
        tree,
        facts,
        stopped,
    }
}

/// Hands one piece to the tokenizer and lets it run until the piece is used up, as
/// html5ever's own driver does (a `Script` result only pauses for a script runner, and
/// Rezzer runs none).
fn feed(tokenizer: &Tokenizer<Gate>, queue: &BufferQueue, piece: &str) {
    if piece.is_empty() {
        return;
    }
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
    /// Bytes of the token's own attributes, plus one per attribute.
    own: u64,
}

/// Passes tokens to html5ever's tree builder while the work stays within the cap, and caps
/// the attributes of formatting tags.
struct Gate {
    builder: TreeBuilder<Handle, Sink>,
    /// html5ever's work counter when this parse began (it counts per thread).
    parser_start: u64,
    /// The work allowed for the bytes fed so far.
    allowed: Cell<u64>,
    /// The work cap was reached: tokens are dropped.
    closed: Cell<bool>,
    /// What the tree builder answered to the last start tag, for the pre-scan.
    switch: Cell<Switch>,
    caps: Caps,
}

impl Gate {
    /// The work of this parse so far: the sink's count and html5ever's.
    fn spent(&self) -> u64 {
        let parser = html5ever::work_steps().wrapping_sub(self.parser_start);
        self.builder.sink.spent().saturating_add(parser)
    }

    /// Closes the gate: no further token reaches the tree builder and the tree is frozen.
    fn close(&self, cap: &'static str, value: u64, max: u64) {
        self.closed.set(true);
        self.builder.sink.stop(cap, value, max);
    }

    /// The first of html5ever's two lists that is longer than its cap, with its length and
    /// cap. Checked before every token, so a token starts with both lists within their caps.
    fn list_over(&self) -> Option<(&'static str, u64, u64)> {
        let open = self.builder.open_elements_len();
        if open > self.caps.max_open_elements {
            return Some((
                "open_elements",
                open as u64,
                self.caps.max_open_elements as u64,
            ));
        }
        let formatting = self.builder.active_formatting_len();
        if formatting > self.caps.max_formatting_entries {
            return Some((
                "formatting_entries",
                formatting as u64,
                self.caps.max_formatting_entries as u64,
            ));
        }
        None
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
            own,
        }
    }

    /// Checks that one token's counted work stayed within [`token_bound`] for the lengths it
    /// started with. Every test and the fuzz target run this check after every token.
    #[cfg(debug_assertions)]
    fn check_token(&self, start: TokenStart) {
        let (parser, sink) = token_bound(start.open, start.formatting, &self.caps);
        let did = html5ever::work_steps().wrapping_sub(start.parser);
        assert!(
            did <= parser,
            "one token took {did} html5ever steps, over its bound {parser} (stack {}, list {})",
            start.open,
            start.formatting
        );
        let own = start.own.saturating_mul(COPY_STEPS_PER_BYTE + 1);
        let sank = self.builder.sink.call_steps().wrapping_sub(start.sink);
        assert!(
            sank <= sink.saturating_add(own),
            "one token took {sank} sink steps, over its bound {sink} + {own} (stack {}, list {})",
            start.open,
            start.formatting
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
        let mut token = token;
        let mut start = false;
        if let Token::TagToken(tag) = &mut token {
            debug_assert!(
                tag.attrs.len() <= self.caps.max_tag_attrs,
                "the pre-scan counted fewer attributes than the tokenizer"
            );
            start = tag.kind == StartTag;
            if start && FORMATTING.contains(&&*tag.name) {
                self.cap_formatting(tag);
            }
        }
        if let Some((cap, value, max)) = self.list_over() {
            self.close(cap, value, max);
            return TokenSinkResult::Continue;
        }
        let spent = self.spent();
        if spent > self.allowed.get() {
            self.close("work", spent, self.allowed.get());
            return TokenSinkResult::Continue;
        }
        #[cfg(debug_assertions)]
        let before = self.token_start(&token);
        let result = self.builder.process_token(token, line_number);
        #[cfg(debug_assertions)]
        self.check_token(before);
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
            self.close(cap, value, max);
            return;
        }
        self.builder.end();
    }

    fn adjusted_current_node_present_but_not_in_html_namespace(&self) -> bool {
        !self.closed.get()
            && self
                .builder
                .adjusted_current_node_present_but_not_in_html_namespace()
    }
}

/// The end of the next piece: `step` bytes moved back to a character boundary, or forward to
/// the end of the first character when that is longer than `step`.
fn piece_end(s: &str, step: usize) -> usize {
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
