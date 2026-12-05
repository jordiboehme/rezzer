# HTML spec re-check before the plan

Date: 2026-11-23. Read-only check of the HTML design
(`/Users/jordi/git/rezzer-html/docs/superpowers/specs/2026-10-28-rezzer-html-design.md`, untracked
in the `feat/html` worktree, 1,674 lines) against today's integration branch `fix/pdf-code-blocks`
(c380437e), the 0.2.0 roadmap, the folder input plan and the mail design of 2026-11-23. Crate
facts from the crates.io API and the local RUSTSEC database (synced 2026-11-23 10:36).

Sources read: the spec in full; `crates/rezzer-model` (`format.rs`, `block.rs`, `inline.rs`,
`facet.rs`, `document.rs`, `reader.rs`, `loss.rs`); `crates/rezzer-detect/src/{lib,text}.rs`;
`crates/rezzer-limits/src/lib.rs`; `crates/rezzer-pipeline/src/{lib,cache}.rs`;
`crates/rezzer-mcp/src/tools/file_uri.rs`; `crates/rezzer-render/src/{frontmatter.rs,split/links.rs}`;
`crates/readers/rezzer-read-markdown/src/builder{.rs,/graph.rs,/blocks.rs}`;
`crates/rezzer/{Cargo.toml,src/main.rs}`; `deny.toml`; `Cargo.toml`; the roadmap
`docs/superpowers/plans/2026-11-23-rezzer-0-2-0-roadmap.md`; the folder input plan (File Structure
and Interfaces); the mail design (all, section 5 in detail); the EPUB spec of 2026-10-28 sections
6.1, 6.2, 16; `feat/office-readers` (xmlguard, office spec 6.1 and 7.5); the engram
`projects/rezzer/rezzer-0-1-0-released-and-0-2-0-scope`.

## 0. The headline

The spec's whole base is gone. It was written to be built after PowerPoint and EPUB had merged
and to reuse what they built (base note, items 1 to 6; sections 8.2, 14, 17, 19.2, 20, 21, 22.2,
22.4). On 2026-11-23 Jordi moved the office readers, EPUB and the languages work to after 0.2.0
and put HTML into 0.2.0 because mail needs it. Facts:

- `feat/html`, `feat/epub` and `feat/pptx` hold no commit beyond the integration branch: they
  are old pointers at df64e4e (519 commits behind `origin/main`). No HTML, XHTML, EPUB or
  shared HTML code was ever written on them
- `feat/office-readers` (unmerged, 249 commits not in HEAD) holds `xmlguard`, `opcparts`,
  `dmlparts`, the `deck` facet and render changes. Nothing HTML-specific
- So none of `htmlparts`, `rezzer-html`, the `languages` facet, `langfacts`,
  `OutlineEntry.anchor`, the stricter anchors pass, the renderer's internal link fragment rule,
  the shared overview parts branch, the additive facet pattern (`deck`), the PPTX partial and
  media rules, the htmlparts fuzz targets or the "no net, no fs" clippy lint exist on the
  integration branch

Every "reused as it is" line becomes "built here". The HTML plan builds the shared HTML layer
first and is its only user in 0.2.0 besides mail. EPUB's two-pass design (EPUB call 47) and its
hooks table (EPUB 16.3) are a guide, not a contract: build the hooks HTML and mail need and keep
the tree and walk neutral so EPUB can add its hooks in 0.3.0.

Also worth saying in the plan: on 2026-11-15 Jordi said the 2026-10-28 specs are "mined, not
reviewed" and could be discarded; on 2026-11-23 he named this spec as the base for the 0.2.0
HTML reader. The spec is therefore the input, with the corrections below, not a reviewed
contract. It should be moved into `rezzer-code/docs/superpowers/specs/` (it is untracked in a
stale worktree today) and the worktree recreated from the integration branch.

## 1. What no longer matches today's code

