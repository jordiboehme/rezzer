// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Chunked parsing of HTML text through html5ever into the capped [`Tree`].

use std::cell::Cell;

use html5ever::TokenizerResult;
use html5ever::buffer_queue::BufferQueue;
use html5ever::interface::Tracer;
use html5ever::tendril::StrTendril;
use html5ever::tokenizer::states::RawKind;
use html5ever::tokenizer::{
    StartTag, Tag, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts,
};
use html5ever::tree_builder::{TreeBuilder, TreeBuilderOpts, TreeSink};

use crate::scan::{Scan, Stop, Switch};
use crate::sink::{CAPTION, CELL, Handle, MARKER_CLASSES, OBJECT, Sink, TEMPLATE};
use crate::tree::Tree;
use crate::{CapHit, Caps, probe};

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
/// short page cannot earn by its bytes: an empty page takes 21 steps, `<p>x` 39, a short page
/// with a title 68. 64 Ki steps covers that with a wide margin and is below a millisecond of
/// work.
pub const WORK_ALLOWANCE: u64 = 1 << 16;

/// How often html5ever's adoption agency may walk the list of active formatting elements for
/// one formatting end tag (or `nobr` start tag): its outer loop runs at most 8 times, and
/// each run looks for the element by name back to the last marker.
const ADOPTION_WALKS: u64 = 8;

/// Steps charged per entry of the formatting list for a formatting start tag, on top of the
/// attributes compared: html5ever compares the new tag with each entry back to the last
/// marker (name, then a clone and sort of both attribute lists when the names match), may
/// remove one entry (Noah's Ark clause) and, for `a`, looks for an open `a` first.
const ENTRY_STEPS: u64 = 3;

/// Attribute value bytes compared per step when html5ever compares two formatting tags.
/// Reason: a byte comparison is far cheaper than a sink call; 64 bytes per step keeps the
/// charge for ordinary links near one step per entry.
const COMPARE_BYTES_PER_STEP: u64 = 64;

/// Walks of the whole formatting list (`position_in_active_formatting`) per handle in one
/// adoption agency run: step 13 makes one per node between the furthest block and the
/// formatting element; those are list entries (at most the handles, in each of the 8 outer
/// runs) or nodes removed from the stack (at most the handles, across all runs). Steps 1 and
/// 18 and the misnested `a` check add 3 more per token.
const POSITION_WALKS_PER_HANDLE: u64 = ADOPTION_WALKS + 1;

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
/// Work bound. html5ever does work Rezzer does not see directly: its scope checks walk the
/// stack of open elements (seen as `elem_name` and `same_node` sink calls), its tokenizer
/// compares every attribute name with the earlier ones of the same tag, and its tree builder
/// walks the list of active formatting elements for formatting tags. All three are charged
/// to one count: the sink counts its calls, a byte pre-scan ([`crate::scan`]) charges the
/// attribute checks before a piece is fed, and the token gate charges each formatting tag
/// with an upper bound of the list walks: the handles html5ever holds, counted through
/// `trace_handles`, bound the list's element entries, and [`Gate::marker_bound`] bounds its
/// markers, which have no handle; both times the per-entry cost and the number of walks. Attribute bytes copied into the tree are
/// charged 8 steps per byte. Once the count passes `max_work_per_byte` times the bytes fed so
/// far plus [`WORK_ALLOWANCE`], no further token reaches the tree builder, nothing more is fed,
/// the tree is frozen as it is and `CapHit "work"` is recorded.
///
/// Proven bound: the count stays at most `max_work_per_byte * bytes + WORK_ALLOWANCE` plus
/// the work of the one token in progress when the gate closes. That token's work is at most a
/// constant number of walks of html5ever's open-element stack and formatting list, both
/// bounded by the elements made so far, which the node cap and the input bound; so the total
/// is linear in the input. The real work behind each counted step is bounded by a constant
/// (attribute comparisons by the 16 attributes and 4 KiB of a formatting tag). Memory: the
/// attribute bytes in the tree are at most 1/8 of the count; text is copied once.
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
        switch: Cell::new(Switch::Data),
        max_tag_attrs: caps.max_tag_attrs,
        max_formatting_attrs: caps.max_formatting_attrs,
        max_formatting_attr_bytes: caps.max_formatting_attr_bytes,
        formatting_attrs_seen: Cell::new(0),
        clears: Cell::new(0),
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
            let charge = scan.take_charge();
            let allowed = caps
                .max_work_per_byte
                .saturating_mul(to as u64)
                .saturating_add(WORK_ALLOWANCE);
            gate.allowed.set(allowed);
            let spent = gate.builder.sink.spent().saturating_add(charge);
            if spent > allowed {
                // The tokenizer's attribute checks in this piece would pass the cap: the piece
                // is not fed.
                gate.close(spent, allowed);
                break 'pieces;
            }
            gate.builder.sink.charge(charge);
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

