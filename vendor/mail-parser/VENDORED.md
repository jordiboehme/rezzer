# Vendored mail-parser

- Crate: mail-parser 1.0.1 from crates.io, Apache-2.0 OR MIT (LICENSES/Apache-2.0.txt,
  LICENSES/MIT.txt).
- Copyright: Copyright (C) 2020, Stalwart Labs LLC
- Source: the published package `mail-parser-1.0.1.crate`, SHA-256
  `3d4ea9311ef3ca6189aa85c5f984bd47b2f12079bcabae28917d900ab26c9ecc` (the checksum in
  Cargo.lock), upstream git commit `a56d5f1dc0050a9de123df926081e436334ba9e5`
  (`.cargo_vcs_info.json`).
- Nothing left out: every file of the package is here byte for byte, its own `.gitignore`
  included (its `Cargo.lock` is added in spite of that `.gitignore`).
- Used through `[patch.crates-io]` in the workspace and fuzz manifests. The directory is
  excluded from the workspace, so its own tests, examples and benches are not built.
- Patch: the diff from commit 27aecdf2 (the unchanged copy) to this directory. It adds a
  budget for the boundary searches that opening a multipart starts
  (`MessageParser::boundary_search_factor`, default the depth limit, and the new
  `PartFlags::SEARCH_LIMIT`) and a count of the bytes those searches read
  (`mail_parser::work::work_steps()`); without it, crafted input made the parse read the rest
  of the input once per multipart part (UPSTREAM.md). No memo or search was changed, so the
  parse result is the same until the budget is spent. A second commit adds the header block
  cap `MessageParser::max_header_bytes` (unlimited by default) and
  `PartFlags::HEADER_LIMIT`; a third adds the fixed floor of the search budget
  (`MessageParser::boundary_search_floor`, 4 MiB); a fourth adds the cap on the header
  bytes of the whole message, `MessageParser::max_total_header_bytes` (unlimited by
  default).
- Check: `vendor/mail-parser-diff` dumps the part trees (every part with its parent, kind,
  offsets, flags, encoding, content type, boundary and children; every message with its body
  lists) for this package's `resources/` folder, 84 hostile shapes and 300,000 generated
  messages (seed 0x9e3779b97f4a7c15), with the default parser and with mimeparts' settings.
  Build it once as is (the published crate) and once with
  `--config 'patch.crates-io.mail-parser.path="../mail-parser"'`, and diff the outputs.
  On 2026-11-24, before the floor: 300,304 lines, identical except 25 of the hostile shapes
  (5 or more sibling multiparts before a far delimiter, S1 and S2 in UPSTREAM.md), where
  the patched build cut with `search_limit`. Over the corpus and the generated messages, all
  boundary searches together read at most 3.2 bytes per input byte and at most 10,655 bytes
  for one input. With the 4 MiB floor all 300,304 lines are identical: none of these inputs
  reaches the budget; the 4 MiB shapes in mimeparts' tests still do.
- On a bump: vendor the new version unchanged in one commit, then apply the patch again
  (`git diff 27aecdf2 -- vendor/mail-parser/src`).
- After any mail-parser bump, rerun the differential harness (the check above) before the
  bump is merged.
