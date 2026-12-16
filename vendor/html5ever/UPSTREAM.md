# Work counter: a possible upstream change

Not sent upstream. This note is for deciding later whether to offer it.

## What it adds

A module `html5ever::work` with one public function, `work_steps() -> u64`. It returns a
per-thread count that only grows. The parser adds to it:

- one step per element it visits in a walk over the stack of open elements (scope checks,
  pops, implied end tags, the foster parenting search, the insertion mode reset, the "any
  other end tag" walk, the adoption agency);
- one step per entry it visits in the list of active formatting elements (reconstruction,
  the search for a formatting element, the Noah's Ark check, the clear to the last marker,
  `trace_handles`), markers included;
- one step per entry moved when it removes from or inserts into these lists;
- when the Noah's Ark check compares two tags: one step per attribute and per byte of its
  name and value on both sides, with the attributes and name bytes counted once more per
  round of the sort (about log2 of the attribute count). Bytes, not attributes, because two
  near-equal values of a few KiB each are compared byte by byte: counting one step per
  attribute let one step stand for up to 4 KiB of work. Bytes and not blocks of bytes, so
  every step stays a small constant amount of work;
- one step per attribute compared in the tokenizer's duplicate attribute check.

It also adds three accessors on `TreeBuilder`: `open_elements_len()` and
`active_formatting_len()`, the current lengths of the two lists, and
`pending_table_text_len()`, the number of pieces of text held back in the "in table text"
insertion mode (all O(1)).

Linear work (reading characters, emitting tokens) is not counted.

## A second change: `shadowrootmode` without case

The tree builder compares the value of a `template`'s `shadowrootmode` attribute with
`open` and `closed` without ASCII case (`eq_ignore_ascii_case`), as the HTML standard says
for this enumerated attribute. Upstream compares it exactly, so `shadowrootmode=OPEN`
attaches no shadow root. This is a plain bug fix and could be offered on its own. Nothing
else changes.

## Why

A program that parses untrusted HTML needs to bound the time a page can take. Several of
html5ever's algorithms do work that grows faster than the input on hostile pages: deep
nesting (scope checks walk the whole stack), formatting tags with distinct attributes (the
Noah's Ark check walks the whole list), markers left on the list by foster-parented
`object` elements (the adoption agency walks past them), and one tag with many attributes
(the duplicate check). Rezzer stops feeding a page when its work per input byte passes a
cap. Without the counter, a caller can only estimate this work from outside, through the
`TreeSink` calls and `trace_handles`. Those estimates either miss work (markers have no
handle) or charge too much on normal deep pages.

A cap checked between tokens does not bound the work inside one token. One `</b>` can make
the adoption agency remove every node between the formatting element and the furthest
block from the middle of the stack, one at a time, each removal shifting the nodes above
it: R x D work for one token, quadratic in the input. With the two lengths a caller stops
feeding once a list is longer than a limit. Every walk and every shift in a token then
touches at most a bounded number of entries, and a token does a bounded number of them, so
the work of one token is bounded by a constant.

Text in a table is a third case. In the "in table text" mode each character token is stored
without work, and the next other token inserts all stored pieces at once. Each piece goes
through reconstruction and foster parenting, which walk the stack. The tokenizer makes one
token per character reference, newline and NUL, so `x&amp;` repeated makes two pieces per six
bytes, and under a deep stack one token can then do work proportional to the stack times the
whole run of text. With `pending_table_text_len()` a caller also stops before the number of
stored pieces passes a limit, and the work of one token stays bounded.

## Shape for an upstream version

A per-parser counter would fit upstream better than a thread-local one. For example, a
`Cell<u64>` in `TreeBuilder` and in `Tokenizer`, with `work_steps(&self)` on both, or a
counter passed in through `TreeBuilderOpts` and `TokenizerOpts`. The places that count
would stay the same. The three accessors would fit upstream as they are; an option in
`TreeBuilderOpts` that makes the tree builder itself stop at given lengths would be another
way.