/// Counts the handles html5ever holds (document, open elements, formatting list entries,
/// head, form and context element) and, among them, the open elements per marker class
/// (formatting list entries are formatting elements, never of a marker class, so those are
/// exactly the open marker elements).
struct Census<'s> {
    sink: &'s Sink,
    handles: Cell<u64>,
    open: Cell<[u64; MARKER_CLASSES]>,
}

impl Tracer for Census<'_> {
    type Handle = Handle;

    fn trace_handle(&self, node: &Handle) {
        self.handles.set(self.handles.get() + 1);
        if let Some(class) = self.sink.marker_class(node) {
            let mut open = self.open.get();
            open[class] += 1;
            self.open.set(open);
        }
    }
}

/// Passes tokens to html5ever's tree builder while the work stays within the cap, caps the
/// attributes of formatting tags and charges their list walks.
struct Gate {
    builder: TreeBuilder<Handle, Sink>,
    /// The work allowed for the bytes fed so far.
    allowed: Cell<u64>,
    /// The work cap was reached: tokens are dropped.
    closed: Cell<bool>,
    /// What the tree builder answered to the last start tag, for the pre-scan.
    switch: Cell<Switch>,
    max_tag_attrs: usize,
    max_formatting_attrs: usize,
    max_formatting_attr_bytes: usize,
    /// The most attributes of a formatting tag passed so far: an upper bound of the
    /// attributes of every entry in html5ever's formatting list.
    formatting_attrs_seen: Cell<u64>,
    /// Tokens during which html5ever surely cleared the formatting list to a marker (see
    /// [`Gate::marker_bound`]).
    clears: Cell<u64>,
}