| Spec place | Spec says | Code today | Should say |
|---|---|---|---|
| Base note, 3, 22.2 | htmlparts, rezzer-html, xml5ever pins come with EPUB | none exist; no html5ever, xml5ever or markup5ever in `Cargo.toml` | the HTML plan adds the three pins and builds `htmlparts` and `rezzer-html` itself (section 3 below) |
| 4.2 `mhtml()` | new check before `eml()`; Certain with `Snapshot-Content-Location`, else Likely; a mail stays a mail on `Received` or `Message-ID` and no `type="text/html"` | already built (3682b02a, 6343d00d): runs before `eml()`; a mail when any of 12 mail headers is present (To, Cc, Bcc, Reply-To, In-Reply-To, References, Message-ID, Received, Return-Path, Delivered-To, DKIM-Signature, Sender) unless `Snapshot-Content-Location` is present; root by `type` parameter or by the first part's Content-Type | describe the code as the rule; drop "a new check". No change needed for the HTML plan except tests |
| 4.2 `FormatId` | adds `Mhtml` and `Webarchive` | `Mhtml` exists (with its doc comment); `Webarchive` does not; `describe.rs` already names MHTML | only `Webarchive` is new, if kept (question 11) |
| 4.2 `html()` | prolog walk replaces the 1,024-character rule | still the old rule in `text.rs:301`; it runs after the JSON check and before `mhtml()` | unchanged in substance; the plan must keep every current detection test green |
| 4.2 MIME hints | `mime_format()` learns `text/html`, `application/xhtml+xml`, `multipart/related` | `mime_format()` knows only CSV, TSV, Markdown; `adjust()` only adjusts those three | add HTML and MHTML to both `mime_format()` and the `hinted` list in `adjust()` |
| 5, 20, 24 `Source.mime` | `Source` gets the declared type with parameters; MCP keeps `charset=` | `Source` has no `mime` field. `file_uri.rs` keeps only the first token (media type, lowercased) and drops `charset=`; `detect_with_hints` strips parameters; the cache key (`cache.rs:164`) has no MIME | the change touches `file_uri.rs` (keep the full first parameter list), `rezzer-detect` (`source.rs`, `from_bytes_with_hints`), the model `Source`, `Pipeline::run_bytes`, `cache.rs::key`. The folder plan's new `Pipeline::open_bytes(name, bytes)` has no MIME argument: coordinate (question 4) |
| 6.1, 26 `title_from` | from plan 6 | exists (`Properties.title_from`, rendered at `frontmatter.rs:328` only when the title is the reader's own) | matches; keep call 63 |
| 8.2 `details` | `Callout { kind: Details, folded }` | exists (`CalloutKind::Details`, `folded: Option<bool>`) | matches |
| 10 `FormField.group` | new optional field | `FormField` has no `group`; the `### Form` table is in `rezzer-render/src/form.rs` | still to add, as written |
| 11.2, 19.2, 20 anchors `h:<n>` | numbered heading anchors `h:<n>` for overview parts (call 59) | the Markdown reader already writes `h:<slug>` (`builder/blocks.rs:86`), and `rezzer-render/src/split/links.rs:20-40` reads any `h:<x>` as a heading slug when it rewrites links across parts | use `h:<slug>` exactly as the Markdown reader does (`rezzer_model::text::heading_slug`, unique per document). `h:<n>` would be misread by the splitter. Keep `id:<id>` for page ids |
| 11.2 internal links | "the renderer writes the nearest heading's fragment (EPUB call 18)" | no such rule: the renderer prints an internal link's target as written; only the splitter rewrites `#frag` targets | the HTML plan either builds the rule in `rezzer-render` (new work, also used by Markdown) or the reader writes `#<heading slug>` itself for links whose target is inside a heading, and plain text for others (question 5) |
| 17 languages | `languages` facet, `langfacts`, section, block and span marks, part frontmatter rule | none exist; `rezzer-enrich/src/language.rs` only fills `properties.language` from body text when empty | cut to: `properties.language` from `xml:lang` (XML parse), else `lang` on `html`, else the first `Content-Language` tag. No facet, no marks, no `main` language anchor. The enrich sample needs no change: it reads the first bytes of the body, and the chrome is moved after the main content |
| 19.2 overview parts | the shared parts branch from EPUB gains a third source | no parts branch for headings; `rezzer-enrich/src/overview.rs` builds parts from sections (sheets, pages) | new work in enrich if wanted; else the Overview lists the chrome section only (question 7) |
| 19.3 `### Entities` | new Logic part | none | new work, as written |
| 20 `Facets.page` | additive facet "like `book` and `deck`" | `Facets` has formulas, graphs, timeline, annotations, embedded, parameters, rules, fields, signatures, outline. `deck` exists only on `feat/office-readers` | `page: Option<Page>` is the first such facet on this branch. Put it after `outline` with `#[serde(default, skip_serializing_if)]`, so the later office merge (which adds `deck` at the same place) is a two-line conflict, not a reorder |
| 20 cache key | gains the declared MIME | key material is sha256, name, format, reader, limits (minus page size) and versions | add the MIME with parameters; changes every cache key once (acceptable, say it in the release notes) |
| 21 caps | a table of caps on top of the core limits | `Limits` is `serde(deny_unknown_fields)`, is part of the cache key, and the folder plan adds five fields to it now | say which caps are reader constants (most) and which are `Limits` fields (question 10) |
| 21 lint | EPUB's `clippy.toml` with `disallowed-types` for `std::net`, `std::fs` | no crate has a `clippy.toml` | new work: a per-crate `clippy.toml` in htmlparts, rezzer-html, the MIME crate and rezzer-read-html |
| 21 fuzz | "htmlparts' fuzz targets (EPUB) get ..." | `fuzz/fuzz_targets/` has 21 targets, none for HTML | new targets: htmlparts tree, encoding prescan, URL resolver, the MIME crate, the HTML reader |
| 22.2 feature | `fmt-html`, on by default | features are `fmt-text`, `fmt-markdown`, `fmt-csv`, `fmt-xlsx`, `fmt-ods`, `fmt-pdf`; readers are registered in `crates/rezzer/src/main.rs` | add `fmt-html` there and to `default` |
| 22.4 | changes needed in the EPUB spec | EPUB is 0.3.0 | drop the section; keep its content as notes for the 0.3.0 EPUB spec |
| 23 Markdown HTML blocks | through htmlparts, behind `fmt-html` | `builder.rs` keeps an HTML block as `Code { lang: "html" }` and inline HTML as text | still possible, but it changes 0.1.0 output and is no longer free (question 9) |
| 27 docs | `docs/formats/html.md` | says "planned for 0.2.0. Nothing is implemented yet" and names scraper and dom_smoothie; `docs/formats/mail.md` still says "after 0.2.0" | both pages change with the readers |
| 28 corpus | `tests/corpus/html/` | the office branch planned `tests/scorecard/<format>` truth frames (later `html`) | either is fine; if HTML is measured, follow the scorecard frame so the office merge finds one layout |

Small points that still hold: `Block::Quote { blocks, anchor }`, `Inline::AnchorMark`,
`Embedded { kind, name, detail, target, text }`, `SectionKind::Other`, `LossReason` (Unsupported,
Damaged, Limit, Encrypted, NotImplemented, Uncertain, Internal), `Severity`, `Asset` with
`needs_vision`, `codes`, `code_unread`, `Blob`, the `Reader` trait (`id`, `version`, `formats`,
`read(&Source, &ReadOptions, &Budget)`), `MODEL_VERSION` 1, the unsupported-format path
(`NO_READER_TEXT`, `pipeline/src/lib.rs:809`), `downloaded_from` in the frontmatter, and the
`barcodes` crate for the PNG and JPEG scan.

One more fact that changes a reason: `crates/formats/fileattrs/src/bplist.rs` is Rezzer's own
bounded binary plist reader (used for `kMDItemWhereFroms`, with a fuzz target). Section 4.6's
reason "needs a plist parser (a new crate or a clean-room one)" for Safari web archives is weaker
now; the follow-up can grow that reader.

## 2. Crate choices

Rust floor: 1.99.1 (rust-toolchain.toml, rust-version). The dependency plan's rule: a version
at least 7 days old.

| Crate | Spec | Newest today | Released | Rust floor | Licence | Maintenance, flags |
|---|---|---|---|---|---|---|
| html5ever | 0.40.1 | 0.40.1 | 2026-09-14 | 1.85 | MIT OR Apache-2.0 | Servo, active. No advisory. Deps: log, markup5ever, memchr (all in the tree except markup5ever) |
| xml5ever | 0.40.0 | 0.40.0 | 2026-09-11 | 1.85 | MIT OR Apache-2.0 | Servo, active. No advisory |
| markup5ever | 0.40.0 | 0.40.0 | 2026-09-11 | 1.85 | MIT OR Apache-2.0 | brings tendril 0.5.1 (2026-07-06), web_atoms 0.3.0, string_cache 0.11.0, phf 0.14.0, phf_shared 0.14, precomputed-hash 0.1.1 (2017), new_debug_unreachable 1.0.6 (2024). tendril 0.5 no longer pulls futf, mac or utf-8. No advisory on any of them |
| mail-parser | 1.0.0 | 1.0.2 | 2026-11-23 (today) | 1.98 | Apache-2.0 OR MIT | Stalwart, active, fuzzed. 1.0.1 (2026-11-02) fixed folded parameter values (`name`, `filename`, `boundary` lost); 1.0.2 fixes address parsing (#166, #167) and `html_to_text` (not used). Deps: encodify 1.0.3 (today, floor 1.89), hashify 0.3.2 (floor 1.88), memchr, simdutf8 0.1.5; encoding_rs optional. Flags below |
| encoding_rs, serde_json, base64, percent-encoding | pinned | 0.8.44, 1.0.154, 0.23.1, 2.3.2 pinned | | | | reused as the spec says; the dependency update may move them |
| dom_smoothie | 0.19.0, not used | 0.20.0 | 2026-11-21 | 1.85 | MIT | still not used (no density guessing) |
| scraper | 0.29.0, not used | 0.29.0 | 2026-10-21 | none stated | ISC | still not used |
| html-to-markdown-rs | 3.x, test comparison only | 3.23.1 | 2026-11-22 | 1.99 | MIT | 3.23.0 and 3.23.1 fail the 7-day rule; 3.22.2 (2026-11-15) fits. Releases weekly or faster: pin it as a dev-dependency only, never in the binary |
| url | 2.5.8, not used | 2.5.9 | 2026-11-20 | 1.63 | MIT OR Apache-2.0 | RUSTSEC-2026-0592 (stack overflow in `Url::origin` on nested `blob:` URLs, fixed in 2.5.9). One more reason for call 28 (own RFC 3986 resolver); not a reason to change it |
| plist | 1.10.3, not now | 1.10.4 | 2026-11-16 | 1.88 | MIT | not needed: `fileattrs` has its own bplist reader |
| cssparser, selectors | not used | 0.38.0, 0.43.0 | 2026-09-07, 2026-11-11 | 1.85, none | MPL-2.0 | still not used |
| mailparse (mail design option C) | | 0.19.0 | 2026-11-21 | 1.85 | 0BSD | not chosen |

Flags:

- **mail-parser pin.** 1.0.2 and encodify 1.0.3 were published today. By the 7-day rule pin
  `=1.0.1` now and move to `=1.0.2` from 2026-11-30, before the mail reader is built (its
  address fixes matter for mail headers; for MHTML 1.0.1 is enough). The `.crate` is 549 KB
  (the spec expected "well under 1 MB" in the binary, the mail design "about 0.2 MB"): the
  builder measures the stripped binary size before and after, it is not assumed. encodify is
  Stalwart's own charset tables beside encoding_rs, so Rezzer carries two charset decoders; turn
  on mail-parser's `encoding_rs` feature only if it removes encodify (it does not on 1.0.1:
  encodify is a normal dependency). Accept it with a note, or decode HTML parts with encoding_rs
  from the raw transfer-decoded bytes (section 4 below) so encodify only serves mail headers and
  text parts
- **phf duplicate.** markup5ever's tree brings phf and phf_shared 0.14. The lockfile has
  phf 0.13.1 only through hayro-interpret 0.8.0, which is held at 0.8.0 on purpose
  (`font_cache_key`, see `Cargo.toml` and the CI pins). hayro-interpret 0.9.0 no longer depends
  on phf. So the spec's "the phf question is closed by then" cannot hold: add dated `deny.toml`
  `skip` entries for `phf@0.13.1` and `phf_shared@0.13.1` with the reason "hayro-interpret
  0.8.0 held; goes with the hayro 0.9 move" (bans is `warn` today, so this keeps the list honest,
  it does not unblock a build)
