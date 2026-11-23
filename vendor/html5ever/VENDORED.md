# Vendored html5ever

- Crate: html5ever 0.40.1 from crates.io, MIT OR Apache-2.0 (LICENSE-MIT, LICENSE-APACHE).
- Source: the published package `html5ever-0.40.1.crate`, SHA-256
  `456a1a377e608e555d22ddab27ac0114bc7a7b4199078108e34c2aeae6c9b130` (the checksum in
  Cargo.lock), upstream git commit `d7232d746d3112f08926d169591576bd12fe2fdf`.
- Left out: `data/bench/` (benchmark inputs, never built here).
- Used through `[patch.crates-io]` in the workspace and fuzz manifests. The directory is
  excluded from the workspace, so its own tests, examples and benches are not built.
- Patch (one commit, one diff against the copy above): a work counter, `html5ever::work`
  with `work_steps()`. It adds one step per element visited in every walk over the stack of
  open elements and the list of active formatting elements, one per entry moved when these
  lists are shifted, the attributes compared in the Noah's Ark check, and one per attribute
  compared in the tokenizer's duplicate attribute check. No other change: the parse result
  is the same (checked on the ten pages of the web-text spike corpus and on generated pages;
  `crates/formats/htmlparts/tests/tree.rs` pins the generated ones). UPSTREAM.md describes
  it as a possible upstream change.
- On a bump: vendor the new version unchanged in one commit, then apply the patch again.
