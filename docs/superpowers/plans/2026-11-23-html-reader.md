# HTML Reader Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Rezzer reads HTML, XHTML and MHTML pages into its document model (structure, page chrome apart from the main content, page metadata, forms, entities, links, pictures, an honest loss list), and offers a body entry point that the mail reader calls for HTML mail parts.

**Architecture:** Four new crates. `crates/formats/htmlparts` (model-free format crate) holds the capped tree built through the markup5ever `TreeSink`, the encoding sniff, the prolog and provenance scans, the RFC 3986 resolver, the hidden check, the neutral walk, landmarks, head metadata, JSON-LD, microdata and forms. `crates/formats/mimeparts` (model-free) wraps mail-parser for MHTML now and mail later. `crates/rezzer-html` (adapter library, not a reader) maps the neutral walk into model blocks, facets, assets and losses through `read_body`, the entry point that both the HTML reader and the mail reader call. `crates/readers/rezzer-read-html` is the reader for `FormatId::Html` and `FormatId::Mhtml`, behind the `fmt-html` feature.

**Tech Stack:** Rust 1.99.1 (edition 2024). New pins: html5ever `=0.40.1`, xml5ever `=0.40.0`, markup5ever `=0.40.0`, mail-parser `=1.0.1` (to `=1.0.2` from 2026-11-30, before mail builds), html-to-markdown-rs `=3.22.2` (dev-dependency only, cuttable). Reused pins: encoding_rs, serde_json, base64, percent-encoding, textenc, barcodes.

**Spec:** /Users/jordi/git/rezzer-code/docs/superpowers/specs/2026-10-28-rezzer-html-design.md. Its "Revision 2026-11-23" note at the top is binding and wins over the text below it. Read with it: /Users/jordi/git/rezzer-code/docs/research/2026-11-23-html-spec-recheck.md (what no longer matches the code, crate table, layout, what mail needs). The consumer of the body entry point: /Users/jordi/git/rezzer-code/docs/superpowers/specs/2026-11-23-rezzer-mail-design.md sections 5 and 5a. The parallel plan that touches the same files: /Users/jordi/git/rezzer-code/docs/superpowers/plans/2026-11-23-folder-input.md.

The spec was written to reuse EPUB and PPTX work that was never built (re-check section 0). Every "as EPUB" in the spec means "built here, by the rule this plan states". The spec's sections 17 (languages facet), 19.2 parts from headings, 22.4 (EPUB spec changes) and Webarchive are cut by the revision note.

**Precondition:** the dependency update (`chore/deps-0.2.0`) is merged into the integration branch `fix/pdf-code-blocks` before Task A1. Work happens in a new worktree from the integration branch, not in the stale `feat/html` worktree.

**Size:** 29 tasks in four parts (B5 and B7 are split into a, b and c to keep each dispatch at 2 to 4 items), each part ending in a tested state:

- **Part A** (A1 to A8): the shared layer below the model: crates, pins, `Source.mime`, detection, tree, encoding, XHTML, URLs, MIME. Nothing reads a page yet.
- **Part B** (B1 to B9, with B5a, B5b, B7a, B7b, B7c): the model additions, the walk, `rezzer-html` with `read_body`, and the HTML reader registered behind `fmt-html`. After Part B the mail plan can build on `read_body`.
- **Part C** (C1 to C8): metadata, forms, entities, notes, MHTML, frontmatter and overview, MCP and CLI, corpus and docs.
- **Part D** (D1): Markdown HTML blocks. Last, and cut first.

Cuttable if the plan runs long, in this order (each leaves an honest loss or a smaller facet, never a wrong value): D1; the html-to-markdown-rs comparison (C8); microdata (C3, JSON-LD stays); marked notes (C4, the links stay links); style-element CSS rules (B2, the `hidden` attribute, inline style and default hidden elements stay); shadow root slots (B8, the shadow tree is read without slot assignment and an Uncertain loss says so); barcode scan of pictures (B7c).

---

## Rulings on the open questions (2026-11-23, controller)

All nine recommendations are taken as written. Notes: (1) the folder plan's `open_bytes` takes `mime: Option<&str>` from its Task 2b on, so the HTML plan only fills `Source.mime`; (2) the release notes say that existing collections convert each unit once after the update because `max_markup_bytes` joins the settings; (3) png and zune-jpeg are already in the binary through hayro-syntax and vello, so B7c may add them as direct dependencies at the same versions. Execution: subagent-driven, one task per implementer dispatch, in worktree /Users/jordi/git/rezzer-html-0.2 on branch feat/html-reader from the integration branch. Mail starts after Part B and C5.

## Open questions for the controller

Each has a recommendation. The tasks are written to the recommendation; if the controller rules otherwise, the named tasks change.

**Q1. `open_bytes` and `Source.mime` (changes A2; changes folder plan Task 2).** The folder plan adds `Pipeline::open_bytes(&self, name: &str, bytes: Vec<u8>) -> Result<Opened, OpenError>`. **Recommendation:** the HTML plan adds `Source.mime: Option<String>` (A2). The folder plan's signature becomes, now, before either plan builds it:

```rust
pub fn open_bytes(&self, name: &str, bytes: Vec<u8>, mime: Option<&str>) -> Result<Opened, OpenError>
```

forwarding `mime` to `rezzer_detect::from_bytes_with_detector(name, mime, bytes, &self.config.limits, d)`, the same argument order as `run_bytes`. ZIP members and folder files pass `None`. The controller amends folder Task 2 with this one line, so the build order of the two plans does not matter. If the folder plan has already built the two-argument form, whichever plan merges second adds the argument and passes `None` at its call sites.

**Q2. `Limits.max_markup_bytes` (changes B1).** The one `Limits` field of this plan, shared by HTML pages, MHTML root parts and mail HTML parts. **Recommendation:** `max_markup_bytes: u64`, default 128 MiB (SingleFile pages carry every picture as `data:` text), placed after `max_text_bytes`. The folder plan adds five fields to the same struct; on merge both blocks stay, folder fields after this one. It goes into the cache key by itself (`cache.rs::key` serializes `Limits`), and it changes the folder plan's settings fingerprint, so every unit of an existing collection converts once after the merge. That is acceptable and goes into the release notes.

**Q3. Barcode scan of HTML pictures (changes B7c).** `barcodes::decode` takes Luma8 pixels. The default binary already holds `zune-jpeg 0.5.15` (through hayro-syntax) and `png 0.18.1` (through vello) in `Cargo.lock`, but no Rezzer crate depends on them directly. **Recommendation:** B7c adds `png = "=0.18.1"` and `zune-jpeg = "=0.5.15"` as direct dependencies of `rezzer-html` (no new crate in the binary), decodes PNG and JPEG assets to Luma8 under a pixel cap, and scans them. GIF, WebP and SVG get the spec's "not scanned for codes" Info loss. If the controller wants no new direct dependency, the scan is cut and every picture gets that loss. When hayro moves to 0.9, these pins follow the lockfile.

**Q4. Links into moved chrome and before the first heading (changes B5b, B6).** The reader resolves in-page links itself (revision note: no renderer change). A Section title renders as a Markdown heading (`rezzer-render/src/blocks.rs`, `fn section`), so its fragment is the slug of its title. **Recommendation:** fragments are computed after the chrome move, on the final block order, with one `SlugState` that registers both headings and chrome section titles in output order:
- target is a heading, or inside a heading: `#<that heading's slug>`
- target after a heading or chrome section title (nearest before it in final order): `#<that slug>`
- target in the main content before any heading, `#`, `#top` without an element: `#<slug of the first heading>`, as the spec's `#top` rule; with no heading at all, the link text stays text with no loss
- target names no element: text, counted in the broken-anchor loss

**Q5. Anchor prefix for mail (changes B5a, B5b).** The splitter reads any `h:<x>` as a heading slug (`rezzer-render/src/split/links.rs`), so `h:` anchors must never get a prefix. **Recommendation:** headings stay `h:<slug>`, unique per document through a `SlugState` the caller owns and passes to every `read_body` call (two bodies with a heading "Summary" give `h:summary` and `h:summary-1`). The prefix applies to `id:`, `field:` and `chrome:` anchors as `id:<prefix><id>`. `SlugState` moves from the Markdown builder into `rezzer_model::text`, and the Markdown reader uses it with its goldens unchanged.

**Q6. Corpus layout (changes B9, C8).** **Recommendation:** `tests/corpus/html/` added to `PIPELINE_FOLDERS` in `crates/rezzer/tests/common/mod.rs`, with a `GOLDEN_HTML` allow-list in `crates/rezzer/tests/corpus.rs` like `GOLDEN_PDF`, so large pages (the periodic table) get facts files but no full golden snapshot. Built fixtures (MHTML, hostile pages) are made in test code, not stored.

**Q7. html-to-markdown-rs (changes C8).** The revision note pins it dev-only. **Recommendation:** C8 adds it only if `cargo tree -e dev` shows it brings no second html5ever or markup5ever and no new duplicate beyond those already skipped; else it is dropped and the corpus facts carry the comparison. Never in the binary.

**Q8. Description template (changes C6).** Spec 26 wants "HTML page, 12 headings, ...". **Recommendation:** keep the shared template of `rezzer-render/src/describe.rs` ("HTML, <size>, "<title>". 3 tables, ...") and add a headings count for `Html` and `Mhtml` only. No new wording per format.

**Q9. Where `read_body` puts page-level facts for mail (changes B5a).** **Recommendation:** `Body.page` holds every fact the spec puts in the `page` facet; the HTML reader moves it into `Facets.page`, and the mail reader is free to drop it (mail design: the mail headers are the metadata). `read_body` never touches `Properties`.

---

## Global Constraints

- License MPL-2.0. Link only MIT, Apache-2.0, BSD, ISC, Zlib, MPL-2.0 or similar. `cargo deny --all-features --locked check` stays clean.
- No external processes. Never run code from a file: no script, no `javascript:` link, no form submit, no `@import` fetch, no DTD or `@context` fetch.
- No network and no file access in `htmlparts`, `mimeparts`, `rezzer-html` and `rezzer-read-html`: each has a `clippy.toml` with `disallowed-types` and `disallowed-methods` for `std::net` and `std::fs`, and a dependency allow-list test (A1). Their tests load fixtures with `include_bytes!` or build them in code, never with `std::fs`.
- Dependencies pinned exactly (`crate = "=x.y.z"`) in `[workspace.dependencies]`; a version at least 7 days old; read the changelog before a bump.
- Rust 1.99.1 (`rust-toolchain.toml`).
- HTML and MIME input is untrusted. Every cap is a field of `htmlparts::Caps` or `mimeparts::Caps` whose `Default` holds the value, with its reason in a doc comment, a test that pins the default, and a test that moves it both ways with a small value. Only `max_markup_bytes` is a `Limits` field (Q2).
- `MODEL_VERSION` stays 1: only new enum variants, optional fields and a new facet. JSON written before still reads (`crates/rezzer-model/tests/fixtures/plan1-document.json`).
- Readers fill the model and never write Markdown. The renderer changes only where this plan names it.
- Output is the same for the same input: no `HashMap` iteration order reaches output; every list in output is in document order or sorted by a stated key. A read-twice test is byte-equal (B9).
- Never in the model or the output: the value of a `password` or `hidden` input, the text of an inline `script` or data block, an absolute path of the input's folder.
- Output frontmatter follows OKF v0.2: OKF keys first, then Rezzer's snake_case keys; values from files quoted and escaped through the frontmatter helpers. No `permalink`, `recorded_at` or `verified`.
- Timing tests count work steps (`work_steps()`, `Clock::steps`), never wall time.
- No em dash or en dash in any file, comment, message or doc. Plain hyphen.
- Commit messages: plain conventional commits. No AI attribution, no co-author trailer, no generated-with line. Commit after each task, with the controller's commit form and leak check.
- Toolchain: `export PATH="/opt/homebrew/opt/rustup/bin:$PATH"` before cargo. Long commands in the foreground with `timeout: 600000`; check `pgrep -fl cargo-nextest` before a test run; never background a build or test.
- Gate per task: `cargo nextest run -p <crates touched>`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all --check`.
- Golden snapshot changes are accepted only with the diff reviewed and explained in the commit body.

## Review Focus

1. **Outlook and newsletter mail bodies built only from tables** (one-column and one-row grids, nested). The prose must come out as paragraphs in order, never as a pipe table of sentences, and a reply header line ("On Mon, ... wrote:") must stay its own paragraph before the quote. Test: B4 `one_row_and_one_column_tables_without_marks_unwrap` and B5a `outlook_reply_header_stays_a_paragraph_before_the_quote`.
2. **A page with no `main` but a long menu, or with a `main` that is hidden.** Nothing may move and nothing may be dropped; the menu stays in place in a `Navigation` section. A hidden `main` does not count as the main region. Test: B6 `hidden_main_does_not_count_and_nothing_moves`.
3. **A page re-saved in UTF-8 that still declares `iso-8859-1`, and an inline `data:` URI with `charset=windows-1252`.** The first reads as UTF-8 with an Uncertain loss; the second decodes by the transport charset, which beats the `meta charset`. Test: A5 `declared_legacy_on_utf8_bytes_reads_utf8_with_a_loss` (the note), B5a `legacy_label_on_utf8_gives_an_uncertain_loss` (the loss), A2 `data_uri_charset_reaches_source_mime`, B9 `transport_charset_beats_meta_through_the_pipeline`.
4. **Secrets in a saved page**: a typed password, a CSRF token in a hidden input, a session token in an inline script or `__NEXT_DATA__`. None of these strings may appear anywhere in the Markdown or the model JSON. Test: C2 `secret_values_appear_nowhere` and B8 `inline_script_text_appears_nowhere`.
5. **Links that look like local or dangerous resources** (`file:///etc/passwd`, `\\server\share`, `javascript:`, `data:text/html`, a 1 MiB href). None is opened; the JSON holds no resolved absolute local path built from the input's location. Test: A7 `dangerous_references_resolve_as_strings_only` and the lint of A1.