- **No unmaintained or RUSTSEC-flagged crate** in the html5ever stack or in mail-parser's tree
  as of today's database. precomputed-hash (2017) and new_debug_unreachable (2024) are old but
  tiny and are Servo's own choice; not a reason for a clean-room parser
- **Size.** The 2026-10-19 spike measured scraper plus html5ever at +0.82 MB. The plan should
  record the release binary size before and after html5ever, xml5ever and mail-parser, as the
  dependency plan does for its bumps

## 3. Where shared code should live

What the three users need:

| Need | HTML reader (0.2.0) | Mail (0.2.0, HTML bodies) | EPUB (later) |
|---|---|---|---|
| html5ever parse into a bounded tree | yes | yes | yes (`text/html` items) |
| xml5ever parse, DOCTYPE subset drop | yes (XHTML) | no | yes (XHTML is the norm) |
| WHATWG encoding sniff with a transport charset | yes | yes (part `charset`) | no (XML rules) |
| semantic walk to neutral blocks, hidden check | yes | yes | yes |
| landmarks and chrome move | yes | no (switched off) | no |
| head metadata, JSON-LD, microdata, Open Graph | yes | no (the mail headers are the metadata) | no (OPF) |
| forms facet | yes | rare, same rule (secrets withheld) | listed only |
| resource resolver (`data:`, `cid:`, `Content-Location`, archive path) | `data:`, MHTML parts | `cid:`, `Content-Location`, `data:` | archive entries |
| RFC 3986 resolver | yes | yes (base from `Content-Location`) | yes (archive paths) |
| MIME multipart parsing | MHTML | every mail | no |
| bounded XML scanner (quick-xml) | no | yes: the `.emlx` XML plist trailer and Apple Mail `Info.plist` | yes (OPF, NCX, container) |

