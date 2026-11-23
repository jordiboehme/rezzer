// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Chunked parsing of HTML text through html5ever into the capped [`Tree`].

use std::cell::Cell;

use html5ever::TokenizerResult;
use html5ever::buffer_queue::BufferQueue;
use html5ever::tendril::StrTendril;
use html5ever::tokenizer::{Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts};
use html5ever::tree_builder::{TreeBuilder, TreeBuilderOpts, TreeSink};

use crate::sink::{Handle, Sink};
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
/// short page cannot earn by its bytes, and the token in progress when the cap is reached
/// finishes its scope walks. Measured: an empty page takes 21 steps, `<p>x` 39, a short page
/// with a title 68; the token in progress at a closed gate took at most about 2,000 steps
/// over in the hostile tests (its walks cover html5ever's stack, which the gate keeps to a
/// few thousand elements). 64 Ki steps covers both with a wide margin and is below a
/// millisecond of work.
pub const WORK_ALLOWANCE: u64 = 1 << 16;

/// Parses `text` as an HTML document (scripting off, so `noscript` holds markup; declarative
/// shadow roots kept) into a tree within `caps`. The text is fed in pieces of
/// `caps.chunk_bytes` cut at a character boundary; `tick` is called between two pieces, and
/// when it returns false nothing more is fed: the tree built so far is returned (the parser
/// still closes its open elements) with `stopped` set.
///
/// html5ever's own scope checks walk its whole stack of open elements, so deep nesting makes
/// its work grow with the square of the input, and one piece alone could take minutes. The
/// tokens therefore pass a gate: once the counted work passes `max_work_per_byte` times the
/// bytes fed so far plus [`WORK_ALLOWANCE`], no further token reaches the tree builder, the
/// tree is frozen as it is and `CapHit "work"` is recorded; nothing more is fed. The total
/// work stays linear in the input.
pub fn parse_html(text: &str, caps: &Caps, tick: &mut dyn FnMut() -> bool) -> Parsed {
    let opts = TreeBuilderOpts {
        scripting_enabled: false,
        iframe_srcdoc: false,
        ..TreeBuilderOpts::default()
    };
    let gate = Gate {
        builder: TreeBuilder::new(Sink::new(caps), opts),
        allowed: Cell::new(WORK_ALLOWANCE),
        closed: Cell::new(false),
    };
    let tokenizer = Tokenizer::new(gate, TokenizerOpts::default());
    let queue = BufferQueue::default();
    let step = caps.chunk_bytes.clamp(1, MAX_PIECE);
    let mut fed = 0u64;
    let mut rest = text;
    let mut stopped = false;
    while !rest.is_empty() {
        let end = piece_end(rest, step);
        fed = fed.saturating_add(end as u64);
        let allowed = caps
            .max_work_per_byte
            .saturating_mul(fed)
            .saturating_add(WORK_ALLOWANCE);
        tokenizer.sink.allowed.set(allowed);
        queue.push_back(StrTendril::from_slice(&rest[..end]));
        // As html5ever's own driver does: a `Script` result only pauses for a script runner,
        // and Rezzer runs none.
        while !matches!(tokenizer.feed(&queue), TokenizerResult::Done) {}
        rest = &rest[end..];
        if tokenizer.sink.closed.get() {
            break;
        }
        if !rest.is_empty() && !tick() {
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

/// Passes tokens to html5ever's tree builder while the work stays within the cap.
struct Gate {
    builder: TreeBuilder<Handle, Sink>,
    /// The work allowed for the bytes fed so far.
    allowed: Cell<u64>,
    /// The work cap was reached: tokens are dropped.
    closed: Cell<bool>,
}

impl TokenSink for Gate {
    type Handle = Handle;

    fn process_token(&self, token: Token, line_number: u64) -> TokenSinkResult<Handle> {
        if self.closed.get() {
            return TokenSinkResult::Continue;
        }
        let spent = self.builder.sink.spent();
        if spent > self.allowed.get() {
            self.closed.set(true);
            self.builder.sink.stop_for_work(spent, self.allowed.get());
            return TokenSinkResult::Continue;
        }
        self.builder.process_token(token, line_number)
    }

    fn end(&self) {
        if !self.closed.get() {
            self.builder.end();
        }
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
