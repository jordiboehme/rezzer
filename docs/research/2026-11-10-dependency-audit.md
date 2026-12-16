# Dependency audit, 2026-11-10

Branch `chore/deps-2026-11`, made from `origin/main` at 5678c56. All versions were checked on
2026-11-10 at the source: the crates.io API for crates, `gh release list` and the GitHub API
for the toolchain, CI tools and Actions. Changelogs were read from the pinned version to the
new one (CHANGELOG.md in the repository, GitHub releases, or the commit list where a project
keeps neither).

Summary: 8 of 47 pinned crates bumped, 3 held (the hayro family), 36 already current. The Rust
toolchain (1.99.1) is current. 5 CI pins bumped, 1 held. Transitive crates updated with
`cargo update`. The fuzz lock, which no longer resolved, now matches the workspace.

## Gate

On the final tree (macOS, Apple silicon): `cargo nextest run --workspace` 3382 passed, 6
skipped; `cargo clippy --workspace --all-targets -- -D warnings` clean on the host,
`x86_64-unknown-linux-gnu` and `x86_64-pc-windows-msvc`; `cargo fmt --all --check` clean;
`cargo deny --all-features --locked check` ok for advisories, bans, licenses and sources (the
duplicate warnings are the same as on main). No snapshot or golden file changed. The fuzz crate
builds with `cargo check`, and every crate it shares with the workspace lock has the same
version.

In the PDF area this branch changes only `crates/formats/pdfparts/tests/meta.rs` (one test
fixture), so a merge with the PDF work in progress should not conflict.

## Release age and the dependabot cooldown

`.github/dependabot.yml` waits 7 days before it proposes a new release, so a broken or
malicious version has time to be yanked. Almost every new release here is younger than that:
zip 9.5.0 and brotli-decompressor 6.3.1 are from 2026-11-09. This branch was asked for
explicitly and is not pushed. Do not merge it before 2026-11-16, and check crates.io for yanks
of the new pins first. (Changed on 2026-11-11, see "Recheck 2026-11-11" below.)

## All pinned crates

Maintenance: "active" means a release or a push to the repository within the last six months
and no RUSTSEC advisory. `cargo deny check advisories` reports no advisory for any crate in the
tree, including unmaintained ones.

| Crate | Old pin | New pin | Latest release | Maintenance |
|---|---|---|---|---|
| rmcp | 3.8.0 | 3.9.0 | 2026-11-05 | active, fast release cycle |
| clap | 4.6.7 | current | 2026-09-14 | active |
| serde | 1.0.229 | current | 2026-07-18 | active |
| serde_json | 1.0.154 | current | 2026-10-11 | active |
| thiserror | 2.0.21 | current | 2026-09-23 | active |
| sha2 | 0.11.1 | current | 2026-10-12 | active |
| memmap2 | 0.9.12 | current | 2026-10-21 | active |
| chardetng | 1.0.0 | current | 2026-03-30 | active, slow and stable |
| encoding_rs | 0.8.44 | current | 2026-10-30 | active |
| pulldown-cmark | 0.13.6 | current | 2026-10-30 | active |
| csv | 1.4.0 | current | 2025-10-17 | active (repository push 2026-08-04), finished crate |
| whatlang | 0.18.0 | current | 2025-10-16 | low activity (last push 2025-12-24), see below |
| tokio | 1.54.1 | current | 2026-10-21 | active |
| schemars | 1.2.3 | current | 2026-10-12 | active |
| toml | 1.1.8 | 1.2.1 | 2026-11-06 | active |
| saphyr-parser | 0.3.3 | current | 2026-10-27 | active |
| anyhow | 1.0.104 | current | 2026-07-18 | active |
| insta | 1.49.0 | current | 2026-10-03 | active |
| tempfile | 3.27.0 | current | 2026-03-11 | active (push 2026-10-30) |
| assert_cmd | 2.2.2 | current | 2026-05-11 | active |
| predicates | 3.1.4 | current | 2026-02-11 | active (push 2026-11-02) |
| zip | 9.2.2 | 9.5.0 | 2026-11-09 | active, six releases in one week |
| cfb | 0.16.0 | current | 2026-10-31 | active |
| libc | 0.2.191 | current | 2026-10-16 | active |
| rustix | 1.1.6 | current | 2026-10-27 | active |
| flate2 | 1.1.10 | 1.1.11 | 2026-11-06 | active |
| base64 | 0.23.1 | current | 2026-08-04 | active |
| percent-encoding | 2.3.2 | current | 2025-08-21 | active (rust-url push 2026-10-30), finished crate |
| unicode-normalization | 0.1.26 | current | 2026-10-16 | active |
| formualizer-parse | 4.1.0 | 4.2.0 | 2026-11-08 | active |
| quick-xml | 0.42.0 | current | 2026-08-22 | active |
| calamine | 0.38.0 | current | 2026-11-02 | active |
| lopdf | 0.46.0 | 0.47.0 | 2026-11-04 | active |
| weezl | 0.2.1 | current | 2026-05-15 | active |
| adler2 | 2.0.1 | current | 2025-06-09 | quiet (no push since 2025-06), finished crate, tiny |
| brotli-decompressor | 6.2.0 | 6.3.1 | 2026-11-09 | active |
| hayro | 0.8.0 | held at 0.8.0 (0.9.0 out) | 2026-11-02 | active |
| hayro-interpret | 0.8.0 | held at 0.8.0 (0.9.0 out) | 2026-11-02 | active |
| hayro-syntax | 0.8.0 | held at 0.8.0 (0.9.0 out) | 2026-11-02 | active |
| kurbo | 0.13.1 | current | 2026-05-13 | active |
| skrifa | 0.49.0 | current | 2026-10-21 | active |
| read-fonts | 0.46.0 | current | 2026-10-21 | active |
| unicode-bidi | 0.3.18 | current | 2024-12-16 | quiet releases, repository push 2026-09-15 |
| rxing | 0.9.3 | 0.9.4 | 2026-11-08 | active |
| ratatui | 0.30.2 | current | 2026-06-19 | active |
| crossterm | 0.29.0 | current | 2025-04-05 | active repository (push 2026-11-01), no release since 2025-04 |
| libfuzzer-sys (fuzz) | 0.4.13 | current | 2026-06-04 | active |