Recommended layout:

- `crates/formats/htmlparts` (format crate, no Rezzer model, no `std::fs` or `std::net`): the
  arena tree and the `TreeSink`, node, depth, attribute and text caps while building; the
  DOCTYPE prolog scan; the encoding prescan; the provenance comment scan; the RFC 3986 resolver;
  the CSS hidden check; the semantic walk into neutral blocks; landmark classification; head
  metadata, JSON-LD and microdata extraction; form extraction; SVG serialisation. Its tree and
  its neutral blocks are public API. This is the "htmlparts" the roadmap question names
- `crates/rezzer-html` (adapter library, no reader): maps htmlparts output into model blocks,
  facets, assets and losses through hooks (resolver, anchor prefix, chrome on or off, loss
  location, scope of `abbr` first use). Both `rezzer-read-html` and the mail reader call it.
  Placing it under `crates/` (next to `rezzer-layout`) and not under `crates/readers/` says it
  is not a reader
- One MIME format crate on mail-parser, used by MHTML and mail (for example
  `crates/formats/mimeparts`). It gives the part tree, decoded bytes with problems, `Content-ID`,
  `Content-Location`, `charset`, the header facts and its own caps and error type. The spec's
  `mhtmlparts` would wrap the same parser a second time for mail; one wrapper with MHTML helpers
  (root part by `start` or first HTML part, lookup by `cid:` and location) is enough. The
  `ContainerReader` walkers for mbox and Maildir stay in the mail plan
