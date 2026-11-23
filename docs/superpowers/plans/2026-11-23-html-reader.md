# HTML Reader Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Rezzer reads HTML, XHTML and MHTML pages into its document model (structure, page chrome apart from the main content, page metadata, forms, entities, links, pictures, an honest loss list), and offers a body entry point that the mail reader calls for HTML mail parts.

**Architecture:** Four new crates. `crates/formats/htmlparts` (model-free format crate) holds the capped tree built through the markup5ever `TreeSink`, the encoding sniff, the prolog and provenance scans, the RFC 3986 resolver, the hidden check, the neutral walk, landmarks, head metadata, JSON-LD, microdata and forms. `crates/formats/mimeparts` (model-free) wraps mail-parser for MHTML now and mail later. `crates/rezzer-html` (adapter library, not a reader) maps the neutral walk into model blocks, facets, assets and losses through `read_body`, the entry point that both the HTML reader and the mail reader call. `crates/readers/rezzer-read-html` is the reader for `FormatId::Html` and `FormatId::Mhtml`, behind the `fmt-html` feature.

**Tech Stack:** Rust 1.99.1 (edition 2024). New pins: html5ever `=0.40.1`, xml5ever `=0.40.0`, markup5ever `=0.40.0`, mail-parser `=1.0.1` (to `=1.0.2` from 2026-11-30, before mail builds), html-to-markdown-rs `=3.22.2` (dev-dependency only, cuttable), png `=0.18.1` and zune-jpeg `=0.5.15` (already in the binary through hayro-syntax and vello). Reused: encoding_rs, serde_json, base64, percent-encoding, textenc, barcodes.

**Spec:** /Users/jordi/git/rezzer-html-0.2/docs/superpowers/specs/2026-10-28-rezzer-html-design.md. Its "Revision 2026-11-23" note at the top is binding and wins over the text below it. Read with it: /Users/jordi/git/rezzer-html-0.2/docs/research/2026-11-23-html-spec-recheck.md (what no longer matches the code, crate table, layout, what mail needs). The consumer of the body entry point: /Users/jordi/git/rezzer-html-0.2/docs/superpowers/specs/2026-11-23-rezzer-mail-design.md sections 5 and 5a. The parallel plan that touches the same files: /Users/jordi/git/rezzer-html-0.2/docs/superpowers/plans/2026-11-23-folder-input.md. The pre-flight scan whose rulings are applied here: /Users/jordi/git/rezzer-html-0.2/.superpowers/sdd/2026-11-23-html-reader/preflight.md.

The spec was written to reuse EPUB and PPTX work that was never built (re-check section 0). Every "as EPUB" in the spec means "built here, by the rule this plan states". The spec's sections 17 (languages facet), 19.2 parts from headings, 22.4 (EPUB spec changes) and Webarchive are cut by the revision note.

**Precondition:** the dependency update (`chore/deps-0.2.0`) is merged into the integration branch `fix/pdf-code-blocks` before Task A1a. Work happens in the worktree /Users/jordi/git/rezzer-html-0.2 on branch `feat/html-reader`.

**Size:** 46 tasks in four parts, each task at most 4 implementer items, each part ending in a tested state:

- **Part A** (A1a to A8b, 12 tasks): the shared layer below the model: crates, pins, `Source.mime`, detection, tree, encoding, XHTML, URLs, MIME. Nothing reads a page yet.
- **Part B** (B1 to B9b, 21 tasks): the model additions, the hidden check, the walk, `rezzer-html` with `read_body`, and the HTML reader registered behind `fmt-html`. After Part B and C5 the mail plan can build on `read_body` and `MimeResolver`.
- **Part C** (C1 to C8b, 12 tasks): metadata, forms, entities, notes, MHTML, frontmatter and overview, MCP and CLI, corpus and docs.
- **Part D** (D1): Markdown HTML blocks. Last, and cut first.

Cuttable if the plan runs long, in this order (each leaves an honest loss or a smaller facet, never a wrong value): D1; the html-to-markdown-rs comparison (C8b); microdata (C3b, JSON-LD stays); marked notes (C4, the links stay links); style-element CSS rules (B2a, the `hidden` attribute, inline style and default hidden elements stay); shadow root slots (B8b, the shadow tree is read without slot assignment and an Uncertain loss says so); barcode scan of pictures (B7d).

---

## Rulings on the open questions (2026-11-23, controller)

All nine recommendations are taken as written. Notes: (1) the folder plan's `open_bytes` takes `mime: Option<&str>` from its Task 2b on, so the HTML plan only fills `Source.mime`; (2) the release notes say that existing collections convert each unit once after the update because `max_markup_bytes` joins the settings; (3) png and zune-jpeg are already in the binary through hayro-syntax and vello, so B7d may add them as direct dependencies at the same versions. Execution: subagent-driven, one task per implementer dispatch, in worktree /Users/jordi/git/rezzer-html-0.2 on branch feat/html-reader from the integration branch. Mail starts after Part B and C5.

Pre-flight rulings (2026-11-23, controller): every proposed ruling of the pre-flight scan (S1 to S19, R1 to R49, the pair mismatches, gaps and defects, and the size splits to at most 4 implementer items per task) is applied in the task text. Controller decisions on the open ones: R8, `meta name=csrf-token`, `csrf-param` and `_csrf` values and `meta http-equiv=set-cookie` values are withheld like passwords; R48 and R49, a withheld value says "value withheld" with no length, and form values whose `autocomplete` is a secret token (`current-password`, `new-password`, `one-time-code`, `cc-number`, `cc-csc`, `cc-exp`, `cc-exp-month`, `cc-exp-year`) are withheld too, each with a test. Choices this plan made where the scan offered two ways: R2 chrome sections are anchored `h:<slug>` (no splitter change), `chrome:<n>` names stay in `page.landmarks`; R12 `PartMiss`; R24 the HTML MIME hint is dropped; R26 one shared agreement test over both prolog walkers; R27 `textenc::detect`; P44 the anchor prefix may show in a mail's Form table (accepted, it tells bodies apart); P47 the words "(with XHTML)" are dropped.

## Open questions for the controller (ruled, kept for reference)

**Q1. `open_bytes` and `Source.mime` (A2; folder plan Task 2b).** The HTML plan adds `Source.mime: Option<String>`. The folder plan's signature is

```rust
pub fn open_bytes(&self, name: &str, bytes: Vec<u8>, mime: Option<&str>) -> Result<Opened, OpenError>
```

forwarding `mime` to `rezzer_detect::from_bytes_with_detector(name, mime, bytes, &self.config.limits, d)`, the order of `run_bytes`. ZIP members and folder files pass `None`.

**Q2. `Limits.max_markup_bytes` (B1).** Default 128 MiB, after `max_text_bytes`. It enters the cache key by itself and changes the folder plan's settings fingerprint once.

**Q3. Barcode scan of HTML pictures (B7d).** `png = "=0.18.1"` and `zune-jpeg = "=0.5.15"` as direct dependencies of `rezzer-html`; PNG and JPEG scanned; other kinds get the "not scanned for codes" Info loss. These pins follow hayro's when it moves.

**Q4. Links into moved chrome and before the first heading (B5b, B5c, B6b).** Heading slugs and link fragments are computed in one final pass after the chrome move, on the final block order (R1), with one `SlugState` that registers headings and chrome section titles in output order. Chrome sections are anchored `h:<slug>` so the splitter resolves them (R2):
- target is a heading, or inside one: `#<that slug>`
- target after a heading or chrome section title (nearest before it in final order): `#<that slug>`
- target in the main content before any heading, `#`, `#top` without an element: `#<slug of the first heading>`; with no heading at all, the link text stays text with no loss
- target names no element: text, counted in the broken-anchor loss

**Q5. Anchor prefix for mail (B5b, B5c, C2b, C4).** `h:` anchors never get a prefix (the splitter reads any `h:<x>` as a heading slug). Uniqueness across bodies comes from the caller-owned `BodyState` (R3). The anchor prefix applies to `id:`, `field:` and `fn:` anchors (R34). Asset ids use a separate `asset_prefix` (R4).

**Q6. Corpus layout (B9a, B9b, C8a).** `tests/corpus/html/` in `PIPELINE_FOLDERS`, with `GOLDEN_HTML` like `GOLDEN_PDF`; built fixtures in test code.

**Q7. html-to-markdown-rs (C8b).** Only if `cargo tree -e dev` shows no second html5ever or markup5ever; when dropped, its pin goes too (R21).

**Q8. Description template (C6).** The shared template plus a headings count for `Html` and `Mhtml`.

**Q9. Page facts for mail (B5b).** `Body.page` holds them; `read_body` never touches `Properties`.

---

## Global Constraints

- License MPL-2.0. Link only MIT, Apache-2.0, BSD, ISC, Zlib, MPL-2.0 or similar. `cargo deny --all-features --locked check` stays clean.
- No external processes. Never run code from a file: no script, no `javascript:` link, no form submit, no `@import` fetch, no DTD or `@context` fetch.
- No network and no file access in `htmlparts`, `mimeparts`, `rezzer-html` and `rezzer-read-html`: each has the `clippy.toml` of A1b, and `crates/rezzer/tests/html_deps.rs` checks their normal dependencies and their transitive dependencies in `Cargo.lock` (A1b). Their tests load fixtures with `include_bytes!` or build them in code, never with `std::fs`.
- Dependencies pinned exactly (`crate = "=x.y.z"`) in `[workspace.dependencies]`; a version at least 7 days old; read the changelog before a bump.
- Rust 1.99.1 (`rust-toolchain.toml`).
- HTML and MIME input is untrusted. Every cap is a field of `htmlparts::Caps` or `mimeparts::Caps` whose `Default` holds the value, with its reason in a doc comment, a test that pins the default, and a test in the task that adds it that moves it both ways with a small value. Only `max_markup_bytes` is a `Limits` field (Q2). Every other constant has its reason in a comment.
- `MODEL_VERSION` stays 1: only new enum variants, optional fields and a new facet. JSON written before still reads (`crates/rezzer-model/tests/fixtures/plan1-document.json`, `list-0.1.0.json`).
- Readers fill the model and never write Markdown. The renderer changes only where this plan names it.
- Output is the same for the same input: no `HashMap` iteration order reaches output; every list in output is in document order or sorted by a stated key. A read-twice test is byte-equal (B9a).
- Never in the model, the losses or the output: the value of a `password` or `hidden` input; a form value whose `autocomplete` is `current-password`, `new-password`, `one-time-code`, `cc-number`, `cc-csc`, `cc-exp`, `cc-exp-month` or `cc-exp-year`; the `content` of `meta name=csrf-token`, `csrf-param`, `_csrf` and `meta http-equiv=set-cookie`; the text of an inline `script` or a data block; `script` elements, `on*` attributes and `javascript:` addresses inside an inline SVG asset; a `javascript:` address beyond its scheme; a `data:` address beyond its header and length; the userinfo of any stored address; an absolute path of the input's folder. Each withheld value is written "value withheld", with no length. The one exception: `page.json_ld_raw` keeps JSON-LD blocks that did not parse, cut at 64 KiB (C3a), because JSON-LD is published metadata by design.
- Output frontmatter follows OKF v0.2: OKF keys first, then Rezzer's snake_case keys; values from files quoted and escaped through the frontmatter helpers. No `permalink`, `recorded_at` or `verified`.
- Timing tests count work steps (`work_steps()`, `Clock::steps`), never wall time.
- No em dash or en dash in any file, comment, message or doc. Plain hyphen.
- Commit messages: plain conventional commits. No AI attribution, no co-author trailer, no generated-with line. Commit after each task, with the controller's commit form and leak check.
- Toolchain: `export PATH="/opt/homebrew/opt/rustup/bin:$PATH"` before cargo. Long commands in the foreground with `timeout: 600000`; check `pgrep -fl cargo-nextest` before a test run; never background a build or test.
- Gate per task: `cargo nextest run -p <crates touched>`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all --check`.
- Golden snapshot changes are accepted only with the diff reviewed and explained in the commit body.

## Review Focus

1. **Outlook and newsletter mail bodies built only from tables** (one-column and one-row grids, nested). The prose comes out as paragraphs in order, a label/value row stays one paragraph, and a reply header line ("On Mon, ... wrote:") stays its own paragraph before the quote. Test: B4b `one_row_and_one_column_tables_without_marks_unwrap`, B4b `one_row_label_value_cells_stay_one_paragraph`, B5b `outlook_reply_header_stays_a_paragraph_before_the_quote`.
2. **A page with no `main` but a long menu, or with a `main` that is hidden.** Nothing moves and nothing is dropped; the menu stays in place in a `Navigation` section. Test: B6b `hidden_main_does_not_count_and_nothing_moves`.
3. **A page re-saved in UTF-8 that still declares `iso-8859-1`, an inline `data:` URI with `charset=windows-1252`, and an Outlook part sent `charset=utf-16le` without BOM.** The first reads as UTF-8 with an Uncertain loss; the second decodes by the transport charset, which beats `meta charset`; the third decodes as UTF-16LE. Test: A5a `declared_legacy_on_utf8_bytes_reads_utf8_with_a_note`, A5a `transport_utf16le_without_bom_is_utf16`, B5b `legacy_label_on_utf8_gives_an_uncertain_loss`, A2 `data_uri_charset_reaches_source_mime`, B9a `transport_charset_beats_meta_through_the_pipeline`.
4. **Secrets in a saved page**: a typed password, an autocomplete-secret field value, a CSRF token in a hidden input or a `meta`, a `set-cookie` meta, a session token in an inline script, `__NEXT_DATA__`, an inline SVG script or a `javascript:` href. None of these strings appears anywhere in the Markdown, the model JSON or a loss, and no length of a withheld value is given. Test: C2b `secret_values_appear_nowhere`, C1 `csrf_and_set_cookie_meta_values_are_withheld`, B8a `inline_script_text_appears_nowhere`, B7c `svg_script_is_absent_from_the_asset`, B5c `javascript_and_data_hrefs_are_stored_short`.
5. **Links that look like local or dangerous resources** (`file:///etc/passwd`, `\\server\share`, `javascript:`, `data:text/html`, a 1 MiB href). None is opened; the stored forms are exact and short. Test: A7a `dangerous_references_resolve_as_strings_only`, the lint and lock check of A1b.

---

## Places shared with the folder input plan

