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
- the attributes compared when the Noah's Ark check compares two tags;
- one step per attribute compared in the tokenizer's duplicate attribute check.

Linear work (reading characters, emitting tokens) is not counted. Nothing else changes.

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

## Shape for an upstream version

A per-parser counter would fit upstream better than a thread-local one. For example, a
`Cell<u64>` in `TreeBuilder` and in `Tokenizer`, with `work_steps(&self)` on both, or a
counter passed in through `TreeBuilderOpts` and `TokenizerOpts`. The places that count
would stay the same.