- `crates/readers/rezzer-read-html`: formats `Html` and `Mhtml`, the reader id `html`
- **xmlguard is not needed by the HTML reader.** XHTML goes through xml5ever, and htmlparts owns
  its own prolog scan. It is needed by mail (emlx trailer, `Info.plist`). Recommendation: the
  mail plan (not the HTML plan) takes `crates/formats/xmlguard` from `feat/office-readers` at a
  named commit, file for file, without the sheetparts move, so the later office merge sees
  identical files. htmlparts must not depend on xmlguard

## 4. What mail needs from the HTML reader that the spec does not cover

The spec plans a reader for one file. Mail needs a library entry point. The HTML plan should
deliver it and test it, so the mail plan only calls it:

1. **An entry that returns a body, not a document.** Input: the part's transfer-decoded bytes,
   an optional transport charset (from the part's `Content-Type`; it is WHATWG step 2 and beats
   a `meta charset`), an optional base (the part's `Content-Location`), a resolver, the caller's
   `Budget` (one budget for the whole mail, never a new one), an anchor prefix and a loss
   location prefix (for example `body/html`). Output: blocks, assets with blobs, losses,
   embedded entries, form fields, and the page facts apart, so mail can ignore `<title>` (the
   subject is the title) and the head metadata. The HTML reader itself is a thin wrapper that
   builds a `Document` from it
2. **A resolver hook shared with MHTML.** `cid:` references (RFC 2392: strip the scheme,
   percent-decode, compare with the `Content-ID` without angle brackets, case-sensitive local
   part) and `Content-Location` matches resolve to part bytes; the entry turns them into assets
   (pictures marked `needs_vision`, barcode scan as for PNG and JPEG). The entry returns the set
   of part ids it used, so mail lists the inline parts the HTML did not show as attachments,
   once, and never twice
3. **Chrome off.** The landmark move (section 7) is for pages. A mail body has no `main`;
   newsletters may use `header` and `footer`. The entry needs a switch that keeps regions in
   place and writes no `chrome:` sections
4. **Quotes.** `blockquote` already maps to `Block::Quote`, which covers `type="cite"` (Apple
   Mail, Thunderbird) and Gmail's `blockquote class="gmail_quote"`. Class names are not read
   (spec call 17 spirit); the element is the evidence. The reply header rule ("On ... wrote:",
   "Am ... schrieb ...:", the Outlook "From: ... Sent: ..." block) is text and belongs in the mail
   reader, run on the model blocks after rezzer-html, the same code for text and HTML bodies. The
   HTML entry must keep the reply header line as its own paragraph (Gmail writes it in a `div`
   before the `blockquote`; Outlook writes a `div` with a top border and the header lines, then
   the old mail as plain blocks). `Block::Quote` has only `blocks` and `anchor`: the mail design's
   "a quote block names the mail it quotes" needs a field (for example `cite: Option<String>` or
   a `role`), additive under `MODEL_VERSION` 1. Decide which plan adds it (question 8)
5. **Layout tables.** HTML mail, above all newsletters and Outlook mail, is built from tables.
   Spec 9.2 keeps a table with no marks and only text cells as a data table. In mail this gives
   many one-column and one-row grids of prose. A table with one row or one column and no data
   mark holds no relation between cells, so unwrapping it loses nothing (question 6)
6. **Remote pictures and privacy.** Remote picture addresses in mail carry per-recipient
   tracking tokens in the query. The spec keeps queries as written (6.2) and counts 1 by 1
   pictures. For mail: count tracking pixels, and decide whether remote picture queries are
   kept (question 12)
7. **Size limits.** The spec's 128 MiB HTML byte cap is per page. In mail the cap applies per
   part, inside the mail's unit budget and the scale design's per-unit limits; the decoded size
   comes from mail-parser's `decoded_len()` before decoding. MHTML part caps (10,000 parts, 4
   levels, 64 MiB per part) and mail-parser's own limits (`max_parts` 10,000, `max_depth` 64)
   should be one setting in the MIME crate