---

## Places shared with the folder input plan

Both plans run in parallel worktrees. Changes here stay additive and small at each of these places:

| Place | Folder plan | This plan | Merge note |
|---|---|---|---|
| `Cargo.toml` `[workspace] members` and `[workspace.dependencies]` | adds `crates/rezzer-collection` | adds `crates/formats/htmlparts`, `crates/formats/mimeparts`, `crates/rezzer-html`, `crates/readers/rezzer-read-html`; pins html5ever, xml5ever, markup5ever, mail-parser, html-to-markdown-rs | HTML members go after `crates/formats/pagevision`, `crates/readers/rezzer-read-pdf` and before `crates/rezzer-derez`; the folder member goes after `crates/rezzer-mcp`. Different lines |
| `crates/rezzer-limits/src/lib.rs` (`Limits`, its `Default`) and `crates/rezzer-limits/tests/limits.rs` | five container and walk fields | `max_markup_bytes` after `max_text_bytes` | two adjacent additive blocks; the settings fingerprint changes once (Q2) |
| `crates/rezzer-detect/src/source.rs` | `open` (lines 24-108) split into `open_file` | `build` (line 278) copies `mime` into `Source` | distinct hunks |
| `crates/rezzer-detect/src/lib.rs` | `open_file` | none (the `from_bytes*` functions already take `mime`) | none |
| `crates/rezzer-pipeline/src/lib.rs` | `Opened`, `open_file`, `open_bytes`, `run_into` | `NO_FETCH_TEXT` constant next to `NO_READER_TEXT` (C7); `run_bytes` already passes `mime` | `open_bytes` takes `mime` (Q1); the constant is an added line |
| `crates/rezzer-pipeline/src/cache.rs` `key` | none | adds `"mime": src.mime` to the key material | none |
| `crates/rezzer-render/src/frontmatter.rs` | unit keys after the part keys; `source_date` made public | `source_url`, `source_url_from`, `canonical_url` after `file_tags`; the save-date fallback inside `source_date` | different lines; the save-date change is inside the body of `source_date`, the folder change is its visibility |
| `crates/rezzer-mcp/src/tools.rs` (near line 420) | `rez` with `output_dir` starts a job | `path` with `http://` or `https://` gets the "Rezzer does not fetch" answer | both before `run_path`; keep the HTML check a single early return |
| `crates/rezzer-cli/src/read.rs` | `read <dir> <address>` | the same web address check before `run_path` | single early return |
| `fuzz/Cargo.toml` | none planned | five new `[[bin]]` targets and deps | none |
| `deny.toml` | none | phf and phf_shared 0.13.1 skips | none |
| `crates/rezzer-detect/tests/detect.rs`, `crates/rezzer-pipeline/tests/pipeline.rs`, `crates/rezzer-render/tests/render.rs` | new tests | new tests (A2, A3, C2, C3, C6) | append-only; keep both |
| Any `Source { .. }` literal | new literals in `rezzer-collection` and its tests, if any | adds the field `Source.mime` (A2) | whichever plan merges second adds `mime: None` to the other plan's literals |
| `crates/rezzer/Cargo.toml` features, `crates/rezzer/src/main.rs` `registry()` | none | `fmt-html` | none |

---

## File Structure

New crate `crates/formats/htmlparts` (no Rezzer crate dependency except `textenc`; `#![forbid(unsafe_code)]`):

| File | Responsibility |
|---|---|
| `Cargo.toml`, `clippy.toml` | deps: html5ever, xml5ever, markup5ever, encoding_rs, textenc, serde_json, base64, percent-encoding; the no-fs/no-net lint |
| `src/lib.rs` | re-exports, `Caps`, `CapHit` |
| `src/work.rs` | `work_steps()` as in `rezzer-read-markdown/src/work.rs` |
| `src/tree.rs` | arena `Tree`, `NodeId`, `Node`, `Element`; read API |
| `src/sink.rs` | `TreeSink` with caps and counted calls |
| `src/parse.rs` | `parse_html`, `parse_xhtml`, `parse_fragment`, chunked feeding |
| `src/prolog.rs` | DOCTYPE and XML declaration scan, internal subset strip |
| `src/encoding.rs` | prescan, WHATWG sniff, decode |
| `src/provenance.rs` | `saved from url` and SingleFile banner scan |
| `src/url.rs` | RFC 3986 resolver with the WHATWG quirks, `data:` URLs |
| `src/css.rs` | the hidden check: inline style, `style` rules, default hidden elements |
| `src/walk.rs`, `src/walk/inline.rs`, `src/walk/table.rs`, `src/walk/media.rs` | the neutral walk |
| `src/landmarks.rs` | landmark kinds and labels |
| `src/head.rs` | head metadata |
| `src/jsonld.rs`, `src/microdata.rs` | entities |
| `src/forms.rs` | form controls |

New crate `crates/formats/mimeparts`: `Cargo.toml`, `clippy.toml`, `src/lib.rs` (`parse`, `Message`, `Part`, `Caps`, `MimeError`), `src/mhtml.rs` (root part, reference lookup), `src/cid.rs` (RFC 2392 matching).

New crate `crates/rezzer-html` (deps: rezzer-model, rezzer-limits, htmlparts, mimeparts, barcodes, png, zune-jpeg): `src/lib.rs` (`read_body`, `BodyInput`, `Body`, `Chrome`, `PartResolver`, `PartRef`, `MimeResolver`), `src/map.rs` (neutral to model), `src/anchors.rs` (ids, slugs, in-page links), `src/chrome.rs`, `src/assets.rs`, `src/page.rs` (Page facet fill), `src/entities.rs`, `src/forms.rs`, `src/notes.rs`, `src/work.rs`.

New crate `crates/readers/rezzer-read-html`: `src/lib.rs` (`HtmlReader`), `src/props.rs` (properties from the page facts), `src/mhtml.rs`, `src/work.rs`, `tests/*.rs`.

Changed:

| File | Change |
|---|---|
| `crates/rezzer-model/src/reader.rs` | `Source.mime` |
| `crates/rezzer-model/src/block.rs` | `Block::Quote.cite` |
| `crates/rezzer-model/src/facet.rs` | `Facets.page`, `Page` and its parts, `FormField.group` |
| `crates/rezzer-model/src/text.rs` | `SlugState` |
| `crates/rezzer-limits/src/lib.rs` | `max_markup_bytes` |
| `crates/rezzer-detect/src/{source.rs,text.rs}` | `mime` on `Source`; prolog walk; MIME hints |
| `crates/rezzer-mcp/src/tools/file_uri.rs`, `src/tools.rs` | keep MIME parameters; web address answer; tool description |
| `crates/rezzer-pipeline/src/cache.rs` | MIME in the key |
| `crates/rezzer-render/src/{form.rs,facets.rs,frontmatter.rs,describe.rs}`, new `src/entities.rs` | Group column, `### Entities`, frontmatter keys, headings count |
| `crates/rezzer-enrich/src/overview.rs` | HTML facts |
| `crates/readers/rezzer-read-markdown/src/builder{.rs,/blocks.rs}` | `SlugState`; D1 HTML blocks |
| `crates/rezzer/{Cargo.toml,src/main.rs}`, `crates/rezzer/tests/{common/mod.rs,corpus.rs,hostile.rs}` | `fmt-html`; corpus folder |
| `crates/rezzer-cli/src/read.rs` | web address answer |
| `fuzz/Cargo.toml`, `fuzz/fuzz_targets/{htmlparts_tree,htmlparts_encoding,htmlparts_url,mimeparts_parse,html_read}.rs` | fuzz targets |
| `deny.toml`, `docs/formats/{html.md,README.md,markdown.md}`, `tests/corpus/{MANIFEST.md,LICENSES.md}` | skips, docs, corpus rows |

---

# Part A: the shared layer below the model

### Task A1: Pins, crate skeletons, the no-fs/no-net lint, size baseline

**Files:**
- Modify: `Cargo.toml` (members, `[workspace.dependencies]`), `deny.toml` (`[bans] skip`)
- Create: `crates/formats/htmlparts/{Cargo.toml,clippy.toml,src/lib.rs,src/work.rs,tests/deps.rs}`, the same four for `crates/formats/mimeparts`, `crates/rezzer-html`, `crates/readers/rezzer-read-html`

**Interfaces:**
- Produces: the four crates as workspace members; `htmlparts::work_steps() -> Option<u64>` (and the same in each crate); the pins below.

- [ ] **Step 1: Record the baseline.** `cargo build --release -p rezzer` and note the stripped size of `target/release/rezzer` (`strip` a copy, `stat -f %z`). Write the number into the commit body. The after-size is taken in B9.
- [ ] **Step 2: Write the failing tests.** In each crate, `tests/deps.rs`:

```rust
/// The crate's normal dependencies are an allow-list: nothing that can open a socket or a file.
#[test]
fn dependencies_are_on_the_allow_list() {
    let manifest = include_str!("../Cargo.toml");
    let deps = normal_dependency_names(manifest); // [dependencies] table keys only
    let allowed = ["html5ever", "xml5ever", "markup5ever", "encoding_rs", "textenc", "serde_json", "base64", "percent-encoding"]; // per crate
    for d in deps { assert!(allowed.contains(&d.as_str()), "{d} is not on the allow-list"); }
}
```

Allow-lists: htmlparts as above; mimeparts `mail-parser`, `encoding_rs`, `base64`; rezzer-html `rezzer-model`, `rezzer-limits`, `htmlparts`, `mimeparts`, `barcodes`, `png`, `zune-jpeg`, `serde_json`; rezzer-read-html `rezzer-model`, `rezzer-limits`, `htmlparts`, `mimeparts`, `rezzer-html`, `textenc`.