No crate-level pins exist outside the workspace table, except the fuzz crate (`fuzz/Cargo.toml`),
which pins libfuzzer-sys and its own zip.

New transitive crates: zip 9.5.0 now pulls in `zeroize` (Apache-2.0 OR MIT) and
`constant_time_eq` (CC0-1.0 OR MIT-0 OR Apache-2.0) even with default features off. Both are
small and pass cargo-deny.

## Toolchain and CI

| Item | Old | New | Notes |
|---|---|---|---|
| Rust (rust-toolchain.toml, cargo-deny-action `rust-version`) | 1.99.1 | current | 1.99.1 is the latest stable (2026-10-16) |
| cargo-nextest (ci.yml) | 0.9.149 | 0.9.151 | see below |
| cargo-cyclonedx (release.yml) | 0.5.9 | held at 0.5.9 | 0.5.10 released today, not yet in install-action's manifest |
| cargo-about (release.yml) | 0.9.3 | current | |
| cargo-auditable (release.yml) | 0.7.7 | current | |
| cargo-fuzz (fuzz.yml) | 0.13.2 | current | |
| cargo-deny (local and cargo-deny-action) | 0.20.2 | current | |
| actions/checkout | v7.0.1 | current | |
| actions/upload-artifact | v7.0.2 | current | |
| actions/download-artifact | v8.0.2 | current | |
| actions/attest | v4.2.2 | current | |
| EmbarkStudios/cargo-deny-action | v2.1.1 | current | |
| github/codeql-action | v4.39.1 | v4.39.3 | |
| zizmorcore/zizmor-action | v0.8.0 | v0.8.1 | |
| taiki-e/install-action | v2.87.32 | v2.90.3 | its manifest knows nextest 0.9.151 |
| sigstore/cosign-installer | v4.1.2 | v4.1.3 | |
| ossf/scorecard-action | v2.5.0 | current | |
| Swatinem/rust-cache | v2.9.3 | current | |
| devops-actions/actionlint | v0.1.13 | current | |

Every Action stays pinned by commit SHA with the version in a comment. The SHAs were taken
with `gh api repos/<owner>/<repo>/commits/<tag>`, so annotated tags resolve to the commit.

cargo-nextest 0.9.150 fixes GHSA-vc25-qg58-w57c: with the experimental run recording,
`cargo nextest run --rerun` on a crafted portable recording could run code during the build.
Rezzer does not use run recording, so it did not affect us. 0.9.151 fixes test groups with
`threads-required` (not used here) and a panic when reusing builds for custom targets.
nextest suggests `nextest-version = "0.9.150"` in `.config/nextest.toml` as a floor; that is a
small follow-up if wanted.

## Bumped crates

### zip 9.2.2 to 9.5.0

- Breaking: none for us. Rezzer reads entries through `ZipArchive` in zipguard and writes test
  archives with `ZipWriter`.
- Features: `ZipIterable::files_with_reader` (9.4.0), `OwnedZipFileEntry` (9.4.1), an
  `ExtractOptions` root directory filter (9.5.0). None is needed: zipguard does its own entry
  walk and never extracts to disk.
- Bugs and security: eight GitHub advisories were published between 2026-10-26 and
  2026-11-07 (stream extraction, `deep_copy_file` memory, colliding normalized paths, staging
  file permissions). All are fixed in 9.1.0, below our old pin, and all are in extraction or
  copy paths Rezzer does not use. The "Merge commit from fork" commits in 9.2.3 to 9.4.2 are
  further hardening of extraction (symlinks, Windows ADS and reserved names). Nothing that
  could have hit zipguard.
- Six releases in one week. No release reverts or re-fixes an earlier one.

### lopdf 0.46.0 to 0.47.0

Rezzer parses PDF objects with its own parser in pdfparts and uses lopdf for its data types,
the page walk and the standard security handler (`decrypt_object`, `EncryptionState`).