| Place | Folder plan | This plan | Merge note |
|---|---|---|---|
| `Cargo.toml` `[workspace] members` and `[workspace.dependencies]` | adds `crates/rezzer-collection` | adds `crates/formats/htmlparts`, `crates/formats/mimeparts`, `crates/rezzer-html`, `crates/readers/rezzer-read-html`; pins | HTML members go after `crates/formats/pagevision`, `crates/readers/rezzer-read-pdf` and before `crates/rezzer-derez`; the folder member after `crates/rezzer-mcp`. Different lines |
| `crates/rezzer-limits/src/lib.rs` (`Limits`, `Default`), `tests/limits.rs` | five container and walk fields | `max_markup_bytes` after `max_text_bytes` | two adjacent additive blocks; the settings fingerprint changes once (Q2) |
| `crates/rezzer-detect/src/source.rs` | `open` (lines 24-108) split into `open_file` | `build` (line 278) copies `mime` into `Source` | distinct hunks |
| `crates/rezzer-pipeline/src/lib.rs` | `Opened`, `open_file`, `open_bytes` (with `mime`), `run_into` | `NO_FETCH_TEXT` next to `NO_READER_TEXT` (C7) | an added line |
| `crates/rezzer-pipeline/src/cache.rs` `key` | none | `"mime": src.mime` | none |
| `crates/rezzer-render/src/frontmatter.rs` | unit keys after the part keys; `source_date` made public | three keys after `file_tags`; the save-date fallback inside `source_date` | different lines; visibility versus body |
| `crates/rezzer-mcp/src/tools.rs` (near line 419), `crates/rezzer-cli/src/read.rs` | job start, `read <dir> <address>` | web address answer before `run_path` | one early return each |
| `crates/rezzer-detect/tests/detect.rs`, `crates/rezzer-pipeline/tests/pipeline.rs`, `crates/rezzer-render/tests/render.rs` | new tests | new tests (A2, A3, C2b, C3c, C6) | append-only |
| Any `Source { .. }` literal | new literals in `rezzer-collection` and its tests, if any | the field `Source.mime` (A2) | whichever plan merges second adds `mime: None` |
| `fuzz/Cargo.toml`, `deny.toml`, `crates/rezzer/Cargo.toml` features, `crates/rezzer/src/main.rs`, `crates/rezzer/tests/common/mod.rs` | none | HTML additions | none |

---

## File Structure

New crate `crates/formats/htmlparts` (Rezzer dependency only `textenc`; `#![forbid(unsafe_code)]`):

| File | Responsibility |
|---|---|
| `Cargo.toml`, `clippy.toml` | deps: html5ever, xml5ever, markup5ever, encoding_rs, textenc, serde_json, base64, percent-encoding; the lint |
| `src/lib.rs` | re-exports, `Caps`, `CapHit` |
| `src/work.rs` | `work_steps()` as in `rezzer-read-markdown/src/work.rs` |
| `src/tree.rs`, `src/sink.rs`, `src/parse.rs` | arena tree, capped `TreeSink`, chunked parsing |
| `src/prolog.rs` | DOCTYPE and XML declaration scan, internal subset strip, parser choice |
| `src/encoding.rs`, `src/provenance.rs` | WHATWG sniff; save records |
| `src/url.rs` | RFC 3986 resolver, stored forms, `data:` URLs |
| `src/css.rs`, `src/hidden.rs` | hiding-rule scanner; the hidden check |
| `src/walk.rs`, `src/walk/{inline.rs,table.rs,layout.rs,media.rs,listed.rs,shadow.rs}` | the neutral walk |
| `src/landmarks.rs`, `src/head.rs`, `src/jsonld.rs`, `src/microdata.rs`, `src/forms.rs` | landmarks, head facts, entities, forms |

New crate `crates/formats/mimeparts`: `Cargo.toml`, `clippy.toml`, `src/lib.rs` (`parse`, `Message`, `Part`, `Caps`, `MimeError`, `Problem`), `src/qp.rs` (quoted-printable), `src/mhtml.rs` (root part, lookup), `src/cid.rs` (RFC 2392).

New crate `crates/rezzer-html` (deps: rezzer-model, rezzer-limits, htmlparts, mimeparts, barcodes, png, zune-jpeg, serde_json): `src/lib.rs` (`read_body`, `BodyInput`, `BodyState`, `Body`, `Chrome`, `PartResolver`, `PartRef`, `PartMiss`, `MimeResolver`, `FragmentInput`, `read_fragment`), `src/map.rs`, `src/finish.rs` (final anchor pass), `src/links.rs`, `src/chrome.rs`, `src/assets.rs`, `src/codes.rs`, `src/page.rs`, `src/entities.rs`, `src/forms.rs`, `src/notes.rs`, `src/work.rs`.

New crate `crates/readers/rezzer-read-html`: `src/lib.rs` (`HtmlReader`), `src/props.rs`, `src/mhtml.rs`, `src/work.rs`, `tests/*.rs`.

Changed:

| File | Change |
|---|---|
| `crates/rezzer-model/src/{reader.rs,block.rs,facet.rs,text.rs}` | `Source.mime`; `Quote.cite`; `Facets.page`, `Page`, `FormField.group`; `SlugState` |
| `crates/rezzer-limits/src/lib.rs` | `max_markup_bytes` |
| `crates/formats/textenc/src/lib.rs` | `detect` (R27) |
| `crates/rezzer-detect/src/{source.rs,text.rs}` | `mime` on `Source`; prolog walk |
| `crates/rezzer-mcp/src/tools/file_uri.rs`, `src/tools.rs` | keep MIME parameters; web address answer; tool description |
| `crates/rezzer-pipeline/src/{cache.rs,lib.rs}` | MIME in the key; `NO_FETCH_TEXT` |
| `crates/rezzer-render/src/{form.rs,facets.rs,frontmatter.rs,describe.rs}`, new `src/entities.rs` | Group column, `### Entities`, frontmatter keys, headings count |
| `crates/rezzer-enrich/src/overview.rs` | HTML facts |
| `crates/readers/rezzer-read-markdown/{Cargo.toml,src/builder.rs,src/builder/blocks.rs}` | `SlugState`; D1 |
| `crates/rezzer/{Cargo.toml,src/main.rs}`, `crates/rezzer/tests/{common/mod.rs,corpus.rs,hostile.rs,html_deps.rs,prolog_agreement.rs}` | `fmt-html`; corpus; checks |
| `crates/rezzer-cli/src/read.rs` | web address answer |
| `fuzz/Cargo.toml`, `fuzz/fuzz_targets/{htmlparts_tree,htmlparts_encoding,htmlparts_url,mimeparts_parse,html_read}.rs` | fuzz targets |
| `deny.toml`, `docs/formats/{html.md,README.md,mail.md,markdown.md}`, `tests/corpus/{MANIFEST.md,LICENSES.md}` | skips, docs, corpus rows |

---

# Part A: the shared layer below the model

### Task A1a: Pins, deny skips, size baseline

**Files:**
- Modify: `Cargo.toml` (`[workspace.dependencies]`), `Cargo.lock`, `deny.toml` (`[bans] skip`)

**Interfaces:**
- Produces: workspace pins `html5ever = "=0.40.1"`, `xml5ever = "=0.40.0"`, `markup5ever = "=0.40.0"`, `mail-parser = { version = "=1.0.1", default-features = false }`, `html-to-markdown-rs = "=3.22.2"` (comment: dev-dependency only, never in the binary; removed in C8b if the comparison is dropped), `png = "=0.18.1"`, `zune-jpeg = "=0.5.15"` (comment: the versions hayro already brings; they follow hayro).

- [ ] **Step 1: Record the baseline.** `cargo build --release -p rezzer`; strip a copy of `target/release/rezzer`; note `stat -f %z`. The number goes into the commit body; the after-size is taken in B9b.
- [ ] **Step 2: Add the pins.** Read mail-parser 1.0.1's `Cargo.toml` for its features. Turn on `encoding_rs` only if it removes encodify (it does not on 1.0.1); say so in a comment.
- [ ] **Step 3: Deny skips.** `{ crate = "phf@0.13.1", reason = "2026-11-23: hayro-interpret 0.8.0 is held (font_cache_key); markup5ever brings phf 0.14; goes with the hayro 0.9 move" }` and the same for `phf_shared@0.13.1`. No crate uses the pins until A1b; `cargo deny` runs again there.
- [ ] **Step 4: Verify.** `cargo deny --all-features --locked check` clean; `cargo nextest run --workspace` unchanged.
- [ ] **Step 5: Commit.** `build(html): pin the HTML and MIME crates`

### Task A1b: Crate skeletons, the no-fs/no-net lint, dependency checks

**Files:**
- Create: `{Cargo.toml,clippy.toml,src/lib.rs,src/work.rs}` in `crates/formats/htmlparts`, `crates/formats/mimeparts`, `crates/rezzer-html`, `crates/readers/rezzer-read-html`
- Create: `crates/rezzer/tests/html_deps.rs`
- Modify: `Cargo.toml` (members), `deny.toml` (further dated skips if the html5ever tree brings them)

**Interfaces:**
- Produces: the four crates as workspace members; `work_steps() -> Option<u64>` in each.

- [ ] **Step 1: Write the failing test** `crates/rezzer/tests/html_deps.rs` (one shared test, R23, R46):

```rust
const MANIFESTS: [(&str, &str, &[&str]); 4] = [
    ("htmlparts", include_str!("../../formats/htmlparts/Cargo.toml"),
     &["html5ever", "xml5ever", "markup5ever", "encoding_rs", "textenc", "serde_json", "base64", "percent-encoding"]),
    ("mimeparts", include_str!("../../formats/mimeparts/Cargo.toml"),
     &["mail-parser", "encoding_rs", "base64", "percent-encoding"]),
    ("rezzer-html", include_str!("../../rezzer-html/Cargo.toml"),
     &["rezzer-model", "rezzer-limits", "htmlparts", "mimeparts", "barcodes", "png", "zune-jpeg", "serde_json"]),
    ("rezzer-read-html", include_str!("../../readers/rezzer-read-html/Cargo.toml"),
     &["rezzer-model", "rezzer-limits", "htmlparts", "mimeparts", "rezzer-html", "textenc"]),
];
const LOCK: &str = include_str!("../../../Cargo.lock");
/// Crates that open sockets or run an async network stack.
const NETWORK: [&str; 12] = ["tokio", "mio", "socket2", "hyper", "h2", "reqwest", "ureq", "curl", "isahc", "attohttpc", "surf", "async-std"];

#[test] fn html_crates_depend_only_on_the_allow_list() { /* [dependencies] keys of each manifest are in its list */ }
#[test] fn no_network_crate_below_the_html_crates() { /* walk Cargo.lock `dependencies = [...]` from each of the four packages; no name in NETWORK */ }
```

- [ ] **Step 2: Run to see it fail.** `cargo nextest run -p rezzer --test html_deps`. Expected: FAIL (manifests missing).
- [ ] **Step 3: Implement.** Each `src/lib.rs`: the MPL header, `#![forbid(unsafe_code)]`, `mod work; pub use work::work_steps;`. Each `clippy.toml` (R22):

```toml
disallowed-types = [
  { path = "std::net::TcpStream", reason = "no network in the HTML crates" },
  { path = "std::net::TcpListener", reason = "no network in the HTML crates" },
  { path = "std::net::UdpSocket", reason = "no network in the HTML crates" },
  { path = "std::os::unix::net::UnixStream", reason = "no sockets" },
  { path = "std::os::unix::net::UnixListener", reason = "no sockets" },
  { path = "std::os::unix::net::UnixDatagram", reason = "no sockets" },
  { path = "std::process::Command", reason = "no external processes" },
  { path = "std::fs::File", reason = "the reader gets the bytes of one file; no file access" },
  { path = "std::fs::OpenOptions", reason = "no file access" },
]
disallowed-methods = [
  "std::fs::read", "std::fs::read_to_string", "std::fs::read_dir", "std::fs::metadata",
  "std::fs::symlink_metadata", "std::fs::canonicalize", "std::fs::read_link", "std::fs::write",
  "std::fs::copy", "std::fs::rename", "std::fs::hard_link", "std::fs::create_dir",
  "std::fs::create_dir_all", "std::fs::remove_file", "std::fs::remove_dir", "std::fs::remove_dir_all",
  "std::path::Path::exists", "std::path::Path::try_exists", "std::path::Path::is_file",
  "std::path::Path::is_dir", "std::path::Path::metadata", "std::path::Path::symlink_metadata",
  "std::path::Path::read_dir", "std::path::Path::canonicalize", "std::path::Path::read_link",
  "std::net::ToSocketAddrs::to_socket_addrs",
]
```

  Workspace members in the positions of the shared-places table. Run `cargo deny --all-features --locked check bans`; give every new duplicate a dated skip with its reason, or report it to the controller.
- [ ] **Step 4: Prove the lint fires in all four crates.** In each crate add `let _ = std::fs::read("x");` and `let _ = std::process::Command::new("x");` to `src/lib.rs`, run `cargo clippy -p <crate> --all-targets -- -D warnings`, see both fail, remove them. Note the check in the commit body.
- [ ] **Step 5: Run.** Expected: PASS; `cargo deny --all-features --locked check` clean.
- [ ] **Step 6: Commit.** `build(html): add the HTML and MIME crates with a no-fs, no-net lint`

### Task A2: `Source.mime`, MIME parameters kept, MIME in the cache key

**Files:**
- Modify: `crates/rezzer-model/src/reader.rs` (`Source`), `crates/rezzer-detect/src/source.rs` (`build`, line 278), `crates/rezzer-mcp/src/tools/file_uri.rs` (`parse_file_uri` and its unit tests, R25), `crates/rezzer-pipeline/src/cache.rs` (`key` and its unit tests)
- Modify (`mime: None`): every `Source { .. }` literal: `crates/rezzer-enrich/tests/enrich.rs`, `crates/rezzer-model/tests/model.rs`, `crates/readers/rezzer-read-pdf/examples/region-report.rs`, `crates/readers/rezzer-read-pdf/tests/common/mod.rs`, `crates/readers/rezzer-read-markdown/tests/{memory.rs,markdown.rs}`, `crates/readers/rezzer-read-csv/tests/{memory.rs,csv.rs}`, `crates/readers/rezzer-read-sheet/tests/common/mod.rs`, `crates/readers/rezzer-read-text/tests/text.rs`, `crates/rezzer-render/tests/{render.rs,roundtrip.rs,split.rs}`, `fuzz/fuzz_targets/{pdf_reader.rs,sheet_reader.rs}`. Re-grep `bytes: Bytes::` before starting
- Test: `crates/rezzer-detect/tests/detect.rs`