impl Gate {
    fn close(&self, spent: u64, allowed: u64) {
        self.closed.set(true);
        self.builder.sink.stop_for_work(spent, allowed);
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
            if kept >= self.max_formatting_attrs {
                over_count = true;
                return false;
            }
            if bytes + b > self.max_formatting_attr_bytes {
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
                self.max_formatting_attrs as u64,
            );
        }
        if over_bytes {
            sink.cut(
                "formatting_attr_bytes",
                total as u64,
                self.max_formatting_attr_bytes as u64,
            );
        }
    }

    /// Traces the handles html5ever holds, charging one step per handle and per marker the
    /// trace steps over (bounded by [`Gate::marker_bound`]). Returns the count and the open
    /// elements per marker class.
    fn census(&self) -> (u64, [u64; MARKER_CLASSES]) {
        let census = Census {
            sink: &self.builder.sink,
            handles: Cell::new(0),
            open: Cell::new([0; MARKER_CLASSES]),
        };
        self.builder.trace_handles(&census);
        let handles = census.handles.get();
        probe::list_handles(handles);
        // The trace also steps over every marker on the formatting list.
        let markers = self.marker_bound();
        probe::markers(markers);
        self.builder.sink.charge(handles.saturating_add(markers));
        (handles, census.open.get())
    }

    /// An upper bound of the markers on html5ever's list of active formatting elements.
    ///
    /// Markers are list entries without a handle, so `trace_handles` does not see them, yet
    /// `position_in_active_formatting` walks them. From html5ever 0.40.1's source:
    /// - A marker is pushed only together with an element of a marker class: `template`
    ///   (rules.rs 257-262, both the declarative shadow and the plain path), `applet`,
    ///   `marquee`, `object` in body (766-773), `caption` in table (1042-1048), `td` and `th`
    ///   in row (1305-1310). Every HTML element of these names is made on one of these paths,
    ///   so the markers ever pushed are at most `made`, the elements of these classes the
    ///   sink was asked to make (kept or dead).
    /// - A marker leaves the list only through `clear_active_formatting_to_marker`, which
    ///   removes entries up to and including the last marker. Every call comes right after
    ///   html5ever popped an element of a marker class in the same step (close the cell, the
    ///   `td` and `th` end tags, the end of a caption, of a template, of `applet`, `marquee`,
    ///   `object`). Every open element of a marker class had its marker pushed, and a clear
    ///   pops at least one such element and removes one marker, so markers >= open marker
    ///   elements holds throughout; hence every clear finds a marker and removes exactly one.
    /// - So markers = pushed - clears <= made - (clears this gate is sure of). The gate is sure
    ///   of a clear when, during one token, an open `td`/`th`, `caption` or `template` left
    ///   the stack, or an `applet`/`marquee`/`object` left it during its own end tag. These
    ///   leave the stack only on those clearing paths: html5ever's other pops cannot reach
    ///   them (`pop_until` for `table`, `select` and the table contexts runs in modes where
    ///   such an element above the target would have set the cell, caption or template
    ///   mode; the "any other end tag" walk and the adoption agency stop at these elements,
    ///   which are special and scope boundaries; the frameset truncation needs frameset-ok,
    ///   which all of them clear; the foreign end-tag truncation removes foreign elements
    ///   only). An `applet`, `marquee` or `object` popped any other way (foster-parented in a
    ///   table and popped with it) leaks its marker: it is never credited, so it stays in the
    ///   bound. At most one clear is credited per token, which can only make the bound higher.
    fn marker_bound(&self) -> u64 {
        let made: u64 = self.builder.sink.markers_made().iter().sum();
        made.saturating_sub(self.clears.get())
    }

    /// Whether a token can make html5ever clear the formatting list to a marker.
    fn may_clear(tag: &Tag) -> bool {
        let name = &*tag.name;
        if tag.kind == StartTag {
            matches!(
                name,
                "caption" | "col" | "colgroup" | "tbody" | "td" | "tfoot" | "th" | "thead" | "tr"
            )
        } else {
            matches!(
                name,
                "td" | "th"
                    | "tr"
                    | "tbody"
                    | "tfoot"
                    | "thead"
                    | "table"
                    | "caption"
                    | "template"
                    | "applet"
                    | "marquee"
                    | "object"
            )
        }
    }

    /// Charges the walks html5ever makes over its formatting list for this tag. The list
    /// is private; the handles html5ever holds bound its element entries, and
    /// [`Gate::marker_bound`] its markers.
    fn charge_formatting(&self, tag: &Tag) {
        let (handles, _) = self.census();
        let start = tag.kind == StartTag;
        let per_entry = if start {
            let attrs = tag.attrs.len() as u64;
            let bytes: u64 = tag.attrs.iter().map(|a| a.value.len() as u64).sum();
            let compare = ENTRY_STEPS
                + attrs
                + self.formatting_attrs_seen.get()
                + bytes / COMPARE_BYTES_PER_STEP;
            self.formatting_attrs_seen
                .set(self.formatting_attrs_seen.get().max(attrs));
            if &*tag.name == "nobr" {
                compare + ADOPTION_WALKS
            } else {
                compare
            }
        } else {
            ADOPTION_WALKS
        };
        let mut charge = handles.saturating_mul(per_entry);
        // The adoption agency (formatting end tags, `a` and `nobr` start tags) walks the
        // whole list, markers included, at most POSITION_WALKS_PER_HANDLE * handles + 3
        // times.
        if !start || matches!(&*tag.name, "a" | "nobr") {
            let walks = handles
                .saturating_mul(POSITION_WALKS_PER_HANDLE)
                .saturating_add(3);
            let markers = self.marker_bound().saturating_mul(walks);
            probe::markers(markers);
            charge = charge.saturating_add(markers);
        }
        self.builder.sink.charge(charge);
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
        let mut clear_check = None;
        if let Token::TagToken(tag) = &mut token {
            debug_assert!(
                tag.attrs.len() <= self.max_tag_attrs,
                "the pre-scan counted fewer attributes than the tokenizer"
            );
            start = tag.kind == StartTag;
            if FORMATTING.contains(&&*tag.name) {
                if start {
                    self.cap_formatting(tag);
                }
                self.charge_formatting(tag);
            }
            if Self::may_clear(tag) {
                let object_end =
                    tag.kind != StartTag && matches!(&*tag.name, "applet" | "marquee" | "object");
                clear_check = Some((
                    self.census().1,
                    self.builder.sink.markers_made(),
                    object_end,
                ));
            }
        }
        let spent = self.builder.sink.spent();
        if spent > self.allowed.get() {
            self.close(spent, self.allowed.get());
            return TokenSinkResult::Continue;
        }
        let result = self.builder.process_token(token, line_number);
        if let Some((open_before, made_before, object_end)) = clear_check {
            let (_, open_after) = self.census();
            let made_after = self.builder.sink.markers_made();
            // Elements of a class that left the stack during this token.
            let left = |c: usize| open_before[c] + (made_after[c] - made_before[c]) > open_after[c];
            if left(CELL) || left(CAPTION) || left(TEMPLATE) || (object_end && left(OBJECT)) {
                self.clears.set(self.clears.get() + 1);
            }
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
