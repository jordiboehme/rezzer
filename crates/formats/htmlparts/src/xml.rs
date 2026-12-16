// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Chunked parsing of XHTML through xml5ever into the same capped [`Tree`], with a gate
//! that stops the read at the first XML error so the caller can read the page as HTML.

use std::cell::Cell;

use markup5ever::TokenizerResult;
use markup5ever::buffer_queue::BufferQueue;
use markup5ever::tendril::StrTendril;
use xml5ever::tokenizer::{ProcessResult, Tag, Token, TokenSink, XmlTokenizer, XmlTokenizerOpts};
use xml5ever::tree_builder::{XmlTreeBuilder, XmlTreeBuilderOpts};

use crate::parse::{MAX_PIECE, Parsed, WORK_ALLOWANCE, piece_end, read_to};
use crate::scan::Stop;
use crate::sink::{COPY_STEPS_PER_BYTE, Handle, Sink};
use crate::xmlscan::XmlScan;
use crate::{CapHit, Caps, record_at};

/// Namespace scopes a lookup may visit besides one per open element: the bottom scope with
/// the predefined `xml` and `xmlns` prefixes, the scope of the tag being processed, and one
/// that an empty `script` tag before the root leaves without an open element (xml5ever keeps
/// its scope). The gate holds the scope stack to this many above the open elements.
const EXTRA_SCOPES: usize = 3;

/// Keys a scope holds besides the tag's own declarations: the bottom scope has the default
/// namespace and the `xml` and `xmlns` prefixes.
const PREDEFINED_KEYS: u64 = 3;

/// Sink calls per step of the end tag's walks. Reason: a step of the walk over the stack asks
/// the sink for one element's name, a round of `pop_until` asks for the current node's name and
/// pops it; the third call is spare.
const SINK_CALLS_PER_STEP: u64 = 3;

/// Sink steps of one token besides those per counted step and per attribute byte: an empty
/// `script` makes and appends an element and pops it, a start tag makes and appends one, and
/// text or a comment appends once; 16 per element made, twice, covers each with room.
const SINK_STEPS_PER_TOKEN: u64 = 32;

/// Keys compared in a search of a `BTreeMap` of `entries` keys: the formula of xml5ever's
/// counter (`vendor/xml5ever/src/work.rs`), so the bound and the count agree.
fn keys_compared(entries: u64) -> u64 {
    let mut height = 1u64;
    let mut least = 11u64;
    while least <= entries {
        height += 1;
        least = least.saturating_mul(6).saturating_add(5);
    }
    entries.min(11u64.saturating_mul(height))
}

/// The most counted work one token can add on the XML path, from the open elements and the
/// namespace scopes when it starts: `(parser, sink)`. Not included: 8 steps per attribute byte
/// of the token itself (copied into the tree).
fn token_bound(open: u64, scopes: u64, caps: &Caps) -> (u64, u64) {
    let attrs = caps.max_tag_attrs as u64;
    let prefix = caps.max_xml_prefix_bytes as u64;
    // A scope holds at most the declarations of one tag, plus the predefined keys; one search
    // of it compares at most `keys_compared` keys, each up to the prefix's bytes.
    let scope = 1u64.saturating_add(
        keys_compared(attrs.saturating_add(PREDEFINED_KEYS))
            .saturating_mul(prefix.saturating_add(1)),
    );
    // The tag name and every prefixed attribute look up their prefix through every scope.
    let lookups = attrs
        .saturating_add(1)
        .saturating_mul(scopes)
        .saturating_mul(scope);
    // Each declaration searches the tag's own scope twice (the check and the insert).
    let declarations = attrs.saturating_mul(2).saturating_mul(scope);
    // An end tag walks the stack and pops to its element; an empty `script` pushes itself
    // first.
    let walks = open.saturating_add(2).saturating_mul(2);
    // The tokenizer's duplicate check and the moves of namespace declarations, before the
    // token reaches the gate: at most `attrs * attrs` together.
    let tokenizer = attrs.saturating_mul(attrs);
    let parser = lookups
        .saturating_add(declarations)
        .saturating_add(walks)
        .saturating_add(tokenizer);
    // The lookups ask the sink nothing; the walks ask it about each element; every failed
    // lookup or declaration and a mismatched end tag report one error.
    let errors = attrs.saturating_mul(2).saturating_add(2);
    let sink = SINK_CALLS_PER_STEP
        .saturating_mul(walks)
        .saturating_add(errors)
        .saturating_add(SINK_STEPS_PER_TOKEN);
    (parser, sink)
}

