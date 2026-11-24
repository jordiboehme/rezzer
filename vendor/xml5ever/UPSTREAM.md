# Work counter: a possible upstream change

Not sent upstream. This note is for deciding later whether to offer it, together with the
same change in html5ever (vendor/html5ever/UPSTREAM.md).

## What it adds

A module `xml5ever::work` with one public function, `work_steps() -> u64`. It returns a
per-thread count that only grows. The parser adds to it:

- one step per element it visits in the end tag's walk over the stack of open elements
  (`tag_in_open_elems`), one per round of `pop_until`, and one per element popped at the end;
- when a prefix is looked up (the tag name, every prefixed attribute): one step per namespace
  scope visited from the top of the scope stack, plus one step per key compared in the scope
  and per byte of the prefix compared (two prefixes that are not the same atom are compared as
  strings);
- the same for the two searches of a namespace declaration (the "already defined" check and
  the insert);
- one step per attribute compared in the tokenizer's duplicate attribute check, and one per
  attribute moved when a namespace declaration is inserted in front of the tag's attributes.

It also adds two accessors on `XmlTreeBuilder`: `open_elements_len()` and
`namespace_depth()`, the lengths of the stack of open elements and of the namespace scopes a
lookup may visit (both O(1)).

Linear work (reading characters, emitting tokens) is not counted. Nothing else changes.

## Why

A program that parses untrusted XML needs to bound the time a document can take. Measured on
2026-11-24 with xml5ever 0.40.0 in a release build:

- Deep nesting: every tag looks up its prefix (or the default namespace) in the scope of every
  open element, from the top down. Unprefixed names are only found at the bottom, so `<a>`
  repeated n times costs n * n / 2 scope visits. 120 KB of `<a>` took 0.76 s; time per byte
  grew 3.4 times for 4 times the input, while the tree sink saw a constant number of calls
  per byte. A caller cannot see this work at all.
- End tags under a deep stack: each end tag walks the whole stack to see whether it closes
  anything, also when it closes nothing, so `</b>` repeated costs the depth each time.
- One tag with k attributes: the duplicate check compares each attribute with all earlier
  ones, and each namespace declaration is inserted at the front: k * k / 2 each.

A cap checked between tokens does not bound the work inside one token: one tag deep in the
document does work proportional to the depth. With the two lengths a caller stops feeding
once the stack is longer than a limit, and with a limit on the attributes per tag every walk
in a token touches a bounded number of entries.

## Shape for an upstream version

As for html5ever: a per-parser counter (a `Cell<u64>` in `XmlTreeBuilder` and
`XmlTokenizer`) would fit upstream better than a thread-local one. A better fix for the
lookups would keep one map from prefix to a stack of namespaces, so a lookup costs the same at
any depth; the duplicate check could use a set.
