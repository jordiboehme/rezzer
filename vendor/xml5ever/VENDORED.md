# Vendored xml5ever

- Crate: xml5ever 0.40.0 from crates.io, MIT OR Apache-2.0 (LICENSE-MIT, LICENSE-APACHE).
- Copyright: Copyright (c) 2014 The html5ever Project Developers
- Source: the published package `xml5ever-0.40.0.crate`, SHA-256
  `73290529dc9bc6c6155bf77fdd70ce0061f98ad387586aa3104cddab29206961` (the checksum in
  Cargo.lock before the patch entry), upstream git commit
  `a193ea7f2492d1e51eb32955a09c241345348dba`.
- Copied whole and unchanged, byte for byte as published (its benchmark data included).
- Used through `[patch.crates-io]` in the workspace and fuzz manifests. The directory is
  excluded from the workspace, so its own examples and benches are not built.
- Why: the HTML reader reads XHTML with xml5ever, and xml5ever does work that grows faster
  than the input on hostile pages without telling anyone (task A6). The patch below adds a
  work counter, as for html5ever (vendor/html5ever/VENDORED.md).
- Patch: the diff from the unchanged copy (commit f15f3834) to this directory. It adds a work
  counter, `xml5ever::work` with `work_steps()`, its own per-thread count (xml5ever does not
  depend on html5ever, so the two counters are read and added by the caller). It counts one
  step per element visited in the end tag's walk over the stack of open elements
  (`tag_in_open_elems`), per round of `pop_until` and per element popped at the end, one step
  per namespace scope visited when a prefix is looked up (`find_uri` through
  `NamespaceMap::get`) plus one step per key and per prefix byte compared in that scope (see
  `scope_cost` in `src/work.rs`), the same for the check and the insert of a namespace
  declaration, one step per attribute compared in the tokenizer's duplicate attribute check
  and one per attribute moved when a namespace declaration is put in front of the tag's
  attributes. `XmlTreeBuilder::open_elements_len()` and `XmlTreeBuilder::namespace_depth()`
  return the lengths of the two stacks. No other change: the parse result is the same.
  UPSTREAM.md describes it as a possible upstream change.
- On a bump: vendor the new version unchanged in one commit, then apply the patch
  (`git diff f15f3834 -- vendor/xml5ever/src`, the counter and the fix below) again.
- Fix (its own commit, `fix(html): accept every character reference XML allows in
  xml5ever`): numeric character references are checked against XML 1.0's `Char` production
  instead of the HTML rules, and C1 controls are no longer replaced. UPSTREAM.md describes it
  as an upstream bug fix. A bump must keep it until upstream fixes it.