/// The most counted work one token can add on the XML path once the gate has let it through,
/// under `caps`: the gate keeps the open elements within [`Caps::max_open_elements`] and the
/// namespace scopes within that plus 3, the pre-scan keeps a tag within
/// [`Caps::max_tag_attrs`] attributes, and the gate stops the read at a prefix longer than
/// [`Caps::max_xml_prefix_bytes`]. A token does at most `max_tag_attrs + 1` prefix lookups,
/// each through every scope; a scope search compares at most 33 keys for 259 keys (11 per
/// level of the standard B-tree), each up to the prefix's bytes. Not included: 8 steps per
/// attribute byte of the token itself. With the default caps this is about 1.15 G steps
/// (HTML's [`crate::token_work_bound`] is about 0.8 G). It is a bound in steps, not in time.
pub fn xml_token_work_bound(caps: &Caps) -> u64 {
    let open = caps.max_open_elements as u64;
    let (parser, sink) = token_bound(open, open.saturating_add(EXTRA_SCOPES as u64), caps);
    parser.saturating_add(sink)
}

/// How an XML read ended.
pub(crate) struct XmlRun {
    pub parsed: Parsed,
    /// The read stopped at an XML error: the errors up to and in the token that stopped it.
    pub errors: Option<u32>,
    /// The counted work of the read (xml5ever's counter and the sink's), for the page budget.
    pub spent: u64,
    /// The prefix cap stopped the read (it counts as an XML error).
    pub prefix_hit: Option<CapHit>,
}

/// Parses `text` as XML within `caps`, with the same pieces, tick, pre-scan and work cap as
/// [`crate::parse_html`]. The gate stops the read at the first XML error: a parse error the
/// tokenizer or the tree builder reports, a prefix over [`Caps::max_xml_prefix_bytes`], or
/// elements still open at the end of a text read whole. A cap or a stopped tick is no error:
/// the tree built so far is kept, as on the HTML path.
pub(crate) fn parse_xml(text: &str, caps: &Caps, tick: &mut dyn FnMut() -> bool) -> XmlRun {
    let gate = XmlGate {
        builder: XmlTreeBuilder::new(Sink::new(caps), XmlTreeBuilderOpts::default()),
        parser_start: xml5ever::work_steps(),
        allowed: Cell::new(WORK_ALLOWANCE),
        closed: Cell::new(false),
        errors: Cell::new(None),
        gate_errors: Cell::new(0),
        prefix_hit: Cell::new(None),
        complete: Cell::new(false),
        caps: caps.clone(),
        queue: BufferQueue::default(),
        piece_end: Cell::new(0),
        text_len: text.len() as u64,
        token_end: Cell::new(0),
    };
    let tokenizer = XmlTokenizer::new(gate, XmlTokenizerOpts::default());
    let bytes = text.as_bytes();
    let mut scan = XmlScan::new(caps.max_tag_attrs as u64);
    let step = caps.chunk_bytes.clamp(1, MAX_PIECE);
    let mut fed = 0usize;
    let mut stopped = false;
    'pieces: while fed < text.len() {
        let limit = fed + piece_end(&text[fed..], step);
        while fed < limit {
            let (to, stop) = scan.advance(bytes, limit);
            let to = to.max(fed);
            let gate = &tokenizer.sink;
            gate.allowed.set(
                caps.max_work_per_byte
                    .saturating_mul(to as u64)
                    .saturating_add(WORK_ALLOWANCE),
            );
            gate.piece_end.set(to);
            feed(&tokenizer, &text[fed..to]);
            fed = to;
            if gate.closed.get() {
                break 'pieces;
            }
            if let Stop::TooMany { attrs } = stop {
                gate.builder.sink.cut_at(
                    "tag_attrs",
                    attrs,
                    caps.max_tag_attrs as u64,
                    to as u64,
                    (text.len() - to) as u64,
                    0,
                    0,
                );
                // The read stops here; what the tokenizer still holds is no XML error.
                gate.closed.set(true);
                break 'pieces;
            }
        }
        if fed < text.len() && !tick() {
            stopped = true;
            tokenizer.sink.closed.set(true);
            break;
        }
    }
    let gate = &tokenizer.sink;
    if !gate.closed.get() {
        gate.complete.set(true);
    }
    tokenizer.end();
    let spent = tokenizer.sink.spent();
    let errors = tokenizer.sink.errors.get();
    let prefix_hit = tokenizer.sink.prefix_hit.get();
    // In XHTML `noframes` and `noembed` hold elements and text, never raw text: their
    // content is read as it is.
    let (tree, facts) = tokenizer.sink.builder.sink.finish_with(|tree, _| {
        tree.mark_read_as_markup();
    });
    XmlRun {
        parsed: Parsed {
            tree,
            facts,
            stopped,
        },
        errors,
        spent,
        prefix_hit,
    }
}