**Interfaces:**
- Produces: `Source.mime: Option<String>`: the declared type as sent, trimmed, type and subtype lowercased, parameters as written (`text/html;charset=Shift_JIS`). `None` for files by path. `FileData.mime` keeps the first token plus every parameter except `name` and `base64`, in written order, `;`-joined. The MIME hint for HTML is not built (R24): `adjust` only raises a Guess, and HTML content evidence is always Certain or Likely.

- [ ] **Step 1: Write the failing tests.**

```rust
// file_uri.rs unit tests
#[test] fn charset_parameter_is_kept() { /* "data:text/html;charset=windows-1252;name=a.html;base64,PGh0bWw+" -> mime Some("text/html;charset=windows-1252") */ }
#[test] fn the_name_and_base64_parameters_are_not_part_of_the_mime() {}
// detect.rs
#[test] fn data_uri_charset_reaches_source_mime() { /* from_bytes_with_hints("a.html", Some("text/html;charset=windows-1252"), b) -> src.mime equal */ }
#[test] fn a_pdf_sent_as_text_html_stays_a_pdf() {}
// cache.rs unit tests
#[test] fn cache_key_changes_with_the_declared_charset() { /* mime None, "text/html;charset=utf-8", "text/html;charset=shift_jis": three keys */ }
```

- [ ] **Step 2: Run to see them fail.** `cargo nextest run -p rezzer-detect -p rezzer-mcp -p rezzer-pipeline`.
- [ ] **Step 3: Implement.** `build` sets `mime: mime.map(str::to_string)` from its existing argument (the detector still normalizes its own copy). `key` adds `"mime": src.mime`.
- [ ] **Step 4: Run** `cargo nextest run --workspace`. Expected: PASS; snapshots unchanged.
- [ ] **Step 5: Commit.** `feat(detect): keep the declared MIME type with its parameters on the source`

### Task A3: Detection by a prolog walk

**Files:**
- Modify: `crates/rezzer-detect/src/text.rs` (`html`, line 301)
- Test: `crates/rezzer-detect/tests/detect.rs`

**Interfaces:**
- Produces: `fn html(t: &str) -> Option<Found>` by spec 4.2. Evidence exactly: `"html doctype"`, `"xhtml doctype"`, `"html root element"`, `"html document without html element"`. `pub(crate) const PROLOG_BYTES: usize = 64 * 1024` (reason: a licence comment before the doctype is rarely over a few KiB; the sniff sample is 1 MiB).

- [ ] **Step 1: Write the failing tests:** `a_long_licence_comment_before_the_doctype_is_html`, `xhtml_doctype_names_xhtml`, `prefixed_xhtml_root_is_html`, `head_or_body_first_is_likely_html`, `svg_with_foreign_object_html_is_not_html`, `xslt_with_an_html_template_is_not_html`, `markdown_starting_with_p_align_center_stays_markdown`, `an_unclosed_comment_ends_the_walk_with_no_result`, `prolog_walk_stops_at_64_kib` (doctype at 64 KiB + 1: not HTML; at 64 KiB - 20: HTML). A6's agreement test copies these cases.
- [ ] **Step 2 to 4:** run (FAIL), implement (place in `classify` unchanged: after `json_like`, before `mhtml`), run `cargo nextest run -p rezzer-detect && cargo nextest run -p rezzer --test corpus`. Expected: PASS, existing tests and snapshots unchanged.
- [ ] **Step 5: Commit.** `feat(detect): find HTML by its prolog and first element`

### Task A4: htmlparts tree, sink, caps and chunked parsing

**Files:**
- Create: `crates/formats/htmlparts/src/{tree.rs,sink.rs,parse.rs}`; modify `src/lib.rs`
- Test: `crates/formats/htmlparts/tests/tree.rs`; fuzz `fuzz/fuzz_targets/htmlparts_tree.rs`, `fuzz/Cargo.toml`

**Interfaces:**
- Produces:
  - `pub struct Caps` with `Default`, reason per field in its doc comment: `max_nodes: usize = 1_000_000`, `max_depth: u32 = 256`, `max_attrs: usize = 256`, `max_attr_bytes: usize = 1 << 20`, `max_data_url_bytes: usize = 64 << 20` (for `src`, `href`, `srcset`, `data`, `poster` holding `data:`; equal to the MHTML part cap), `chunk_bytes: usize = 64 << 10`. Later tasks add their caps.
  - `pub struct CapHit { pub cap: &'static str, pub value: u64, pub max: u64 }`
  - `pub struct NodeId(pub u32)` (`Copy, Ord, Hash`); `pub struct Tree`; `pub enum NodeKind { Document, Doctype { name: String, public_id: String, system_id: String }, Element(Element), Text(String), ProcessingInstruction }`; `pub struct Element { pub ns: Ns, pub local: String, pub prefix: Option<String>, pub attrs: Vec<(String, String)>, pub template: Option<NodeId>, pub shadow: Option<NodeId> }`; `pub enum Ns { Html, Svg, MathMl, Other(String) }`
  - `impl Tree { pub fn document(&self) -> NodeId; pub fn kind(&self, id: NodeId) -> &NodeKind; pub fn children(&self, id: NodeId) -> &[NodeId]; pub fn parent(&self, id: NodeId) -> Option<NodeId>; pub fn element(&self, id: NodeId) -> Option<&Element>; pub fn attr(&self, id: NodeId, name: &str) -> Option<&str>; pub fn len(&self) -> usize }`
  - `pub struct ParseFacts { pub comments: u32, pub parse_errors: u32, pub quirks: bool, pub doctype: Option<String>, pub subset_dropped: bool, pub cut: Vec<CapHit> }`
  - `pub struct Parsed { pub tree: Tree, pub facts: ParseFacts, pub stopped: bool }`
  - `pub fn parse_html(text: &str, caps: &Caps, tick: &mut dyn FnMut() -> bool) -> Parsed`. `tick` is called between chunks; `false` stops feeding and what was built is returned with `stopped: true`.