- Breaking for us: `Document::save_to` now raises the header to 1.5 when it writes a
  cross-reference stream (#627). This only touches test fixtures: `pdfparts/tests/meta.rs`
  `version_from_header_or_catalog` built a 1.4 file and now writes a classic cross-reference
  table, as the other fixture builders already did. The reader is unchanged.
- Bug that could have hit us: V4 and V5 encryption with `/StmF /Identity`, `/StrF /Identity`
  or omitted default filter names fell back to RC4 (#624), which corrupts strings and streams
  that should stay clear. This path runs in `pdfparts/src/parse/crypt.rs` for every encrypted
  PDF. Our tests and the corpus have no file with Identity crypt filters, so they would not have
  shown it. A test file with `/StmF /Identity` would be a good addition to the corpus.
- Other fixes (dates without a UT offset, named destinations without `/D`, referenced outline
  titles, inherited `/Resources`, object stream comments, free entries of earlier revisions,
  default decompression bound of 256 MiB) are in lopdf's own loader and document helpers.
  pdfparts has its own versions of these (own parser, own date reader in `objects.rs`, own
  decompression guard), so they did not affect us.
- Features: `/Trapped` in `PdfMetadata`, linearization parameters and revision count. pdfparts
  already reads revisions itself (`revisions.rs`); `/Trapped` could be added to the PDF
  metadata in `meta.rs` if wanted, but it needs no lopdf help.

### rmcp 3.8.0 to 3.9.0

- Breaking: none. The `#[tool]` macros and `schema_for_output` keep their API.
- Behaviour change: `schema_for_output` now builds the output schema for the serialize contract
  (#1378): an `Option` without `skip_serializing_if` is `required`. Rezzer uses it for
  `RezOutput` (`rezzer-mcp/src/tools.rs`, wired in `lib.rs`). Its fields `page`, `format`,
  `sha256` and `main_file` are always written (as null when empty), so the `rez` output schema
  in `tools/list` now lists them as required; `message` is skipped when empty and stays
  optional. This matches what the server sends, so it does not break a client; it is a small,
  correct change to the MCP contract. `rez_declares_an_output_schema` checks the properties,
  not `required`, so no test changed.
- Bugs: "don't treat `_meta` alone as a CallToolResult" (#1405), protocol error replies kept
  across cancellation (#1370). These are relevant to the stdio server but no test showed a
  difference. GHSA-c9f9-cp8h-jcj5 (unbounded response body in Streamable HTTP clients) does
  not affect us: Rezzer is a stdio server and uses the client only in tests. It matters for the
  later server mode.
- Feature: the Skills extension (SEP-2640). Rezzer could offer a skill that tells an agent how
  to use `rez` and how to read OKF output; worth a look for `rezzer-mcp` later.

### rxing 0.9.3 to 0.9.4

No changelog and no GitHub tag for 0.9.4; read from the commit list.

- Breaking: none.
- Bugs that could have hit the barcode reader (`crates/formats/barcodes`): QR byte mode now
  guesses the charset from the data with ISO-8859-1 as the default, as the specification says,
  and honours the `CharacterSet` hint; Code 128 no longer stops at 80 characters and ignores
  function codes in the checksum; Data Matrix Base 256 bytes are kept unchanged and ECIs above
  899 are treated as unknown; PDF417 handles ECI codewords 925 and 926; RSS Expanded uses the
  2023 GS1 AI table; EAN-2 add-ons are decoded from the found guard. The barcode tests all pass
  unchanged, so our test codes do not use these cases. Real QR codes with Latin-1 text or long
  Code 128 codes would read better now. Rezzer passes no `CharacterSet` hint, so QR byte mode
  without an ECI goes through rxing's guess. The new guess (`common/string_utils.rs`) still
  returns UTF-8 for valid UTF-8 with a multi-byte character, so codes made by phones keep
  decoding as UTF-8; only bytes that are neither UTF-8 nor Shift_JIS now fall to ISO-8859-1.
- Jordi's own fix for the MaxiCode detector loop on narrow images is in this release. Rezzer
  never asks for MaxiCode, so it was not reachable.

### formualizer-parse 4.1.0 to 4.2.0

- Breaking: none in the API.
- `ParserError.position` is now a byte offset everywhere (before, some sites gave a token
  index). formulakit does not use the position.
- The parser now refuses a union with a constant operand: `=1,000` was read as the union of 1
  and 0. The sheet reader will now say it cannot read such a formula instead of showing a wrong
  structure. An improvement; no test changed.

### toml 1.1.8 to 1.2.1

Serializer speedups and a `size_hint` in the deserializer. Rezzer only deserializes (config in
`rezzer-pipeline/src/config.rs`, `+++` frontmatter in `rezzer-read-markdown`). No effect.

### flate2 1.1.10 to 1.1.11

Fixes in gzip header reads after input errors and sync flushes across output buffer
boundaries. Rezzer uses raw `Decompress` with its own loop in the PDF decode guard,
`ZlibEncoder` for packing, and `DeflateDecoder` in `rezzer-detect/src/zipwalk.rs`; no gzip.
Nothing that could have hit us.

### brotli-decompressor 6.2.0 to 6.3.1

A large rework of the decoder internals (Huffman table sizing, command loop, bit reader) for
speed and lower memory, with allocation failures now reported instead of aborting. 6.3.1 sizes
the one-shot ring buffer from the output buffer. Rezzer uses the streaming
`DecompressorWriter` for the PDF `/BrotliDecode` filter in `pdfparts/src/guard/decode.rs`.
The tests pass. Because the rework is large and two days old, this is the bump most worth the
cooldown wait. The older brotli-decompressor 5.0.3 stays in the tree through hayro-cmap and
brotli 8.

### Transitive

aes, cc, crc32fast, hayro-cmap 0.1.0 to 0.1.1, hayro-postscript 0.1.0 to 0.2.0, inout, itoa,
js-sys, log, rxing-one-d-proc-derive, smallvec, syn, unicode-properties, uuid, wasm-bindgen,
winnow. All tests pass.

## Held back

### hayro, hayro-interpret, hayro-syntax 0.8.0 (0.9.0 available)

hayro 0.9 moves fonts into a new `hayro-font` crate. With that, `OutlineGlyph::font_cache_key`
is gone, and nothing public links a glyph to its font dictionary any more:
`OutlineGlyph::identifier` and `font_data().cache_key` depend only on the font program (two
dictionaries over one program, or every non-embedded Helvetica, look the same), and
`font_data()` is `None` for Type 1 fonts.

The PDF text device in `crates/readers/rezzer-read-pdf/src/text.rs` joins every glyph with the
font information Rezzer reads from the font dictionary (`known.fonts`, keyed by the
dictionary's cache key): whether the font is embedded (text from the font's own tables), its
style, and whether it is a barcode font. Without the key, the text output would get worse.

Upstream has an open pull request for exactly this: LaurenzV/hayro#1734 "Expose the font
dictionary of a glyph run" adds `GlyphRun::font_dict()`. Once a release has it, the bump is
small. The other two breaks are easy: `Device::begin_marked_content` takes the property list
dictionary instead of an MCID (read `/MCID` from it), and `InterpreterSettings::render_annotations`
became `render_content` (`RenderContent::PAGE`). `kurbo` stays at 0.13.

What 0.9 would give us: one copy fewer of skrifa and read-fonts (hayro-font uses skrifa 0.49,
so skrifa 0.46.2 and read-fonts 0.43.3 drop out; skrifa 0.44.0 and read-fonts 0.41.0 stay in
the lock through glifo under vello_cpu, hayro's renderer), character codes and the property list given to
devices, better Unicode mapping of glyph names, the `Crypt` filter, text with render mode 7 as
invisible text, and many fixes for panics and memory use on malformed files.

What it would take: a release with `GlyphRun::font_dict()`, then key the text device by the
run's font dictionary (`Dict::cache_key()`, the same key `set_font` already uses), adapt
the two `Device` impls (`text.rs`, `render/cost.rs`) and the settings, and check the PDF
golden files for changed text. This touches rezzer-read-pdf, where another branch is at work.

### cargo-cyclonedx 0.5.9 (0.5.10 available)

Released today. taiki-e/install-action v2.90.3, the newest, does not list it yet, so the
pinned install would fall back to a slower path or fail. Bump once install-action knows it.
0.5.10 adds CycloneDX 1.6 and 1.7 output and license inheritance for target subcomponents.

## Crates to consider replacing

None needs action now. No crate in the tree has a RUSTSEC advisory, and no repository is
archived.

- whatlang 0.18.0: last release 2025-10, last push 2025-12. Still fine; watch it. If it gets
  an unmaintained advisory, a small clean-room trigram detector in its own format crate
  would be the way out (see docs/research/2026-10-27-language-detection.md).
- crossterm 0.29.0: no release since 2025-04 but the repository is active. Only used by the
  terminal view.
- adler2 2.0.1 and unicode-bidi 0.3.18: quiet but finished. adler2 is already in the tree
  through miniz_oxide.
- Duplicates: skrifa 0.46.2 and read-fonts 0.43.3 (from hayro-interpret 0.8) go away with
  hayro 0.9; skrifa 0.44.0 and read-fonts 0.41.0 (glifo under vello_cpu) and
  brotli-decompressor 5.0.3 (brotli 8 under hayro-cmap) stay after that.
- Holding hayro also leaves out 0.9's fixes for panics, stack overflows and large allocations
  on malformed files. A stack overflow aborts the process past `catch_unwind`, and Rezzer reads
  hostile PDFs. Bump as soon as a hayro release has `GlyphRun::font_dict()`.

## Recheck 2026-11-11

Every exact pin was compared with the crates.io `max_stable_version` on 2026-11-11, and the
toolchain and CI items with `gh release list` and the GitHub API, as above. Changelogs were read
from the pin to the new version (GitHub release notes, the fontations release pull request
#2459 and the commit lists).

Summary: 3 crates bumped (zip, skrifa, read-fonts), the hayro family still held, all other
pins current. Toolchain and CI unchanged: everything is current except cargo-cyclonedx, which
stays held.

| Crate | Old pin | New pin | Released | Notes |
|---|---|---|---|---|
| zip | 9.5.0 | 9.5.1 | 2026-11-10 | one write fix, see below |
| skrifa | 0.49.0 | 0.50.0 | 2026-11-10 | Type 1 behind a feature, see below |
| read-fonts | 0.46.0 | 0.47.0 | 2026-11-10 | with skrifa |
| hayro, hayro-interpret, hayro-syntax | 0.8.0 | held at 0.8.0 | 0.9.0 from 2026-11-02 | `font_dict()` still not released |

The fuzz lock moved with the workspace lock: zip, skrifa and read-fonts have the same versions in
both. No other package in either lock changed.

### Gate

On the final tree (macOS, Apple silicon): `cargo nextest run --workspace` 3382 passed, 6
skipped; `cargo clippy --workspace --all-targets -- -D warnings` clean on the host,
`x86_64-unknown-linux-gnu` and `x86_64-pc-windows-msvc`; `cargo fmt --all --check` clean;
`cargo deny --all-features --locked check` ok for advisories, bans, licenses and sources, with
the same duplicate warnings as before (skrifa and read-fonts are still two built copies each).
No snapshot or golden file changed. The fuzz crate builds with `cargo check`.

### zip 9.5.0 to 9.5.1

- Breaking: none.
- Bug: `raw_copy_file` now keeps an encrypted entry decryptable (#1288); it used to lose the
  ZipCrypto check byte flag. Rezzer never copies raw entries (zipguard reads, tests write with
  `ZipWriter`), so it did not affect us.
- The other commits are CI updates.

### skrifa 0.49.0 to 0.50.0, read-fonts 0.46.0 to 0.47.0

Rezzer uses them only in `rezzer-read-pdf/src/text.rs` (`GlyphNames::read`): skrifa `FontRef`
for the cmap and the glyph names of embedded TrueType and OpenType programs, read-fonts
`CffFontRef::new_cff` for the charset of bare CFF programs, and `ps::agl` for glyph names.

- Breaking: Type 1 font support is now behind a `type1` feature, off by default (#2457, about
  62 KB of code). Rezzer does not read Type 1 programs with read-fonts (hayro handles them), so
  it needs no new feature. The workspace builds and tests pass with the default features.
- Bugs near what we use: a format 0 CFF charset lookup is now bounded to the glyph count
  (#2397), and CFF custom encodings no longer map codes to glyphs past the font (#2398).
  Rezzer walks the charset with `charset().iter()` (glyph to string id), which in 0.46 already
  stops at the glyph count (`string_id` checks it), and never calls `Encoding::map`, so these
  were not reachable. The fixes harden only Rezzer's own copy: hayro 0.8's skrifa 0.46.2 still
  has them. Also new: no overflow on an `i32::MIN` roll shift in the CFF interpreter
  (#2393), offsets in generated code add with saturation, and malformed VARC and AAT tables
  are handled.
- Other changes: CID-keyed Type 1 support, a fix for MIRP twilight points in hinting, classic
  ClearType `hdmx` handling, speedups of layout closure and `IntSet`. Nothing Rezzer uses.
- Duplicates: skrifa 0.49.0 and read-fonts 0.46.0 were only used by `rezzer-read-pdf`, so the
  bump replaces them and adds no copy. The lock still lists three skrifa and three read-fonts
  versions (0.44.0 and 0.41.0 from glifo under vello_cpu, 0.46.2 and 0.43.3 from
  hayro-interpret 0.8, and now 0.50.0 and 0.47.0). Only two of each are built: `cargo tree -d`
  and cargo-deny show 0.46.2 and 0.50.0 (0.43.3 and 0.47.0), because no enabled feature pulls
  glifo's copy in. One change to the plan above: hayro-font 0.5
  and hayro main both use skrifa 0.49. The hayro bump drops a copy only if Rezzer then pins
  skrifa and read-fonts to the version hayro-font uses. The comment at the pin in `Cargo.toml`
  says so. Staying at 0.49 today would not save a copy, so the bump costs nothing now.

### hayro still held

LaurenzV/hayro#1734 "Expose the font dictionary of a glyph run" is still open, with no review
and no activity since 2026-11-03. hayro main has no public `font_dict` (only the internal
`resolve_font(font_dict)`), and no release came after 0.9.0. The hold from above stands. hayro
main has since added more safety work (JBIG2 memory and size limits, cancel handles for JBIG2
and CCITT), which is one more reason to bump once the pull request is released.

### Toolchain and CI

| Item | Pin | Latest | Notes |
|---|---|---|---|
| Rust | 1.99.1 | 1.99.1 (2026-10-16) | current |
| cargo-nextest | 0.9.151 | 0.9.151 (2026-11-03) | current |
| cargo-cyclonedx | 0.5.9 | 0.5.10 (2026-11-10) | still held: install-action's manifest lists 0.5.9 as the newest, on v2.90.3 and on main |
| cargo-about, cargo-auditable, cargo-fuzz, cargo-deny | 0.9.3, 0.7.7, 0.13.2, 0.20.2 | same | current |
| taiki-e/install-action | v2.90.3 | v2.90.3 (2026-11-08) | current |
| actions/checkout, upload-artifact, download-artifact, attest | v7.0.1, v7.0.2, v8.0.2, v4.2.2 | same | current |
| EmbarkStudios/cargo-deny-action | v2.1.1 | v2.1.1 | current |
| github/codeql-action | v4.39.3 | v4.39.3 (2026-11-04) | current |
| zizmorcore/zizmor-action | v0.8.1 | v0.8.1 | current |
| sigstore/cosign-installer | v4.1.3 | v4.1.3 | current |
| ossf/scorecard-action, Swatinem/rust-cache, devops-actions/actionlint | v2.5.0, v2.9.3, v0.1.13 | same | current |

### Release age and merge

On 2026-11-11 zip 9.5.1, skrifa 0.50.0 and read-fonts 0.47.0 are one day old,
brotli-decompressor 6.3.1 two days, formualizer-parse 4.2.0 and rxing 0.9.4 three days, toml
1.2.1 and flate2 1.1.11 five days and rmcp 3.9.0 six days. Only lopdf 0.47.0 (2026-11-04) is
past the 7-day dependabot cooldown. The owner chose to merge on 2026-11-11 without waiting for
the cooldown. Just before the merge (2026-11-11, 07:52 UTC), every new pin of this branch was
checked on crates.io and none is yanked: rmcp 3.9.0, toml 1.2.1+spec-1.1.0, zip 9.5.1, flate2
1.1.11, formualizer-parse 4.2.0, lopdf 0.47.0, brotli-decompressor 6.3.1, rxing 0.9.4, skrifa
0.50.0 and read-fonts 0.47.0. This replaces the date in "Release age and the dependabot
cooldown" above.

## HTTP client for `rezzer model pull` (2026-12-04)

`rezzer model pull` downloads the four vision model files from Hugging Face. Jordi decided on
2026-12-04: "add ISC to deny.toml; use the operating system's certificates instead". ISC is
now in the general allow list of deny.toml and in `accepted` of about.toml, last in both so
cargo-about keeps picking MIT for "Apache-2.0 OR ISC OR MIT". The single ISC exception for
libloading is gone, as the allow list covers it.

Checked on crates.io on 2026-12-04 (none yanked, no RUSTSEC advisory, `cargo deny` passes).
All three are optional dependencies of rezzer-vision behind its `pull` feature; rezzer-cli's
`pull` feature and rezzer's `vision` feature turn it on. Default and `--no-default-features`
builds of rezzer have no ureq, rustls or ring (`cargo tree -p rezzer -e normal | grep -cE
' ring v[0-9]'` is 0 there, 2 with `--features vision`). Without the feature `rezzer model
pull` says "This build of Rezzer has no vision."

| Crate | Pin | Released | Licence | Why |
|---|---|---|---|---|
| ureq | =3.5.2 | 2026-11-12 | MIT OR Apache-2.0 | blocking HTTP/1.1 client, pure Rust; no default features, only `rustls-no-provider` |
| rustls | =0.23.46 | 2026-10-14 | Apache-2.0 OR ISC OR MIT | TLS; features `ring`, `std`, `tls12` |
| rustls-native-certs | =0.8.5 | 2026-10-13 | Apache-2.0 OR ISC OR MIT | the root certificates of the operating system |

New crates in the lock through them: ring 0.17.14 (Apache-2.0 AND ISC, 2025-03-11, the newest
release), untrusted 0.9.0 (ISC), rustls-webpki 0.103.17 (ISC), subtle 2.6.1 (BSD-3-Clause),
rustls-pki-types 1.16.0, ureq-proto 0.7.1, utf8-zero 0.8.1, http 1.6.0, httparse 1.10.1,
getrandom 0.2.17, openssl-probe 0.2.2 (Linux), security-framework 3.7.0,
security-framework-sys 2.17.0 and core-foundation 0.10.1 (macOS), schannel 0.1.30 (MIT,
Windows), windows-sys 0.52.0 and windows-targets 0.52.6 with its windows_* crates (Windows);
all of those without a licence named here are MIT OR Apache-2.0.

Certificates: rustls-native-certs reads the keychain on macOS, the certificate store on
Windows and the CA files on Linux (SSL_CERT_FILE, SSL_CERT_DIR, then the usual /etc/ssl
places through openssl-probe). There is no bundled list: `webpki-roots` and
`webpki-root-certs` (CDLA-Permissive-2.0) are not in the graph (`cargo tree -i` finds neither,
also with `--target x86_64-unknown-linux-gnu`, `x86_64-pc-windows-msvc` and `all`). When the
store holds no certificate, `pull` fails with a message that names it.

Not chosen:

- ureq's `rustls` feature: it brings webpki-roots.
- ureq's `platform-verifier` feature: rustls-platform-verifier 0.7.1 brings webpki-root-certs
  for wasm32, and cargo-deny checks all targets, so the licence check fails.
- rustls' default aws-lc-rs provider: a large C library (aws-lc-sys) for what ring gives.

Crypto provider: ring. Jordi decided on 2026-12-04 to keep ring as the rustls crypto provider,
as an exception to the spec's "pure Rust with rustls". ring compiles C and assembly in its
build script; its licence is Apache-2.0 AND ISC. It is only in builds with the `pull` feature,
that is vision builds. rustls is pinned to 0.23.46, a version before the ring deprecation:
0.23.48 (2026-12-03) marks `rustls::crypto::ring::default_provider` deprecated ("no support for
post-quantum algorithms"), and 0.23.47 (2026-12-02) is inside the 7-day dependabot cooldown.
0.23.46 meets ureq 3.5.2's `^0.23.46`. Look at the provider choice again when rustls drops ring.

Notes:

- Cross checks from macOS for linux-gnu and windows-msvc with the `pull` feature fail without a
  C cross toolchain (ring's build script); without the feature they run.
- Two new duplicates in vision builds: getrandom 0.2.17 and windows-sys 0.52.0, both through
  ring 0.17.14. Not added to the skip list.
- Requests have a connect timeout of 30 s and a per-read timeout of 60 s, never a limit on the
  whole transfer. An https download refuses a redirect to plain http (`https_only`).
- about.toml lists cargo-about's `ring` workaround for ring's LICENSE-BoringSSL and
  LICENSE-other-bits.

## Vision in the macOS and Linux builds (2026-12-04)

rezzer's `vision` feature is now a default feature. It turns on rezzer-vision's `engine`
(pagevision's detectors and Qwen through llama-cpp-2 =0.1.161 and llama-cpp-sys-2 0.1.161)
and rezzer-cli's `pull` (ureq, rustls and ring, see the section above). The macOS and Linux
release builds use the default features; the Windows release builds and the Windows CI legs
use `--no-default-features --features fmt-text,fmt-markdown,fmt-csv,fmt-xlsx,fmt-ods,fmt-pdf`.
`cargo tree -p rezzer` with those flags finds neither llama-cpp-sys-2 nor ring for
x86_64-pc-windows-msvc and aarch64-pc-windows-msvc. No OpenMP: `cargo tree -p rezzer -e features
--target x86_64-unknown-linux-musl | grep -c openmp` is 0 (also for aarch64); pagevision takes
llama-cpp-2 without default features, so its `openmp` feature is off and libgomp is never
linked. llama-cpp-2 turns on llama-cpp-sys-2's default feature `common`, which builds
llama.cpp's common library (with cpp-httplib) next to mtmd.

So vision builds have C (ring) and C++ (llama.cpp and ggml). The crate licence of
llama-cpp-sys-2 is MIT OR Apache-2.0, and cargo-deny and cargo-about see only that. The C and
C++ code it compiles has its own licences. These files are compiled into the binary (CMake
targets llama, ggml, mtmd, common and vendor/hash with the options of llama-cpp-sys-2's
build.rs: no tools, no server, no curl, KleidiAI off; build.rs turns OpenSSL off only for
Emscripten, so .cargo/config.toml sets `CMAKE_DISABLE_FIND_PACKAGE_OpenSSL=ON` and cpp-httplib
finds no OpenSSL; before that it found Homebrew's libssl on a Mac, see the notes):

| Code | Path in the crate | Licence | Copyright line |
|---|---|---|---|
| llama.cpp, ggml | llama.cpp/LICENSE | MIT | Copyright (c) 2023-2026 The ggml authors |
| llamafile sgemm | ggml/src/ggml-cpu/llamafile/sgemm.cpp | MIT | Copyright 2024 Mozilla Foundation |
| YaRN rope | ggml/src/ggml-cpu/ops.cpp, ggml-metal/kernels/rope.metal | MIT | Copyright (c) 2023 Jeffrey Quesnelle and Bowen Peng |
| JSON for Modern C++ 3.12.0 | vendor/nlohmann | MIT | 2013 - 2025 Niels Lohmann (with parts by Evan Nemerson, The Abseil Authors, Björn Hoehrmann and Florian Loitsch, declared MIT in the file) |
| cpp-httplib | vendor/cpp-httplib | MIT | Copyright (c) 2017 yhirose |
| rotate-bits | vendor/hash/rotate-bits | MIT | Copyright (c) 2021 William Casarin |
| stb_image | vendor/stb | MIT or Unlicense | Copyright (c) 2017 Sean Barrett |
| miniaudio | vendor/miniaudio | Unlicense or MIT-0 | Copyright 2026 David Reid |
| subprocess.h | vendor/sheredom | Unlicense | none (public domain dedication) |
| base64.hpp | common/base64.hpp | Unlicense | none (public domain dedication) |
| xxHash | vendor/hash/xxhash | BSD-2-Clause | Copyright (c) 2012-2021 Yann Collet |
| SHA-1 | vendor/hash/sha1/sha1.c | public domain | By Steve Reid, "100% Public Domain" |
| SHA-256 | vendor/hash/sha256 | public domain | "2010-06-11 : Igor Pavlov : Public domain" |
| ring | crate ring 0.17.14 | Apache-2.0 AND ISC | Brian Smith; BoringSSL parts under Apache-2.0 |

xxHash (BSD-2-Clause) and the two plain public domain dedications of SHA-1 and SHA-256 (no
SPDX licence) were outside the allow list. mtmd links vendor/hash for its image hashes, so they
are in every vision build. Jordi decided on 2026-12-04: "add all three". deny.toml and
about.toml now allow `BSD-2-Clause` and `LicenseRef-Public-Domain`, and both tools have a
clarification for llama-cpp-sys-2 with the expression `(MIT OR Apache-2.0) AND BSD-2-Clause AND
LicenseRef-Public-Domain`, pinned to the three files (cargo-deny by its xxHash32 file hash,
cargo-about by sha-256). `cargo deny list` now shows llama-cpp-sys-2 with MIT, Apache-2.0,
BSD-2-Clause and LicenseRef-Public-Domain. The three texts are in
licenses/vendored-native-code.txt and so in the release notices.

Crates without a licence file in their package, which cargo-about `--fail` could not list:
candle-nn 0.11.1 (MIT OR Apache-2.0), llama-cpp-2 0.1.161 and llama-cpp-sys-2 0.1.161 (MIT OR
Apache-2.0), pulp-wasm-simd-flag 0.1.1 (MIT). about.toml clarifies each with the upstream
LICENSE-MIT and LICENSE-APACHE (pulp: LICENSE) at the commit of the crate's
.cargo_vcs_info.json, pinned by sha-256; all four are MIT or Apache-2.0 as declared. r-efi
5.3.0 has no licence file either, but it is UEFI only and outside the six release targets.

Notices: licenses/vendored-native-code.txt holds the texts above, copied unchanged from
llama-cpp-sys-2 0.1.161, and scripts/third-party-notices.sh appends it to
THIRD-PARTY-NOTICES.txt after the bundled data. The notices job in release.yml checks a line
of each text and the crate entries llama-cpp-sys-2 and ring. ring's texts come through
cargo-about's ring workaround (about.toml). On a bump of llama-cpp-2 or llama-cpp-sys-2, check
the vendor folder and the CMake targets again and update the file.

Linux musl: musl-tools has no C++ standard library for musl. The musl legs build with zig
0.17.1 (PyPI ziglang) through cargo-zigbuild 0.24.1, both pinned by version and hash in
scripts/ci/zig-requirements.txt; zig links musl and LLVM's libc++, libc++abi and libunwind
statically. Those are build tools; the libc++ parts linked into the binary are Apache-2.0 WITH
LLVM-exception, which asks for no notice in a binary. The static musl link of llama.cpp is not
verified yet: it runs first in CI.

Notes:

- Subprocesses (AGENTS.md: no external processes). With llama.cpp's defaults, mtmd's video
  input (MTMD_VIDEO, on unless LLAMA_SUBPROCESS is off) and common/subproc.cpp use the sheredom
  subprocess.h code: mtmd_helper_bitmap_init_from_buf falls back to ffmpeg and ffprobe from
  PATH, reachable through llama-cpp-2's `MtmdBitmap::from_file` and `from_buffer`. pagevision
  uses only `from_image_data`. Two guards: clippy.toml forbids the two methods
  (`disallowed-methods`), and the build turns the code off. llama-cpp-sys-2 passes every
  `CMAKE_*` environment variable to CMake, so .cargo/config.toml sets `CMAKE_PROJECT_INCLUDE` to
  cmake/llama-no-subprocess.cmake, which sets `LLAMA_SUBPROCESS` and `MTMD_VIDEO` OFF (cache,
  FORCE); .cargo/config.toml itself sets `CMAKE_DISABLE_FIND_PACKAGE_OpenSSL=ON`. In CI the
  rust-cache key includes the hash of both files, and scripts/ci/check-llama-cmake.sh fails a
  job whose llama.cpp CMake cache has either option on or found an OpenSSL library. Checked on 2026-12-04 with a fresh
  release build on macOS: the CMake cache has `LLAMA_SUBPROCESS:BOOL=OFF`, `MTMD_VIDEO:BOOL=OFF`
  and `CMAKE_DISABLE_FIND_PACKAGE_OpenSSL=ON` and no OpenSSL library (before: ON, ON and
  /opt/homebrew/lib/libssl.dylib found); libmtmd.a has no posix_spawn and no "ffprobe" string
  (before: 7 posix_spawn symbols, 4 strings), libllama-common.a no posix_spawn (before: 7; only
  the stub of common_subproc, whose create() always fails, and a help text naming ffprobe stay).
  The release binary has no "ffmpeg" or "ffprobe" string before or after (the linker dropped the
  unused code). Its posix_spawn and execvp imports (10) are the same before and after, so they
  come from Rust code, not llama.cpp. llama-cpp-sys-2's build script does not rerun when these
  variables change: after a change, `cargo clean -p llama-cpp-sys-2`.
- musl itself (MIT) is linked statically into the Linux binaries, also before this change (Rust's
  self-contained musl). THIRD-PARTY-NOTICES.txt does not carry its notice yet.