/// Hands one piece to the tokenizer and lets it run until the piece is used up; a `Script`
/// result only pauses for a script runner, and Rezzer runs none.
fn feed(tokenizer: &XmlTokenizer<XmlGate>, piece: &str) {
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
    scopes: u64,
    /// Bytes of the token's own attributes (prefixes included), plus one per attribute.
    own: u64,
}

/// Passes tokens to xml5ever's tree builder while the read is well-formed XML and within the
/// caps.
struct XmlGate {
    builder: XmlTreeBuilder<Handle, Sink>,
    /// xml5ever's work counter when this parse began (it counts per thread).
    parser_start: u64,
    /// The work allowed for the bytes fed so far.
    allowed: Cell<u64>,
    /// The reading stopped (an error, a cap or the tick): tokens are dropped.
    closed: Cell<bool>,
    /// The read stopped at an XML error, with the errors counted up to then.
    errors: Cell<Option<u32>>,
    /// Errors the gate saw itself (the tokenizer's, the prefix cap, open elements at the end).
    gate_errors: Cell<u32>,
    prefix_hit: Cell<Option<CapHit>>,
    /// The whole text was fed with no stop, so elements open at its end are an error.
    complete: Cell<bool>,
    caps: Caps,
    queue: BufferQueue,
    piece_end: Cell<usize>,
    text_len: u64,
    /// About where the last token ended: the offset the tokenizer had read to.
    token_end: Cell<u64>,
}

impl XmlGate {
    /// The work of this parse so far: the sink's count and xml5ever's.
    fn spent(&self) -> u64 {
        let parser = xml5ever::work_steps().wrapping_sub(self.parser_start);
        self.builder.sink.spent().saturating_add(parser)
    }

    /// Stops the read at an XML error. The count is the gate's own errors plus those the tree
    /// builder reported to the sink, all from this token or before it.
    fn fail(&self, gate_errors: u32) {
        let total = self
            .gate_errors
            .get()
            .saturating_add(gate_errors)
            .saturating_add(self.builder.sink.parse_errors());
        self.gate_errors
            .set(self.gate_errors.get().saturating_add(gate_errors));
        self.errors.set(Some(total));
        self.closed.set(true);
    }

    /// Stops the read at a cap: the tree is frozen and the hit recorded with where the loss
    /// begins.
    fn close(&self, cap: &'static str, value: u64, max: u64, at: u64) {
        self.closed.set(true);
        self.builder
            .sink
            .stop(cap, value, max, at, self.text_len.saturating_sub(at));
    }

    /// The longest prefix of the tag, of its attributes and of the names it declares with
    /// `xmlns:NAME`: each is compared as a string in the scopes xml5ever searches.
    fn longest_prefix(tag: &Tag) -> usize {
        let own = tag.name.prefix.as_ref().map_or(0, |p| p.len());
        tag.attrs
            .iter()
            .map(|a| match &a.name.prefix {
                Some(p) if &**p == "xmlns" => p.len().max(a.name.local.len()),
                Some(p) => p.len(),
                None => 0,
            })
            .fold(own, usize::max)
    }

