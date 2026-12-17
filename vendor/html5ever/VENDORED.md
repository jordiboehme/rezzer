# Vendored html5ever

- Crate: html5ever 0.40.1 from crates.io, MIT OR Apache-2.0 (LICENSE-MIT, LICENSE-APACHE).
- Copyright: Copyright (c) 2014 The html5ever Project Developers
- Source: the published package `html5ever-0.40.1.crate`, SHA-256
  `456a1a377e608e555d22ddab27ac0114bc7a7b4199078108e34c2aeae6c9b130` (the checksum in
  Cargo.lock), upstream git commit `d7232d746d3112f08926d169591576bd12fe2fdf`.
- Left out: `data/bench/` (benchmark inputs, never built here).
- Used through `[patch.crates-io]` in the workspace and fuzz manifests. The directory is
  excluded from the workspace, so its own tests, examples and benches are not built.
- Patch: the diff from commit 88fb2a0a (the unchanged copy) to this directory, made in the
  commits named here: 32d8a42c adds a work counter, `html5ever::work` with `work_steps()`,
  5a56aa03 adds the two list length accessors and counts compared attribute bytes, the next
  commit adds `TreeBuilder::pending_table_text_len()`, and 305d2d73 compares the
  `shadowrootmode` value without ASCII case. The counter adds one step per element visited in
  every walk over the stack of open elements and the list of active formatting elements, one
  per entry moved when these lists are shifted, in the Noah's Ark check one per attribute and
  per name and value byte compared (see `compare_cost` in `src/work.rs`), and one per
  attribute compared in the tokenizer's duplicate attribute check.
  `TreeBuilder::open_elements_len()` and `TreeBuilder::active_formatting_len()` return the
  lengths of the two lists, and `TreeBuilder::pending_table_text_len()` the number of pieces
  of table text held back. These three do not change the parse result (checked on the ten
  pages of the web-text spike corpus and on generated pages;
  `crates/formats/htmlparts/tests/tree.rs` pins the generated ones). The `shadowrootmode`
  change does, as the HTML standard says for this enumerated attribute: upstream compares the
  value exactly, so `OPEN` attached no shadow root. No other change. UPSTREAM.md describes
  both as possible upstream changes.
- On a bump: vendor the new version unchanged in one commit, then apply the patch
  (`git diff 88fb2a0a -- vendor/html5ever/src`) again.