8. **Anchors in a mail with several HTML parts** (an alternative body plus an attached
   `.html`, or the MCP inline case where attachments become sections): page ids `id:<id>` would
   collide. The anchor prefix of point 1 fixes it
9. **What mail should not get:** the `page` facet frontmatter keys (`source_url`,
   `canonical_url`), the description template "HTML page, ..." and the Overview HTML branch;
   the mail document has its own

## 5. Builder questions

Ranked by how much a wrong guess would cost. Each has a recommendation.

1. **Scope of the shared layer now.** Build htmlparts and rezzer-html complete for HTML and
   mail, or EPUB-ready too? Recommendation: build the tree, sink, walk and hooks neutral (no
   HTML-page-only logic in the walk), but only the hooks HTML and mail use. No two-pass mode, no
   `epub:type` vocabulary beyond the DPUB-ARIA roles a web page uses, no xml5ever recovery mode
   for EPUB. EPUB adds its hooks in 0.3.0
2. **The mail entry point** (section 4, points 1, 2, 3, 8). Recommendation: specify its
   signature in the plan's Interfaces, with tests for a transport charset, a `cid:` picture, a
   `Content-Location` picture, an unused inline part reported back, chrome off, and an anchor
   prefix. The HTML reader is built on that entry, so it is tested by both
3. **One MIME crate or `mhtmlparts`.** Recommendation: one crate on mail-parser `=1.0.1`,
   named for MIME, not for MHTML, with the MHTML helpers in it; the mail plan extends it