- [ ] **Step 3: Run to see them fail.** `cargo nextest run -p htmlparts -p mimeparts -p rezzer-html -p rezzer-read-html`. Expected: FAIL (crates missing).
- [ ] **Step 4: Implement.**
  - Pins in `[workspace.dependencies]`: `html5ever = "=0.40.1"`, `xml5ever = "=0.40.0"`, `markup5ever = "=0.40.0"`, `mail-parser = { version = "=1.0.1", default-features = false }` (read 1.0.1's `Cargo.toml` for the features; turn on `encoding_rs` only if it removes encodify, which it does not on 1.0.1; record that in a comment), `html-to-markdown-rs = "=3.22.2"` (comment: dev-dependency only, never in the binary), `png = "=0.18.1"`, `zune-jpeg = "=0.5.15"` (comment: the versions hayro already brings; they follow hayro).
  - `deny.toml` `[bans] skip`: `{ crate = "phf@0.13.1", reason = "2026-11-23: hayro-interpret 0.8.0 is held (font_cache_key); markup5ever brings phf 0.14; goes with the hayro 0.9 move" }` and the same for `phf_shared@0.13.1`. Check with `cargo deny --all-features --locked check bans` which other duplicates the html5ever tree adds and list each with a dated reason, or report them to the controller.
  - `clippy.toml` in each crate:

```toml
disallowed-types = [
  { path = "std::net::TcpStream", reason = "no network in the HTML crates" },
  { path = "std::net::TcpListener", reason = "no network in the HTML crates" },
  { path = "std::net::UdpSocket", reason = "no network in the HTML crates" },
  { path = "std::fs::File", reason = "the reader gets the bytes of one file; no file access" },
  { path = "std::fs::OpenOptions", reason = "no file access" },
]
disallowed-methods = [
  { path = "std::fs::read", reason = "no file access" },
  { path = "std::fs::read_to_string", reason = "no file access" },
  { path = "std::fs::read_dir", reason = "no file access" },
  { path = "std::fs::metadata", reason = "no file access" },
  { path = "std::fs::canonicalize", reason = "no file access" },
  { path = "std::net::ToSocketAddrs::to_socket_addrs", reason = "no network" },
]
```

  - Each `src/lib.rs`: the MPL header, `#![forbid(unsafe_code)]`, `mod work; pub use work::work_steps;`.
- [ ] **Step 5: Prove the lint fires.** Add `let _ = std::fs::read("x");` to `htmlparts/src/lib.rs`, run `cargo clippy -p htmlparts --all-targets -- -D warnings`, see it fail with `disallowed_methods`, remove the line. Note the check in the commit body.
- [ ] **Step 6: Run the tests.** Expected: PASS; `cargo deny --all-features --locked check` clean.
- [ ] **Step 7: Commit.**

```bash
git add Cargo.toml Cargo.lock deny.toml crates/formats/htmlparts crates/formats/mimeparts crates/rezzer-html crates/readers/rezzer-read-html
git commit -m "build(html): add the HTML and MIME crates with pins and a no-fs, no-net lint"
```

### Task A2: `Source.mime`, MIME parameters kept, MIME in the cache key, MIME hints

**Files:**
- Modify: `crates/rezzer-model/src/reader.rs` (`Source`), `crates/rezzer-detect/src/source.rs` (`build`, line 278), `crates/rezzer-detect/src/text.rs` (`mime_format`, `adjust`), `crates/rezzer-mcp/src/tools/file_uri.rs` (`parse_file_uri`), `crates/rezzer-pipeline/src/cache.rs` (`key`)
- Modify (one line each, `mime: None`): every `Source { .. }` literal: `crates/rezzer-enrich/tests/enrich.rs`, `crates/rezzer-model/tests/model.rs`, `crates/readers/rezzer-read-pdf/examples/region-report.rs`, `crates/readers/rezzer-read-pdf/tests/common/mod.rs`, `crates/readers/rezzer-read-markdown/tests/{memory.rs,markdown.rs}`, `crates/readers/rezzer-read-csv/tests/{memory.rs,csv.rs}`, `crates/readers/rezzer-read-sheet/tests/common/mod.rs`, `crates/readers/rezzer-read-text/tests/text.rs`, `crates/rezzer-render/tests/{render.rs,roundtrip.rs,split.rs}`, `fuzz/fuzz_targets/{pdf_reader.rs,sheet_reader.rs}`. Re-grep `bytes: Bytes::` before starting; the list must be complete
- Test: `crates/rezzer-detect/tests/detect.rs`, `crates/rezzer-mcp/tests/` (the file holding the `parse_file_uri` tests), `crates/rezzer-pipeline/src/cache.rs` tests

**Interfaces:**
- Produces: `Source.mime: Option<String>`: the declared type as the sender gave it, with its parameters, trimmed, type and subtype lowercased, parameters as written (`text/html;charset=Shift_JIS`). `None` for files by path. Not serialized (Source has no serde). `FileData.mime` keeps the first token plus every parameter except `name` and `base64` (in written order, `;`-joined).

- [ ] **Step 1: Write the failing tests.**

```rust
#[test] fn data_uri_charset_reaches_source_mime() {
    // parse_file_uri("data:text/html;charset=windows-1252;name=a.html;base64,PGh0bWw+") -> mime == Some("text/html;charset=windows-1252")
    // from_bytes_with_hints("a.html", mime, bytes) -> src.mime == Some("text/html;charset=windows-1252")
}
#[test] fn the_name_parameter_is_not_part_of_the_mime() { /* ;name=x.html dropped, ;base64 dropped */ }
#[test] fn cache_key_changes_with_the_declared_charset() {
    // same bytes, mime None / "text/html;charset=utf-8" / "text/html;charset=shift_jis": three different keys
}
#[test] fn html_mime_raises_a_likely_html_result() {
    // "<!-- x --><p>a</p>" sent as text/html: no format change (not HTML by content); a Likely HTML result sent as text/html stays HTML, evidence ends "; MIME type text/html agrees"
}
#[test] fn a_pdf_sent_as_text_html_stays_a_pdf() {}
```

- [ ] **Step 2: Run to see them fail.** `cargo nextest run -p rezzer-detect -p rezzer-mcp -p rezzer-pipeline`. Expected: FAIL to compile.
- [ ] **Step 3: Implement.** `build` sets `mime: mime.map(str::to_string)` from its existing `mime` argument (the detector still gets it and normalizes). `mime_format` learns `text/html` and `application/xhtml+xml` (Html), `multipart/related` and `application/x-mimearchive` (Mhtml); `adjust`'s `hinted` list gains `Html` and `Mhtml`. `key` adds `"mime": src.mime` to the JSON material.
- [ ] **Step 4: Run all tests.** `cargo nextest run --workspace`. Expected: PASS; every snapshot unchanged (the cache key is not in any snapshot).
- [ ] **Step 5: Commit.**

```bash
git commit -m "feat(detect): keep the declared MIME type with its parameters on the source"
```

### Task A3: Detection by a prolog walk

**Files:**
- Modify: `crates/rezzer-detect/src/text.rs` (`html`, line 301)
- Test: `crates/rezzer-detect/tests/detect.rs`

**Interfaces:**
- Produces: `fn html(t: &str) -> Option<Found>` with the spec 4.2 rule. Evidence strings exactly: `"html doctype"`, `"xhtml doctype"`, `"html root element"`, `"html document without html element"`.

- [ ] **Step 1: Write the failing tests.**

```rust
#[test] fn a_long_licence_comment_before_the_doctype_is_html() { /* 3 KiB comment, then <!DOCTYPE html>: Html, Certain, "html doctype" */ }
#[test] fn xhtml_doctype_names_xhtml() { /* <?xml ...?><!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.0 Strict//EN" ...>: "xhtml doctype" */ }
#[test] fn prefixed_xhtml_root_is_html() { /* <h:html xmlns:h="http://www.w3.org/1999/xhtml"> : Certain, "html root element" */ }
#[test] fn head_or_body_first_is_likely_html() {}
#[test] fn svg_with_foreign_object_html_is_not_html() {}
#[test] fn xslt_with_an_html_template_is_not_html() {}
#[test] fn markdown_starting_with_p_align_center_stays_markdown() {}
#[test] fn an_unclosed_comment_ends_the_walk_with_no_result() {}
#[test] fn prolog_walk_stops_at_64_kib() { /* doctype at 64 KiB + 1: not HTML by this rule; at 64 KiB - 20: HTML */ }
```

- [ ] **Step 2: Run to see them fail.** `cargo nextest run -p rezzer-detect`.
- [ ] **Step 3: Implement** the walk over `&str` (BOM, white space, XML declaration, processing instructions, comments, one DOCTYPE, in any order, up to `PROLOG_BYTES = 64 * 1024` with its reason in a comment), then the first element's local name decides. Keep the place in `classify` (after `json_like`, before `mhtml`).
- [ ] **Step 4: Run.** `cargo nextest run -p rezzer-detect && cargo nextest run -p rezzer --test corpus`. Expected: PASS, every existing detection test and snapshot unchanged.
- [ ] **Step 5: Commit.** `feat(detect): find HTML by its prolog and first element`

### Task A4: htmlparts tree, sink and caps

**Files:**
- Create: `crates/formats/htmlparts/src/{tree.rs,sink.rs,parse.rs}`; modify `src/lib.rs`
- Test: `crates/formats/htmlparts/tests/tree.rs`; fuzz `fuzz/fuzz_targets/htmlparts_tree.rs`, `fuzz/Cargo.toml`

**Interfaces:**
- Produces:
  - `pub struct Caps` with `Default` (reason per field in its doc comment): `max_nodes: usize = 1_000_000`, `max_depth: u32 = 256`, `max_attrs: usize = 256`, `max_attr_bytes: usize = 1 << 20`, `max_data_url_bytes: usize = 64 << 20` (`src`, `href`, `srcset`, `data`, `poster` holding `data:`), `chunk_bytes: usize = 64 << 10`; later tasks add their caps to this struct.
  - `pub struct CapHit { pub cap: &'static str, pub value: u64, pub max: u64 }`
  - `pub struct NodeId(u32)`; `pub struct Tree`; `pub enum NodeKind { Document, Doctype { name: String, public_id: String, system_id: String }, Element(Element), Text(String), ProcessingInstruction }`; `pub struct Element { pub ns: Ns, pub local: String, pub prefix: Option<String>, pub attrs: Vec<(String, String)>, pub template: Option<NodeId>, pub shadow: Option<NodeId> }`; `pub enum Ns { Html, Svg, MathMl, Other(String) }`
  - `impl Tree { pub fn document(&self) -> NodeId; pub fn kind(&self, id: NodeId) -> &NodeKind; pub fn children(&self, id: NodeId) -> &[NodeId]; pub fn parent(&self, id: NodeId) -> Option<NodeId>; pub fn element(&self, id: NodeId) -> Option<&Element>; pub fn attr(&self, id: NodeId, name: &str) -> Option<&str>; pub fn len(&self) -> usize }`
  - `pub struct ParseFacts { pub comments: u32, pub parse_errors: u32, pub quirks: bool, pub doctype: Option<String>, pub cut: Vec<CapHit> }`
  - `pub struct Parsed { pub tree: Tree, pub facts: ParseFacts, pub stopped: bool }`
  - `pub fn parse_html(text: &str, caps: &Caps, tick: &mut dyn FnMut() -> bool) -> Parsed`. `tick` is called between chunks; `false` stops feeding (the budget's time check and stop flag), and what was built is returned with `stopped: true`.

- [ ] **Step 1: Write the failing tests.**

```rust
#[test] fn noscript_is_parsed_as_markup() { /* <noscript><p>x</p></noscript> in body: a p element child, not text */ }
#[test] fn declarative_shadow_root_is_kept_under_its_host() { /* <div><template shadowrootmode="open"><p>s</p></template></div>: Element.shadow is Some */ }
#[test] fn comments_are_counted_not_kept() {}
#[test] fn node_cap_cuts_both_ways() { /* caps.max_nodes = 50: 100 p -> cut has "nodes"; 50-node page: no cut */ }
#[test] fn depth_cap_appends_deeper_content_to_the_deepest_allowed_element() { /* max_depth 8, 20 nested divs with text at the bottom: text kept, tree depth 8, one CapHit "depth" */ }
#[test] fn attribute_caps_cut_both_ways() { /* max_attrs 4 with 5 attrs and with 4; max_attr_bytes 10 with 11 and 10 bytes; a data: src may reach max_data_url_bytes */ }
#[test] fn chunk_size_does_not_change_the_tree() { /* chunk_bytes 1 KiB vs 64 KiB on a 200 KiB page with multibyte text across chunk borders: equal trees */ }
#[test] fn tick_false_stops_between_chunks() { /* tick returns false on the 2nd call: stopped, tree holds the first chunk */ }
#[test] fn hostile_shapes_take_bounded_counted_work() {
    // 100_000 nested divs, 20_000 nested tables, 20_000 misnested <a><b>: work_steps() per input byte stays under a pinned ratio;
    // the ratio is measured once and pinned with a comment; the test fails if it grows
}
#[test] fn caps_default_values_are_pinned() {}
```

- [ ] **Step 2: Run to see them fail.** `cargo nextest run -p htmlparts`.
- [ ] **Step 3: Implement.** The sink holds the arena in a `RefCell` (markup5ever 0.40's `TreeSink` methods take `&self`). Each sink call adds one work step, also `elem_name` and `same_node`, which html5ever's scope checks call. The parser runs with `TreeBuilderOpts { scripting_enabled: false, ..Default::default() }` and `iframe_srcdoc: false`; `allow_declarative_shadow_roots` returns true and `attach_declarative_shadow` stores the root in `Element.shadow`. Text is fed with `parser.process(StrTendril)` in pieces of `chunk_bytes` cut at a char boundary, `tick()` between pieces, then `finish()`. A node over `max_nodes` is not created (the handle points at a sink-owned dead node whose children are dropped), recorded once in `cut`. Depth is kept per node; an append under a node at `max_depth` goes to that node's ancestor at `max_depth`.
- [ ] **Step 4: Add the fuzz target** `htmlparts_tree` (bytes as lossy UTF-8 into `parse_html` with small caps; must not panic).
- [ ] **Step 5: Run.** Expected: PASS.
- [ ] **Step 6: Commit.** `feat(htmlparts): build a capped tree from HTML through html5ever`

### Task A5: Encoding sniff and provenance scan

**Files:**
- Create: `crates/formats/htmlparts/src/{encoding.rs,provenance.rs}`
- Test: `crates/formats/htmlparts/tests/encoding.rs`; fuzz `fuzz/fuzz_targets/htmlparts_encoding.rs`

**Interfaces:**
- Produces:
  - `pub enum EncodingFrom { Bom, Transport, Meta, XmlDeclaration, Utf8, Detected }` with `fn name(&self) -> &'static str` (`bom`, `transport`, `meta`, `xml-declaration`, `utf-8`, `detected`)
  - `pub enum EncodingNote { UnknownLabel(String), DeclaredButUtf8 { declared: String } }`
  - `pub struct Sniffed { pub encoding: &'static encoding_rs::Encoding, pub from: EncodingFrom, pub declared: Option<String>, pub notes: Vec<EncodingNote> }`
  - `pub fn sniff(bytes: &[u8], transport_charset: Option<&str>, xml: bool) -> Sniffed` (spec section 5, steps 1 to 6, the label rules and call 10)
  - `pub fn prescan(bytes: &[u8]) -> Option<String>` (first 1,024 bytes, WHATWG byte rules)
  - `pub struct Decoded { pub text: String, pub replaced: usize }`; `pub fn decode(bytes: &[u8], sniffed: &Sniffed) -> Decoded`
  - `pub fn charset_param(mime: &str) -> Option<&str>` (the `charset` parameter of a declared type, quotes removed)
  - `pub struct Provenance { pub saved_from: Option<String>, pub singlefile: Option<SingleFile> }`; `pub struct SingleFile { pub url: Option<String>, pub date: Option<String> }`; `pub fn provenance(bytes: &[u8]) -> Provenance` (`saved from url` must start in the first 2,048 bytes, the SingleFile banner within 4 KiB; only `http` and `https`; userinfo removed)

- [ ] **Step 1: Write the failing tests.**

```rust
#[test] fn bom_wins_over_everything() {}
#[test] fn transport_beats_meta() { /* meta charset=utf-8, transport shift_jis: Shift_JIS, from Transport */ }
#[test] fn meta_after_1024_bytes_is_ignored() {}
#[test] fn utf16_label_without_bom_means_utf8() {}
#[test] fn x_user_defined_means_windows_1252() {}
#[test] fn unknown_and_replacement_labels_fall_through_with_a_note() { /* note UnknownLabel("foo"); a 10_000-byte label is cut in the note to 64 bytes */ }
#[test] fn declared_legacy_on_utf8_bytes_reads_utf8_with_a_loss() { /* meta iso-8859-1, bytes "caf\u{e9}" in UTF-8: UTF-8, note DeclaredButUtf8; pure ASCII bytes: declaration wins, no note */ }
#[test] fn xml_declaration_counts_only_for_xml() {}
#[test] fn undecodable_bytes_are_counted() { /* decode reports replaced = 2 */ }
#[test] fn saved_from_comment_counts_only_in_the_first_2048_bytes() { /* at 2047: found; at 2049: not; about:internet: not; https://u:p@h/x -> https://h/x */ }
#[test] fn singlefile_banner_gives_url_and_date() {}
```

- [ ] **Step 2: Run to see them fail.**
- [ ] **Step 3: Implement** from the WHATWG HTML "prescan a byte stream" and Encoding standard rules (facts only), `encoding_rs::Encoding::for_label`, and `textenc::decode`'s detector for step 6.
- [ ] **Step 4: Fuzz target** `htmlparts_encoding` (bytes into `sniff` and `provenance`).
- [ ] **Step 5: Run.** Expected: PASS.
- [ ] **Step 6: Commit.** `feat(htmlparts): sniff the page encoding and its save records`

### Task A6: XHTML through xml5ever with fallback, DOCTYPE subset dropped

**Files:**
- Create: `crates/formats/htmlparts/src/prolog.rs`; modify `src/parse.rs`
- Test: `crates/formats/htmlparts/tests/xhtml.rs`

**Interfaces:**
- Consumes: `Tree`, sink, `Caps` (A4).
- Produces:
  - `pub struct Prolog { pub xml_declaration: bool, pub xml_encoding: Option<String>, pub doctype: Option<String>, pub xhtml_root: bool, pub internal_subset: Option<std::ops::Range<usize>> }`; `pub fn prolog(text: &str) -> Prolog`
  - `pub fn wants_xml(prolog: &Prolog, declared_mime: Option<&str>, name: &str) -> bool` (spec 4.3: XHTML root plus an XML declaration, or `application/xhtml+xml`, or as tie-break only `.xhtml`/`.xht`)
  - `pub enum ParserUsed { Html, Xml, XmlThenHtml { errors: u32 } }` with `name()` = `html`, `xml`, `xml-then-html`
  - `pub fn parse_page(text: &str, xml: bool, caps: &Caps, tick: &mut dyn FnMut() -> bool) -> (Parsed, ParserUsed)`: xml5ever when `xml`; any parse error reported to the sink means a second parse with html5ever, and that result is used. An internal subset is removed from the text before either parser sees it, and `ParseFacts` gains `pub subset_dropped: bool`

- [ ] **Step 1: Write the failing tests.**

```rust
#[test] fn self_closing_anchor_in_xhtml_does_not_swallow_the_text() { /* <?xml?><html xmlns=xhtml><body><a id="x"/>text</body></html>: a has no children */ }
#[test] fn not_well_formed_xhtml_is_read_as_html_with_the_error_count() {}
#[test] fn xhtml_doctype_without_xml_evidence_uses_html5ever() {}
#[test] fn billion_laughs_subset_stays_literal() {
    // XHTML and HTML file each with <!DOCTYPE html [<!ENTITY lol9 ...>]> and &lol9; in the body:
    // subset_dropped == true; the text "&lol9;" (XML: an unknown entity reported as error -> HTML fallback keeps "&lol9;") stays; tree under 100 nodes
}
```

- [ ] **Step 2 to 4:** run, implement (read xml5ever 0.40.0's `driver` module at the pin for its entry point; same sink as A4), run. Expected: PASS.
- [ ] **Step 5: Commit.** `feat(htmlparts): read XHTML as XML and fall back to HTML on errors`

### Task A7: RFC 3986 resolver and `data:` URLs

**Files:**
- Create: `crates/formats/htmlparts/src/url.rs`
- Test: `crates/formats/htmlparts/tests/url.rs`; fuzz `fuzz/fuzz_targets/htmlparts_url.rs`

**Interfaces:**
- Produces:
  - `pub fn resolve(base: Option<&str>, reference: &str) -> String`: RFC 3986 5.2 (merge, remove dot segments) plus the WHATWG quirks the spec 11.1 lists (backslash as slash in `http`, `https`, `ftp`, `file`, `ws`, `wss` paths; leading and trailing C0 and space removed; tab and newline removed; host lowercased). Without a base a relative reference is returned cleaned but relative.
  - `pub fn scheme(url: &str) -> Option<String>` (lowercased), `pub fn host(url: &str) -> Option<String>`, `pub fn without_userinfo(url: &str) -> String`, `pub fn fragment(url: &str) -> Option<&str>`, `pub fn same_document(url: &str, page: Option<&str>) -> bool`
  - `pub struct DataUrl { pub mime: String, pub base64: bool, pub decoded_len: usize }`; `pub fn data_url(url: &str) -> Option<DataUrl>` (header only, the decoded length computed without decoding); `pub fn decode_data_url(url: &str, max: usize) -> Result<Vec<u8>, DataUrlError>`; `pub enum DataUrlError { TooLarge { size: usize, max: usize }, Malformed }`

- [ ] **Step 1: Write the failing tests.** The RFC 3986 section 5.4 normal and abnormal examples as a table test (all of them, base `http://a/b/c/d;p?q`); the quirks; and:

```rust
#[test] fn dangerous_references_resolve_as_strings_only() {
    // "file:///etc/passwd", "\\\\server\\share", "javascript:alert(1)", "data:text/html,<b>" and a 1 MiB href resolve to strings; no other effect (the lint holds for this crate)
}
#[test] fn data_url_size_is_known_before_decoding() { /* 100 MiB of base64 text with max 64 MiB: TooLarge, decode never allocates the output (checked by a counting allocator-free length test on decoded_len) */ }
```

- [ ] **Step 2 to 4:** run, implement, run. Fuzz target `htmlparts_url` (two strings into `resolve`; result never panics and is idempotent: `resolve(None, &r) == r` for an absolute `r`).
- [ ] **Step 5: Commit.** `feat(htmlparts): resolve addresses by RFC 3986 and read data: URLs`

### Task A8: `mimeparts` on mail-parser

**Files:**
- Create: `crates/formats/mimeparts/src/{lib.rs,mhtml.rs,cid.rs}`
- Test: `crates/formats/mimeparts/tests/mime.rs`; fuzz `fuzz/fuzz_targets/mimeparts_parse.rs`

**Interfaces:**
- Produces:
  - `pub struct Caps { pub max_parts: usize = 10_000, pub max_depth: u32 = 4, pub max_part_bytes: u64 = 64 << 20 }` (`Default`; MHTML uses the defaults; the mail plan passes its own depth and part size; one setting also feeds mail-parser's own limits where its API takes them)
  - `pub fn parse(bytes: &[u8], caps: &Caps) -> Result<Message, MimeError>`; `pub enum MimeError { NotMime, Damaged(String) }`
  - `pub struct Message { pub headers: Vec<(String, String)>, pub parts: Vec<Part>, pub problems: Vec<Problem> }`
  - `pub struct Part { pub id: String /* "1", "1.2" */, pub depth: u32, pub media_type: String /* lowercased type/subtype */, pub params: Vec<(String, String)>, pub charset: Option<String>, pub content_id: Option<String> /* without angle brackets */, pub content_location: Option<String>, pub content_language: Option<String>, pub transfer_encoding: Option<String>, pub decoded_len: u64, bytes: Option<Vec<u8>> }` with `pub fn bytes(&self) -> Option<&[u8]>` (transfer-decoded, never charset-decoded; `None` when cut)
  - `pub enum Problem { DepthCut { part: String }, PartsCut { more: u64 }, PartTooLarge { part: String, size: u64 }, BadTransferEncoding { part: String } }`
  - `impl Message { pub fn header(&self, name: &str) -> Option<&str>; pub fn root_html(&self) -> Option<&Part>; pub fn by_content_id(&self, cid: &str) -> Option<&Part>; pub fn by_location(&self, location: &str) -> Option<&Part>; pub fn lookup(&self, written: &str, resolved: &str) -> Option<&Part> }`
  - `pub fn cid_matches(reference: &str, content_id: &str) -> bool` (RFC 2392: strip `cid:`, percent-decode, compare with the bracket-less Content-ID, local part case-sensitive, domain case-insensitive)

- [ ] **Step 1: Write the failing tests** with MIME built in test code (a helper `mime_related(parts: &[(&str, &str, &[u8])]) -> Vec<u8>`):

```rust
#[test] fn root_is_the_start_part_else_the_first_html_part() {}
#[test] fn quoted_printable_and_base64_parts_decode_to_bytes() {}
#[test] fn charset_is_reported_not_applied() { /* a Shift_JIS part: bytes are the raw Shift_JIS bytes, charset Some("shift_jis") */ }
#[test] fn folded_parameters_are_read() { /* boundary and name folded over two lines (the 1.0.1 fix) */ }
#[test] fn lookup_by_cid_and_by_location() {}
#[test] fn caps_cut_both_ways() { /* max_parts 3 with 4 and 3 parts; max_depth 2 with nesting 3 and 2; max_part_bytes 10 with 11 and 10 */ }
#[test] fn a_boundary_that_never_ends_is_bounded() { /* 4 MiB without closing boundary: returns, work steps under a pinned ratio */ }
#[test] fn no_headers_is_not_mime() {}
```

- [ ] **Step 2: Run to see them fail.**
- [ ] **Step 3: Implement.** Read mail-parser 1.0.1's source at the pin (Context7 or the registry copy) for how to reach the part tree, header values and raw body ranges. Never use `body_html` or `body_text` (they invent bodies). If transfer-decoded bytes of a text part are only reachable charset-decoded, take the part's raw body range and decode base64 (the pinned `base64` crate) and quoted-printable (RFC 2045 6.7, a small decoder here) yourself. Compute `decoded_len` before decoding and check `max_part_bytes` first. Measure the stripped binary size change and record it in the commit body.
- [ ] **Step 4: Fuzz target** `mimeparts_parse`.
- [ ] **Step 5: Run.** Expected: PASS.
- [ ] **Step 6: Commit.** `feat(mimeparts): read MIME part trees for MHTML and mail`

---

# Part B: model, walk, `read_body` and the reader

### Task B1: Model additions and the markup bytes limit

**Files:**
- Modify: `crates/rezzer-model/src/{block.rs,facet.rs,lib.rs}`, every exhaustive `Block::Quote { blocks, anchor }` pattern (grep; add `..` or `cite`), `crates/rezzer-limits/src/lib.rs`
- Test: `crates/rezzer-model/tests/model.rs`, `crates/rezzer-limits/tests/limits.rs`

**Interfaces:**
- Produces:
  - `Block::Quote { blocks, cite: Option<String> /* serde default, skip if None, after blocks */, anchor }`. The renderer writes nothing new for it; the mail plan fills it.
  - `FormField.group: Option<String>` (serde default, skip if None).
  - `Facets.page: Option<Page>` after `outline`, `#[serde(default, skip_serializing_if = "Option::is_none")]` (the office merge adds `deck` at the same place: a two-line conflict).
  - In `facet.rs`, all `Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema`, every field `serde(default)` and skipped when empty:

```rust
pub struct Page {
    pub parser: String,                 // html, xml, xml-then-html
    pub doctype: Option<String>,        // as written; None means quirks mode
    pub encoding_from: String,          // EncodingFrom::name
    pub declared_encoding: Option<String>,
    pub title: Option<String>,          // the title element as written
    pub base: Option<String>,
    pub canonical: Option<String>,
    pub source_url: Option<SourceUrl>,  // { url, from: "mhtml" | "saved-from comment" | "singlefile comment" }
    pub saved: Option<SavedBy>,         // { tool: Option<String>, date: Option<String> }
    pub meta: Vec<(String, String)>,
    pub open_graph: Vec<(String, String)>,
    pub twitter: Vec<(String, String)>,
    pub refresh: Option<Refresh>,       // { seconds: u32, target: Option<String> }
    pub links: Vec<HeadLink>,           // { rel, href, resolved: Option, media_type: Option (serde rename "type"), hreflang: Option, title: Option }
    pub dates: Vec<PageDate>,           // { key: "published" | "modified", value, source }
    pub entities: Vec<Entity>,          // { types: Vec<String>, id: Option, name: Option, source: "json-ld" | "microdata", properties: Vec<EntityProperty>, more_properties: u32 }
    pub json_ld_raw: Vec<String>,
    pub landmarks: Vec<Landmark>,       // { kind, label: Option, anchor: Option<Anchor>, moved: bool, place: Option<String>, characters: u64 }
    pub link_list: Vec<PageLink>,       // { href, target, text, rel: Vec<String>, anchor: Option<Anchor> }
    pub more_links: u64,
    pub link_stats: LinkStats,          // { internal, external, broken: u64, broken_first: Vec<String>, by_scheme: Vec<(String, u64)>, top_hosts: Vec<(String, u64)> }
    pub tables: Vec<TableNote>,         // { anchor: Option<Anchor>, header_column: bool, sort_keys: Vec<(String, u64)>, layout: Option<String>, description: Option<String> }
    pub pictures: Vec<PictureNote>,     // { target, alt: Option, width: Option<String>, height: Option<String>, kind: "data" | "part" | "local" | "remote", sources: Vec<String> }
    pub mhtml: Option<MhtmlFacts>,      // { parts: u32, unused_parts: u32, root_location: Option<String> }
    pub counts: PageCounts,             // { scripts, data_blocks, handlers, comments, templates, frames, tracking_pixels, spacers: u64, custom_elements: Vec<(String, u64)> }
}
pub struct EntityProperty { pub key: String, pub value: String, pub entity: Option<u32> /* index into entities */ }
```

  - `Limits.max_markup_bytes: u64`, default `128 * MIB`, doc comment: the HTML bytes of one page, MHTML root part or mail HTML part before parsing; SingleFile pages carry every picture as `data:` text; a user may lower it.

- [ ] **Step 1: Write the failing tests.**

```rust
#[test] fn old_json_without_page_cite_or_group_still_reads() { /* plan1-document.json and list-0.1.0.json parse; page None */ }
#[test] fn page_facet_round_trips_and_empty_fields_are_left_out() {}
#[test] fn json_schema_names_page_and_cite() {}
// limits.rs
#[test] fn max_markup_bytes_default_and_toml() { /* default 134217728; "max_markup_bytes = 10" parses; unknown field still refused */ }
```

- [ ] **Step 2 to 4:** run (FAIL), implement, run `cargo nextest run --workspace`. Expected: PASS, snapshots unchanged.
- [ ] **Step 5: Commit.** `feat(model): add the page facet, quote cite and field group`

### Task B2: The hidden check

**Files:**
- Create: `crates/formats/htmlparts/src/css.rs`
- Test: `crates/formats/htmlparts/tests/hidden.rs`

**Interfaces:**
- Consumes: `Tree` (A4).
- Produces:
  - `Caps` gains `max_css_bytes: usize = 8 << 20`, `max_css_rules: usize = 50_000`, `max_import_depth: u32 = 4`.
  - `pub struct StyleSheet` (parsed hiding rules only); `pub fn style_sheet(css: &str, caps: &Caps) -> (StyleSheet, CssFacts)`; `pub struct CssFacts { pub rules: u32, pub unmatched_hiding: u32, pub positioned: u32, pub imports: Vec<String>, pub cut: Vec<CapHit> }`
  - `pub struct Hidden { /* per node */ }`; `pub fn hidden(tree: &Tree, sheets: &[StyleSheet], keep: &dyn Fn(NodeId) -> bool) -> Hidden`; `impl Hidden { pub fn is_hidden(&self, id: NodeId) -> bool; pub fn first_hidden_text(&self) -> Option<String>; pub fn count(&self) -> u32 }`. `keep` is the caller's never-hide test: `read_body` (B5a) collects the `#fragment` of every `a href` in the tree before the check and passes that set; the B2 test passes a set by hand.
  - Selectors read: type, `.class`, `#id`, `[attr]`, `[attr=value]`, compounds of these, selector lists. A hiding rule with any other selector is not applied and counts in `unmatched_hiding` (the Uncertain loss). Declarations read: `display: none`, `visibility: hidden | collapse`, and `position: absolute | fixed` (counted only). `@media` all, screen or none is read; `print`, width and `prefers-*` queries are skipped. `@import` targets are returned, never fetched.
  - Default hidden (WHATWG rendering): `[hidden]` except `hidden="until-found"`, `dialog:not([open])`, `input[type=hidden]`, `area`, `datalist`, `noembed`, `param`, `rp`, `template`, `script`, `style`, `head`, `noframes` (except in a frameset page). Never hidden: `math` and its ancestors up to the nearest block, `noscript` content, `keep` targets. `aria-hidden` is not hidden. The visually-hidden clip pattern is not hidden.

- [ ] **Step 1: Write the failing tests:** one per default-hidden element and each never-hidden case; `until_found_is_kept`; `mediawiki_hidden_math_is_kept`; `skip_link_target_is_kept`; `descendant_selector_rule_is_unmatched_and_counted`; `print_media_rule_is_skipped`; `css_caps_cut_both_ways` (rules 3 with 4 and 3, bytes 100 with 101 and 100); `style_rule_on_class_hides`.
- [ ] **Step 2 to 4:** run, implement (Rezzer's own scanner from CSS Syntax facts: comments, strings, blocks, at-rules; no crate), run.
- [ ] **Step 5: Commit.** `feat(htmlparts): find hidden content by attributes, inline style and simple rules`

### Task B3: The neutral walk: blocks and inlines

**Files:**
- Create: `crates/formats/htmlparts/src/walk.rs`, `src/walk/inline.rs`
- Test: `crates/formats/htmlparts/tests/walk.rs`

**Interfaces:**
- Consumes: `Tree` (A4), `Hidden` (B2).
- Produces (all `Debug, Clone, PartialEq`):

```rust
pub enum HBlock {
    Heading { level: u8, inlines: Vec<HInline>, id: Option<String> },
    Paragraph { inlines: Vec<HInline>, role: Option<&'static str>, id: Option<String> }, // roles: address
    List { ordered: bool, start: Option<u32>, items: Vec<Vec<HBlock>>, id: Option<String> },
    Quote { blocks: Vec<HBlock>, cite: Option<String>, id: Option<String> },
    Code { lang: Option<String>, text: String, id: Option<String> },
    Rule,
    Details { summary: Vec<HInline>, open: bool, blocks: Vec<HBlock>, id: Option<String> },
    Figure { blocks: Vec<HBlock>, caption: Vec<HInline>, id: Option<String> },
    Aside { blocks: Vec<HBlock>, id: Option<String> },   // aside inside main content
    Table(HTable),                                       // B4
    Region { kind: LandmarkKind, label: Option<String>, blocks: Vec<HBlock>, node: NodeId }, // B6
    Picture(HPicture),                                   // B7a
    Math { latex: Option<String>, text: String, display: bool, fallback: Option<String> }, // B7b
}
pub enum HInline {
    Text { text: String, em: bool, strong: bool, strike: bool, code: bool },
    Break,
    Link { href: String, title: Option<String>, inlines: Vec<HInline> },
    Picture(HPicture),
    Math { latex: Option<String>, text: String },
    Id(String),           // an element id starts here (also <a name>)
    Control(ControlRef),  // C2
    NoteRef { target: String, label: String }, // C4
}
pub struct WalkOptions { pub regions: bool /* landmark regions as Region blocks, B6 */ }
pub struct Walked { pub blocks: Vec<HBlock>, pub listed: Vec<Listed> /* B7b, B8 */, pub facts: WalkFacts }
pub struct WalkFacts { pub hidden_first: Option<String>, pub hidden: u32, pub layout_tables: u32, pub nested_tables: u32, /* later tasks add */ }
pub fn walk(tree: &Tree, hidden: &Hidden, opts: &WalkOptions, caps: &Caps, tick: &mut dyn FnMut() -> bool) -> Walked
```

Variants and fields marked with a later task (`Table`, `Region`, `Picture`, `Math`, `HInline::Picture`, `HInline::Math`, `Control`, `NoteRef`, `listed`) are added by that task, so this task compiles without them.

Rules (spec 8.2, plus the EPUB rules the spec cites, stated here): white space as HTML renders it (runs folded to one space, kept inside `pre`); `dl` as a list of "term: definition" items; `sub`/`sup` as Unicode super- and subscript characters when every character has one, else as text in `^(...)` / `_(...)`; ruby as base text then the reading in parentheses (`rt`, `rp` left out); `time datetime` and `data value` give the text then the value in parentheses when they differ; `abbr title` gives the full form in parentheses at its first use in this walk; `mark` strong; `q` in `"..."`; `kbd`, `samp`, `code` inline code, `var` emphasis; `pre` with `language-<name>` on `code` else on `pre` as `Code.lang`, highlight spans unwrapped, text exact; `details open` gives `open: true`; `hgroup` keeps its children; `menu` a list; `meter`, `progress` their text else "<value> of <max>"; `wbr` nothing; old presentational elements their content; `blockquote cite` into `Quote.cite`; unknown and custom elements their content; a block inside a paragraph splits it. Depth of the walk is the tree's (already capped).

- [ ] **Step 1: Write the failing tests**, one per rule above, plus `gmail_reply_header_div_stays_its_own_paragraph_before_the_blockquote`, `hidden_content_is_left_out_and_counted`, `walk_is_the_same_for_the_same_tree` (twice, equal).
- [ ] **Step 2 to 4:** run, implement, run.
- [ ] **Step 5: Commit.** `feat(htmlparts): walk the tree into neutral blocks`

### Task B4: Tables and layout tables

**Files:**
- Create: `crates/formats/htmlparts/src/walk/table.rs`
- Test: `crates/formats/htmlparts/tests/tables.rs`

**Interfaces:**
- Produces: `pub struct HTable { pub caption: Option<Vec<HInline>>, pub header_rows: usize, pub rows: Vec<Vec<HCell>>, pub header_column: bool, pub sort_keys: Vec<(usize /* column */, u64 /* differing cells */)>, pub description: Option<String>, pub id: Option<String> }`; `pub struct HCell { pub inlines: Vec<HInline>, pub row_span: u32, pub col_span: u32, pub header: bool }`. `Caps` gains `max_table_columns: u32 = 1_000`, `max_table_rows: u32 = 65_534` (the HTML standard's span limits). `WalkFacts.layout_tables` counts tables unwrapped by the block rule.
- Rules: spec 9.1 and 9.2, plus the revision rule: a table with no data mark (`caption`, `thead`, `th`, `scope`, `headers`, `summary`, `role="table"` or `"grid"`) and only one row or only one column is unwrapped and counted with the block-rule tables in the same Uncertain loss. A data table inside a data table: its cells joined with ` / ` and the outer cell keeps the text; counted in `nested_tables` (the NotImplemented loss). Cell blocks flatten to inlines with `Break` between blocks.

- [ ] **Step 1: Write the failing tests:** `spans_are_kept`, `span_caps_cut_both_ways`, `header_rows_from_thead_else_leading_th_rows`, `role_presentation_unwraps`, `heading_in_a_markless_cell_unwraps`, `one_row_and_one_column_tables_without_marks_unwrap` (an Outlook-like 1x1 table holding paragraphs, a 1x3 row of prose cells, nested three deep: paragraphs in order, no table), `a_markless_2x2_text_grid_stays_a_table`, `sort_value_differences_are_counted_per_column`, `header_column_when_every_body_row_starts_with_th`.
- [ ] **Step 2 to 4:** run, implement, run.
- [ ] **Step 5: Commit.** `feat(htmlparts): read data tables and unwrap layout tables`

### Task B5a: `rezzer-html`: `read_body`, mapping and losses

**Files:**
- Create: `crates/rezzer-html/src/{lib.rs,map.rs,page.rs}`
- Modify: `crates/rezzer-model/src/text.rs` (`SlugState`), `crates/readers/rezzer-read-markdown/src/builder.rs` and `builder/blocks.rs` (`unique_slug` replaced by `SlugState`)
- Test: `crates/rezzer-html/tests/body.rs`, `crates/rezzer-model` unit tests

**Interfaces:**
- Consumes: A4 to A7, B1 to B4.
- Produces:

```rust
// rezzer_model::text
#[derive(Debug, Clone, Default)]
pub struct SlugState { /* seen slugs */ }
impl SlugState {
    /// heading_slug(text), "section" when empty, then "-1", "-2" on repeats (the Markdown reader's rule).
    pub fn unique(&mut self, text: &str) -> String;
}

// rezzer_html
pub enum Chrome { Move, Off }
pub struct PartRef<'a> { pub id: String, pub media_type: String, pub charset: Option<String>, pub bytes: &'a [u8] }
pub trait PartResolver { fn resolve(&self, written: &str, resolved: &str) -> Option<PartRef<'_>>; }
pub struct BodyInput<'a> {
    pub bytes: &'a [u8],
    pub name: &'a str,                      // for the .xhtml tie-break only
    pub transport_charset: Option<&'a str>, // a part's charset or Source.mime's
    pub declared_mime: Option<&'a str>,
    pub base: Option<&'a str>,              // Content-Location of the part, else None
    pub resolver: Option<&'a dyn PartResolver>,
    pub anchor_prefix: &'a str,             // "" for a page; applies to id:, field:, chrome:
    pub loss_prefix: &'a str,               // "" for a page; for example "body/html"
    pub chrome: Chrome,
    pub extract_assets: bool,
    pub caps: &'a htmlparts::Caps,
}
pub struct Body {
    pub blocks: Vec<Block>,
    pub assets: Vec<Asset>,
    pub blobs: Vec<Blob>,
    pub losses: Vec<Loss>,
    pub embedded: Vec<Embedded>,
    pub fields: Vec<FormField>,
    pub graphs: Vec<Graph>,
    pub page: Page,
    pub used_parts: Vec<String>,   // sorted, each once
    pub encoding: String,          // WHATWG name used
    pub cut: bool,                 // a cap cut shown content: the caller's read is Partial
}
pub fn read_body(input: &BodyInput<'_>, slugs: &mut SlugState, budget: &Budget) -> Body;
```

Behaviour fixed here (B5a):
- `read_body` runs `htmlparts::prolog` and `wants_xml(prolog, declared_mime, name)` itself, then `sniff(bytes, transport_charset, xml)`, `decode`, `provenance`, `parse_page`, the hidden check, the walk and the mapping.
- Bytes over `budget.limits().max_markup_bytes` are not parsed (one Limit Warning loss, `cut`). The parse's `tick` is `|| budget.check_time().is_ok()`.
- Skip-link targets: before `hidden()`, collect the `#fragment` of every `a href` in the tree (no visibility filter) and pass `|id| targets.contains(id)` as `keep` (B2).
- Tree and walk cap hits become Limit Warning losses (`cut`); list caps Limit Info.
- Encoding and parser losses, from the htmlparts notes and facts: unknown or `replacement` label (Damaged Info); declared legacy encoding on UTF-8 bytes (Uncertain Info); undecodable bytes (Damaged Info, Warning and `cut` when `replaced` is over 1% of the characters); XHTML read as HTML after errors (Uncertain Info); internal subset dropped (Damaged Info).
- One Info loss each for hidden content (Unsupported, naming the first passage), unmatched hiding rules (Uncertain), positioned elements (Uncertain, spec 16), layout tables (Uncertain), nested data tables (NotImplemented).
- Every loss's `location` starts with `"{loss_prefix}: "` when the prefix is not empty.
- Headings get `h:<slugs.unique(text)>`. Model elements are charged with `budget.add_elements`, text with `charge_text`.
- `page.encoding_from`, `page.declared_encoding`, `page.parser`, `page.doctype`, `page.base` are filled.

- [ ] **Step 1: Write the failing tests.**

```rust
#[test] fn slug_state_matches_the_markdown_reader() { /* "Summary" x3 -> summary, summary-1, summary-2; "" -> section */ }
#[test] fn two_bodies_share_one_slug_state() { /* both have h2 "Summary": h:summary and h:summary-1 */ }
#[test] fn losses_carry_the_location_prefix() {}
#[test] fn markup_over_the_limit_is_not_parsed() { /* max_markup_bytes 100 with 101 and 100 bytes */ }
#[test] fn legacy_label_on_utf8_gives_an_uncertain_loss() {}
#[test] fn unknown_label_undecodable_bytes_subset_and_xml_fallback_give_their_losses() { /* one test per loss; 1% rule both ways */ }
#[test] fn skip_link_target_is_kept() { /* <a href="#c">skip</a> ... <div id="c" style="display:none">text</div>: text kept */ }
#[test] fn outlook_reply_header_stays_a_paragraph_before_the_quote() {}
#[test] fn blockquote_cite_reaches_the_model() {}
#[test] fn time_stop_returns_what_was_built() { /* Clock::steps budget that stops after N readings: cut, Limit loss, blocks non-empty */ }
```

- [ ] **Step 2: Run to see them fail.** `cargo nextest run -p rezzer-html -p rezzer-model`.
- [ ] **Step 3: Implement.** Move the Markdown builder's `unique_slug` into `SlugState` and switch the builder to it first; run `cargo nextest run -p rezzer-read-markdown -p rezzer --test corpus` and see every Markdown snapshot unchanged before going on.
- [ ] **Step 4: Run.** Expected: PASS.
- [ ] **Step 5: Commit.** `feat(html): map HTML bodies into the model through read_body`

### Task B5b: Anchors, in-page links, link facts and table notes

**Files:**
- Create: `crates/rezzer-html/src/anchors.rs`; modify `crates/rezzer-html/src/{map.rs,page.rs}`
- Test: `crates/rezzer-html/tests/links.rs`

**Interfaces:**
- Consumes: `read_body`, `SlugState` (B5a).
- Produces (behaviour; no new public type):
  - Only ids that a kept link points at get an `Inline::AnchorMark { anchor: id:<prefix><id> }` (or the block anchor); `a name` counts as an id; control characters become `_`; ids over 200 bytes are cut and numbered; an id spelled like a reserved name (`fn:1`, `chrome:1`, `field:x`, `p3`) is still `id:fn:1`.
  - In-page links follow Q4 (computed on the final block order, so B6 re-runs the fragment pass after the move) and are written `internal: true` with target `#<slug>`; links to other documents keep the resolved target, `internal: false`; `javascript:` links become text and count with scripts; `data:` links become text with `Embedded { kind: "data-link" }`; `mailto:`, `tel:`, `sms:`, `geo:` stay links; broken fragments become text and one Info Damaged loss names the count and the first five; text fragments `#:~:text=` give no loss.
  - `page.link_list` (written href, target, text, rel, place anchor; `Caps.max_links = 100_000`, the rest in `more_links`, Info Limit) and `page.link_stats` (internal, external, broken with the first five, by scheme sorted by name, top 10 hosts sorted by count then host; `Caps.max_internal_links = 1_000_000`).
  - `page.tables` from `HTable` (anchor, header column, sort keys, layout).

- [ ] **Step 1: Write the failing tests:** `anchor_prefix_applies_to_ids_not_to_headings` (prefix `m2/`: `id:m2/x`, heading `h:intro`), `reserved_looking_ids_stay_apart`, `link_to_an_id_inside_a_section_points_at_the_heading_before_it`, `link_before_the_first_heading_and_hash_top_point_at_the_first_heading`, `broken_fragments_are_text_with_one_loss_naming_five`, `a_split_document_resolves_links_into_two_bodies` (two bodies with "Summary" headings through `rezzer_render`'s splitter), `link_caps_both_ways`, `top_hosts_are_sorted_by_count_then_host`, `sort_key_notes_reach_the_page_facet`.
- [ ] **Step 2 to 4:** run, implement, run.
- [ ] **Step 5: Commit.** `feat(html): resolve in-page links to heading fragments and count links`

### Task B6: Landmarks and the chrome move

**Files:**
- Create: `crates/formats/htmlparts/src/landmarks.rs`, `crates/rezzer-html/src/chrome.rs`
- Test: `crates/formats/htmlparts/tests/landmarks.rs`, `crates/rezzer-html/tests/chrome.rs`

**Interfaces:**
- Produces: `pub enum LandmarkKind { Main, Banner, Navigation, ContentInfo, Complementary, Search, Dialog }` with `words()` = `Main content`, `Banner`, `Navigation`, `Footer`, `Sidebar`, `Search`, `Dialog`; `pub fn landmark(tree: &Tree, id: NodeId) -> Option<(LandmarkKind, Option<String> /* aria-label, else aria-labelledby text */)>` by the spec 7.1 table (header/footer scoped to body; aside outside main, article, section; section and form with a name are read in place). In `rezzer-html`, `Chrome::Move` does spec 7.2: one visible main: the main content first, then one `Section { kind: Other, title: "Outside the main content", anchor: chrome:outside }` holding one `Section { kind: Other, title: "<Words>: <label>" }` per top-level chrome region in page order (`chrome:1`, `chrome:2`), each opening with a `place` paragraph ("Before the main content" / "After the main content"); loose content outside main moves under "Other content outside the main region". No main or several visible mains: regions wrapped in place with `chrome:<n>`; several mains add one Info Uncertain loss. `Chrome::Off`: regions are read in place with no section and no anchor. `page.landmarks` filled with character counts. Moved chrome sits before any Footnotes section.

- [ ] **Step 1: Write the failing tests:** `header_inside_article_is_content`, `aside_inside_main_is_a_sidebar_callout`, `one_main_moves_chrome_after_it_in_page_order`, `no_main_wraps_regions_in_place`, `two_mains_move_nothing_with_a_loss`, `hidden_main_does_not_count_and_nothing_moves`, `chrome_off_keeps_regions_in_place_without_sections`, `nothing_is_dropped` (every text run of the input page appears once in the output), `link_into_moved_chrome_points_at_its_section_title` (Q4).
- [ ] **Step 2 to 4:** run, implement, run.
- [ ] **Step 5: Commit.** `feat(html): move page chrome after the main content`

### Task B7a: Pictures and the part resolver

**Files:**
- Create: `crates/formats/htmlparts/src/walk/media.rs`, `crates/rezzer-html/src/assets.rs`
- Test: `crates/formats/htmlparts/tests/media.rs`, `crates/rezzer-html/tests/assets.rs`

**Interfaces:**
- Produces: `pub struct HPicture { pub src: Option<String>, pub srcset: Vec<String>, pub sources: Vec<String>, pub alt: Option<String>, pub caption: Option<Vec<HInline>>, pub decorative: bool, pub width: Option<String>, pub height: Option<String>, pub svg: Option<SvgFacts> }` (`src`, else the `img` in a `picture`, else the first `srcset` candidate; `data-*` lazy attributes not read; alt from `alt`, `aria-label`, `title`; caption from `figcaption` else `aria-describedby` text).
- In `rezzer-html`:
  - `data:` pictures decoded under `caps.max_data_url_bytes` (size known first); MHTML or mail parts through `input.resolver`, the part id added to `used_parts`; the type checked against the bytes (PNG, JPEG, GIF, WebP, AVIF, JPEG XL, SVG, BMP, ICO signatures).
  - A decoded PNG, GIF, WebP or BMP whose header gives width or height of 2 or less is a spacer: counted in `page.counts.spacers`, one Info Unsupported loss, not extracted, not `needs_vision`.
  - Remote pictures stay `Inline::Image { target, alt, title }` and are listed as `Embedded { kind: "remote-resource" }`; a remote picture with `width` and `height` of 1 counts in `tracking_pixels` and is not listed one by one; one Info NotImplemented loss per page.
  - Local addresses (relative, `file:`) listed as `Embedded { kind: "local-resource" }` (detail percent-decoded), one Info NotImplemented loss per page.
  - Extracted pictures are `Asset` plus `Blob` with `needs_vision` true unless decorative, a `Block::Media` at their place (a picture inside a paragraph splits it), asset ids `{anchor_prefix}pic{n}` from 1 in document order; `page.pictures` filled.

- [ ] **Step 1: Write the failing tests:** `data_png_becomes_an_asset_that_needs_vision`, `data_url_over_the_cap_is_not_decoded`, `spacer_by_its_own_header_both_ways` (2x2 spacer, 3x3 asset), `remote_tracking_pixel_is_counted`, `saved_complete_page_pictures_stay_local_and_relative` (with a `saved from url` comment: targets stay `./Page_files/x.png`), `cid_picture_resolves_and_is_reported_used`, `content_location_picture_resolves`, `unused_inline_part_is_not_in_used_parts`, `decorative_picture_does_not_need_vision`.
- [ ] **Step 2 to 4:** run, implement, run.
- [ ] **Step 5: Commit.** `feat(html): extract pictures and list remote and local resources`

### Task B7b: MathML, SVG and media

**Files:**
- Modify: `crates/formats/htmlparts/src/walk/media.rs`, `crates/rezzer-html/src/{assets.rs,map.rs}`
- Test: `crates/formats/htmlparts/tests/math.rs`, `crates/rezzer-html/tests/media.rs`

**Interfaces:**
- Produces: `HBlock::Math`, `HInline::Math`; `pub struct SvgFacts { pub title: Option<String>, pub desc: Option<String>, pub text: Option<String> }`; `pub enum Listed { Media { kind: &'static str, src: Option<String>, sources: Vec<String>, poster: Option<String> } }` (B8 adds variants).
- MathML: `annotation encoding="application/x-tex"` or a LaTeX-looking `alttext` gives `Math`; MediaWiki `{\displaystyle ...}` and `{\textstyle ...}` wrappers removed; display from `display="block"`; the fallback `img` whose `alt` equals the LaTeX in the same parent, or as the next sibling of the hidden wrapper, is not a picture (its address kept as `fallback`); else the characters in a code span with one NotImplemented loss.
- Inline SVG: title and desc as alt and caption, its text as "Text in the picture: ...", serialised as an SVG asset with `needs_vision`; `foreignObject` HTML read in place.
- Audio and video listed with their sources; `data:` or part media an asset with `needs_vision`; `poster` a picture; one NotImplemented loss per page.

- [ ] **Step 1: Write the failing tests:** `mediawiki_formula_keeps_latex_and_drops_the_fallback_picture`, `mathml_without_tex_is_a_code_span_with_a_loss`, `inline_svg_is_an_asset_with_its_text`, `video_is_listed_and_its_poster_is_a_picture`.
- [ ] **Step 2 to 4:** run, implement, run.
- [ ] **Step 5: Commit.** `feat(html): read formulas, inline SVG and media`

### Task B7c: Barcode scan of pictures (cuttable)

**Files:**
- Modify: `crates/rezzer-html/{Cargo.toml,src/assets.rs}`
- Test: `crates/rezzer-html/tests/codes.rs`

**Interfaces:**
- Produces: PNG and JPEG assets decoded to Luma8 with `png` and `zune-jpeg` (Q3) under `Caps.max_scan_pixels = 40_000_000` (reason: the pixel budget the PDF reader's scan allows a page picture; a picture over it is not decoded and gets the loss), then `barcodes::decode`; codes into `Asset.codes`, `code_unread` as the barcodes crate reports; a read code sets `needs_vision` false only when the code is the whole picture, as the PDF reader does. GIF, WebP, AVIF, JPEG XL, BMP, ICO and SVG get one Info Unsupported loss "pictures of a kind not scanned for codes".
- [ ] **Steps:** tests `qr_code_in_a_data_png_is_read`, `qr_code_in_a_data_jpeg_is_read`, `pixel_cap_both_ways`, `gif_gets_the_not_scanned_loss`; run, implement, run; commit `feat(html): read barcodes in PNG and JPEG pictures`.

### Task B8: Scripts, data blocks, frames, templates, custom elements, shadow roots

**Files:**
- Modify: `crates/formats/htmlparts/src/walk.rs`, `crates/rezzer-html/src/map.rs`
- Test: `crates/formats/htmlparts/tests/listed.rs`, `crates/rezzer-html/tests/listed.rs`

**Interfaces:**
- Produces: `Listed` variants `Script { media_type: Option<String>, src: Option<String>, inline_bytes: u64 }`, `DataBlock { media_type: String, id: Option<String>, bytes: u64 }`, `Frame { kind: &'static str /* iframe, frame, object, embed, canvas, portal, fencedframe */, target: Option<String>, title: Option<String>, width: Option<String>, height: Option<String>, srcdoc_bytes: Option<u64> }`. Mapped to `Embedded` entries `script`, `data-block`, `iframe` and so on with `text: None` always. Counts into `page.counts` (scripts, data blocks, handlers from `on*` attributes, templates, frames, custom elements with no children and no shadow root by name, comments from `ParseFacts`). Losses, one Info per kind per page: scripts with handlers and `javascript:` links (NotImplemented, "the page has 23 scripts; content they build when the page is shown is not here"), frames, `srcdoc`, empty custom elements. `noscript` content is content. `template` (without `shadowrootmode`) is not content, counted. A declarative shadow root is read in place of its host's children with slot assignment (`slot="name"` to `slot name="name"`, unnamed to the first unnamed slot, a slot with nothing assigned shows its fallback); unassigned light children are hidden and counted in the hidden loss. `application/ld+json` blocks are kept apart for C3. A frameset page reads its `noframes` content.

- [ ] **Step 1: Write the failing tests:** `inline_script_text_appears_nowhere` (a token in an inline script and in `__NEXT_DATA__` is absent from the model JSON), `data_block_is_listed_with_size`, `iframe_is_listed_never_loaded`, `srcdoc_is_listed_with_its_length`, `frameset_reads_noframes`, `template_is_counted_not_read`, `slots_assign_light_children`, `unslotted_children_count_as_hidden`, `empty_custom_elements_are_counted_by_name_sorted`.
- [ ] **Step 2 to 4:** run, implement, run.
- [ ] **Step 5: Commit.** `feat(html): list scripts, frames and templates and read shadow roots`

### Task B9: The HTML reader behind `fmt-html`

**Files:**
- Create: `crates/readers/rezzer-read-html/src/{lib.rs,props.rs}`, `tests/reader.rs`; `fuzz/fuzz_targets/html_read.rs`
- Modify: `crates/rezzer/Cargo.toml` (`fmt-html = ["dep:rezzer-read-html"]`, in `default`), `crates/rezzer/src/main.rs` (`registry()`), `crates/rezzer/tests/common/mod.rs` (`PIPELINE_FOLDERS` gains `"html"`), `crates/rezzer/tests/corpus.rs` (`GOLDEN_HTML`, `golden()`), `tests/corpus/MANIFEST.md`, `tests/corpus/LICENSES.md`
- Create: `tests/corpus/html/` with three first files and their `.facts.json`: `mdn-details-element.html`, `w3c-blog-post.html`, `rust-book-chapter.html` (spec 28 rows; each with source URL, licence, SHA-256, fetch date in MANIFEST; downloaded into a fresh empty folder, never opened in a browser, never executed)

**Interfaces:**
- Consumes: `read_body` (B5a, B5b, B6, B7a to B8).
- Produces: `pub struct HtmlReader;` with `id() = "html"`, `formats() = &[FormatId::Html]`. C5 adds `FormatId::Mhtml`; until then MHTML gets the pipeline's unsupported-format answer (`NO_READER_TEXT`), since no reader claims a format only to fail it (spec call 61). `read` builds `BodyInput` with `transport_charset = Source.mime`'s charset parameter, `chrome: Move`, empty prefixes, the default `Caps`; moves `Body` into the `Document` (`facets.page = Some(page)`, `source.encoding`); sets `properties.title` from the `title` element (else the first `h1` of the main content with `title_from: "first heading"`; C1 completes the order), `properties.language` from `xml:lang` on the root when parsed as XML, else `lang` on `html`, else the first `Content-Language` tag; completeness Partial when `cut`, Failed with one Damaged Error loss when the tree holds no element; a panic is caught by the pipeline as today.

- [ ] **Step 1: Write the failing tests.**

```rust
#[test] fn reads_a_small_page_end_to_end() { /* title, headings h:..., a table, a picture listed remote */ }
#[test] fn transport_charset_beats_meta_through_the_pipeline() { /* Pipeline::run_bytes with mime "text/html;charset=shift_jis" */ }
#[test] fn read_twice_is_byte_equal() { /* model JSON and Markdown of two reads equal (generated line removed) */ }
#[test] fn chunk_size_does_not_change_the_model() { /* Caps.chunk_bytes 1 KiB vs default */ }
#[test] fn counted_work_is_linear_on_a_large_page() { /* work_steps for 1x and 4x the same page: ratio under 4.5 */ }
#[test] fn mhtml_still_gets_the_unsupported_format_answer() { /* through Pipeline: NO_READER_TEXT */ }
// crates/rezzer/tests/hostile.rs
#[test] fn hostile_html_pages_end_within_their_caps() { /* the spec 21 list built in code: 1M nested divs, 100k nested tables, 100k misnested a/b, 1 MiB id, 1,000,001 in-page links: each returns, partial where a cap cut content, under Clock::steps */ }
```

- [ ] **Step 2: Run to see them fail.**
- [ ] **Step 3: Implement** and register. Add the corpus files and their facts (title and its source, headings, landmarks moved, losses by reason). `GOLDEN_HTML` names the three files.
- [ ] **Step 4: Run** `cargo nextest run -p rezzer-read-html -p rezzer`, then `cargo insta review` for the three new snapshots: read every line, accept only what the facts and the spec explain.
- [ ] **Step 5: Measure the binary.** Stripped release size after; record before (A1), after, and the difference in the commit body. Report to the controller if it grows by more than 2 MB.
- [ ] **Step 6: Fuzz target** `html_read` (bytes through `rezzer_detect::from_bytes("fuzz.html", ..)` into `HtmlReader` with small limits).
- [ ] **Step 7: Commit.** `feat(html): read HTML pages`

---

# Part C: metadata, forms, entities, MHTML and output

### Task C1: Head metadata and properties

**Files:**
- Create: `crates/formats/htmlparts/src/head.rs`; modify `crates/rezzer-html/src/page.rs`, `crates/readers/rezzer-read-html/src/props.rs`
- Test: `crates/formats/htmlparts/tests/head.rs`, `crates/readers/rezzer-read-html/tests/props.rs`

**Interfaces:**
- Produces: `pub struct Head { pub title: Option<String>, pub base_href: Option<String>, pub base_target: Option<String>, pub lang: Option<String>, pub xml_lang: Option<String>, pub content_language: Vec<String>, pub meta: Vec<(String, String)>, pub open_graph: Vec<(String, String)>, pub twitter: Vec<(String, String)>, pub refresh: Option<(u32, Option<String>)>, pub links: Vec<HeadLinkRaw>, pub counted_links: u32, pub rdfa_marks: u32 }`; `pub fn head(tree: &Tree, caps: &Caps) -> Head` (values trimmed, white space folded, cut at `Caps.max_value_chars = 2_000`; `max_meta = 200`). `read_body` fills `page` from it (base resolution: the first `base href` against the input base; links resolved and kept in both forms; `source_url` from the provenance scan, MHTML first in C5). `props.rs` fills properties by spec 6.1 and 6.6: title order (title element, `og:title`, first `h1` of the main content, MHTML `Subject` in C5, file name) with `title_from` empty only for the title element; authors, created, modified (ISO 8601 and RFC 3339 only; addresses are never authors), description, keywords (folded, no duplicates); `page.dates` holds every date with its source. RDFa: one Info NotImplemented loss only when `vocab` or `prefix` appears.

- [ ] **Step 1: Write the failing tests:** `title_order_and_title_from`, `site_suffix_is_kept`, `og_article_author_url_is_not_an_author`, `two_published_dates_are_both_kept`, `non_iso_date_stays_text_and_is_not_created`, `base_href_resolves_links_saved_from_is_never_a_base`, `refresh_is_read`, `meta_cap_both_ways`, `rdfa_loss_only_with_vocab_or_prefix`, `language_order`.
- [ ] **Step 2 to 4:** run, implement, run.
- [ ] **Step 5: Commit.** `feat(html): read page metadata into properties and the page facet`

### Task C2: Forms

**Files:**
- Create: `crates/formats/htmlparts/src/forms.rs`, `crates/rezzer-html/src/forms.rs`
- Modify: `crates/rezzer-render/src/form.rs` (Group column)
- Test: `crates/formats/htmlparts/tests/forms.rs`, `crates/rezzer-html/tests/forms.rs`, `crates/rezzer-render/tests/render.rs`

**Interfaces:**
- Produces: `pub struct ControlRef(pub u32)` (index into `Forms.controls`); `pub struct Forms { pub forms: Vec<HForm>, pub controls: Vec<HControl> }` with the spec 10.1 table as fields (kind, name, label, value, options, flags, constraints in words, autocomplete, group from `fieldset` legends joined " > ", form index); `Caps` gains `max_forms = 1_000`, `max_fields = 10_000`, `max_options = 10_000`. Mapping: `FormField` per control (radio groups merged), anchors `field:<prefix>form<k>/<name>` or `field:<prefix><name>`, repeats `#2`; `Inline::AnchorMark` at the control's place; each form with fields as `Embedded { kind: "form", target: action resolved, detail: "post, multipart/form-data, 6 fields" }`; password and hidden values never stored: `format` says "value withheld (<n> characters)" and one Info Unsupported loss counts them. Renderer: `### Form` gets a `Group` column when any field has a group (column after the name).

- [ ] **Step 1: Write the failing tests:** one per row of the spec 10.1 table, `label_order`, `radio_group_is_one_field`, `select_in_a_sentence_keeps_the_sentence`, `field_anchors_are_unique_across_forms`, `fields_and_options_caps_both_ways` (cut is a Warning and partial), `secret_values_appear_nowhere` (a password value and a hidden token absent from JSON and Markdown), `group_column_only_when_a_field_has_a_group` (render test; existing PDF form snapshots unchanged).
- [ ] **Step 2 to 4:** run, implement, run.
- [ ] **Step 5: Commit.** `feat(html): read form controls into form fields with groups`

### Task C3: JSON-LD, microdata and `### Entities`

**Files:**
- Create: `crates/formats/htmlparts/src/{jsonld.rs,microdata.rs}`, `crates/rezzer-html/src/entities.rs`, `crates/rezzer-render/src/entities.rs`
- Modify: `crates/rezzer-render/src/facets.rs` (`logic` adds `### Entities` after the form)
- Test: `crates/formats/htmlparts/tests/entities.rs`, `crates/rezzer-render/tests/render.rs`

**Interfaces:**
- Produces: `pub struct HEntity { pub types: Vec<String>, pub id: Option<String>, pub name: Option<String>, pub source: &'static str, pub properties: Vec<(String, HValue)> }`; `pub enum HValue { Text(String), Ref(u32) }`; `pub fn json_ld(blocks: &[&str], caps: &Caps) -> (Vec<HEntity>, Vec<String> /* raw, not parsed */)`; `pub fn microdata(tree: &Tree, caps: &Caps) -> Vec<HEntity>` (cuttable). `Caps` gains `max_json_ld_bytes = 4 << 20`, `max_json_ld_blocks = 100`, `max_json_depth = 64` (bracket count before serde_json), `max_entities = 10_000`, `max_properties = 200`, `max_items = 10_000`, `max_itemref_steps = 1_000`. Mapping: `page.entities`, and `Graph { id: "entities", kind: "entity" }` with an edge per reference property. Render: `### Entities` table (Type, Name, Source, Properties: up to 6 `key=value`, then "and N more") and the graph as Mermaid under the existing graph caps; nothing when there are no entities.

- [ ] **Step 1: Write the failing tests:** `compact_json_ld_types_names_and_relations`, `context_is_named_never_resolved`, `unparsed_block_is_kept_raw_with_one_loss`, `json_depth_and_size_caps_both_ways`, `id_cycle_is_two_edges`, `microdata_nested_items_and_itemref_cycle`, `entities_render_after_the_form` (snapshot of one small document).
- [ ] **Step 2 to 4:** run, implement, run.
- [ ] **Step 5: Commit.** `feat(html): read JSON-LD and microdata entities with their relations`

### Task C4: Marked notes (cuttable)

**Files:**
- Modify: `crates/formats/htmlparts/src/walk.rs`; create `crates/rezzer-html/src/notes.rs`
- Test: `crates/rezzer-html/tests/notes.rs`

**Interfaces:**
- Produces: `HInline::NoteRef` from `role="doc-noteref"` or `epub:type="noteref"`; notes from `doc-footnote`, `doc-endnote`, `li` in `doc-endnotes`. Mapped as the Markdown reader maps footnotes (`Inline::FootnoteRef { id }` and the trailing footnotes `Section` with `fn:<label>` anchors, see `crates/readers/rezzer-read-markdown/src/builder.rs`), back links removed, the endnote list replaced by a count line. Labels: the note id when unique and valid, else `note-<n>`. Class names never count: Wikipedia's references stay links.
- [ ] **Steps:** tests `dpub_notes_become_footnotes`, `wikipedia_references_stay_links`; run, implement, run; commit `feat(html): read notes marked with DPUB-ARIA as footnotes`.

### Task C5: MHTML

**Files:**
- Create: `crates/readers/rezzer-read-html/src/mhtml.rs`; modify `crates/rezzer-html/src/lib.rs` (`MimeResolver`)
- Test: `crates/readers/rezzer-read-html/tests/mhtml.rs`

**Interfaces:**
- Consumes: `mimeparts` (A8), `read_body` (B5a).
- Produces: `HtmlReader::formats() = &[FormatId::Html, FormatId::Mhtml]`; `pub struct MimeResolver<'a> { pub message: &'a mimeparts::Message }` implementing `PartResolver` through `Message::lookup` (the mail plan uses the same type). The reader for `FormatId::Mhtml`: `mimeparts::parse` with default caps; root by `root_html`; root bytes into `read_body` with `transport_charset` from the part, `base` from its `Content-Location` else `Snapshot-Content-Location`; style sheet parts that a `link rel=stylesheet` resolves to feed the hidden check (`@import` across parts at most 4 levels, never twice); HTML parts a frame points at are listed, not read; `page.mhtml` with parts and unused parts (parts minus `used_parts` minus the root); `page.source_url` from `Snapshot-Content-Location` else the root's `Content-Location` (`from: "mhtml"`); `page.saved` from `From` (`<Saved by Blink>` gives "Chromium") and `Date`; `Subject` as the title fallback; nesting over the cap gives an Info Limit loss; no HTML root or an undecodable root: failed with one Damaged Error loss.
- [ ] **Step 1: Write the failing tests** with MHTML built in code: `chrome_form_mhtml_reads_root_pictures_and_frame_listing` (quoted-printable root, base64 PNG, a frame part), `word_form_mhtml_without_from`, `unused_parts_are_counted`, `css_part_hides_content`, `import_loop_between_parts_ends`, `no_html_root_fails_with_a_loss`, `subject_is_the_title_fallback`.
- [ ] **Step 2 to 4:** run, implement (add `FormatId::Mhtml` to `HtmlReader::formats()`; B9's `mhtml_still_gets_the_unsupported_format_answer` becomes a read test), run.
- [ ] **Step 5: Commit.** `feat(html): read MHTML pages with their parts`

### Task C6: Frontmatter keys and the overview

**Files:**
- Modify: `crates/rezzer-render/src/frontmatter.rs` (`render`, `source_date`), `crates/rezzer-render/src/describe.rs` (headings count, Q8), `crates/rezzer-enrich/src/overview.rs` (`facts`)
- Test: `crates/rezzer-render/tests/render.rs`, `crates/rezzer-enrich/tests/enrich.rs`

**Interfaces:**
- Produces: after the `file_tags` line, when `facets.page` has them: `source_url: "<url>"`, `source_url_from: <token>`, `canonical_url: "<url>"`. `source_date`: after the document's own dates, the page's save date (`page.saved.date`, a real calendar date) as `inferred`, before the file system dates. Description template: `Html` and `Mhtml` add "<n> headings" as the first count. Overview facts for a document with `facets.page` (each line only when not empty, in this order): `Main content` ("the main element, 18,400 characters" or "not marked"), `Moved after it` ("1 banner, 3 navigation regions, 1 footer (2,100 characters)"), `Encoding` ("windows-1252 (meta)"), `Parser`, `Source address` (with its source), `Canonical address`, `Saved` (tool, date), `Redirect`, `Published` / `Modified` (every source when they disagree), `Entities` (count by type, main entity named), `Links` (internal, external, broken), `Top hosts` (at most 10, sorted by count then host), `Feeds`, `Pictures` (extracted, needing vision, local, remote, spacers, tracking pixels), `Scripts`, `Data blocks` (the largest named when over 100 KB), `Frames`, `Templates`, `Custom elements`, `Source comments`.
- [ ] **Step 1: Write the failing tests:** `html_keys_follow_the_source_keys_and_are_quoted`, `no_page_facet_no_new_keys` (every existing snapshot unchanged), `save_date_is_inferred_after_own_dates`, `overview_html_facts_in_order`, `top_hosts_sort_is_stable`.
- [ ] **Step 2 to 4:** run, implement, run.
- [ ] **Step 5: Commit.** `feat(render): show page addresses in the frontmatter and page facts in the overview`

### Task C7: MCP and CLI

**Files:**
- Modify: `crates/rezzer-pipeline/src/lib.rs` (`NO_FETCH_TEXT` next to `NO_READER_TEXT`), `crates/rezzer-mcp/src/tools.rs` (the `path` branch near line 420; the `rez` tool description), `crates/rezzer-cli/src/read.rs` (before `run_path`)
- Test: `crates/rezzer-mcp/tests/` (tools test file), `crates/rezzer/tests/cli.rs`

**Interfaces:**
- Produces: `pub const NO_FETCH_TEXT: &str = "Rezzer does not fetch web addresses. Save the page as HTML or MHTML and give the file, or pass its bytes as a data: URI";` in `rezzer-pipeline` (one place for both). A `path` or CLI argument starting with `http://` or `https://` (any case) gives a failed result with that text and no request. The `rez` description gains one sentence: HTML pages come with their forms, entities and page chrome after the main content; ask for `sections: ["content"]` for the article only. `formats` lists HTML (with XHTML) and MHTML as read, from the registry, with no code change beyond a test.
- [ ] **Steps:** tests `web_address_path_is_refused_without_a_request` (MCP and CLI), `formats_lists_html_and_mhtml`; run, implement, run; commit `feat(cli): answer web addresses with how to give a page`.

### Task C8: Corpus, goldens, comparison and docs

**Files:**
- Create: `tests/corpus/html/` rows of spec 28 not yet added: `wikipedia-pythagorean-theorem.html`, `wikipedia-nobel-physics.html`, `wikipedia-periodic-table.html` (facts only, not in `GOLDEN_HTML`), `ko-wikipedia-pythagoras.html`, `govuk-highway-code.html`, `whatwg-tables.html`, `w3c-wai-forms-validation.html`, `w3c-wai-forms-grouping.html`, `schemaorg-microdata-blogposting.html`, `aozora-botchan.html` (only if the file's own terms allow redistribution; else left out and said in the MANIFEST note), a Standard Ebooks single-page edition; each with facts; MANIFEST and LICENSES rows
- Modify: `crates/rezzer/tests/corpus.rs` (`GOLDEN_HTML`), `docs/formats/html.md`, `docs/formats/README.md`, `docs/formats/mail.md` (HTML bodies now possible), `crates/readers/rezzer-read-html/Cargo.toml` (dev-dependency html-to-markdown-rs, Q7), `crates/readers/rezzer-read-html/tests/compare.rs`
- Create: release-notes lines for the 0.2.0 draft (the controller names the file): HTML and MHTML read; cache keys change once; settings fingerprint note (Q2)

**Interfaces:** none new.

- [ ] **Step 1: Facts first.** For each new file, a fact file written from the file's own content before looking at Rezzer's output (title and source, landmarks, tables with spans, fields with groups, withheld values, entities and edges, broken anchors, pictures by kind, language, encoding and its evidence, losses by reason).
- [ ] **Step 2: Run** `cargo nextest run -p rezzer --test corpus` and fix the reader where a fact fails (a fix starts from the failing fact and its path; re-run all facts).
- [ ] **Step 3: Goldens.** Accept new snapshots with `cargo insta review` after reading each one; list in the commit body what each golden shows.
- [ ] **Step 4: Comparison** (cuttable, Q7): `compare.rs` reads the golden pages with html-to-markdown-rs and Rezzer and asserts that every paragraph text of the comparison's main content appears in Rezzer's Markdown, with known differences named in the test. Dropped if `cargo tree -e dev` shows a second html5ever.
- [ ] **Step 5: Docs.** `docs/formats/html.md`: "Built on" (htmlparts, html5ever, xml5ever, mail-parser, Rezzer's own reader), main content by landmarks only, MHTML read, Known limitations (folder next to the page not read, password and hidden values withheld, scripts not run, RDFa, `srcdoc`, Safari web archives). Status line changes from planned. README table. Plain sentences, no internal names, no Oxford comma in the release-notes lines.
- [ ] **Step 6: Commit.** `test(html): add the HTML corpus with facts and goldens`

---

# Part D: Markdown HTML blocks (last, cut first)

### Task D1: Balanced HTML blocks in Markdown

**Files:**
- Modify: `crates/formats/htmlparts/src/parse.rs` (`parse_fragment`), `crates/rezzer-html/src/lib.rs` (`read_fragment`), `crates/readers/rezzer-read-markdown/{Cargo.toml,src/builder.rs}` (optional dependency on `rezzer-html` behind a `html` feature, which `fmt-html` turns on in `crates/rezzer/Cargo.toml`)
- Test: `crates/readers/rezzer-read-markdown/tests/markdown.rs`, Markdown corpus snapshots

**Interfaces:**
- Produces: `pub fn parse_fragment(text: &str, caps: &Caps, tick: &mut dyn FnMut() -> bool) -> Parsed` (html5ever fragment parse, `body` context, scripting off); `pub fn read_fragment(html: &str, slugs: &mut SlugState, budget: &Budget) -> Option<Body>`: `None` when the block is not balanced (an element opened and not closed in the block). In the Markdown builder at `TagEnd::HtmlBlock`: a comment-only block is left out; a balanced block's `Body.blocks` (with assets and losses) replace the `Code { lang: "html" }`; an unbalanced block stays a code block. Inline HTML: only `<br>` (line break) and one complete `<img ...>` tag (`Inline::Image`); everything else stays text. Without the `html` feature the builder is as today.
- [ ] **Step 1: Write the failing tests:** `balanced_p_align_center_with_img_becomes_a_picture`, `details_written_in_one_block_is_a_folded_callout`, `unbalanced_details_stays_code`, `comment_block_is_left_out`, `br_and_single_img_inline`, `without_the_feature_output_is_unchanged`.
- [ ] **Step 2 to 4:** run, implement, run `cargo nextest run -p rezzer-read-markdown -p rezzer --test corpus`.
- [ ] **Step 5: Review the Markdown golden diff line by line**; every change explained in the commit body; release-notes line: Markdown files with HTML blocks read differently.
- [ ] **Step 6: Commit.** `feat(markdown): read balanced HTML blocks through the HTML reader`

---

## Left out of this plan, with reasons

- Spec 17 languages facet, section and span marks, the `main` anchor, enrich's sample rule: cut by the revision note; only `properties.language` (B9).
- Spec 19.2 overview parts from `h1` and `h2` with `h:<n>`: cut; `h:<n>` would be misread by the splitter. The chrome section is a top-level `Section`, so the existing overview lists it as a part with no change.
- Spec 22.4 EPUB spec changes and the EPUB hooks (two-pass mode, `epub:type` vocabulary beyond notes): EPUB is 0.3.0; the tree and walk stay neutral.
- `FormatId::Webarchive` and its magic: out of 0.2.0 (revision note).
- Spec 11.2 "the renderer writes the nearest heading's fragment": the reader writes the fragment (revision note, Q4).
- Reading `iframe srcdoc` and MHTML frame parts as documents, RDFa entities, CSS beyond hiding and position counts, a guessed main content: spec follow-ups (29).
- The `quirks` facts beyond `page.doctype`: the spec records the doctype only.
- The spec's per-page description template wording "HTML page, ...": replaced by the shared template plus a headings count (Q8).