- [ ] **Step 1: Write the failing tests:** `noscript_is_parsed_as_markup`, `declarative_shadow_root_is_kept_under_its_host`, `comments_are_counted_not_kept`, `node_cap_cuts_both_ways` (50 with 100 and 50 nodes), `depth_cap_appends_deeper_content_to_the_deepest_allowed_element` (depth 8, 20 nested divs: text kept, one `CapHit "depth"`), `attribute_caps_cut_both_ways` (`max_attrs` 4 with 5 and 4; `max_attr_bytes` 10 with 11 and 10; a `data:` src up to `max_data_url_bytes` and one byte over), `chunk_size_does_not_change_the_tree` (1 KiB against 64 KiB with multibyte text across borders), `tick_false_stops_between_chunks`, `hostile_shapes_take_bounded_counted_work` (100,000 nested divs, 20,000 nested tables, 20,000 misnested `<a><b>`: `work_steps()` per input byte under a ratio measured once and pinned with a comment), `caps_default_values_are_pinned`.
- [ ] **Step 2: Run to see them fail.** `cargo nextest run -p htmlparts`.
- [ ] **Step 3: Implement.** The sink holds the arena in a `RefCell` (markup5ever 0.40's `TreeSink` methods take `&self`); every sink call adds a work step, also `elem_name` and `same_node`. `TreeBuilderOpts { scripting_enabled: false, iframe_srcdoc: false, ..Default::default() }`; `allow_declarative_shadow_roots` returns true; `attach_declarative_shadow` stores the root in `Element.shadow`. Text is fed with `parser.process(StrTendril)` in pieces of `chunk_bytes` cut at a char boundary, `tick()` between pieces, then `finish()`. A node over `max_nodes` is a sink-owned dead node whose children are dropped, recorded once in `cut`. An append under a node at `max_depth` goes to its ancestor at `max_depth`.
- [ ] **Step 4: Fuzz target** `htmlparts_tree` (bytes as lossy UTF-8 into `parse_html` with small caps; must not panic).
- [ ] **Step 5: Run.** Expected: PASS.
- [ ] **Step 6: Commit.** `feat(htmlparts): build a capped tree from HTML through html5ever`

### Task A5a: Encoding sniff

**Files:**
- Create: `crates/formats/htmlparts/src/encoding.rs`; modify `crates/formats/textenc/src/lib.rs`
- Test: `crates/formats/htmlparts/tests/encoding.rs`, `crates/formats/textenc` unit tests

**Interfaces:**
- Produces:
  - `textenc::detect(bytes: &[u8]) -> (&'static encoding_rs::Encoding, bool /* confident */)`: the detector `decode` uses, without decoding (R27); `decode` calls it, its output unchanged.
  - `pub enum EncodingFrom { Bom, Transport, Meta, XmlDeclaration, Utf8, Detected }` with `fn name(&self) -> &'static str` (`bom`, `transport`, `meta`, `xml-declaration`, `utf-8`, `detected`)
  - `pub enum EncodingNote { UnknownLabel(String), DeclaredButUtf8 { declared: String } }` (a label in a note is cut at `Caps.max_label_bytes = 64`, reason: every WHATWG label is under 20 bytes)
  - `pub struct Sniffed { pub encoding: &'static encoding_rs::Encoding, pub from: EncodingFrom, pub declared: Option<String>, pub notes: Vec<EncodingNote> }`
  - `pub fn sniff(bytes: &[u8], transport_charset: Option<&str>, xml: bool, caps: &Caps) -> Sniffed` (spec 5 steps 1 to 6 and call 10). The UTF-16 to UTF-8 and `x-user-defined` to windows-1252 remaps apply to a `meta` or XML declaration label only, never to a transport charset (R10)
  - `pub fn prescan(bytes: &[u8]) -> Option<String>` (first 1,024 bytes, WHATWG byte rules)
  - `pub struct Decoded { pub text: String, pub replaced: usize, pub chars: usize }`; `pub fn decode(bytes: &[u8], sniffed: &Sniffed) -> Decoded`
  - `pub fn charset_param(mime: &str) -> Option<&str>`

- [ ] **Step 1: Write the failing tests:** `bom_wins_over_everything`, `transport_beats_meta`, `transport_utf16le_without_bom_is_utf16`, `meta_after_1024_bytes_is_ignored`, `meta_utf16_label_without_bom_means_utf8`, `meta_x_user_defined_means_windows_1252`, `unknown_and_replacement_labels_fall_through_with_a_note` (label cap both ways: 65 bytes cut to 64, 64 kept), `declared_legacy_on_utf8_bytes_reads_utf8_with_a_note` (pure ASCII bytes: the declaration wins, no note), `xml_declaration_counts_only_for_xml`, `undecodable_bytes_are_counted` (`replaced == 2`), `textenc_detect_agrees_with_decode`.
- [ ] **Step 2 to 4:** run, implement from the WHATWG HTML prescan and Encoding standard rules (facts only, `encoding_rs::Encoding::for_label`), run.
- [ ] **Step 5: Commit.** `feat(htmlparts): sniff the page encoding by the WHATWG rules`

### Task A5b: Provenance scan

**Files:**
- Create: `crates/formats/htmlparts/src/provenance.rs`; fuzz `fuzz/fuzz_targets/htmlparts_encoding.rs`
- Test: `crates/formats/htmlparts/tests/provenance.rs`

**Interfaces:**
- Produces: `pub struct Provenance { pub saved_from: Option<String>, pub singlefile: Option<SingleFile> }`; `pub struct SingleFile { pub url: Option<String>, pub date: Option<String> /* as written */ }`; `pub fn provenance(bytes: &[u8]) -> Provenance`. `saved from url` counts only when it starts in the first 2,048 bytes (Microsoft's rule), the SingleFile banner within 4 KiB (it follows the doctype and `html` start tag); only `http` and `https`; userinfo removed.
- [ ] **Step 1: Write the failing tests:** `saved_from_comment_counts_only_in_the_first_2048_bytes` (at 2047 found, at 2049 not; `about:internet` not; `https://u:p@h/x` gives `https://h/x`), `singlefile_banner_gives_url_and_date`.
- [ ] **Step 2 to 4:** run, implement, run. Fuzz target `htmlparts_encoding`: bytes into `sniff` and `provenance`.
- [ ] **Step 5: Commit.** `feat(htmlparts): read the save records of a page`

### Task A6: XHTML through xml5ever with fallback, one prolog rule

**Files:**
- Create: `crates/formats/htmlparts/src/prolog.rs`; modify `src/parse.rs`
- Create: `crates/rezzer/tests/prolog_agreement.rs`; modify `crates/rezzer/Cargo.toml` (dev-dependency `htmlparts`)
- Test: `crates/formats/htmlparts/tests/xhtml.rs`

**Interfaces:**
- Consumes: `Tree`, sink, `Caps`, `ParseFacts.subset_dropped` (A4).
- Produces:
  - `pub struct Prolog { pub xml_declaration: bool, pub xml_encoding: Option<String>, pub doctype: Option<String>, pub xhtml_root: bool, pub html_root: bool, pub internal_subset: Option<std::ops::Range<usize>> }`; `pub fn prolog(text: &str) -> Prolog`
  - `pub fn wants_xml(prolog: &Prolog, declared_mime: Option<&str>, name: &str) -> bool` (spec 4.3)
  - `pub enum ParserUsed { Html, Xml, XmlThenHtml { errors: u32 } }` with `name()` = `html`, `xml`, `xml-then-html`
  - `pub fn parse_page(text: &str, xml: bool, caps: &Caps, tick: &mut dyn FnMut() -> bool) -> (Parsed, ParserUsed)`: the internal subset removed before either parser; xml5ever when `xml`; any parse error reported to the sink means a second parse with html5ever, whose result is used

- [ ] **Step 1: Write the failing tests:** `self_closing_anchor_in_xhtml_does_not_swallow_the_text`, `not_well_formed_xhtml_is_read_as_html_with_the_error_count`, `xhtml_doctype_without_xml_evidence_uses_html5ever`, `billion_laughs_subset_stays_literal` (XHTML and HTML files with `<!DOCTYPE html [<!ENTITY lol9 ...>]>` and `&lol9;`: `subset_dropped`, text `&lol9;` kept, tree under 100 nodes); in `prolog_agreement.rs`, `detect_and_htmlparts_agree_on_the_prolog_cases` (R26: the A3 cases through `rezzer_detect::detect` and `htmlparts::prolog`; HTML by detection exactly when `prolog` gives `html_root` or an `html` doctype).
- [ ] **Step 2 to 4:** run, implement (read xml5ever 0.40.0's `driver` module at the pin; same sink), run.
- [ ] **Step 5: Commit.** `feat(htmlparts): read XHTML as XML and fall back to HTML on errors`

### Task A7a: RFC 3986 resolver and stored address forms

**Files:**
- Create: `crates/formats/htmlparts/src/url.rs`; fuzz `fuzz/fuzz_targets/htmlparts_url.rs`
- Test: `crates/formats/htmlparts/tests/url.rs`

**Interfaces:**
- Produces:
  - `pub fn resolve(base: Option<&str>, reference: &str) -> String`: RFC 3986 5.2 plus the spec 11.1 WHATWG quirks (backslash as slash in `http`, `https`, `ftp`, `file`, `ws`, `wss` paths; leading and trailing C0 and space removed; tab and newline removed; host lowercased). Without a base a relative reference comes back cleaned and relative.
  - `pub fn scheme(url: &str) -> Option<String>` (lowercased), `pub fn host(url: &str) -> Option<String>`, `pub fn fragment(url: &str) -> Option<&str>`, `pub fn without_userinfo(url: &str) -> String` (the whole `user:password@` removed, as `downloaded_from` does, R9)
  - `pub fn same_document(url: &str, page: Option<&str>) -> bool`: `page` is the document's own address for this read (the resolved `base href`, else the input base); never the saved-from address (R28)
  - `pub fn stored_href(href: &str) -> String` (R6): `javascript:` hrefs become `javascript:`; `data:` hrefs become `data:<type>;<n> bytes` with the decoded length; anything else `without_userinfo` of the input

- [ ] **Step 1: Write the failing tests.** The RFC 3986 section 5.4 normal and abnormal examples as a table (all, base `http://a/b/c/d;p?q`); the quirks; and:

```rust
#[test] fn dangerous_references_resolve_as_strings_only() {
    assert_eq!(resolve(None, "file:///etc/passwd"), "file:///etc/passwd");
    assert_eq!(resolve(None, "\\\\server\\share"), "\\\\server\\share");
    assert_eq!(resolve(Some("https://h/a"), "javascript:alert(1)"), "javascript:alert(1)");
    // a 1 MiB href: returns, work_steps() under 4 per input byte
}
#[test] fn stored_href_keeps_no_script_or_payload() {
    assert_eq!(stored_href("javascript:steal('TOKEN')"), "javascript:");
    assert_eq!(stored_href("data:text/html;base64,PGI+VE9LRU48L2I+"), "data:text/html;12 bytes");
    assert_eq!(stored_href("https://u:p@h/x"), "https://h/x");
}
#[test] fn same_document_uses_the_page_address() {}
```

- [ ] **Step 2 to 4:** run, implement, run. Fuzz target `htmlparts_url` (two strings into `resolve`; never panics; `resolve(None, r) == r` for an absolute clean `r`).
- [ ] **Step 5: Commit.** `feat(htmlparts): resolve addresses by RFC 3986`

### Task A7b: `data:` URLs

**Files:**
- Modify: `crates/formats/htmlparts/src/url.rs`
- Test: `crates/formats/htmlparts/tests/data_url.rs`

**Interfaces:**
- Produces: `pub struct DataUrl { pub mime: String, pub base64: bool, pub decoded_len: usize }`; `pub fn data_url(url: &str) -> Option<DataUrl>` (header only, length computed without decoding); `pub fn decode_data_url(url: &str, max: usize) -> Result<Vec<u8>, DataUrlError>`; `pub enum DataUrlError { TooLarge { size: usize, max: usize }, Malformed }`. `stored_href` (A7a) uses `data_url` for its length.
- [ ] **Steps:** tests `base64_and_percent_data_urls_decode`, `data_url_size_is_known_before_decoding` (100 MiB of base64 text, `max` 64 MiB: `TooLarge` with the exact size; `max` equal to the size decodes), `malformed_data_url_is_an_error`; run, implement (the pinned `base64` and `percent-encoding`), run; commit `feat(htmlparts): read data: URLs within a size cap`.

### Task A8a: `mimeparts` part tree, decoding and caps

**Files:**
- Create: `crates/formats/mimeparts/src/{lib.rs,qp.rs}`
- Test: `crates/formats/mimeparts/tests/mime.rs`

**Interfaces:**
- Produces:
  - `pub struct Caps { pub max_parts: usize = 10_000, pub max_depth: u32 = 4, pub max_part_bytes: u64 = 64 << 20 }` (`Default`; MHTML uses the defaults; the mail plan passes its own depth and part size; the same values feed mail-parser's own limits where its API takes them)
  - `pub fn parse(bytes: &[u8], caps: &Caps) -> Result<Message, MimeError>`; `pub enum MimeError { NotMime, Damaged(String) }`
  - `pub struct Message { pub headers: Vec<(String, String)>, pub parts: Vec<Part>, pub problems: Vec<Problem> }`; `impl Message { pub fn header(&self, name: &str) -> Option<&str> }`
  - `pub struct Part { pub id: String /* "1", "1.2" */, pub depth: u32, pub media_type: String, pub params: Vec<(String, String)>, pub charset: Option<String>, pub content_id: Option<String> /* without angle brackets */, pub content_location: Option<String>, pub content_language: Option<String>, pub transfer_encoding: Option<String>, pub decoded_len: u64, bytes: Option<Vec<u8>> }`, `pub fn bytes(&self) -> Option<&[u8]>` (transfer-decoded, never charset-decoded; `None` when cut)
  - `pub enum Problem { DepthCut { part: String }, PartsCut { more: u64 }, PartTooLarge { part: String, size: u64 }, BadTransferEncoding { part: String }, Unterminated }`

- [ ] **Step 1: Write the failing tests** (MIME built by a test helper `mime_related(parts: &[(&str, &str, &[u8])]) -> Vec<u8>`): `quoted_printable_and_base64_parts_decode_to_bytes`, `charset_is_reported_not_applied`, `folded_parameters_are_read`, `caps_cut_both_ways` (`max_parts` 3 with 4 and 3; `max_depth` 2 with nesting 3 and 2; `max_part_bytes` 10 with 11 and 10), `no_headers_is_not_mime`, and (R40) `a_boundary_that_never_ends_returns_with_a_problem`: 1 MiB and 4 MiB inputs without a closing boundary return `Ok` with `Problem::Unterminated` and parts within caps. A comment says the bound on mail-parser's own work rests on its upstream fuzzing and the A8b fuzz target.
- [ ] **Step 2 to 4:** run, implement, run. Read mail-parser 1.0.1's source at the pin for the part tree, header values and raw body ranges; never use `body_html` or `body_text`. If transfer-decoded bytes of a text part are only reachable charset-decoded, decode the raw body range yourself (base64 with the pinned crate; quoted-printable by RFC 2045 6.7 in `qp.rs`). `decoded_len` is computed and checked against `max_part_bytes` before decoding.
- [ ] **Step 5: Commit.** `feat(mimeparts): read MIME part trees within caps`

### Task A8b: `mimeparts` lookup, `cid:`, fuzz

**Files:**
- Create: `crates/formats/mimeparts/src/{mhtml.rs,cid.rs}`; fuzz `fuzz/fuzz_targets/mimeparts_parse.rs`
- Test: `crates/formats/mimeparts/tests/lookup.rs`

**Interfaces:**
- Produces: `impl Message { pub fn root_html(&self) -> Option<&Part>; pub fn by_content_id(&self, cid: &str) -> Option<&Part>; pub fn by_location(&self, location: &str) -> Option<&Part>; pub fn lookup(&self, written: &str, resolved: &str) -> Option<&Part> }` (`lookup` also finds cut parts, whose `bytes()` is `None`); `pub fn cid_matches(reference: &str, content_id: &str) -> bool` (RFC 2392: strip `cid:`, percent-decode with `percent-encoding`, compare with the bracket-less Content-ID, local part case-sensitive, domain case-insensitive).
- [ ] **Steps:** tests `root_is_the_start_part_else_the_first_html_part`, `lookup_by_cid_and_by_location`, `cid_case_rules`; run, implement, run; fuzz target `mimeparts_parse`; commit `feat(mimeparts): find the MHTML root and referenced parts`.

---

# Part B: model, walk, `read_body` and the reader

### Task B1: Model additions and the markup bytes limit

**Files:**
- Modify: `crates/rezzer-model/src/{block.rs,facet.rs,lib.rs}`, every exhaustive `Block::Quote { blocks, anchor }` pattern (grep), `crates/rezzer-limits/src/lib.rs`
- Test: `crates/rezzer-model/tests/model.rs`, `crates/rezzer-limits/tests/limits.rs`

**Interfaces:**
- Produces:
  - `Block::Quote { blocks, cite: Option<String>, anchor }` (serde default, skipped when `None`). Doc (R30): "what the quote names as its source: an address from `blockquote cite`, or a document link the mail reader sets".
  - `FormField.group: Option<String>`.
  - `Facets.page: Option<Page>` after `outline`, `#[serde(default, skip_serializing_if = "Option::is_none")]`.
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
    pub saved: Option<SavedBy>,         // { tool: Option<String>, date: Option<String> /* RFC 3339 or None */, date_written: Option<String> }
    pub meta: Vec<(String, String)>,    // secret names hold "value withheld"
    pub open_graph: Vec<(String, String)>,
    pub twitter: Vec<(String, String)>,
    pub refresh: Option<Refresh>,       // { seconds: u32, target: Option<String> }
    pub links: Vec<HeadLink>,           // { rel, href, resolved: Option, media_type: Option (serde rename "type"), hreflang: Option, title: Option }
    pub dates: Vec<PageDate>,           // { key: "published" | "modified", value, source }
    pub entities: Vec<Entity>,          // { types: Vec<String>, id: Option, name: Option, source: "json-ld" | "microdata", properties: Vec<EntityProperty>, more_properties: u32 }
    pub json_ld_raw: Vec<String>,       // cut at 64 KiB each
    pub landmarks: Vec<Landmark>,       // { kind, label: Option, anchor: Option<Anchor> /* chrome:<n> */, moved: bool, place: Option<String>, characters: u64 }
    pub link_list: Vec<PageLink>,       // { href /* stored_href */, target, text, rel: Vec<String>, anchor: Option<Anchor> }
    pub more_links: u64,
    pub link_stats: LinkStats,          // { internal, external, broken: u64, broken_first: Vec<String>, by_scheme: Vec<(String, u64)>, top_hosts: Vec<(String, u64)> }
    pub tables: Vec<TableNote>,         // { anchor: Option<Anchor>, header_column: bool, sort_keys: Vec<(String, u64)>, layout: Option<String>, description: Option<String> }
    pub pictures: Vec<PictureNote>,     // { target, alt: Option, width: Option<String>, height: Option<String>, kind: "data" | "part" | "part-missing" | "local" | "remote" | "svg", sources: Vec<String> }
    pub mhtml: Option<MhtmlFacts>,      // { parts: u32, unused_parts: u32, root_location: Option<String> }
    pub counts: PageCounts,             // { scripts, data_blocks, handlers, comments, templates, frames, tracking_pixels, spacers, withheld: u64, custom_elements: Vec<(String, u64)> }
}
pub struct EntityProperty { pub key: String, pub value: String, pub entity: Option<u32> /* index into entities */ }
```

  - `Limits.max_markup_bytes: u64`, default `128 * MIB`, doc: the HTML bytes of one page, MHTML root part or mail HTML part before parsing; SingleFile pages carry every picture as `data:` text; a user may lower it.

- [ ] **Step 1: Write the failing tests:** `old_json_without_page_cite_or_group_still_reads`, `page_facet_round_trips_and_empty_fields_are_left_out`, `json_schema_names_page_and_cite`, `max_markup_bytes_default_and_toml` (default 134217728; `max_markup_bytes = 10` parses; unknown field still refused).
- [ ] **Step 2 to 4:** run, implement, run `cargo nextest run --workspace`. Expected: PASS, snapshots unchanged.
- [ ] **Step 5: Commit.** `feat(model): add the page facet, quote cite and field group`

### Task B2a: The hiding-rule scanner

**Files:**
- Create: `crates/formats/htmlparts/src/css.rs`
- Test: `crates/formats/htmlparts/tests/css.rs`

**Interfaces:**
- Produces: `Caps` gains `max_css_bytes: usize = 8 << 20`, `max_css_rules: usize = 50_000`, `max_import_depth: u32 = 4`. `pub struct StyleSheet` (hiding and positioning rules only); `pub struct CssFacts { pub rules: u32, pub unmatched_hiding: u32, pub positioned: u32, pub imports: Vec<String>, pub cut: Vec<CapHit> }`; `pub fn style_sheet(css: &str, caps: &Caps) -> (StyleSheet, CssFacts)`; `pub fn inline_style_hides(style: &str) -> bool`. Selectors read: type, `.class`, `#id`, `[attr]`, `[attr=value]`, compounds of these, selector lists; a hiding rule with any other selector is not applied and counts in `unmatched_hiding`. Declarations read: `display: none`, `visibility: hidden | collapse`, `position: absolute | fixed` (counted). `@media` all, screen or none read; `print`, width and `prefers-*` skipped. `@import` targets returned, never fetched. Rezzer's own scanner from CSS Syntax facts (comments, strings, blocks, at-rules), no crate.
- [ ] **Steps:** tests `style_rule_on_class_hides`, `descendant_selector_rule_is_unmatched_and_counted`, `print_media_rule_is_skipped`, `imports_are_returned_not_fetched`, `css_caps_cut_both_ways` (rules 3 with 4 and 3; bytes 100 with 101 and 100); run, implement, run; commit `feat(htmlparts): scan style sheets for hiding rules`.

### Task B2b: The hidden check

**Files:**
- Create: `crates/formats/htmlparts/src/hidden.rs`
- Test: `crates/formats/htmlparts/tests/hidden.rs`

**Interfaces:**
- Consumes: `Tree` (A4), `StyleSheet`, `inline_style_hides` (B2a).
- Produces: `pub struct ScopedSheet { pub sheet: StyleSheet, pub scope: Option<NodeId> /* a shadow root; None for the document */ }`; `pub struct Hidden`; `pub fn hidden(tree: &Tree, sheets: &[ScopedSheet], keep: &dyn Fn(&str) -> bool) -> Hidden`; `impl Hidden { pub fn is_hidden(&self, id: NodeId) -> bool; pub fn first_hidden_text(&self) -> Option<String>; pub fn count(&self) -> u32 }`. `keep` gets an element id; `read_body` (B5b) passes the set of `#fragment` targets of every `a href` in the tree.
  - Author-hidden (counted and named, R5): `hidden` attribute except `hidden="until-found"`, inline style and sheet rules, `dialog` without `open`, `noembed`, `noframes` (except in a frameset page), unassigned slot children (B8b).
  - Not content (never counted, never named): `head`, `script`, `style`, `template`, `input[type=hidden]`, `param`, `datalist`, `area`, `rp`.
  - Never hidden: `math` and its ancestors up to the nearest block, `noscript` content, `keep` targets. `aria-hidden` and the visually-hidden clip pattern are not hidden.
- [ ] **Steps:** tests one per author-hidden case and each never-hidden case, `until_found_is_kept`, `mediawiki_hidden_math_is_kept`, `skip_link_target_is_kept`, `head_and_script_are_neither_counted_nor_named`, `shadow_scoped_sheet_does_not_reach_light_content` (a sheet with `scope: Some(root)` hides only under that root); run, implement, run; commit `feat(htmlparts): find content the author hid`.

### Task B3a: The neutral walk: blocks

**Files:**
- Create: `crates/formats/htmlparts/src/walk.rs`
- Test: `crates/formats/htmlparts/tests/walk_blocks.rs`

**Interfaces:**
- Consumes: `Tree` (A4), `Hidden` (B2b).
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
    Aside { blocks: Vec<HBlock>, id: Option<String> },   // an aside inside the main content
    Table(HTable),                                       // B4a
    Region { kind: LandmarkKind, label: Option<String>, blocks: Vec<HBlock> }, // B6a
    Picture(HPicture),                                   // B7a
    Math { latex: Option<String>, text: String, display: bool, fallback: Option<String> }, // B7c
}
pub struct ControlRef(pub u32);
#[derive(Default)] pub struct ControlMap(pub std::collections::BTreeMap<NodeId, ControlRef>); // filled by forms() in C2a (R11)
pub struct WalkOptions { pub regions: bool /* landmark regions as Region blocks, B6a */ }
pub struct Walked { pub blocks: Vec<HBlock>, pub listed: Vec<Listed> /* B7c, B8a */, pub json_ld: Vec<String> /* B8a, R33 */, pub style_blocks: Vec<(String, Option<NodeId>)> /* B8b */, pub facts: WalkFacts }
pub struct WalkFacts { pub hidden_first: Option<String>, pub hidden: u32, pub layout_tables: u32, pub nested_tables: u32 /* later tasks add */ }
pub fn walk(tree: &Tree, hidden: &Hidden, controls: &ControlMap, opts: &WalkOptions, caps: &Caps, tick: &mut dyn FnMut() -> bool) -> Walked
```

Variants and fields marked with a later task are added by that task. Block rules: `dl` as a list of "term: definition" items; `pre` with `language-<name>` on `code` else on `pre` as `Code.lang`, highlight spans unwrapped, text exact; `details open` gives `open: true`; `hgroup` keeps its children; `menu` a list; `address` paragraphs with role `address`; `blockquote cite` into `Quote.cite`; unknown and custom elements their content; a block inside a paragraph closes it and a new one opens after it.
- [ ] **Steps:** tests one per rule, `gmail_reply_header_div_stays_its_own_paragraph_before_the_blockquote`, `hidden_content_is_left_out_and_counted`, `walk_is_the_same_for_the_same_tree`; run, implement, run; commit `feat(htmlparts): walk the tree into neutral blocks`.

### Task B3b: The neutral walk: inlines

**Files:**
- Create: `crates/formats/htmlparts/src/walk/inline.rs`
- Test: `crates/formats/htmlparts/tests/walk_inlines.rs`

**Interfaces:**
- Produces:

```rust
pub enum HInline {
    Text { text: String, em: bool, strong: bool, strike: bool, code: bool },
    Break,
    Link { href: String, title: Option<String>, inlines: Vec<HInline> },
    Picture(HPicture),                   // B7a
    Math { latex: Option<String>, text: String }, // B7c
    Id(String),                          // an element id (or a name) starts here
    Control(ControlRef),                 // C2a
    NoteRef { target: String, label: String }, // C4
}
```

Rules: white space as HTML renders it (runs folded, kept in `pre`); `sub`/`sup` as Unicode super- and subscript characters when every character has one, else `^(...)` / `_(...)`; ruby as base text then the reading in parentheses (`rt`, `rp` dropped); `time datetime` and `data value` give the text then the value in parentheses when they differ; `abbr title` gives the full form in parentheses at its first use, scoped to one `walk` call, which is one `read_body` call (R36); `mark` strong; `q` in `"..."`; `kbd`, `samp`, `code` inline code, `var` emphasis; `wbr` nothing; old presentational elements their content; `meter`, `progress` their text else "<value> of <max>".
- [ ] **Steps:** tests one per rule plus `abbr_first_use_is_per_walk`; run, implement, run; commit `feat(htmlparts): walk inline markup`.

### Task B4a: Data tables

**Files:**
- Create: `crates/formats/htmlparts/src/walk/table.rs`
- Test: `crates/formats/htmlparts/tests/tables.rs`

**Interfaces:**
- Produces: `pub struct HTable { pub caption: Option<Vec<HInline>>, pub header_rows: usize, pub rows: Vec<Vec<HCell>>, pub header_column: bool, pub sort_keys: Vec<(usize /* column */, u64)>, pub description: Option<String>, pub id: Option<String> }`; `pub struct HCell { pub inlines: Vec<HInline>, pub row_span: u32, pub col_span: u32, pub header: bool }`. `Caps` gains `max_col_span: u32 = 1_000` and `max_row_span: u32 = 65_534` (R15: the HTML standard's span clamps; a span over them is clamped as a browser does; table size is bounded by `max_nodes`). Header rows from `thead`, else leading rows of all `th`; header column when every body row starts with `th` or `scope="row"`; `data-sort-value` or `data value` that differ from the cell text counted per column; `summary` and `aria-describedby` text as `description`. Cell blocks flatten to inlines with `Break` between blocks.
- [ ] **Steps:** tests `spans_are_kept`, `span_clamps_both_ways`, `a_70000_row_table_is_kept_whole` (under `max_nodes`), `header_rows_from_thead_else_leading_th_rows`, `header_column_when_every_body_row_starts_with_th`, `sort_value_differences_are_counted_per_column`; run, implement, run; commit `feat(htmlparts): read data tables`.

### Task B4b: Layout tables and nested tables

**Files:**
- Create: `crates/formats/htmlparts/src/walk/layout.rs`
- Test: `crates/formats/htmlparts/tests/layout_tables.rs`

**Interfaces:**
- Produces: the layout decision. Unwrapped: `role="presentation"` or `"none"`; or no data mark (`caption`, `thead`, `th`, `scope`, `headers`, `summary`, `role="table"` or `"grid"`) and a cell holding a heading, nested table, form, or list next to other blocks; or no data mark and only one row or only one column (revision note). Unwrapped content is read row by row, cell by cell. A one-row table whose cells hold only inlines keeps them in one paragraph in order, cells joined by a space (R18). `WalkFacts.layout_tables` counts tables taken by the block rule and the one-row/one-column rule. A data table inside a data table: cells joined with ` / `, rows with `; `, in the outer cell (R18); counted in `nested_tables`.
- [ ] **Steps:** tests `role_presentation_unwraps`, `heading_in_a_markless_cell_unwraps`, `one_row_and_one_column_tables_without_marks_unwrap` (Outlook-like 1x1 with paragraphs, nested three deep: paragraphs in order, no table), `one_row_label_value_cells_stay_one_paragraph` ("Total", "42", "EUR" gives one paragraph `Total 42 EUR`), `a_markless_2x2_text_grid_stays_a_table`, `nested_data_table_keeps_row_breaks`; run, implement, run; commit `feat(htmlparts): unwrap layout tables`.

### Task B5a: `SlugState` and `BodyState`

**Files:**
- Modify: `crates/rezzer-model/src/text.rs`, `crates/readers/rezzer-read-markdown/src/builder.rs`, `src/builder/blocks.rs` (`unique_slug`, line 94)
- Modify: `crates/rezzer-html/src/lib.rs` (`BodyState`)
- Test: `crates/rezzer-model` unit tests

**Interfaces:**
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
#[derive(Debug, Clone, Default)]
pub struct BodyState { pub slugs: SlugState, pub pictures: u32 } // caller-owned across read_body and read_fragment calls (R3)
```

- [ ] **Steps:** test `slug_state_matches_the_markdown_reader` ("Summary" three times gives `summary`, `summary-1`, `summary-2`; "" gives `section`); run; move the builder's `unique_slug` into `SlugState` and switch the builder; run `cargo nextest run -p rezzer-model -p rezzer-read-markdown -p rezzer --test corpus` and see every Markdown snapshot unchanged; commit `refactor(model): share unique heading slugs`.

### Task B5b: `read_body`: run order, mapping, losses, final pass

**Files:**
- Create: `crates/rezzer-html/src/{map.rs,finish.rs,page.rs}`; modify `src/lib.rs`
- Test: `crates/rezzer-html/tests/body.rs`

**Interfaces:**
- Consumes: A4 to A7b, B1 to B5a.
- Produces:

```rust
pub enum Chrome { Move, Off }
pub struct PartRef<'a> { pub id: String, pub media_type: String, pub charset: Option<String>, pub bytes: &'a [u8] }
pub enum PartMiss { NotFound, Cut { size: u64 } } // R12
pub trait PartResolver { fn resolve(&self, written: &str, resolved: &str) -> Result<PartRef<'_>, PartMiss>; }
pub struct BodyInput<'a> {
    pub bytes: &'a [u8],
    pub name: &'a str,                      // the .xhtml tie-break only
    pub transport_charset: Option<&'a str>,
    pub declared_mime: Option<&'a str>,
    pub base: Option<&'a str>,              // a part's Content-Location, else None
    pub resolver: Option<&'a dyn PartResolver>,
    pub anchor_prefix: &'a str,             // "" for a page; applies to id:, field:, fn:
    pub asset_prefix: &'a str,              // "" or [a-z0-9-]+ ending in "-" (R4)
    pub loss_prefix: &'a str,               // "" for a page; for example "body/html"
    pub chrome: Chrome,
    pub extract_assets: bool,
    pub caps: &'a htmlparts::Caps,
}
pub struct Body {
    pub blocks: Vec<Block>, pub assets: Vec<Asset>, pub blobs: Vec<Blob>, pub losses: Vec<Loss>,
    pub embedded: Vec<Embedded>, pub fields: Vec<FormField>, pub graphs: Vec<Graph>, pub page: Page,
    pub used_parts: Vec<String>,   // sorted, each once
    pub encoding: String,          // WHATWG name used
    pub cut: bool,                 // a cap cut shown content: the caller's read is Partial
}
pub fn read_body(input: &BodyInput<'_>, state: &mut BodyState, budget: &Budget) -> Body;
pub(crate) struct IdTargets { /* ids a kept link points at; filled in B5c */ }
pub(crate) fn finish(blocks: &mut Vec<Block>, targets: &IdTargets, state: &mut BodyState, anchor_prefix: &str); // the one final pass (R1)
```

Run order: `prolog` and `wants_xml(prolog, declared_mime, name)`; `sniff(bytes, transport_charset, xml, caps)`, `decode`, `provenance`; bytes over `budget.limits().max_markup_bytes` not parsed (Limit Warning, `cut`); `parse_page` with `tick = || budget.check_time().is_ok()`; the first `base href`, resolved against `input.base`, into `page.base` (R14); the `#fragment` targets of every `a href` for `keep`; style sheets from `style` elements (B8b adds parts and scopes); `hidden`; `forms` (C2a adds it; until then an empty `ControlMap`); `walk`; mapping; chrome (B6b inserts here); `finish`.

Mapping table (R41): `Heading` to `Block::Heading` (anchor set by `finish`); `Paragraph` to `Paragraph` with its role; `List` to `List`; `Quote` to `Quote` with `cite`; `Code` to `Code`; `Rule` to `Rule`; `Details` to `Callout { kind: Details, title: summary text, folded: Some(!open) }`; `Figure` to its blocks with the caption as a `Paragraph { role: "caption" }` after them (B7a puts it on the asset when the figure holds one picture); `Aside` to `Callout { kind: Note, title: "Sidebar" }`; `Table` to `Table` (caption inlines as plain text); `Region` per B6b; `Math` to `Block::Math { latex, source_kind: "mathml" }` for a display formula, `Inline::Math` otherwise.

`finish` assigns `h:<state.slugs.unique(text)>` to every heading in final output order (also chrome section titles, B6b); B5c adds link resolution to it.

Losses, every `location` starting with `"{loss_prefix}: "` when the prefix is not empty: tree and walk cap hits (Limit Warning, `cut`), list caps (Limit Info); unknown or `replacement` label (Damaged Info); declared legacy encoding on UTF-8 bytes (Uncertain Info); undecodable bytes (Damaged Info; Warning and `cut` when `replaced * 100 > chars`, reason in a comment: below 1% a reader still gets the text, and a ramp would change only the severity word, not what is output); XHTML read as HTML (Uncertain Info); internal subset dropped (Damaged Info); hidden content (Unsupported Info, naming the first author-hidden passage); unmatched hiding rules (Uncertain Info); positioned elements (Uncertain Info, spec 16); layout tables (Uncertain Info); nested data tables (NotImplemented Info). Elements charged with `budget.add_elements`, text with `charge_text`. `page.encoding_from`, `declared_encoding`, `parser`, `doctype`, `base` filled.

- [ ] **Step 1: Write the failing tests:** `losses_carry_the_location_prefix`, `markup_over_the_limit_is_not_parsed` (100 with 101 and 100 bytes), `legacy_label_on_utf8_gives_an_uncertain_loss`, `encoding_and_parser_losses` (one assertion each: unknown label, undecodable bytes with the 1% rule both ways, subset dropped, XML fallback), `skip_link_target_is_kept`, `base_href_resolves_against_the_input_base`, `outlook_reply_header_stays_a_paragraph_before_the_quote`, `blockquote_cite_reaches_the_model`, `details_maps_to_a_folded_callout`, `two_bodies_share_one_body_state` (both with h2 "Summary": `h:summary` and `h:summary-1`), `time_stop_returns_what_was_built` (`Clock::steps` budget: `cut`, Limit loss, blocks non-empty).
- [ ] **Step 2 to 4:** run, implement, run `cargo nextest run -p rezzer-html`.
- [ ] **Step 5: Commit.** `feat(html): map HTML bodies into the model through read_body`

### Task B5c: Anchors and in-page links

**Files:**
- Create: `crates/rezzer-html/src/links.rs`; modify `src/finish.rs`, `src/map.rs`
- Test: `crates/rezzer-html/tests/links.rs`

**Interfaces:**
- Consumes: `read_body`, `finish`, `IdTargets`, `BodyState` (B5a, B5b); `stored_href`, `same_document`, `resolve`, `without_userinfo` (A7a).
- Produces: `IdTargets` filled. Only targeted ids get an `Inline::AnchorMark { anchor: id:<anchor_prefix><id> }` (or the block anchor); `a name` counts as an id; control characters become `_`; ids over 200 bytes are cut and numbered; `fn:1`, `chrome:1`, `field:x`, `p3` as ids stay `id:fn:1` and so on. `finish` resolves in-page links by Q4 on the final order (`same_document` with `page.base`) and writes `internal: true` with `#<slug>`; other links keep the resolved target without userinfo, `internal: false`; `javascript:` links become text and count with scripts; `data:` links become text with `Embedded { kind: "data-link", name: "data link <n>", target: Some(stored_href) }`; `mailto:`, `tel:`, `sms:`, `geo:` stay links; broken fragments become text with one Info Damaged loss naming the count and the first five; `#:~:text=` gives no loss.
- [ ] **Steps:** tests `anchor_prefix_applies_to_ids_not_to_headings` (prefix `m2/`: `id:m2/x`, heading `h:intro`), `reserved_looking_ids_stay_apart`, `link_to_an_id_inside_a_section_points_at_the_heading_before_it`, `link_before_the_first_heading_and_hash_top_point_at_the_first_heading`, `broken_fragments_are_text_with_one_loss_naming_five`, `javascript_and_data_hrefs_are_stored_short` (a token in a `javascript:` and a `data:text/html` href is absent from JSON and Markdown), `a_split_document_resolves_links_into_two_bodies` (through `rezzer_render`'s splitter); run, implement, run; commit `feat(html): resolve in-page links to heading fragments`.

### Task B5d: Link facts and table notes

**Files:**
- Modify: `crates/rezzer-html/src/{page.rs,links.rs}`
- Test: `crates/rezzer-html/tests/link_facts.rs`

**Interfaces:**
- Produces: `page.link_list` (`stored_href`, target, text, rel, place anchor; `Caps.max_links = 100_000`, the rest in `more_links`, Info Limit) and `page.link_stats` (internal, external, broken with the first five, by scheme sorted by name, top 10 hosts sorted by count then host; `Caps.max_internal_links = 1_000_000` internal links checked, the rest counted unchecked with an Info Limit loss); `page.tables` from `HTable`.
- [ ] **Steps:** tests `link_list_cap_both_ways`, `internal_link_cap_both_ways`, `top_hosts_are_sorted_by_count_then_host`, `userinfo_is_never_stored` (link list, targets), `sort_key_notes_reach_the_page_facet`; run, implement, run; commit `feat(html): count links and note table facts`.

### Task B6a: Landmarks

**Files:**
- Create: `crates/formats/htmlparts/src/landmarks.rs`; modify `src/walk.rs` (`Region` blocks when `opts.regions`)
- Test: `crates/formats/htmlparts/tests/landmarks.rs`

**Interfaces:**
- Produces: `pub enum LandmarkKind { Main, Banner, Navigation, ContentInfo, Complementary, Search, Dialog }` with `words()` = `Main content`, `Banner`, `Navigation`, `Footer`, `Sidebar`, `Search`, `Dialog`; `pub fn landmark(tree: &Tree, id: NodeId) -> Option<(LandmarkKind, Option<String>)>` by spec 7.1 (header and footer scoped to body; aside outside main, article, section; a named section or form read in place; label from `aria-label`, else `aria-labelledby` text). A hidden `main` is no landmark.
- [ ] **Steps:** tests `header_inside_article_is_content`, `aside_inside_main_is_a_sidebar`, `role_attributes_count`, `labels_from_aria`; run, implement, run; commit `feat(htmlparts): classify landmarks`.

### Task B6b: The chrome move

**Files:**
- Create: `crates/rezzer-html/src/chrome.rs`; modify `src/lib.rs` (run order)
- Test: `crates/rezzer-html/tests/chrome.rs`

**Interfaces:**
- Consumes: `Region` blocks (B6a), `finish` (B5b, B5c).
- Produces: `Chrome::Move`: one visible main gives the main content first, then one `Section { kind: Other, title: "Outside the main content" }` holding one `Section { kind: Other, title: "<Words>: <label>" }` per top-level chrome region in page order, each opening with a `place` paragraph ("Before the main content" / "After the main content"); loose content outside main moves under "Other content outside the main region". No main or several visible mains: regions wrapped in place; several mains add one Info Uncertain loss. `Chrome::Off`: regions in place, no sections. Chrome sections are anchored `h:<slug of the title>` by `finish` (R2), so the splitter resolves links into them; `page.landmarks[].anchor` holds `chrome:outside`, `chrome:1`, `chrome:2` in page order. Moved chrome stands before any Footnotes section. The move runs before `finish`.
- [ ] **Steps:** tests `one_main_moves_chrome_after_it_in_page_order`, `no_main_wraps_regions_in_place`, `two_mains_move_nothing_with_a_loss`, `hidden_main_does_not_count_and_nothing_moves`, `chrome_off_keeps_regions_in_place_without_sections`, `nothing_is_dropped` (every text run once), `same_heading_text_in_nav_and_main_lands_on_main` (R1: a link `#contents` lands on the main heading after the move), `link_into_moved_chrome_points_at_its_section_title` (also through the splitter on a split document); run, implement, run; commit `feat(html): move page chrome after the main content`.

### Task B7a: Pictures from `data:` URLs and parts

**Files:**
- Create: `crates/formats/htmlparts/src/walk/media.rs`, `crates/rezzer-html/src/assets.rs`
- Test: `crates/formats/htmlparts/tests/pictures.rs`, `crates/rezzer-html/tests/assets.rs`

**Interfaces:**
- Produces: `pub struct HPicture { pub src: Option<String>, pub srcset: Vec<String>, pub sources: Vec<String>, pub alt: Option<String>, pub caption: Option<Vec<HInline>>, pub decorative: bool, pub width: Option<String>, pub height: Option<String>, pub svg: Option<SvgFacts> }` (`src`, else the `img` in a `picture`, else the first `srcset` candidate; `data-*` lazy attributes not read; alt from `alt`, `aria-label`, `title`; caption from `figcaption` else `aria-describedby` text). In `rezzer-html`: `data:` pictures decoded under `caps.max_data_url_bytes`; parts through `input.resolver`, the part id into `used_parts`; `Err(PartMiss::Cut { size })` gives a Limit Info loss at the picture; `Err(PartMiss::NotFound)` for a `cid:` gives `Embedded { kind: "part-missing" }` and `PictureNote.kind = "part-missing"`; the type checked against the bytes (PNG, JPEG, GIF, WebP, AVIF, JPEG XL, SVG, BMP, ICO); assets deduped by part id and by SHA-256 of the bytes (R44), blob bytes charged with `budget.add_unpacked`; ids `{asset_prefix}pic{n}` with `n` from `state.pictures`; `needs_vision` true unless decorative.
- [ ] **Steps:** tests `data_png_becomes_an_asset_that_needs_vision`, `data_url_over_the_cap_is_not_decoded`, `cid_picture_resolves_and_is_reported_used`, `content_location_picture_resolves`, `cut_part_gives_a_limit_loss_at_the_picture`, `missing_cid_is_part_missing`, `unused_inline_part_is_not_in_used_parts`, `same_part_many_times_is_one_asset` (100,000 references), `every_asset_id_is_safe` (matches `^[a-z0-9-]{1,64}$`, the rule of `rezzer-pipeline/src/files.rs::safe_asset_id`, with asset prefix `m2-`), `two_bodies_number_pictures_on` (`pic1`, `pic2`); run, implement, run; commit `feat(html): extract pictures from data: URLs and parts`.

### Task B7b: Spacers, remote and local pictures, placement

**Files:**
- Modify: `crates/rezzer-html/src/{assets.rs,map.rs,page.rs}`
- Test: `crates/rezzer-html/tests/pictures.rs`

**Interfaces:**
- Produces: a decoded PNG, GIF, WebP or BMP whose own header gives width or height of 2 or less is a spacer (reason in a comment: positive evidence from the picture's header; a share of the page's picture sizes would call a small icon a spacer on a page of thumbnails): `page.counts.spacers`, one Info Unsupported loss, not extracted; remote pictures stay `Inline::Image { target, alt, title }`, listed as `Embedded { kind: "remote-resource" }`, a remote picture with `width` and `height` of 1 counts in `tracking_pixels` and is not listed one by one, one Info NotImplemented loss; local addresses (relative, `file:`) listed as `Embedded { kind: "local-resource" }` (detail percent-decoded), one Info NotImplemented loss; placement (R16): a picture standing alone is a `Block::Media` at its place; a picture inside text puts an `Inline::AnchorMark { anchor: <asset id> }` at its place and its `Block::Media` right after the paragraph; `page.pictures` filled.
- [ ] **Steps:** tests `spacer_by_its_own_header_both_ways` (2x2 spacer, 3x3 asset), `remote_tracking_pixel_is_counted`, `saved_complete_page_pictures_stay_local_and_relative` (with a `saved from url` comment: targets stay `./Page_files/x.png`), `icon_inside_a_sentence_keeps_the_sentence_whole`, `picture_alone_is_media_in_place`; run, implement, run; commit `feat(html): list remote and local pictures and place pictures in text`.

### Task B7c: MathML, SVG and media

**Files:**
- Modify: `crates/formats/htmlparts/src/walk/media.rs`, `crates/rezzer-html/src/{assets.rs,map.rs}`
- Test: `crates/formats/htmlparts/tests/math.rs`, `crates/rezzer-html/tests/media.rs`

**Interfaces:**
- Produces: `HBlock::Math`, `HInline::Math`; `pub struct SvgFacts { pub title: Option<String>, pub desc: Option<String>, pub text: Option<String> }`; `pub enum Listed { Media { kind: &'static str, src: Option<String>, sources: Vec<String>, poster: Option<String> } }` (B8a adds variants). MathML: `annotation encoding="application/x-tex"` or a LaTeX-looking `alttext` gives the LaTeX; `{\displaystyle ...}` and `{\textstyle ...}` removed; display from `display="block"`; the fallback `img` whose `alt` equals the LaTeX in the same parent or as the next sibling of the hidden wrapper is not a picture (`fallback`); else the characters in a code span with one NotImplemented loss. Inline SVG: title and desc as alt and caption, its text as "Text in the picture: ...", serialised as an SVG asset (`PictureNote.kind = "svg"`) with `needs_vision`; the serializer drops `script` elements, `on*` attributes and `javascript:` hrefs, counted with the scripts (R7); `foreignObject` HTML read in place. Audio and video listed; `data:` or part media an asset with `needs_vision`; `poster` a picture; one NotImplemented loss.
- [ ] **Steps:** tests `mediawiki_formula_keeps_latex_and_drops_the_fallback_picture`, `mathml_without_tex_is_a_code_span_with_a_loss`, `inline_svg_is_an_asset_with_its_text`, `svg_script_is_absent_from_the_asset` (a token in an SVG `script` and `onload` is not in the asset bytes or the JSON), `video_is_listed_and_its_poster_is_a_picture`; run, implement, run; commit `feat(html): read formulas, inline SVG and media`.

### Task B7d: Barcode scan of pictures (cuttable)

**Files:**
- Create: `crates/rezzer-html/src/codes.rs`; modify `crates/rezzer-html/Cargo.toml` (png, zune-jpeg)
- Test: `crates/rezzer-html/tests/codes.rs`

**Interfaces:**
- Produces: PNG and JPEG assets decoded to Luma8 with `png` and `zune-jpeg` (Q3) and scanned with `barcodes::decode(&Picture, &limits)`, where `limits` is `barcodes::Limits::default()` (R38: its `max_pixels` is the bound the PDF reader uses; a picture over it is not decoded and gets the loss). `pub(crate) fn scan(bytes: &[u8], mime: &str, limits: &barcodes::Limits) -> Scanned` so a test passes a small limit. Codes into `Asset.codes`, `code_unread` as the crate reports; GIF, WebP, AVIF, JPEG XL, BMP, ICO and SVG get one Info Unsupported loss "pictures of a kind not scanned for codes".
- [ ] **Steps:** tests `qr_code_in_a_data_png_is_read`, `qr_code_in_a_data_jpeg_is_read`, `picture_over_max_pixels_is_not_decoded` (small `max_pixels`, both ways), `gif_gets_the_not_scanned_loss`; run, implement, run; commit `feat(html): read barcodes in PNG and JPEG pictures`.

### Task B8a: Scripts, data blocks, frames, templates, custom elements

**Files:**
- Create: `crates/formats/htmlparts/src/walk/listed.rs`; modify `crates/rezzer-html/src/map.rs`
- Test: `crates/formats/htmlparts/tests/listed.rs`, `crates/rezzer-html/tests/listed.rs`

**Interfaces:**
- Produces: `Listed` variants `Script { media_type: Option<String>, src: Option<String>, inline_bytes: u64 }`, `DataBlock { media_type: String, id: Option<String>, bytes: u64 }`, `Frame { kind: &'static str /* iframe, frame, object, embed, canvas, portal, fencedframe */, target: Option<String>, title: Option<String>, width: Option<String>, height: Option<String>, srcdoc_bytes: Option<u64> }`; `Walked.json_ld` holds the text of `application/ld+json` blocks for C3a (R33). Mapped to `Embedded` entries (`script`, `data-block`, `iframe`, ...) with `text: None` always and `name` the `src`, id or "<kind> <n>". `object` and `canvas` children are walked in place as fallback content (R13); a frameset page reads its `noframes`. Counts into `page.counts` (scripts, data blocks, handlers from `on*`, templates, frames, empty custom elements by name sorted, comments). Losses, one Info per kind per page: scripts with handlers and `javascript:` links (NotImplemented, "the page has 23 scripts; content they build when the page is shown is not here"), frames, `srcdoc`, empty custom elements. `noscript` content is content; `template` without `shadowrootmode` is not content.
- [ ] **Steps:** tests `inline_script_text_appears_nowhere` (a token in an inline script and in `__NEXT_DATA__`, the script standing first in the body, is absent from JSON, Markdown and losses), `data_block_is_listed_with_size`, `iframe_is_listed_never_loaded`, `object_fallback_text_is_read`, `srcdoc_is_listed_with_its_length`, `frameset_reads_noframes`, `template_is_counted_not_read`, `empty_custom_elements_are_counted_by_name_sorted`; run, implement, run; commit `feat(html): list scripts, frames and templates`.

### Task B8b: Shadow roots, slots and style sheets from parts

**Files:**
- Create: `crates/formats/htmlparts/src/walk/shadow.rs`; modify `crates/rezzer-html/src/lib.rs` (style sheet collection)
- Test: `crates/formats/htmlparts/tests/shadow.rs`, `crates/rezzer-html/tests/styles.rs`

**Interfaces:**
- Produces: a declarative shadow root is read in place of its host's children with slot assignment (`slot="name"` to `slot name="name"`, unnamed to the first unnamed slot, an empty slot shows its fallback); unassigned light children are author-hidden (B2b). `Walked.style_blocks` holds each `style` element's text with its shadow root scope; `read_body` builds `ScopedSheet`s from them (R32). `read_body` resolves `link rel=stylesheet` and `@import` through `input.resolver` (depth `caps.max_import_depth`, a visited set, never twice), adds those parts to `used_parts` and feeds them to the hidden check (R31); local and remote style sheets are listed, never read.
- [ ] **Steps:** tests `slots_assign_light_children`, `unslotted_children_count_as_hidden`, `shadow_style_hides_only_inside_its_root`, `stylesheet_part_hides_content_and_is_used`, `import_loop_between_parts_ends`, `import_depth_both_ways` (`max_import_depth` 1 with 2 and 1 levels); run, implement, run; commit `feat(html): read shadow roots and style sheets from parts`.

### Task B9a: The HTML reader behind `fmt-html`

**Files:**
- Create: `crates/readers/rezzer-read-html/src/{lib.rs,props.rs}`, `tests/reader.rs`
- Modify: `crates/rezzer/Cargo.toml` (`fmt-html = ["dep:rezzer-read-html"]`, in `default`; dev-dependency `rezzer-read-html`), `crates/rezzer/src/main.rs` (`registry()`), `crates/rezzer/tests/common/mod.rs` (`pipeline()` registers `HtmlReader`, R37)

**Interfaces:**
- Consumes: `read_body`, `BodyState` (B5a to B8b); `charset_param` (A5a).
- Produces: `pub struct HtmlReader;` with `id() = "html"`, `formats() = &[FormatId::Html]` (C5 adds `Mhtml`; until then MHTML gets `NO_READER_TEXT`, spec call 61). `read` builds `BodyInput` with `transport_charset = src.mime.as_deref().and_then(charset_param)`, `declared_mime = src.mime`, `chrome: Move`, empty prefixes, `Caps::default()`, a fresh `BodyState`; moves `Body` into the `Document` (`facets.page`, `source.encoding`, assets, blobs, losses, embedded, fields, graphs); `properties.title` from the `title` element, else the first `h1` of the main content with `title_from: "first heading"` (C1 completes the order); `properties.language` from `xml:lang` on the root when parsed as XML, else `lang` on `html`, else the first `Content-Language` tag; Partial when `cut`; Failed with one Damaged Error loss when the tree holds no element.
- [ ] **Steps:** tests `reads_a_small_page_end_to_end`, `transport_charset_beats_meta_through_the_pipeline` (`Pipeline::run_bytes` with `text/html;charset=shift_jis`), `read_twice_is_byte_equal` (JSON and Markdown, the `generated:` line removed), `chunk_size_does_not_change_the_model` (`Caps.chunk_bytes` 1 KiB against the default), `counted_work_is_linear_on_a_large_page` (the sum of `htmlparts::work_steps`, `rezzer_html::work_steps` and `rezzer_read_html::work_steps` for 1x and 4x the same page: ratio under 4.5), `mhtml_still_gets_the_unsupported_format_answer`; run, implement, register; run `cargo nextest run -p rezzer-read-html -p rezzer`; commit `feat(html): read HTML pages`.

### Task B9b: First corpus files, hostile pages, fuzz, size

**Files:**
- Create: `tests/corpus/html/{mdn-details-element.html,w3c-blog-post.html,rust-book-chapter.html}` with `.facts.json`; `fuzz/fuzz_targets/html_read.rs`
- Modify: `crates/rezzer/tests/common/mod.rs` (`PIPELINE_FOLDERS` gains `"html"`), `crates/rezzer/tests/corpus.rs` (`GOLDEN_HTML`, `golden()` gains an `html` branch like `pdf`), `crates/rezzer/tests/hostile.rs`, `tests/corpus/{MANIFEST.md,LICENSES.md}`

**Interfaces:** none new.

- [ ] **Step 1: Corpus.** Download each file into a fresh empty folder (never opened in a browser, never executed), add MANIFEST rows (source URL, licence, SHA-256, fetch date), write facts from the file's own content (title and its source, headings, landmarks moved, losses by reason) before looking at the output.
- [ ] **Step 2: Hostile test** `hostile_html_pages_end_within_their_caps` in `hostile.rs`, every spec 21 shape built in code (R45): 1M nested divs, 100k nested tables, 100k misnested `a`/`b`, a 1 MiB id, 1,000,001 in-page links, a 100 MiB `data:` picture, a 9 MiB `style` element, an XHTML and an HTML billion-laughs page, a `meta charset` after 1,024 bytes, a 10,000-byte label. Shapes whose code lands later are added by that task: a `select` with 100,001 options (C2a), 101 JSON-LD blocks and one nested 100,000 deep (C3a), an `itemref` cycle and an `itemref` to its own ancestor (C3b), 10,001 MHTML parts, nesting 5 deep, a never-ending boundary, 1M `<img src=cid:x>` of one part (C5). Each returns under `Clock::steps`, Partial exactly where a cap cut shown content.
- [ ] **Step 3: Run** `cargo nextest run -p rezzer`; `cargo insta review` for the three snapshots, reading every line.
- [ ] **Step 4: Size and fuzz.** Stripped release size after; record before (A1a), after and the difference in the commit body; report to the controller if it grows over 2 MB. Fuzz target `html_read` (bytes through `rezzer_detect::from_bytes("fuzz.html", ..)` into `HtmlReader` with small limits).
- [ ] **Step 5: Commit.** `test(html): add the first HTML corpus files and hostile pages`

---

# Part C: metadata, forms, entities, MHTML and output

### Task C1: Head metadata and properties

**Files:**
- Create: `crates/formats/htmlparts/src/head.rs`; modify `crates/rezzer-html/src/page.rs`, `crates/readers/rezzer-read-html/src/props.rs`
- Test: `crates/formats/htmlparts/tests/head.rs`, `crates/readers/rezzer-read-html/tests/props.rs`

**Interfaces:**
- Produces: `pub struct Head { pub title: Option<String>, pub base_target: Option<String>, pub lang: Option<String>, pub xml_lang: Option<String>, pub content_language: Vec<String>, pub meta: Vec<(String, String)>, pub open_graph: Vec<(String, String)>, pub twitter: Vec<(String, String)>, pub refresh: Option<(u32, Option<String>)>, pub links: Vec<HeadLinkRaw>, pub counted_links: u32, pub rdfa_marks: u32 }`; `pub struct HeadLinkRaw { pub rel: String, pub href: String, pub media_type: Option<String>, pub hreflang: Option<String>, pub title: Option<String> }`; `pub fn head(tree: &Tree, caps: &Caps) -> Head` (`base href` is read in B5b). Values trimmed, white space folded, cut at `Caps.max_value_chars = 2_000`; `Caps.max_meta = 200`. The `content` of `meta name` in `csrf-token`, `csrf-param`, `_csrf` (any case) and of `meta http-equiv=set-cookie` is stored as "value withheld" and counted in `page.counts.withheld` (R8). Head links resolved and stored without userinfo. `props.rs` fills properties by spec 6.1 and 6.6: title order (title element, `og:title`, first `h1` of the main content, MHTML `Subject` in C5, file name), `title_from` empty only for the title element; authors, created, modified (ISO 8601 and RFC 3339 only; addresses are never authors); description; keywords folded without duplicates; `page.dates` with every date and source. RDFa: one Info NotImplemented loss only when `vocab` or `prefix` appears.
- [ ] **Steps:** tests `title_order_and_title_from`, `site_suffix_is_kept`, `og_article_author_url_is_not_an_author`, `two_published_dates_are_both_kept`, `non_iso_date_stays_text_and_is_not_created`, `refresh_is_read`, `meta_cap_both_ways`, `value_chars_cap_both_ways`, `csrf_and_set_cookie_meta_values_are_withheld` (one test per name; tokens absent from JSON, Markdown and losses; no length given), `head_link_userinfo_is_removed`, `rdfa_loss_only_with_vocab_or_prefix`, `language_order`; run, implement, run; commit `feat(html): read page metadata into properties and the page facet`.

### Task C2a: Form controls in htmlparts

**Files:**
- Create: `crates/formats/htmlparts/src/forms.rs`; modify `src/walk/inline.rs` (`HInline::Control`), `crates/rezzer-html/src/lib.rs` (call `forms` before `walk`), `crates/rezzer/tests/hostile.rs`
- Test: `crates/formats/htmlparts/tests/forms.rs`

**Interfaces:**
- Produces: `pub fn forms(tree: &Tree, caps: &Caps) -> (Forms, ControlMap)`, run before the walk (R11); `pub struct Forms { pub forms: Vec<HForm>, pub controls: Vec<HControl>, pub cut: Vec<CapHit> }`; `pub struct HForm { pub name: Option<String>, pub action: Option<String>, pub method: Option<String>, pub enctype: Option<String> }`; `pub struct HControl { pub node: NodeId, pub form: Option<u32>, pub kind: String, pub input_type: Option<String>, pub name: Option<String>, pub label: Option<String>, pub label_from_placeholder: bool, pub value: Option<String>, pub options: Vec<String>, pub flags: Vec<String>, pub constraints: Vec<String>, pub autocomplete: Option<String>, pub group: Option<String>, pub value_secret: bool }` by the spec 10.1 table; `value_secret` is true for `password` and `hidden` inputs and for an `autocomplete` token in `current-password`, `new-password`, `one-time-code`, `cc-number`, `cc-csc`, `cc-exp`, `cc-exp-month`, `cc-exp-year`, and then `value` is `None` (the value is never copied). `Caps` gains `max_forms = 1_000`, `max_fields = 10_000`, `max_options = 10_000`. The walk emits `HInline::Control(ref)` from the `ControlMap`.
- [ ] **Steps:** tests one per row of the spec 10.1 table, `label_order`, `hidden_input_between_two_text_inputs_keeps_refs_right`, `fieldset_legends_give_the_group`, `forms_fields_and_options_caps_both_ways`, `secret_values_are_never_copied` (one test per secret kind and per autocomplete token); the `select` with 100,001 options joins the hostile test; run, implement, run; commit `feat(htmlparts): read form controls`.

### Task C2b: Form fields in the model and the Group column

**Files:**
- Create: `crates/rezzer-html/src/forms.rs`; modify `crates/rezzer-render/src/form.rs`
- Test: `crates/rezzer-html/tests/forms.rs`, `crates/rezzer-render/tests/render.rs`

**Interfaces:**
- Consumes: `forms`, `Forms`, `ControlMap` (C2a).
- Produces: one `FormField` per control (radio groups merged), anchors `field:<anchor_prefix>form<k>/<name>` or `field:<anchor_prefix><name>`, repeats `#2`; `Inline::AnchorMark` at the control's place; each form with fields as `Embedded { kind: "form", name, target: action resolved without userinfo, detail: "post, multipart/form-data, 6 fields" }`; a secret field's `format` says "value withheld" (no length), it is counted in `page.counts.withheld`, and one Info Unsupported loss counts them. Renderer: `### Form` gets a `Group` column after the name when any field has a group.
- [ ] **Steps:** tests `radio_group_is_one_field`, `select_in_a_sentence_keeps_the_sentence`, `field_anchors_are_unique_across_forms`, `field_cap_cut_is_a_warning_and_partial`, `secret_values_appear_nowhere` (password, hidden and each autocomplete secret token: the value absent from JSON, Markdown and losses; "value withheld" without a length), `group_column_only_when_a_field_has_a_group` (PDF form snapshots unchanged); run, implement, run; commit `feat(html): read form controls into form fields with groups`.

### Task C3a: JSON-LD entities

**Files:**
- Create: `crates/formats/htmlparts/src/jsonld.rs`, `crates/rezzer-html/src/entities.rs`; modify `crates/rezzer/tests/hostile.rs`
- Test: `crates/formats/htmlparts/tests/jsonld.rs`, `crates/rezzer-html/tests/entities.rs`

**Interfaces:**
- Consumes: `Walked.json_ld` (B8a).
- Produces: `pub struct HEntity { pub types: Vec<String>, pub id: Option<String>, pub name: Option<String>, pub source: &'static str, pub properties: Vec<(String, HValue)>, pub more_properties: u32 }`; `pub enum HValue { Text(String), Ref(u32) }`; `pub fn json_ld(blocks: &[String], caps: &Caps) -> (Vec<HEntity>, Vec<String> /* not parsed, each cut at caps.max_json_ld_raw_bytes */)`. `Caps` gains `max_json_ld_bytes = 4 << 20`, `max_json_ld_blocks = 100`, `max_json_depth = 64` (bracket count before serde_json), `max_json_ld_raw_bytes = 64 << 10` (R19), `max_entities = 10_000`, `max_properties = 200`. Mapping: `page.entities`, `page.json_ld_raw` with one Info Damaged loss, and `Graph { id: "entities", kind: "entity" }` with an edge per reference property.
- [ ] **Steps:** tests `compact_json_ld_types_names_and_relations`, `context_is_named_never_resolved`, `unparsed_block_is_kept_raw_with_one_loss`, `raw_cut_both_ways`, `json_depth_and_size_caps_both_ways`, `blocks_entities_and_properties_caps_both_ways`, `id_cycle_is_two_edges`; the two JSON-LD shapes join the hostile test; run, implement, run; commit `feat(html): read JSON-LD entities with their relations`.

### Task C3b: Microdata (cuttable)

**Files:**
- Create: `crates/formats/htmlparts/src/microdata.rs`; modify `crates/rezzer-html/src/entities.rs`, `crates/rezzer/tests/hostile.rs`
- Test: `crates/formats/htmlparts/tests/microdata.rs`

**Interfaces:**
- Produces: `pub fn microdata(tree: &Tree, caps: &Caps) -> (Vec<HEntity>, bool /* an itemref cycle was cut */)` by the WHATWG microdata model (spec 6.4); `Caps` gains `max_items = 10_000`, `max_itemref_steps = 1_000`; entities join the JSON-LD list with `source: "microdata"`, type name the last path segment of `itemtype`; values cut at 500 characters (reason: the entity holds a copy of body text that stays in the body); a cut cycle gives one Info Damaged loss.
- [ ] **Steps:** tests `microdata_nested_items`, `itemref_cycle_and_itemref_to_ancestor_end`, `items_and_steps_caps_both_ways`; the two `itemref` shapes join the hostile test; run, implement, run; commit `feat(html): read microdata items`.

### Task C3c: `### Entities`

**Files:**
- Create: `crates/rezzer-render/src/entities.rs`; modify `crates/rezzer-render/src/facets.rs` (`logic`)
- Test: `crates/rezzer-render/tests/render.rs`

**Interfaces:**
- Produces: `pub(crate) fn section(doc: &Document) -> Option<String>`: `### Entities` after the form in `## Logic`: a table (Type, Name, Source, Properties: up to 6 `key=value`, then "and N more") and the `entities` graph as Mermaid under the existing graph caps; `None` without entities.
- [ ] **Steps:** tests `entities_render_after_the_form` (snapshot of one small document), `no_entities_no_section` (existing snapshots unchanged); run, implement, run; commit `feat(render): show page entities in the logic section`.

### Task C4: Marked notes (cuttable)

**Files:**
- Modify: `crates/formats/htmlparts/src/walk/inline.rs`; create `crates/rezzer-html/src/notes.rs`
- Test: `crates/rezzer-html/tests/notes.rs`

**Interfaces:**
- Produces: `HInline::NoteRef` from `role="doc-noteref"` or `epub:type="noteref"`; notes from `doc-footnote`, `doc-endnote`, `li` in `doc-endnotes`. Mapped as the Markdown reader maps footnotes (`Inline::FootnoteRef { id }` and the trailing footnotes `Section` with `fn:<anchor_prefix><label>` anchors, R34; see `crates/readers/rezzer-read-markdown/src/builder.rs`), back links removed, the endnote list replaced by a count line. Labels: the note id when unique and valid, else `note-<n>`. Class names never count.
- [ ] **Steps:** tests `dpub_notes_become_footnotes`, `wikipedia_references_stay_links`, `two_bodies_with_note_1_do_not_collide`; run, implement, run; commit `feat(html): read notes marked with DPUB-ARIA as footnotes`.

### Task C5: MHTML

**Files:**
- Create: `crates/readers/rezzer-read-html/src/mhtml.rs`; modify `crates/rezzer-html/src/lib.rs` (`MimeResolver`), `crates/rezzer/tests/hostile.rs`
- Test: `crates/readers/rezzer-read-html/tests/mhtml.rs`

**Interfaces:**
- Consumes: `mimeparts` (A8a, A8b), `read_body`, `PartResolver`, `PartMiss` (B5b), style sheets through the resolver (B8b).
- Produces: `HtmlReader::formats() = &[FormatId::Html, FormatId::Mhtml]`; `pub struct MimeResolver<'a> { pub message: &'a mimeparts::Message }` implementing `PartResolver` through `Message::lookup` (`Err(PartMiss::Cut { size: part.decoded_len })` when the part is found but `bytes()` is `None`, `Err(PartMiss::NotFound)` when none is found). The reader for `Mhtml`: `mimeparts::parse` with default caps; root by `root_html`; root bytes into `read_body` with `transport_charset` from the part and `base` from its `Content-Location` else `Snapshot-Content-Location`; HTML parts a frame points at listed, not read; `page.mhtml` (parts; unused = parts minus `used_parts` minus the root); `page.source_url` from `Snapshot-Content-Location` else the root's `Content-Location` (`from: "mhtml"`, userinfo removed); `page.saved` with `tool` from `From` (`<Saved by Blink>` gives "Chromium"), `date` the `Date` header converted from RFC 5322 to RFC 3339 (else `None`), `date_written` as written (R29); `Subject` as the title fallback; mimeparts problems as Info Limit or Damaged losses; no HTML root or an undecodable root: Failed with one Damaged Error loss.
- [ ] **Steps:** tests with MHTML built in code: `chrome_form_mhtml_reads_root_pictures_and_frame_listing` (quoted-printable root, base64 PNG, a frame part), `word_form_mhtml_without_from`, `unused_parts_are_counted`, `save_date_is_rfc3339`, `no_html_root_fails_with_a_loss`, `subject_is_the_title_fallback`; B9a's `mhtml_still_gets_the_unsupported_format_answer` becomes `mhtml_is_read`; the MHTML shapes join the hostile test; run, implement, run; commit `feat(html): read MHTML pages with their parts`.

### Task C6: Frontmatter keys and the overview

**Files:**
- Modify: `crates/rezzer-render/src/frontmatter.rs` (`render`, `source_date`), `crates/rezzer-render/src/describe.rs`, `crates/rezzer-enrich/src/overview.rs` (`facts`)
- Test: `crates/rezzer-render/tests/render.rs`, `crates/rezzer-enrich/tests/enrich.rs`

**Interfaces:**
- Produces: after the `file_tags` line, when `facets.page` has them: `source_url: "<url>"`, `source_url_from: <token>`, `canonical_url: "<url>"`. `source_date`: after the document's own dates, `page.saved.date` (RFC 3339 with a real calendar date) as `inferred`, before the file system dates. Description: `Html` and `Mhtml` add "<n> headings" as the first count. Overview facts when `facets.page` is set, each only when not empty, in this order: `Main content`, `Moved after it`, `Encoding` ("windows-1252 (meta)"), `Parser`, `Source address`, `Canonical address`, `Saved`, `Redirect`, `Published` / `Modified` (every source when they disagree), `Entities`, `Links`, `Top hosts` (at most 10, by count then host), `Feeds`, `Pictures`, `Scripts`, `Data blocks` (the largest named when over 100 KB), `Frames`, `Templates`, `Custom elements`, `Source comments`, `Withheld values`.
- [ ] **Steps:** tests `html_keys_follow_the_source_keys_and_are_quoted`, `no_page_facet_no_new_keys` (existing snapshots unchanged), `save_date_is_inferred_after_own_dates`, `overview_html_facts_in_order`; run, implement, run; commit `feat(render): show page addresses in the frontmatter and page facts in the overview`.

### Task C7: MCP and CLI

**Files:**
- Modify: `crates/rezzer-pipeline/src/lib.rs` (`NO_FETCH_TEXT`), `crates/rezzer-mcp/src/tools.rs` (path branch near line 419; `rez` description), `crates/rezzer-cli/src/read.rs` (before `run_path`, line 41)
- Test: the MCP tools test file in `crates/rezzer-mcp/tests/`, `crates/rezzer/tests/cli.rs`

**Interfaces:**
- Produces: `pub const NO_FETCH_TEXT: &str = "Rezzer does not fetch web addresses. Save the page as HTML or MHTML and give the file, or pass its bytes as a data: URI";`. A `path` or CLI argument starting with `http://` or `https://` (any case) gives a failed result with that text and no request. The `rez` description gains: "HTML pages come with their forms, entities and page chrome after the main content; ask for sections: [\"content\"] for the article only." `formats` lists `html` and `mhtml` from the registry with no code change (P47).
- [ ] **Steps:** tests `web_address_path_is_refused_without_a_request` (MCP and CLI), `formats_lists_html_and_mhtml`; run, implement, run; commit `feat(cli): answer web addresses with how to give a page`.

### Task C8a: Corpus and goldens

**Files:**
- Create in `tests/corpus/html/` with facts: `wikipedia-pythagorean-theorem.html`, `wikipedia-nobel-physics.html`, `wikipedia-periodic-table.html` (facts only, not in `GOLDEN_HTML`), `ko-wikipedia-pythagoras.html`, `govuk-highway-code.html`, `whatwg-tables.html`, `w3c-wai-forms-validation.html`, `w3c-wai-forms-grouping.html`, `schemaorg-microdata-blogposting.html`, `aozora-botchan.html` (only if its own terms allow redistribution, else left out and said in the MANIFEST), a Standard Ebooks single-page edition
- Modify: `crates/rezzer/tests/corpus.rs` (`GOLDEN_HTML`), `tests/corpus/{MANIFEST.md,LICENSES.md}`

**Interfaces:** none new.

- [ ] **Step 1: Facts first** for each file from its own content (title and source, landmarks, tables with spans, fields with groups, withheld values, entities and edges, broken anchors, pictures by kind, language, encoding and evidence, losses by reason).
- [ ] **Step 2: Run** `cargo nextest run -p rezzer --test corpus`; a failing fact is fixed from its path trace; all facts re-run.
- [ ] **Step 3: Goldens** accepted with `cargo insta review` after reading each; the commit body says what each shows.
- [ ] **Step 4: Commit.** `test(html): add the HTML corpus with facts and goldens`

### Task C8b: Comparison, docs and release notes

**Files:**
- Create: `crates/readers/rezzer-read-html/tests/compare.rs`; modify `crates/readers/rezzer-read-html/Cargo.toml` (dev-dependency), `Cargo.toml` (pin removed if dropped), `docs/formats/{html.md,README.md,mail.md}`
- Create: release-notes lines for the 0.2.0 draft (the controller names the file)

**Interfaces:** none new.

- [ ] **Step 1: Comparison** (cuttable, Q7): only if `cargo tree -e dev` shows no second html5ever or markup5ever. `compare.rs` asserts that every paragraph text of html-to-markdown-rs's output for each golden page appears in Rezzer's Markdown, with known differences named in the test. When dropped, remove the `html-to-markdown-rs` pin from `Cargo.toml` (R21).
- [ ] **Step 2: Docs.** `docs/formats/html.md`: status, built on (htmlparts, html5ever, xml5ever, mail-parser, Rezzer's own reader), main content by landmarks only, MHTML read, known limitations (folder next to the page not read, secret values withheld, scripts not run, RDFa, `srcdoc`, Safari web archives). README table. `mail.md`: HTML bodies through the HTML reader. Plain sentences, no internal names.
- [ ] **Step 3: Release notes lines** (no Oxford comma): HTML and MHTML read; cache keys change once; existing collections convert each unit once (Q2).
- [ ] **Step 4: Commit.** `docs(html): describe the HTML reader`

---

# Part D: Markdown HTML blocks (last, cut first)

### Task D1: Balanced HTML blocks in Markdown

**Files:**
- Modify: `crates/formats/htmlparts/src/parse.rs` (`parse_fragment`), `crates/rezzer-html/src/lib.rs` (`FragmentInput`, `read_fragment`), `crates/readers/rezzer-read-markdown/{Cargo.toml,src/builder.rs}` (optional `rezzer-html` behind a `html` feature, which `fmt-html` turns on in `crates/rezzer/Cargo.toml`)
- Test: `crates/readers/rezzer-read-markdown/tests/markdown.rs`, Markdown corpus snapshots

**Interfaces:**
- Produces: `pub fn parse_fragment(text: &str, caps: &Caps, tick: &mut dyn FnMut() -> bool) -> Parsed` (html5ever fragment parse, `body` context, scripting off); `pub struct FragmentInput<'a> { pub html: &'a str, pub base: Option<&'a str>, pub caps: &'a htmlparts::Caps, pub extract_assets: bool }` (R35; chrome is always `Off`, prefixes empty); `pub fn read_fragment(input: &FragmentInput<'_>, state: &mut BodyState, budget: &Budget) -> Option<Body>`, `None` when the block is not balanced. The Markdown builder keeps one `BodyState` for the whole file (shared slugs and picture numbers, R3) and at `TagEnd::HtmlBlock` (line 518): a comment-only block is left out and counted in one Info loss for the file ("<n> HTML comment blocks are not shown", R17); a balanced block's blocks, assets and losses replace the `Code { lang: "html" }`; an unbalanced block stays a code block. Inline HTML: only `<br>` and one complete `<img ...>` tag are mapped. Without the `html` feature the builder is as today.
- [ ] **Steps:** tests `balanced_p_align_center_with_img_becomes_a_picture`, `details_written_in_one_block_is_a_folded_callout`, `unbalanced_details_stays_code`, `comment_blocks_are_left_out_and_counted`, `two_html_blocks_number_pictures_on`, `br_and_single_img_inline`, `without_the_feature_output_is_unchanged`; run, implement, run `cargo nextest run -p rezzer-read-markdown -p rezzer --test corpus`; review the Markdown golden diff line by line, every change explained in the commit body; release-notes line: Markdown files with HTML blocks read differently; commit `feat(markdown): read balanced HTML blocks through the HTML reader`.

---

## Left out of this plan, with reasons

- Spec 17 languages facet, marks, the `main` anchor, enrich's sample rule: cut by the revision note; only `properties.language` (B9a).
- Spec 19.2 overview parts from `h1` and `h2` with `h:<n>`: `h:<n>` would be misread by the splitter. The chrome section is a top-level `Section`, so the overview lists it as a part with no change.
- Spec 20 and call 47 `chrome:outside` and `chrome:<n>` as block anchors: chrome sections are anchored `h:<slug>` so the splitter resolves links into them (R2); the reserved names stay in `page.landmarks`.
- Spec 22.4 EPUB spec changes and EPUB hooks: EPUB is 0.3.0; the tree and walk stay neutral.
- `FormatId::Webarchive`: out of 0.2.0 (revision note).
- Spec 11.2 renderer fragment rule: the reader writes the fragment (revision note, Q4).
- Spec 4.2 MIME hints for HTML and MHTML: they would change nothing, because HTML content evidence is Certain or Likely and `adjust` only raises a Guess (R24).
- Spec 10.4 "value withheld (24 characters)": the length is not given (controller, R48).
- `iframe srcdoc` and MHTML frame parts as documents, RDFa entities, CSS beyond hiding and position counts, a guessed main content: spec follow-ups (29).
- The spec's "HTML page, ..." description wording: the shared template plus a headings count (Q8).
