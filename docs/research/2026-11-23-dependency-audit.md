# Dependency audit, 2026-11-23

Branch `chore/deps-0.2.0`, made from the integration branch `fix/pdf-code-blocks` at 37bd401f.
Part 1a of Task 1 of the 0.2.0 dependency update: the crates. Facts only; no code or pin was
changed. Part 1b (CI, tools and baselines) adds its own sections.

Method: every exact pin in the workspace table of `Cargo.toml`, in the member crates and in
`fuzz/Cargo.toml` was checked on 2026-11-23 against the crates.io API (`/api/v1/crates/<name>`
and its versions, with a generic User-Agent): newest version, release date, `rust_version` (the
`rust-version` of the crate's own Cargo.toml as published), yanked flag and licence. The
repository push date and archive state come from the GitHub API, advisories from
`rustsec/advisory-db`. Changelogs were read from the pin to the target (CHANGELOG.md, GitHub
releases, or the commit list and diff where a project keeps neither). Call sites were found with
grep in this worktree. No cargo build was run; `cargo tree --offline --locked -p
rezzer-read-pdf` was used to see which crates are on the PDF path.

Rules for the target: the newest version that is not yanked, whose `rust-version` is at most
1.99.1 (Jordi, 2026-11-23: "1.100.x has issues with some libraries"), and that is at least 7
days old on 2026-11-23 (the dependabot cooldown), so released on 2026-11-16 or earlier.

## Summary

The dependency update for 0.2.0, as it stands on `chore/deps-0.2.0` at the close. Rust stays at 1.99.1.

### Bumped

State of the branch after the update of 2026-12-05 (the pins are final; the old column is the pin on the integration branch):

| Crate | Old | New | Commit |
|---|---|---|---|
| clap (clap_builder 4.6.10, clap_derive 4.6.9) | 4.6.7 | 4.6.10 | a40e23c2 |
| saphyr-parser | 0.3.4 | 0.4.1 | 140c32c2, a40e23c2 (test first in f1f35b73) |
| sha2 | 0.11.1 | 0.11.3 | a40e23c2 |
| formualizer-parse (and formualizer-common) | 4.2.0 | 4.4.0 | a40e23c2, 49672630 |
| toml | 1.2.1 | 1.2.3 | ed2c9716, 2e813a0a |
| toml_parser (transitive) | 1.1.5 | 1.1.7 | 2e813a0a |
| anyhow | 1.0.104 | 1.0.105 | ed2c9716 |
| zip (workspace and fuzz) | 9.6.0 | 9.9.0 | ed2c9716, 55d038f2 |
| brotli-decompressor | 6.3.1 | 6.4.2 | 05f12452, 4cb84e13, 49672630 |
| calamine | 0.38.0 | 0.39.0 | f25fe826 |
| lopdf | 0.47.0 | 0.48.0 | d3676249 |
| pin-project-lite (transitive, lock only, workspace and fuzz) | 0.2.17 (yanked) | 0.2.19 | 49672630 |
| rmcp and rmcp-macros | 3.10.0 | 3.11.0 (3.12.1 held, see below) | 200686db (tests in b8ec77c2 and f4726959) |

- Everything up to the update of 2026-12-03 was taken ahead of the 7-day rule on Jordi's word (see Decisions). zip 9.6.1 carried a security fix in `ZipArchive::new`, which zipguard reaches.
- saphyr-parser 0.4.0 changes spans; a test pins the values of block scalars in frontmatter (f1f35b73).
- rmcp 3.11.0: methods for prompts, resources and completion that Rezzer does not advertise now answer -32601, as the specification says. The change that drops non-object tool output (#1340) drops no Rezzer output. The tests pin the served methods, the negotiated version and the result shape of every tool. It adds one transitive crate, unicode-general-category 1.1.0.
- calamine 0.39.0 fixes RUSTSEC-2026-0628; `cargo deny` advisories pass without an ignore.
- The PDF scorecard after the brotli-decompressor bump of 2026-12-03 is identical to the baseline of that day (below).
- formualizer 4.4.0 orders reversed ranges on each axis; lopdf 0.48.0 holds reals as f64. The PDF scorecard tables after the update of 2026-12-05 are identical to the baseline of that day (see "Update of 2026-12-05").

### Held

- hayro, hayro-interpret and hayro-syntax stay at 0.8.0. 0.9.0 drops `OutlineGlyph::font_cache_key`, which Rezzer uses (upstream issue #1620 is open); see "hayro". A dependabot ignore for the three crates is in PR #56.
- No crate is held for the Rust floor.

- rmcp and rmcp-macros stay at 3.11.0: 3.12.1 breaks `a_message_over_the_bound_gets_an_error_answer` (see "Update of 2026-12-03"). Re-checked on 2026-12-05: unchanged.

### CI and tool pins (PR #56, merged to main, not on this branch)

- EmbarkStudios/cargo-deny-action v2.1.1 to v2.1.2 (70f81531115945ba6eb6b941ec9d39d063438eb9, cargo-deny 0.21.0).
- taiki-e/install-action v2.90.3 to v2.90.5 (ab49d3c64680143e184118bed66a46419fc15519).
- cargo-nextest 0.9.151 to 0.9.152, cargo-cyclonedx 0.5.9 to 0.5.10, zizmor 1.31.1 to 1.32.0.
- A dependabot ignore for the hayro family. The other action pins are current or too young.

### Fuzz lock

`fuzz/Cargo.lock` was resolved again (474aedca, 2a807624 for the update of 2026-12-03, and 49672630 and d3676249 for the update of 2026-12-05). Every crate it shares with the workspace has a version the workspace lock has too; only libfuzzer-sys, arbitrary and rezzer-fuzz are extra, and the workspace lock has some older second versions (base64, getrandom, hashbrown, nom, r-efi, shlex, thiserror; rand and rand_core no longer since lopdf 0.48.0) that the fuzz graph does not build.

### Gate on 474aedca

- `cargo fmt --all --check`: clean.
- `cargo clippy --workspace --all-targets -- -D warnings`: clean on the host, x86_64-unknown-linux-gnu and x86_64-pc-windows-msvc.
- `cargo +1.99.1 check --workspace --all-targets --locked`: passes.
- `cargo deny --all-features --locked check`: advisories ok, bans ok, licenses ok, sources ok.
- `cargo nextest run --workspace` in 4 parts: 1262 of 1263, 1228 of 1228, 1195 of 1195, 1163 of 1163 (the corpus tests are part of it). The one failure is pagevision-eval `scorecard::tests::scorecard_matches_build`: it compares the pagevision-c version in scorecard.json with the build and was already red on the integration branch. da7361ad fixes it there (the version is no longer compared), so it goes away at the merge.

### Duplicates

`cargo tree -d --workspace -e normal` against the baseline: the same 22 duplicate crates, two versions each. No duplicate is added or removed. Only version lines moved (brotli-decompressor, rmcp, rmcp-macros, saphyr-parser, toml, zip). unicode-general-category 1.1.0 is a new single version, not a duplicate.

### Release binary

`cargo build --release -p rezzer`: 21,634,896 bytes against 21,551,392 at the baseline, 83,504 bytes more (+0.39%).

### PDF scorecard

`scorecard.sh` on 474aedca and `rescore.sh 7e360dc0` with the truth copy, MEASURE_FORMS set, against sc/before and sc/before-rescore: the scorecard and regions tables, the summary, all check files, the reads (dump) and the truth are identical. Both runs exit 4 with "1 assertion files have no read" as before. Total wrong stays 46.

## Findings on 2026-11-23

This is the audit as written before the bumps. The summary of the finished update is at the top of the document.

- 51 crates are pinned exactly (52 pin lines: the fuzz crate pins zip again, at the same
  version as the workspace). Only `fuzz/Cargo.toml` pins crates outside the workspace table
  (libfuzzer-sys and zip); every member crate takes its versions from the workspace.
- 3 crates move: clap 4.6.7 to 4.6.8, zip 9.6.0 to 9.6.1 (workspace and fuzz), and
  brotli-decompressor 6.3.1 to 6.3.2. Timing: clap 4.6.8 and zip 9.6.1 are 7 days old by
  calendar day, but they reach 7 full days only at 2026-11-23 23:54 UTC and 20:53 UTC. The bump
  task checks the timestamp before it takes them. zip 9.6.1 carries an unpublished security fix
  (see below), and dependabot.yml lets security updates skip the cooldown; whether that counts
  here is Jordi's call. brotli-decompressor 6.3.2 is past 7 full days.
- 3 crates are held for their API: hayro, hayro-interpret and hayro-syntax stay at 0.8.0. 0.9.0
  is the newest, fits Rust 1.99.1 (it needs 1.92) and is old enough, but the hold reason of
  2026-11-15 is still true (see "hayro").
- 0 crates are held for the Rust floor. No newest version of any pinned crate needs more than
  1.99.1; the highest is mail-parser 1.0.1 with 1.98 (not a dependency yet), then hayro 0.9.0
  with 1.92 and zip 9.8.x with 1.89.
- 4 crates are held for release age: rmcp 3.11.0, toml 1.2.2, saphyr-parser 0.4.0 and
  anyhow 1.0.105 are younger than 7 days, so these stay at their pin. clap (4.6.9) and zip (9.7.0
  to 9.8.2) also have releases that are too young; they move only part of the way and are
  counted as moving. No version at or above any pin is yanked.
- 41 crates are at their newest release (3 + 3 + 0 + 4 + 41 = 51).
- No pinned version is affected by a RUSTSEC advisory. The 2026 advisories for rmcp, memmap2,
  pulldown-cmark, tokio, anyhow, zip, rustix, quick-xml, calamine and lopdf are all patched at
  or below our pins (newest: rmcp RUSTSEC-2026-0462, patched in 3.9.0; zip RUSTSEC-2026-0548,
  patched in 9.0.5). No repository is archived.

Groups for the bump tasks:

- A, no breaking change, not on the PDF path: clap 4.6.8, zip 9.6.1 (with the fuzz pin). Both
  only from 2026-11-23 23:54 and 20:53 UTC (7 full days); the bump task re-checks the time.
- B, no breaking change, on the PDF path: brotli-decompressor 6.3.2.
- C, a breaking change Rezzer's code hits: the hayro family 0.9.0, which stays held. No crate
  that moves in this update has a breaking change.

## All pinned crates

"Newest needs Rust" is the `rust-version` of the newest release ("not set" when the crate
declares none). "Yanked" says whether any release at or above the pin is yanked. Maintenance:
"active" means a push to the repository within the last six months, "quiet" means none.

| Crate | Pin | Newest (released) | Newest needs Rust | Yanked | Target (1.99.1, 7 days) | Licence | Maintenance |
|---|---|---|---|---|---|---|---|
| rmcp | 3.10.0 | 3.11.0 (2026-11-17) | 1.88 | no | current | Apache-2.0 | active (push 2026-11-21) |
| clap | 4.6.7 | 4.6.9 (2026-11-20) | 1.85 | no | 4.6.8 | MIT OR Apache-2.0 | active (push 2026-11-20) |
| serde | 1.0.229 | 1.0.229 (2026-07-18) | 1.56 | no | current | MIT OR Apache-2.0 | active (push 2026-11-23) |
| serde_json | 1.0.154 | 1.0.154 (2026-10-11) | 1.71 | no | current | MIT OR Apache-2.0 | active (push 2026-11-16) |
| thiserror | 2.0.21 | 2.0.21 (2026-09-23) | 1.77 | no | current | MIT OR Apache-2.0 | active (push 2026-11-23) |
| sha2 | 0.11.1 | 0.11.1 (2026-10-12) | 1.88 | no | current | MIT OR Apache-2.0 | active (push 2026-11-20) |
| memmap2 | 0.9.12 | 0.9.12 (2026-10-21) | 1.65 | no | current | MIT OR Apache-2.0 | active (push 2026-10-21) |
| chardetng | 1.0.0 | 1.0.0 (2026-03-30) | 1.40 | no | current | Apache-2.0 OR MIT | quiet (push 2026-03-30) |
| encoding_rs | 0.8.44 | 0.8.44 (2026-10-30) | 1.88 | no | current | (Apache-2.0 OR MIT) AND BSD-3-Clause | active (push 2026-11-18) |
| pulldown-cmark | 0.13.6 | 0.13.6 (2026-10-30) | 1.71.1 | no | current | MIT | active (push 2026-11-16) |
| csv | 1.4.0 | 1.4.0 (2025-10-17) | 1.73 | no | current | Unlicense/MIT | active (push 2026-08-04) |
| whatlang | 0.18.0 | 0.18.0 (2025-10-16) | not set | no | current | MIT | quiet (push 2025-12-24) |
| tokio | 1.54.1 | 1.54.1 (2026-10-21) | 1.85 | no | current | MIT | active (push 2026-11-21) |
| schemars | 1.2.3 | 1.2.3 (2026-10-12) | 1.74 | no | current | MIT | active (push 2026-10-12) |
| toml | 1.2.1 | 1.2.2 (2026-11-21) | 1.85 | no | current | MIT OR Apache-2.0 | active (push 2026-11-21) |
| saphyr-parser | 0.3.4 | 0.4.0 (2026-11-21) | 1.85.0 | no | current | MIT OR Apache-2.0 | active (push 2026-11-21) |
| anyhow | 1.0.104 | 1.0.105 (2026-11-23) | 1.68 | no | current | MIT OR Apache-2.0 | active (push 2026-11-23) |
| insta | 1.49.0 | 1.49.0 (2026-10-03) | 1.66.0 | no | current | Apache-2.0 | active (push 2026-10-26) |
| tempfile | 3.27.0 | 3.27.0 (2026-03-11) | 1.63 | no | current | MIT OR Apache-2.0 | active (push 2026-11-22) |
| assert_cmd | 2.2.2 | 2.2.2 (2026-05-11) | 1.85 | no | current | MIT OR Apache-2.0 | active (push 2026-11-18) |
| predicates | 3.1.4 | 3.1.4 (2026-02-11) | 1.74 | no | current | MIT OR Apache-2.0 | active (push 2026-11-16) |
| zip | 9.6.0 | 9.8.2 (2026-11-23) | 1.89 | no | 9.6.1 | MIT | active (push 2026-11-23) |
| cfb | 0.16.0 | 0.16.0 (2026-10-31) | 1.74 | no | current | MIT | active (push 2026-11-12) |
| libc | 0.2.191 | 0.2.191 (2026-10-16) | 1.65 | no | current | MIT OR Apache-2.0 | active (push 2026-11-23) |
| rustix | 1.1.6 | 1.1.6 (2026-10-27) | 1.65 | no | current | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | active (push 2026-11-12) |
| flate2 | 1.1.11 | 1.1.11 (2026-11-06) | 1.67.0 | no | current | MIT OR Apache-2.0 | active (push 2026-11-21) |
| base64 | 0.23.1 | 0.23.1 (2026-08-04) | 1.71.0 | no | current | MIT OR Apache-2.0 | active (push 2026-11-19) |
| percent-encoding | 2.3.2 | 2.3.2 (2025-08-21) | 1.51 | no | current | MIT OR Apache-2.0 | active (push 2026-11-20) |
| unicode-normalization | 0.1.26 | 0.1.26 (2026-10-16) | 1.36 | no | current | (MIT OR Apache-2.0) AND Unicode-3.0 | active (push 2026-10-29) |
| formualizer-parse | 4.2.0 | 4.2.0 (2026-11-08) | not set | no | current | MIT OR Apache-2.0 | active (push 2026-11-21) |
| quick-xml | 0.42.0 | 0.42.0 (2026-08-22) | 1.86 | no | current | MIT | active (push 2026-11-23) |
| calamine | 0.38.0 | 0.38.0 (2026-11-02) | 1.88 | no | current | MIT | active (push 2026-11-14) |
| lopdf | 0.47.0 | 0.47.0 (2026-11-04) | 1.88 | no | current | MIT | active (push 2026-11-20) |
| weezl | 0.2.1 | 0.2.1 (2026-05-15) | 1.88.0 | no | current | MIT OR Apache-2.0 | active (push 2026-11-21) |
| adler2 | 2.0.1 | 2.0.1 (2025-06-09) | not set | no | current | 0BSD OR MIT OR Apache-2.0 | quiet (push 2025-06-09) |
| brotli-decompressor | 6.3.1 | 6.3.2 (2026-11-15) | not set | no | 6.3.2 | BSD-3-Clause/MIT | active (push 2026-11-21) |
| hayro | 0.8.0 | 0.9.0 (2026-11-02) | 1.92 | no | 0.9.0, held (API) | Apache-2.0 OR MIT | active (push 2026-11-19) |
| hayro-interpret | 0.8.0 | 0.9.0 (2026-11-02) | 1.92 | no | 0.9.0, held (API) | Apache-2.0 OR MIT | active (push 2026-11-19) |
| hayro-syntax | 0.8.0 | 0.9.0 (2026-11-02) | 1.92 | no | 0.9.0, held (API) | Apache-2.0 OR MIT | active (push 2026-11-19) |
| kurbo | 0.13.1 | 0.13.1 (2026-05-13) | 1.85 | no | current | Apache-2.0 OR MIT | active (push 2026-11-19) |
| skrifa | 0.50.0 | 0.50.0 (2026-11-10) | 1.85 | no | current | MIT OR Apache-2.0 | active (push 2026-11-21) |
| read-fonts | 0.47.0 | 0.47.0 (2026-11-10) | 1.85 | no | current | MIT OR Apache-2.0 | active (push 2026-11-21) |
| unicode-bidi | 0.3.18 | 0.3.18 (2024-12-16) | 1.47.0 | no | current | MIT OR Apache-2.0 | active (push 2026-09-15) |
| rxing | 0.9.4 | 0.9.4 (2026-11-08) | 1.85 | no | current | Apache-2.0 | active (push 2026-11-20) |
| ratatui | 0.30.2 | 0.30.2 (2026-06-19) | 1.88.0 | no | current | MIT | active (push 2026-11-22) |
| crossterm | 0.29.0 | 0.29.0 (2025-04-05) | 1.63.0 | no | current | MIT | active (push 2026-11-13) |
| image | 0.25.10 | 0.25.10 (2026-03-10) | 1.88.0 | no | current | MIT OR Apache-2.0 | active (push 2026-11-11) |
| llama-cpp-2 | 0.1.161 | 0.1.161 (2026-11-03) | not set | no | current | MIT OR Apache-2.0 | active (push 2026-11-19) |
| candle-core | 0.11.1 | 0.11.1 (2026-10-31) | not set | no | current | MIT OR Apache-2.0 | active (push 2026-11-19) |
| candle-nn | 0.11.1 | 0.11.1 (2026-10-31) | not set | no | current | MIT OR Apache-2.0 | active (push 2026-11-19) |
| libfuzzer-sys (fuzz) | 0.4.13 | 0.4.13 (2026-06-04) | not set | no | current | (MIT OR Apache-2.0) AND NCSA | active (push 2026-06-04) |

Notes on the table:

- clap 4.6.8 was released on 2026-11-16 at 23:54 UTC and zip 9.6.1 on 2026-11-16 at 20:53
  UTC. Counted in days they are 7 days old today; counted in hours they reach 7 full days only
  this evening (UTC). brotli-decompressor 6.3.2 (2026-11-15, 17:40 UTC) is past 7 full days.
- whatlang, chardetng and adler2 are quiet. chardetng and adler2 are finished crates (adler2 is
  in the tree through miniz_oxide anyway). whatlang is unchanged since the 2026-11-10 audit: last
  release 2025-10, last push 2025-12, no advisory. See the 2026-11-10 audit for the way out if
  it gets an unmaintained advisory.
- csv has the licence "Unlicense/MIT" and brotli-decompressor "BSD-3-Clause/MIT"; both are
  allowed today, as before.

## Held for release age

These have a release newer than the target that is younger than 7 days. They become old enough
at the time given (7 full days after the release, UTC). Short notes from their changelogs, for a later bump:

| Crate | Pin | Too young | Old enough on | What it brings |
|---|---|---|---|---|
| rmcp | 3.10.0 | 3.11.0 (2026-11-17) | 2026-11-24 15:32 | client and auth fixes, "reject unadvertised capability methods by default" (#1446), "omit non-object tool output for legacy peers" (#1340), bounded Streamable HTTP buffers. No breaking change listed. Rezzer is a stdio server (`crates/rezzer-mcp/src/transport.rs`), so most fixes are in code it does not run; #1446 and #1340 touch the server and need a look at the bump |
| clap | 4.6.7 | 4.6.9 (2026-11-20) | 2026-11-27 01:40 | derive: avoid an `unused_result` lint. Nothing else |
| zip | 9.6.0 | 9.7.0 to 9.8.2 (2026-11-17 to 2026-11-23) | 9.7.3 on 2026-11-26 06:13, 9.8.2 on 2026-11-30 09:01 | 9.7.0 adds safe fixed-header parse methods; 9.8.0 a `zstd-rs` feature; 9.8.1 fixes the file header length check (the central directory check ignored the file comment, the local header check was too strict by one byte); 9.8.2 validates EOCD candidates in the fallback loop and rejects a multi-disk EOCD. 9.8.1 and 9.8.2 are read fixes that reach zipguard (`ZipArchive::new` and `validate_header_consistency`, `crates/formats/zipguard/src/lib.rs:94` and `:100`). 9.8.x needs Rust 1.89, which fits |
| toml | 1.2.1 | 1.2.2 (2026-11-21) | 2026-11-28 04:25 | parser: handle a stack overflow on invalid TOML. Rezzer reads the user's config with toml (`crates/rezzer-pipeline/src/config.rs`) and dev manifests; a hostile config file is unlikely but this fix is worth taking then |
| saphyr-parser | 0.3.4 | 0.4.0 (2026-11-21) | 2026-11-28 08:10 | breaking: the span of a block scalar now starts at its `|` or `>`. Rezzer ignores the span (`let (event, _) = item` in `crates/readers/rezzer-read-markdown/src/frontmatter.rs:253`), so the break does not hit it |
| anyhow | 1.0.104 | 1.0.105 (2026-11-23) | 2026-11-30 06:21 | `ensure!` names `Err` by absolute path, boxed errors stay downcastable after reallocation. Nothing Rezzer needs |

## Moving crates

### clap 4.6.7 to 4.6.8 (group A)

- Changelog: one entry, "derive: reduce stack usage in `dev` profile".
- Breaking: none.
- Features: none.
- Fixed bugs that may have hit Rezzer: none. Rezzer uses the derive API in
  `crates/rezzer-cli/src/lib.rs:38` (`Parser`) and `:49` (`Subcommand`), and builds errors with
  `clap::Error` (`:185`, `:200`). The lower stack use only helps debug and test builds.

### zip 9.6.0 to 9.6.1 (group A, workspace and fuzz pin)

Read from CHANGELOG.md and the diff (the changelog lists only one fix; the two "Merge commit
from fork" commits are security fixes without a published advisory yet).

- Breaking: none. Rezzer reads with `ZipArchive::new`, `validate_header_consistency`,
  `file_names` and `by_name` in `crates/formats/zipguard/src/lib.rs` (`:94`, `:100`, `:104`,
  `:172`), and writes test archives with `ZipWriter` (tests of sheetparts, zipguard,
  rezzer-detect, rezzer-read-sheet and rezzer, and `fuzz/fuzz_targets/common/package.rs:10`).
- Features: none.
- Fixed bug that may have hit Rezzer (robustness): the ZIP64 end of central directory search
  was quadratic. `find_central_directory_end` parsed every cached ZIP64 EOCD signature again for
  each EOCD candidate and read each record's extensible data before the length check rejected
  it. The commit message says a 99 KB crafted file took about 8 s to open and a 400 KB file about
  4 minutes. This runs in `ZipArchive::new` (`zipguard/src/lib.rs:94`), so it was reachable for
  every ZIP-based file Rezzer reads (OOXML and ODF documents and sheets, XLSB, and the other
  readers that go through zipguard), before any of zipguard's own limits apply. Rezzer's time
  limit would have stopped the run, but the file would have used the whole budget. 9.6.1 makes
  the search linear.
- Other fixes: the extended timestamp in the central header now refers to the local header
  (#1310, a write fix; only test archives are written), and header consistency is checked before
  parallel extraction (Rezzer never extracts).
- The fuzz crate pins zip `=9.6.0` in `fuzz/Cargo.toml:34`; it moves with the workspace pin.

### brotli-decompressor 6.3.1 to 6.3.2 (group B)

No changelog; read from the commit list and the diff (7 files, about 40 lines).

- Changes: `BrotliDecoderVersion` now includes the crate version and is kept in sync with it
  (new `src/version.rs`, the FFI module). No decoder code changed.
- Breaking: none. Features: none. Fixed bugs: none that touch decoding.
- Rezzer uses `brotli_decompressor::DecompressorWriter` for the PDF `/BrotliDecode` filter in
  `crates/formats/pdfparts/src/guard/decode.rs:582`. This is on the PDF path, so the bump task
  runs the scorecard; no change in output is expected.
- brotli-decompressor 5.0.3 stays in the tree through hayro-cmap and brotli 8.
- 6.3.2 sets no `rust-version` (edition 2015), so the fit with 1.99.1 is assumed; the build in
  part 1b confirms it.

## hayro

Question: is the hold reason of 2026-11-15 (0.9.0 drops `OutlineGlyph::font_cache_key`) still
true in the newest hayro? Yes. 0.9.0 is still the newest release of hayro, hayro-interpret and
hayro-syntax (2026-11-02; hayro-font 0.5.0 from the same day is also the newest), and its API
still gives no way from a glyph to its font dictionary.

The API of hayro-interpret 0.9.0, read from the published crate:

- `GlyphRun` has two public methods, `glyphs()` and `writing_mode()`. No font, no font
  dictionary.
- `Glyph` (re-exported from `font`) is `Outline(OutlineGlyph)` or `Type3(Box<Type3Glyph>)`,
  with `as_unicode()` and `char_code()`. `PositionedGlyph` adds `transform()`.
- `OutlineGlyph` comes from hayro-font 0.5.0 and has `outline()`, `hinted_outline()`,
  `identifier()`, `as_unicode()`, `font_data()`, `glyph_id()`, `char_code()` and
  `advance_width()`. There is no `font_cache_key`. `identifier()` holds only the font program
  and the glyph id (`GlyphIdentifier { program, glyph }`, its `cache_key()` hashes those), and
  `font_data()` is `None` for Type 1 fonts. Two font dictionaries over one program, and every
  non-embedded standard font that uses one stand-in program, still look the same.
- hayro main (last push 2026-11-19) has the same `GlyphRun` API: `glyphs()` and
  `writing_mode()` only.

Upstream state: LaurenzV/hayro#1734 ("Expose the font dictionary of a glyph run",
`GlyphRun::font_dict()`) was closed unmerged on 2026-11-12, "in favor of #1620, whose
`FontProperties::dict()` covers this use case across all font subtypes". LaurenzV/hayro#1620
("Add the font properties to glyph runs", `GlyphRun::font()` returning
`Option<&FontProperties>` with `dict()`, `base_font`, `flags`, `weight` and the descriptor) is
open, with conflicts with main (mergeable state "dirty") and no review. Once a release has
#1620, Rezzer could key the text device by `run.font()?.dict().cache_key()` and could also take
the font flags and weight from hayro instead of reading them itself.

Rezzer call sites that 0.9.0 breaks (all in `crates/readers/rezzer-read-pdf`):

- `src/text.rs:3292`, `:3384` and `:4249`: `OutlineGlyph::font_cache_key()`, the key under
  which the text device files every font fact (style, monospaced flag, embedded program, bar
  fonts). No replacement in 0.9.0. This is the hold.
- `src/text.rs:4372`: `Device::begin_marked_content(&mut self, tag, mcid: Option<i32>)` becomes
  `begin_marked_content(&mut self, tag, properties: Option<&Dict>)`; read `/MCID` from the
  dictionary.
- `src/text.rs:685`: `InterpreterSettings { render_annotations: false, .. }` becomes
  `render_content` (a `RenderContent` bitflag, `RenderContent::PAGE` for the page only).
- `src/render/cost.rs:813` and `:855`: the second `Device` impl; `draw_glyph_run` keeps its
  signature in 0.9.0, so it should compile unchanged, but it must be checked with the rest.
- Other hayro imports, to check at the bump: `src/fallback.rs`, `src/render.rs`,
  `src/render/inline.rs` and `src/render/stencils.rs`.

What 0.9.0 would give Rezzer is listed in the 2026-11-10 audit ("What 0.9 would give us"). Since
then hayro main gained more safety work that is not released yet: JBIG2 memory limits for
global segments (#1825), crash fixes in type 4 functions (#1834), Type 0 sample indices kept
below `Size` (#1756) and two JBIG2 decoding fixes (#1858, #1859). These are reasons to lift the
hold once #1620 is released.

`kurbo` stays at 0.13.1 (hayro-interpret 0.9.0 asks for `^0.13.0`). hayro-font 0.5.0 uses
skrifa `^0.49.0`, so a hayro move drops a skrifa copy only if Rezzer pins skrifa 0.49 and
read-fonts 0.46 (see the comment at the pin).

## Open dependabot PRs

On jordiboehme/rezzer three dependabot PRs are open, all opened on 2026-11-16 (read only; no
comment was written and nothing was closed):

| PR | Change | Superseded by the update plan? | What to do |
|---|---|---|---|
| #43 | hayro-syntax 0.8.0 to 0.9.0 | No bump task takes it: held for the `font_cache_key` hold above | close with the reason once the update branch merges |
| #44 | hayro 0.8.0 to 0.9.0 | same | same |
| #45 | hayro-interpret 0.8.0 to 0.9.0 | same | same |

None of the three can build on its own: the three hayro crates must move together (hayro-interpret
0.9.0 asks for hayro-syntax `^0.9.0`), and by its API 0.9.0 would not compile with
`rezzer-read-pdf` (see the call sites above; not built here). Keeping them open adds nothing; a closing comment
can point to the hold and to LaurenzV/hayro#1620.

`.github/dependabot.yml` has no ignore rule today. The three PRs came one by one, not in the
grouped `cargo-minor-patch` PR, so dependabot did not count 0.8 to 0.9 as a minor or patch
update. To stop new PRs until the hold is lifted, add an `ignore` entry for `hayro`,
`hayro-interpret` and `hayro-syntax` with only `dependency-name` (no `update-types`), so it does
not depend on how dependabot classes a 0.x step. Closing a dependabot PR also makes dependabot leave that version alone (it says so when the
PR is closed), so after closing #43 to #45 it would come back only with a later release such as
0.9.1 or 0.10.0. Recommendation: add the ignore rule with a comment that names the hold, and
remove it in the task that lifts the hold.

## mail-parser (not a dependency yet)

To be added for mail in 0.2.0.

- Newest: 1.0.1 (2026-11-02), not yanked, old enough. 1.0.0 is from 2026-10-24. A 1.0.2 is in
  the changelog as unreleased.
- Rust floor: 1.0.x needs Rust 1.98 (0.11.9 declared none). Fits 1.99.1.
- Licence: Apache-2.0 OR MIT. New dependencies: encodify 1.0 (Apache-2.0 OR MIT, needs Rust
  1.89), hashify 0.3 (Apache-2.0 OR MIT), memchr and simdutf8 (MIT OR Apache-2.0). Optional:
  encoding_rs (feature `full_encoding`) and serde. Default features are empty.
- Maintenance: active (repository push 2026-11-19), from Stalwart Labs.
- Changelog since 0.11.9:
  - 1.0.0 is a rewrite with a new read-only API. Parsed messages are read through `Copy` views
    that borrow the `Message` (`MessageRef`, `MessagePart`, `Headers`, `AddressList`,
    `ContentType` and others). Bodies are decoded on access (`decoded()`, `text()`,
    `decoded_checked()` and `text_checked()` also return the decoding problems). Part ids are
    global across nested messages. `text_bodies()` and `html_bodies()` now yield text; the parts
    are `text_body()` and `html_body()`. Address fields are an `AddressList` of mailboxes and
    groups in document order. Body lists follow RFC 8621 `parseStructure` exactly; each part has
    one `PartRole`, and `other_parts()` lists parts in no list.
  - Damaged structure is recorded per part (`PartFlags`: `MISSING_DELIMITER`,
    `FALLBACK_DELIMITER`, `NO_BLANK_LINE`, `UNTERMINATED`, `NESTING_LIMIT`, `LIMIT_REACHED`), and
    there are limits for depth, parts and encoded nesting (64, 10,000 and 3 by default). This
    fits Rezzer's rule to say what it could not read.
  - Raw access: `raw()`, `raw_headers()`, `raw_body()`, MIME boundaries, `Header::raw_name()`
    and `raw_value()`, and offsets into the source. Useful for provenance.
  - `unsafe` code in the SIMD kernels (NEON, AVX2, SSE2) and in one audited UTF-8 module; the
    rest of the crate denies it.
  - 1.0.1: a parameter value on a folded line after `=` was read as a new parameter name, which
    lost `name`, `filename` and `boundary`.
  - 1.0.2 (unreleased): quoted local parts in addresses, `html_to_text` spacing, and `<` or `>`
    inside quoted HTML attribute values.
- Since Rezzer has no code on 0.11, the 1.0 API breaks cost nothing. Start on 1.0.1, pinned
  `=1.0.1`, and take 1.0.2 after its cooldown if it is out by then.

## CI, tools and baselines

A pin counts as movable when the newest release is at least 7 days old on 2026-11-23 (published on or before 2026-11-16).

### CI action pins

| Action | Pin (hash, comment) | Newest release | Date | Newest hash | 7 days old | Newest that qualifies |
|---|---|---|---|---|---|---|
| actions/checkout | 3d3c42e5 v7.0.1 | v7.0.1 | 2026-07-20 | same | yes | current |
| actions/upload-artifact | cf430e03 v7.0.2 | v7.0.2 | 2026-10-07 | same | yes | current |
| actions/download-artifact | 9000827c v8.0.2 | v8.0.2 | 2026-10-07 | same | yes | current |
| actions/attest | 1e69f48a v4.2.2 | v4.2.2 | 2026-08-04 | same | yes | current |
| Swatinem/rust-cache | d1527c8f v2.9.3 | v2.9.3 | 2026-10-20 | same | yes | current |
| sigstore/cosign-installer | 756fe2d2 v4.1.3 | v4.1.3 | 2026-11-04 | same | yes | current |
| EmbarkStudios/cargo-deny-action | 3c634983 v2.1.1 | v2.1.3 (cargo-deny 0.22.0) | 2026-11-19 | 17aeb3c8 | no (4 days) | v2.1.2 (cargo-deny 0.21.0, 2026-11-16) 70f81531115945ba6eb6b941ec9d39d063438eb9 |
| taiki-e/install-action | cfdb7ed4 v2.90.3 | v2.90.8 | 2026-11-21 | fe3acb53a98b62c772db35de75ce0e4595e7ca8c | no (2 days) | v2.90.5 (2026-11-15) ab49d3c64680143e184118bed66a46419fc15519; knows nextest 0.9.152 and cargo-cyclonedx 0.5.10 |
| github/codeql-action (init, analyze, upload-sarif) | 33d7b85d v4.39.3 | v4.39.4 | 2026-11-20 | 1bd86f2fdb4b86187fa4059f16f31a3202acc9ea | no (3 days) | v4.39.3, current |
| ossf/scorecard-action | fa7117db v2.5.0 | v2.6.0 | 2026-11-19 | 23f22cd43608bae7a1f1fa2603d7314dee9538a5 | no (4 days) | v2.5.0, current |
| zizmorcore/zizmor-action | 45d7276c v0.8.1 | v0.9.0 | 2026-11-22 | bd12b495c90993a4301c73398142281a61499af3 | no (1 day) | v0.8.1, current |
| devops-actions/actionlint | ec02b366 v0.1.13 | v1.0.0 | 2026-11-19 | 216abcda9203ffeaeb953db1b151c94e1927c5bf | no (4 days) | v0.1.13, current (v1.0.0 still ships actionlint 1.7.12) |

Pins that move under the 7-day rule: cargo-deny-action to v2.1.2 and install-action to v2.90.5.

### Tool versions

| Tool | Where | Pin | Newest | Moves |
|---|---|---|---|---|
| cargo-nextest | ci.yml (4 places) | 0.9.151 | 0.9.152 (2026-11-13) | yes, to 0.9.152 |
| cargo-cyclonedx | release.yml (2 places) | 0.5.9 | 0.5.10 (2026-11-10) | yes, to 0.5.10 (install-action v2.90.5 has it) |
| cargo-about | release.yml | 0.9.3 | 0.9.3 | current |
| cargo-auditable | release.yml | 0.7.7 | 0.7.7 | current |
| cargo-fuzz | fuzz.yml | 0.13.2 | 0.13.2 | current |
| cargo-deny | action container; local | v2.1.1 ships 0.20.2; local 0.22.0 | 0.22.0 (2026-11-19) | action v2.1.2 gives 0.21.0; 0.22.0 is 4 days old |
| zizmor | ci.yml and security.yml | 1.31.1 | 1.33.1 (2026-11-22) | to 1.32.0 (2026-11-02), the newest at least 7 days old |
| actionlint | image digest in the action | 1.7.12 | 1.7.12 | current |

The `rust-version: '1.99.1'` input of the cargo-deny action matches rust-toolchain.toml and stays.

### Baselines (unchanged branch, HEAD 37bd401f)

Scorecard: `scripts/measure/scorecard.sh HEAD $MEASURE_HOME/sc/before`, then `scripts/measure/rescore.sh 7e360dc0 sc/before sc/before-rescore $MEASURE_HOME/truth`, with MEASURE_HOME=$HOME/.cache/rezzer-measure-deps. The truth in $MEASURE_HOME/truth is a copy of the integration branch truth. The tables to compare are in `$MEASURE_HOME/sc/before-rescore`. Both runs exit 4 and print "1 assertion files have no read" (tests/corpus/pdf/qpdf-user-password.pdf, encrypted, 6 unread facts in the corpus held half).

Facts held / total (missing / wrong):

| Set | dev | held half |
|---|---|---|
| code | 81 / 81 (0 / 0) | 37 / 37 (0 / 0) |
| corpus | 288 / 288 (0 / 0) | 51 / 51 (0 / 0), 6 unread |
| corpus-untagged | 271 / 288 (12 / 5) | 50 / 51 (1 / 0) |
| forms | 1409 / 1627 (218 / 0) | 359 / 366 (7 / 0) |
| forms-untagged | 995 / 1610 (607 / 8) | 231 / 323 (92 / 0) |
| generated | 13839 / 14033 (161 / 33) | 19976 / 20053 (77 / 0) |

Wrong over all sets: 46.

cargo deny (`--all-features --locked check`) exits 0. Duplicates (22, two versions each): alloc-no-stdlib, alloc-stdlib, base64, brotli-decompressor, darling, darling_core, darling_macro, fearless_simd, foldhash, getrandom, hashbrown, itertools, miniz_oxide, nom, r-efi, rand, rand_core, read-fonts, shlex, skrifa, thiserror, thiserror-impl. Two advisory-not-detected warnings for the ignore entries RUSTSEC-2024-0436 and RUSTSEC-2026-0543. The `cargo tree -d --workspace -e normal` baseline is in $MEASURE_HOME/tree-d.txt.

Release binary (`cargo build --release -p rezzer`, strip = true): 21,551,392 bytes (about 20.55 MiB).

## Decisions

- Jordi, 2026-11-23: take rmcp 3.11.0, toml 1.2.2, saphyr-parser 0.4.0 and anyhow 1.0.105 now, ahead of the 7-day age rule.
- zip 9.6.1 is taken ahead of its 7 days (it reaches them 2026-11-23 20:53 UTC): it carries a read-path security fix in ZipArchive::new, which zipguard reaches.
- clap 4.6.8 waits for the close re-check (7 full days at 2026-11-23 23:54 UTC).
- The hayro family is held (font_cache_key); a dependabot ignore rule is added in Task 4.

## Update of 2026-12-03

Task 6 on `chore/deps-0.2.0`, base f0dcd07a. Jordi, 2026-12-03: "update to the newest versions now". The versions below were taken although some are younger than 7 days; each was checked on crates.io for a yank (none yanked).

| Crate | Old | New | Commit |
|---|---|---|---|
| clap | 4.6.7 | 4.6.10 | a40e23c2 |
| saphyr-parser | 0.4.0 | 0.4.1 | a40e23c2 |
| sha2 | 0.11.1 | 0.11.3 (0.11.2 is yanked and never used) | a40e23c2 |
| formualizer-parse | 4.2.0 | 4.3.0 (builds on 1.99.1; drops once_cell) | a40e23c2 |
| toml | 1.2.2 | 1.2.3 | 2e813a0a |
| zip (workspace and fuzz) | 9.6.1 | 9.9.0 | 55d038f2 |
| brotli-decompressor | 6.3.2 | 6.4.1 | 4cb84e13 |
| calamine | 0.38.0 | 0.39.0 | f25fe826 |
| fuzz lock | | matched to the workspace | 2a807624 |
| anyhow | 1.0.105 | stays (newest) | |
| rmcp, rmcp-macros | 3.11.0 | held at 3.11.0 (3.12.1 not taken) | |

Gate on each commit: `cargo +1.99.1 check --workspace --all-targets --locked`, fmt, clippy `-D warnings` on the host, x86_64-unknown-linux-gnu and x86_64-pc-windows-msvc, nextest in 4 parts, `cargo deny`. The only red test is the known pagevision-eval `scorecard_matches_build` (fixed on the integration branch by da7361ad). `cargo deny` advisories were red on the commits before calamine only for RUSTSEC-2026-0628 and are green from f25fe826.

### toml 1.2.3

It fixes two stack overflows on crafted TOML (1.2.2: invalid TOML in the parser; 1.2.3: many dotted keys in serde). The test `config_crafted_toml_gives_an_error_not_a_crash` (config reading) feeds 100000-deep arrays, inline tables, array-table headers and dotted keys, and expects an error and no crash. It is a regression guard, not a red test: it also passes on toml 1.2.1 (checked with toml 1.2.1 and toml_parser 1.1.5), because Rezzer's config path (`deny_unknown_fields`, parser limits) did not reach the overflows that upstream fixed. What 1.2.1 does for the upstream shapes is an abort by stack overflow, which `catch_unwind` cannot catch.

### zip 9.9.0

The 17 zipguard tests pass. calamine 0.39.0 needs zip ^9.1.

### brotli-decompressor 6.4.1

Rezzer uses the streaming `DecompressorWriter` for `/BrotliDecode` (pdfparts guard). 6.4.1 grows the ring buffer to the full window sooner; the output size cap of the guard still bounds it. The PDF scorecard on 4cb84e13 has the same scorecard and regions tables as the baseline of that day, and a second full run has identical reads. The first run differed in one generated file ("a scan of dots 3.8 px apart, 2 px a point, blur 1"), which got an info loss "barcode scan stopped: time limit": that is the wall-clock limit of the barcode scan under machine load, not the bump.

### calamine 0.39.0

Fixes RUSTSEC-2026-0628 (crafted xls, xlsb and ods panic or allocate without bound). It compiles with no change in Rezzer: Rezzer matches only `XlsbError::Password`, `OdsError::Password` and `XlsbError::Io` and has catch-all arms that give named losses (damaged, internal); cell errors are printed with `to_string`, so the new `CellErrorType` values pass through. New dependency: cfb 0.16 (MIT). One test changed, by the changelog line "XLS/XLSB formula references fixed (columns, `$`, sheet names with quotes)": calamine now writes a sheet name such as `Q1-2024` quoted in XLSB formula text, so the old ambiguity with a sheet named `2024` is gone. `xlsb_sheet_names_in_references_are_quoted` now expects `='Q1-2024'!$A$1*2`, the reference `'Q1-2024'!A1` and no note or "not analyzed" loss. New cases: a sheet `Bob's` gives `='Bob''s'!$A$1*2` and a sheet `2024` gives `='2024'!$A$1*2`. The ambiguity guard in `Quoting::apply` stays as a defence for unquoted text and is pinned by two unit tests. Ruling: Jordi's controller, 2026-12-03 (take 0.39.0, update the test as above).

### rmcp 3.12.1: held

The pin change compiles and `cargo deny` accepts the new dependencies (jiff, jiff-core, jiff-static, portable-atomic-util; chrono is gone), and Rezzer does not call `Annotations::for_resource` or `with_timestamp`. One Task 3 test fails: `a_message_over_the_bound_gets_an_error_answer` (rezzer-mcp tests/mcp.rs:1321) gets `-32600 "Invalid request"` without the file size and the hint "by path". Cause: since 3.12.1 (#1471) rmcp itself answers a line over its bound, with the generic message, written straight to the output. Rezzer's `LineTransport` relies on rmcp dropping the over-long line and on its own answer, so the client now gets two answers for one request id, and the generic one can come first. Two ways to adapt were tried or weighed: raising rmcp's own bound lets the line the guard cut (which can still be complete JSON, exactly at the bound) reach the parser, which is wrong; suppressing rmcp's answer needs a wrapper around the output. Neither was taken; the tree is left at 3.11.0 and the try is kept as `.superpowers/sdd/2026-11-23-dependency-update/task-6-rmcp-3.12.1.patch`. A later task should either filter rmcp's generic answer in a writer wrapper (and keep Rezzer's message) or drop Rezzer's answer and accept the generic message with a changed test.

### Duplicates

`cargo tree -d --workspace -e normal` against tree-d-dec.txt: only version lines moved (brotli-decompressor, zip, calamine, formualizer-parse and -common, toml). No duplicate was added or removed (10 crates with two versions in both, as at the baseline of that day).

## Decisions of 2026-12-03

- Jordi, 2026-12-03: take the newest versions now, ahead of the 7-day rule.
- hayro, hayro-interpret and hayro-syntax stay at 0.8.0 for 0.3.0: 0.9.0 still drops `OutlineGlyph::font_cache_key` (upstream #1620) and has the open issues #1864 (i32 overflow in the glyph cache) and #1865 (render time grows about 4x per tiling pattern nesting level).
- html-to-markdown-rs 3.24.0 and mail-parser 1.0.3 are not workspace dependencies on this branch; they are bumped on the HTML and mail branches. mail-parser 1.0.3 does not change the parser, so the vendored boundary fix stays.
- calamine 0.39.0 is taken and the XLSB quoting test is updated as above (ruling of the controller, 2026-12-03).
- The toml test is a regression guard that also passes on toml 1.2.1; it does not prove the fix.
- rmcp 3.12.1 is held until the double answer to an over-long line is solved.

## Update of 2026-12-05

On `chore/deps-0.2.0`, base 1360fb6b. Jordi, 2026-12-05: take the bumps of the check of that day, lopdf in its own commit. None of the versions is yanked; all build on Rust 1.99.1; no licence changes.

| Crate | Old | New | Commit |
|---|---|---|---|
| pin-project-lite (transitive, workspace and fuzz lock) | 0.2.17 (yanked) | 0.2.19 | 49672630 |
| brotli-decompressor | 6.4.1 | 6.4.2 | 49672630 |
| formualizer-parse and formualizer-common | 4.3.0 | 4.4.0 | 49672630 |
| lopdf (workspace and fuzz lock) | 0.47.0 | 0.48.0 | d3676249 |

The workspace lock was changed with `cargo update -p pin-project-lite --precise 0.2.19`, which also took brotli-decompressor 6.4.2 and formualizer 4.4.0 from the changed pins, and `cargo update -p lopdf --precise 0.48.0`. The fuzz lock took the first three with `cargo update -p pin-project-lite --precise 0.2.19` and lopdf with `cargo check --offline`. A diff of both locks showed that only the lines of these crates moved. lopdf 0.48.0 also removes rand 0.10.3, rand_core 0.10.1 and chacha20 0.10.2 from both locks.

Gate on each commit: `cargo +1.99.1 check --workspace --all-targets --locked`, `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` (host only), `cargo nextest run --workspace` (4853 tests: 4852 pass, 23 skipped; the one failure is the known pagevision-eval `scorecard_matches_build`), `cargo deny --all-features --locked check` (advisories ok, bans ok, licenses ok, sources ok; the warning for the yanked pin-project-lite is gone), `cargo check --offline` in `fuzz/`.

### pin-project-lite 0.2.19

0.2.17 and 0.2.18 are yanked. This is a lock change only; no Rezzer code uses the crate directly.

### brotli-decompressor 6.4.2

These are decoder fixes. A dictionary copy that continues into the LZ77 window is accepted again (RFC 9841 3.2; only custom dictionaries reach this, and `/BrotliDecode` in PDF has none). A new decoder starts at NO_ERROR. A block-switch countdown runs only when a switch is possible. There are FFI error names. The API is unchanged. Rezzer uses the streaming `DecompressorWriter` in the pdfparts guard.

### formualizer 4.4.0

formualizer 0.17.0 has parser and common at 4.4.0. Most of its changelog is about the evaluator, which Rezzer does not link. The parser item: a reversed range is ordered on each axis (`B5:A7` is `A5:B7`, `A7:$A$5` is `A$5:$A7`), and each `$` stays with its own coordinate (#599, #650). A probe on 4.3.0 and 4.4.0 showed this in Rezzer's output:

- The display text of a formula keeps the text of the file (`=SUM(B5:A7)` on both).
- The reference, its anchor and the pattern key change. On 4.3.0 the reference of `B5:A7` had its start after its end (anchor `S!B5:A7`, key `R[-5]C[-8]:R[-3]C[-9]`). On 4.4.0 it is `S!A5:B7` with the key `R[-5]C[-9]:R[-3]C[-8]`, equal to that of `A5:B7`.
- Whole columns and rows act the same way (`B:A` is `A:B`, `5:3` is `3:5`).

This is right: Excel reads both forms as the same cells, the `$` flags move with their coordinate, so a copied formula moves the same way, and a reference whose start is after its end could mislead a check for containment. The new test `reversed_ranges_are_ordered_per_axis` (formulakit tests/analyze.rs) pins it. All sheet goldens and corpus tests pass unchanged.

### lopdf 0.48.0

From the release notes: `Object::Real` holds f64, not f32 (#674, breaking). Other changes: ToUnicode and CMap text fixes (#660, #661, #665, #676), abbreviated filter names (#669), `LoadOptions::filter` for encrypted files (#671), inline image filters (#673), an xref subsection start as u64 (#667), outline fixes in `get_toc` including `/Dests` (#675, #677, #679, #680, #683), and the xref offset load bounded (#678). It drops rand 0.10.

Call sites in pdfparts:

- `parse/lexer.rs`: the lexer stores the parsed value as f64. It was already parsed as f64 and only cast down.
- `objects.rs`: `number()` and `get_int` narrow the real to f32 first and check that it is finite. So a value past the f32 range is `None` as before.
- `revisions.rs` (`value_text`) and `forms.rs` (field value): the real was printed as f32 in d3676249. d1f2284e prints the full f64 in its shortest form, so a value like 1234567.89 keeps all its digits (it was 1234567.9) and 0.1 stays 0.1. No golden changed.

No other code puts f32 into lopdf objects. The scorecard crate only uses `Document::load_mem`.

The corpus goldens are unchanged. `cargo tree -d --workspace -e normal` is unchanged apart from the lopdf version lines. The duplicate warnings of `cargo deny` go from 22 to 20 (rand and rand_core).

### PDF scorecard

`scripts/measure/scorecard.sh` and `rescore.sh 7e360dc0` with the truth copy and MEASURE_FORMS set, as on 2026-12-03. Every run exits 4 with "1 assertion files have no read" (qpdf-user-password.pdf, encrypted), as before. The runs were made on unreferenced commits with the same tree as the commits: 6ef5ba08 for 49672630, 9b361db7 for d3676249.

| Run | dev passed | dev wrong | held passed | held wrong |
|---|---|---|---|---|
| baseline 1360fb6b | 16883 of 17927 | 46 | 20704 of 20881 | 0 |
| after 49672630 | 16883 of 17927 | 46 | 20704 of 20881 | 0 |
| after d3676249 | 16883 of 17927 | 46 | 20704 of 20881 | 0 |

The scorecard and regions tables of all three are byte-identical. The baseline tables are also identical to those of 2026-12-03. After 49672630 all reads are identical too. After d3676249 the reads differ only in `source_sha256` and `source_size` of seven untagged files (three of corpus-untagged, four of forms-untagged). The scorecard tool writes the stripped copy with lopdf, and lopdf 0.48 now writes every digit of a real (`1294.92188`, not `1294.9219`). Apart from these two lines, the reads of these files are the same.

### Holds re-checked

- rmcp and rmcp-macros stay at 3.11.0. 3.12.1 is still the newest. It still answers an over-long stdio line itself, so one request id gets two answers. The follow-up upstream (configured limit in the message, late ids) is not released.
- hayro, hayro-interpret and hayro-syntax stay at 0.8.0. 0.9.0 is still the newest. #1620 (`font_cache_key` replacement) and #1864 (i32 overflow in the glyph cache) are still open. A likely fix for #1865 (#1908) is on main but not released.
- Rust stays at 1.99.1. There is no 1.99.2. 1.100.0 and 1.100.1 have open regressions that touch the gate (#166324 debuginfo on x86_64-pc-windows-msvc, #164727 coherence time).
- Not in this update: rustls stays at 0.23.46 (Jordi, 2026-12-05): 0.23.48 deprecates `ring::default_provider()` with no replacement, and the ring provider is a recorded exception. CI pins are in their own PR on main.

## Update of 2026-12-25: GIF, WebP and BMP through image

On `feat/picture-facts`, base 75b3b0ad. The crate rezzer-picture turns on the features `gif`, `webp` and `bmp` of image 0.25.10, which the workspace had with `png` only. PNG stays on png and JPEG on zune-jpeg. bmp pulls in no crate.

| Crate added to the lock | Version | Licence | Released | Pulled by |
|---|---|---|---|---|
| gif | 0.14.2 (newest) | MIT OR Apache-2.0 | 2026-04-09 | image, feature `gif` |
| color_quant | 1.1.0 (2.0.0 is newest) | MIT | 2020-10-09 | gif, which asks for 1.1 |
| weezl | 0.1.12 (0.2.1 is newest) | MIT OR Apache-2.0 | 2025-11-11 | gif, which asks for 0.1 |
| image-webp | 0.2.5 (newest) | MIT OR Apache-2.0 | 2026-12-02 | image, feature `webp` |
| quick-error | 2.0.1 (newest) | MIT/Apache-2.0 | 2021-05-07 | image-webp |

None is yanked and none has an advisory: `cargo deny --all-features --locked check` gives advisories ok, bans ok, licenses ok, sources ok. All licences are already in the lists of deny.toml and about.toml. color_quant and quick-error are small and have had no change for years; no advisory calls them unmaintained.

weezl is now in the lock twice: lopdf and pdfparts use 0.2.1. It has an entry with its reason in the skip list of deny.toml, which goes when gif moves to weezl 0.2.

The decoders do not bound what they allocate by themselves (WebPDecoder does not use `max_alloc`), so rezzer-picture checks size, data and memory from the file's own blocks before it calls them. See the module comment of `crates/rezzer-picture/src/formats.rs`; `tests/picture_memory.rs` compares the real peak with the need. It has to be measured again on a bump of image, gif or image-webp.

### Release binary

`cargo build --release -p rezzer --locked` on macOS arm64: 45,200,032 bytes against 44,780,784 at the base, 419,248 bytes more (+0.94%).