4. **`Source.mime` and the cache key.** The folder plan adds `Pipeline::open_bytes(name,
   bytes)` and `open_file` without a MIME. Recommendation: the HTML plan adds `Source.mime:
   Option<String>` (full declared type with parameters), keeps `charset=` in `file_uri.rs`,
   adds it to the cache key, and the folder plan's `open_bytes` takes `mime: Option<&str>`
   (one argument, agreed between the two plans before either builds Task 2 / the HTML Source
   task). Whichever plan lands second adapts
5. **Heading anchors and internal links.** Recommendation: `h:<slug>` with the Markdown
   reader's `heading_slug` and uniqueness rule, never `h:<n>`. An in-page link to a heading id
   becomes `#<slug>`; to any other id it becomes a link to the slug of the nearest heading
   before the target (the reader knows both after its walk), so no renderer change is needed;
   a link to nothing stays text with the broken-anchor loss
6. **Layout tables in mail and pages.** Recommendation: keep spec 9.2 and add one positive rule:
   a table with no data mark and only one row or only one column is unwrapped (nothing in it
   relates cells to each other). Count it in the same Uncertain loss
7. **Languages and overview parts.** Recommendation: cut section 17 to `properties.language`
   (order of call 60), no `languages` facet, no `main` language anchor. Keep `chrome:outside` and
   `chrome:<n>`. Overview parts: list the chrome section and the `h1` and `h2` headings of the
   main content only if the enrich change is small; else leave parts out and say so
8. **`Quote` gets a field for mail.** Recommendation: the HTML plan adds `cite: Option<String>`
   to `Block::Quote` (from the `cite` attribute; additive, skipped when `None`), and the renderer
   writes nothing new for it yet; the mail plan fills it with `[[mail/<key>]]` and decides how it
   renders. One owner avoids two edits of `block.rs`
9. **Markdown HTML blocks (spec 23).** It changes 0.1.0 output for every README with HTML,
   and it was planned on an EPUB-built htmlparts. Recommendation: keep it in 0.2.0 but as the
   last task of the HTML plan, its own commit with the golden diff reviewed; cut it first if the
   plan runs long. It is not needed by mail
10. **Caps: constants or `Limits`.** Recommendation: reader constants with a reason and a
    two-way test each (AGENTS.md), except the HTML byte cap per page or part, which becomes one
    `Limits` field (`max_markup_bytes`, default 128 MiB) because mail and HTML share it and a
    user may want to lower it. Coordinate the field list with the folder plan's new `Limits`
    fields (same struct, same `deny_unknown_fields`, same cache key)
11. **`Webarchive`.** Recommendation: drop it from 0.2.0. MHTML is already detected; a
    `.webarchive` stays an unknown binary today. Adding a variant only to say "not read" is cheap
    but is not needed for mail. If kept, detect it in `magic.rs` as the spec says
12. **Remote picture queries in mail.** Recommendation: the HTML entry keeps addresses as
    written (spec rule); the mail plan decides about tracking tokens. Note it as an open privacy
    question for Jordi in the mail plan, not in the HTML plan
13. **Pins and duplicates.** Recommendation: html5ever `=0.40.1`, xml5ever `=0.40.0`,
    markup5ever through them, mail-parser `=1.0.1` (to `=1.0.2` from 2026-11-30),
    html-to-markdown-rs `=3.22.2` as a dev-dependency only, dated `deny.toml` skips for phf and
    phf_shared 0.13.1. The first task of the plan records the binary size before and after
14. **Where the spec lives.** Recommendation: copy it into
    `rezzer-code/docs/superpowers/specs/` with a revision note listing the changes above, and
    retire the stale `feat/html` worktree (519 commits behind) in favour of a new one from the
    integration branch after the dependency update merges

## 6. Follow-ups that are fine to leave

- The paragraph pattern pass of the office spec 7.5 ("built once for PPTX, DOCX, HTML and
  EPUB") lives on `feat/office-readers`; HTML does not need it in 0.2.0
- Reading the `_files` folder of a saved page: the folder input walk will now see that folder
  as ordinary units (pictures become not-read lines or units). Nothing to change in 0.2.0; the
  spec's "input only" rule per reader still holds