    #[cfg(debug_assertions)]
    fn token_start(&self, token: &Token) -> TokenStart {
        let own = match token {
            Token::Tag(tag) => tag
                .attrs
                .iter()
                .map(|a| {
                    // The sink copies the prefix and its colon too.
                    let prefix = a.name.prefix.as_ref().map_or(0, |p| p.len() + 1);
                    (prefix + a.name.local.len() + a.value.len() + 1) as u64
                })
                .sum(),
            _ => 0,
        };
        TokenStart {
            parser: xml5ever::work_steps(),
            sink: self.builder.sink.call_steps(),
            open: self.builder.open_elements_len() as u64,
            scopes: self.builder.namespace_depth() as u64,
            own,
        }
    }

    /// Checks that one token's counted work stayed within [`token_bound`] for the lengths it
    /// started with. Every test and the fuzz target run this check after every token.
    #[cfg(debug_assertions)]
    fn check_token(&self, start: TokenStart) {
        let (parser, sink) = token_bound(start.open, start.scopes, &self.caps);
        let did = xml5ever::work_steps().wrapping_sub(start.parser);
        assert!(
            did <= parser,
            "one token took {did} xml5ever steps, over its bound {parser} (stack {}, scopes {})",
            start.open,
            start.scopes
        );
        let own = start.own.saturating_mul(COPY_STEPS_PER_BYTE + 1);
        let sank = self.builder.sink.call_steps().wrapping_sub(start.sink);
        assert!(
            sank <= sink.saturating_add(own),
            "one token took {sank} sink steps, over its bound {sink} + {own} (stack {}, scopes {})",
            start.open,
            start.scopes
        );
    }
}

impl TokenSink for XmlGate {
    type Handle = Handle;

    fn process_token(&self, token: Token) -> ProcessResult<Handle> {
        if self.closed.get() {
            return ProcessResult::Continue;
        }
        let at = self.token_end.get();
        self.token_end
            .set(read_to(&self.queue, self.piece_end.get()));
        match &token {
            Token::ParseError(_) => {
                self.fail(1);
                return ProcessResult::Continue;
            }
            Token::EndOfFile if self.complete.get() && self.builder.open_elements_len() > 0 => {
                // Elements still open at the end of the text: the page is cut short.
                self.fail(1);
                return ProcessResult::Continue;
            }
            Token::Tag(tag) => {
                debug_assert!(
                    tag.attrs.len() <= self.caps.max_tag_attrs,
                    "the XML pre-scan counted fewer attributes than the tokenizer"
                );
                let longest = Self::longest_prefix(tag);
                if longest > self.caps.max_xml_prefix_bytes {
                    let mut cut = Vec::new();
                    record_at(
                        &mut cut,
                        "xml_prefix_bytes",
                        longest as u64,
                        self.caps.max_xml_prefix_bytes as u64,
                        Some(at),
                        0,
                        0,
                        0,
                    );
                    self.prefix_hit.set(cut.pop());
                    self.fail(1);
                    return ProcessResult::Continue;
                }
            }
            _ => {}
        }
        let open = self.builder.open_elements_len();
        let scopes = self.builder.namespace_depth();
        let max = self.caps.max_open_elements;
        if open > max || scopes > max.saturating_add(EXTRA_SCOPES) {
            self.close("open_elements", open as u64, max as u64, at);
            return ProcessResult::Continue;
        }
        let spent = self.spent();
        if spent > self.allowed.get() {
            self.close("work", spent, self.allowed.get(), at);
            return ProcessResult::Continue;
        }
        #[cfg(debug_assertions)]
        let before = self.token_start(&token);
        let result = self.builder.process_token(token);
        #[cfg(debug_assertions)]
        self.check_token(before);
        if self.builder.sink.parse_errors() > 0 {
            self.fail(0);
            return ProcessResult::Continue;
        }
        result
    }

    fn end(&self) {
        if self.closed.get() {
            return;
        }
        self.builder.end();
    }
}
