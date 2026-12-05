# Rezzer HTML design

> **Revision 2026-11-23 (0.2.0 cut, controller rulings; Jordi may override).** Re-check: docs/research/2026-11-23-html-spec-recheck.md. Where this note and the text below disagree, this note wins.
> - The base this spec expected from PPTX and EPUB does not exist: the HTML plan builds the shared layer itself. `crates/formats/htmlparts` (model-free: capped tree and sink, prolog and encoding scans, RFC 3986 resolver, hidden check, neutral walk, landmarks, metadata, JSON-LD, microdata, forms) and `crates/rezzer-html` (model adapter with hooks: resolver, anchor prefix, chrome on or off, loss location, abbr scope). Only the hooks HTML and mail use; no EPUB two-pass mode.
> - One MIME crate on mail-parser `=1.0.1` serves MHTML and mail (no `mhtmlparts`). `crates/readers/rezzer-read-html` reads `Html` and `Mhtml`. `htmlparts` does not depend on `xmlguard`.
> - A mail body entry point is part of the HTML plan's Interfaces: part bytes, charset, base, the caller's budget, anchor and loss-location prefixes in; blocks, assets and page facts apart out. A shared `cid:` / `Content-Location` resolver reports the parts it used. Chrome moving can be switched off. `Quote` gets `cite: Option<String>` (additive). Tables with one row or one column and no data marks are unwrapped as layout.
> - `Source` gets `mime`; `file_uri.rs` keeps the `charset=` parameter; the cache key includes it; the folder plan's `open_bytes` takes `mime: Option<&str>`.
> - Anchors are `h:<slug>` as in the Markdown reader; a link to an id that is not a heading points at the slug of the nearest heading before it. No renderer change.
> - Languages: only `properties.language` (no languages facet). Safari `Webarchive` is out of 0.2.0. The Markdown HTML-blocks change (section 23) is the last task and is cut first if the plan runs long.
> - Caps are reader constants, except one `Limits` field for the HTML bytes per page or part, coordinated with the folder plan's new `Limits` fields.
> - Pins: html5ever `=0.40.1`, xml5ever and markup5ever `=0.40.0`, mail-parser `=1.0.1` (1.0.2 from 2026-11-30), html-to-markdown-rs dev-only `=3.22.2`; dated deny.toml skips for the phf 0.13/0.14 duplicate (hayro hold); binary size measured in the first task.


Date: 2026-10-28. Status: draft, written without Jordi (he allowed it on 2026-10-27: specs for
0.2.0 are written, reviewed and built without waiting for him; he checks them afterwards).
Every choice made here without him is marked "Rezzer's call" and numbered in section 30.
Branch `feat/html` in the worktree `~/git/rezzer-html`, from main df64e4e. Timing: only specs
are written before the 0.1.0 tag; nothing is built before it.
Revision 1 (2026-10-28) applies the controller's answers and the rulings on the builder check
(`.superpowers/html-spec-answers.md`) as calls 56 to 64, revises calls 4, 5, 7, 11, 27, 35,
42, 43, 44, 47, 48, 51 and 54, and lists the changes the EPUB spec needs (section 22.4).

Base (Rezzer's call 1): the HTML work is built on main after the EPUB work (branch
`feat/epub`, spec `2026-10-28-rezzer-epub-design.md`) has merged. The 0.2.0 order is
PowerPoint, then EPUB, then HTML (Jordi, 2026-10-27). So these exist when HTML starts and
are reused as they are, not redesigned:

- `htmlparts` (EPUB section 16.2): Rezzer's own tree built through the markup5ever `TreeSink`
  from html5ever 0.40.1 (HTML) or xml5ever 0.40.0 (XHTML), with node, depth, attribute and
  text caps while it builds; the DOCTYPE prolog pre-scan; the `epub:type` and DPUB-ARIA
  vocabulary; the small CSS scanner and hidden check; the semantic walk into neutral blocks;
  SVG subtree serialisation. Its tree is public API (EPUB call 55)
- `rezzer-html` (EPUB 16.2 and 16.3): the one mapper from the neutral blocks into the model,
  driven by hooks (base and resolver, anchor naming, the ids that get anchors, note
  resolution, asset callback, hidden check, section words, loss location)
- The `languages` facet and `langfacts` (EPUB calls 33 and 48, languages spec 8.5)
- `OutlineEntry.anchor`, the stricter anchors pass (EPUB call 53), the internal link fragment
  rule of the renderer (EPUB call 18), the shared overview parts branch (EPUB call 52)
- From PPTX: the additive facet pattern (`deck`), the partial rule (PPTX call 33), the media
  rule (audio and video marked `needs_vision`), the barcode scan of PNG and JPEG pictures
- From plan 6: `Properties.title_from`

This spec says what plain web pages need on top. Where it changes a shared piece, it says so
and names the effect on EPUB (sections 8.1 and 22).

Inputs: AGENTS.md; the EPUB design (2026-10-28) read in full with its answers and rulings
(`~/git/rezzer-epub/.superpowers/epub-spec-answers.md`); the PPTX design and its rulings
(`~/git/rezzer-pptx/.superpowers/pptx-spec-rulings-r1.md`); the languages design with its
section 8.5 and answers (`~/git/rezzer-lang/.superpowers/lang-spec-answers.md`);
docs/formats/html.md, markdown.md and mail.md; docs/spike-2026-10-19/web-text.md and
MANIFEST-web-text.md; the code of rezzer-detect (`lib.rs`, `text.rs`), rezzer-read-markdown
(`builder.rs`), rezzer-mcp (`tools.rs`, `tools/file_uri.rs`), rezzer-model (`block.rs`,
`inline.rs`, `facet.rs`, `document.rs`, `reader.rs`), rezzer-render (`frontmatter.rs`,
`form.rs`) and rezzer-derez (`plan/source.rs`) at df64e4e; the engrams
`projects/rezzer/rezzer-0-2-0-scope-more-languages`, `projects/rezzer/rezzer-powerpoint-design-rulings`,
`projects/rezzer/choose-values-on-positive-evidence-never-by-absence` and
`projects/rezzer/rezzer-spike-web-and-text-formats-findings`. The html5ever 0.40.1 source was
read on 2026-10-28 for its options (section 8.1). Crate versions were checked on the
crates.io API on 2026-10-28; Wikipedia revision ids on the Wikipedia API the same day.

Sources of facts (specifications, not code): the WHATWG HTML standard (parsing, encoding
sniffing and the prescan, `hidden`, the rendering section's default hidden elements, forms
and constraint attributes, microdata, `template`, declarative shadow roots, `noscript`, the
`base` element, `meta` names and `http-equiv`); the WHATWG Encoding standard (labels); HTML-AAM
1.0 (landmark roles of `header`, `footer`, `aside`, `section`, `form`); WAI-ARIA 1.2 (landmark
and dialog roles, `aria-hidden`); DPUB-ARIA 1.1; JSON-LD 1.1 (only the compact form's
keywords); schema.org (type and property names); the Open Graph protocol; RFC 3986 (URI
reference resolution, section 5.2); RFC 2045, 2046 and 2557 (MIME and MHTML); RFC 2397
(`data:` URLs); MathML Core; Microsoft's "Mark of the Web" documentation (the
`saved from url` comment). No other reader's source is used as reference.

## 1. Intent

Agents get web pages all the time: a page saved from a browser, a page a tool fetched and
stored, a single-file archive, an HTML report from a build tool, a help page shipped with a
product. What such a page means is more than its text:

- Which part is the content and which is the site around it (navigation, banner, footer)
- Its structure: headings, lists, tables with their header cells and spans, figures with
  captions, code with its language, formulas
- What the page says about itself: title, description, author, dates, language, canonical
  address, Open Graph and schema.org data, the address it was saved from
- What it asks of the reader: forms with their fields, labels, rules and values
- Where it points: in-page anchors, links to other pages, feeds, other language versions
- What Rezzer could not read: pictures that need vision, content a script would build,
  frames, remote resources

This work gives an agent all of that from an HTML file (and from a single-file MHTML
archive), as OKF Markdown and as model JSON, with an honest list of what is missing and why.
It never fetches anything and never runs anything.

## 2. Goals, non-goals, anti-goals

Goals:

- Read `.html` and `.htm` files, XHTML files, pages saved by a browser, and MHTML single-file
  archives (section 4)
- Decode any encoding the page declares or a browser would sniff; output UTF-8 (section 5)
- Page metadata as facts: title, description, author, dates, language, canonical address,
  base address, Open Graph and Twitter cards, `meta refresh`, feeds and alternates, JSON-LD
  and microdata entities with their relations (section 6)
- Main content apart from page chrome, by HTML elements and ARIA landmarks only (section 7)
- Structure: headings, paragraphs, lists, definition lists, tables with spans and captions,
  layout tables unwrapped, figures, quotes, code with its language, MathML, `details`
  (sections 8 and 9)
- Forms: every field with type, label, value, options, rules and group (section 10)
- Links: in-page anchors resolved, relative addresses resolved against the page's base,
  broken anchors counted, external hosts counted (section 11)
- Pictures with alt text, captions and place in the text; `data:` pictures extracted; local
  and remote pictures listed with their address; SVG and MathML inline (section 12)
- Scripts, styles, frames, objects, templates, custom elements and source comments listed or
  counted, never run or loaded (section 13)
- Footnotes on web pages when the page marks them (section 15)
- Language marks for the languages stream (section 17)
- Limits against hostile pages (section 21)

Non-goals (this work):

- Fetching anything: no page, picture, style sheet, script, frame, `@context`, feed or
  redirect target. Rezzer has no network code (section 21)
- Running scripts, building what a script would build, or rendering CSS layout
- Reading the `_files` folder of a page saved as "complete" (section 4.4)
- Safari web archives, WARC files and other multi-page archives (section 4.6)
- Guessing the main content by text density or class names (section 7)
- RDFa beyond the Open Graph `meta property` tags (section 6.5)
- HTML writing, validation or repair

Anti-goals (a failure even if it works):

- A network request, a file read beside or outside the input, a script run, a form submitted
- Content dropped silently: every region moved, left out or not read is named in the output
- A cookie banner, a menu or a footer guessed from words or class names
- A formula lost because the page hides its MathML and shows a picture of it (section 12.4)
- A field value that is a password shown in the output (section 10.4)
- A wrong value chosen because nothing contradicted it (the positive evidence rule of the
  engram "Choose Values on Positive Evidence, Never by Absence")
- A Markdown README with inline HTML read as an HTML page (section 4.2)

## 3. Constraints

- AGENTS.md holds: MPL-2.0; only permissive or MPL crates; no external processes; never run
  code from a file; clean-room parsers (facts from public specifications, never another
  implementation's code); dependencies at their latest maintained version, pinned exactly;
  readers fill the model and never write Markdown; losses are said in the output; pictures
  Rezzer cannot interpret are extracted and listed as needing vision; comments and notes stay
  attached to their passage; output UTF-8; no em or en dashes; plain conventional commits
  without AI attribution
- The model keeps `MODEL_VERSION` 1 (section 20)
- New third-party crate: mail-parser 1.0.0 for MHTML (section 22). html5ever, xml5ever and
  markup5ever come with the EPUB work. Nothing else
- No network code and no file system access in htmlparts, rezzer-html, mhtmlparts or
  rezzer-read-html. The reader gets the bytes of one file, as every reader does

## 4. Input kinds and detection

### 4.1 What is read

| Input | How it is recognised | In 0.2.0 | Read as |
|---|---|---|---|
| HTML (`.html`, `.htm`, any name) | content: doctype or root element (4.2) | yes | `FormatId::Html`, html5ever |
| XHTML (`.xhtml`, `.xht`, or HTML written as XML) | XHTML root plus XML evidence (4.3) | yes | `FormatId::Html`, xml5ever with fallback |
| XHTML served as HTML (XHTML doctype, no XML evidence) | as HTML | yes | html5ever, as a browser reads a `text/html` page |
| Page saved by a browser as "HTML only" | HTML; the `saved from url` comment is a provenance fact (6.2) | yes | as HTML |
| Page saved as "complete" (HTML plus a `<name>_files` folder) | the HTML file | the HTML file only | local pictures and style sheets listed, not read (4.4) |
| Single-file page with `data:` resources (for example SingleFile) | HTML | yes | as HTML; `data:` pictures decoded (12.2) |
| MHTML (`.mhtml`, `.mht`; Chrome, Edge, Internet Explorer and Word "single file web page") | MIME headers with `multipart/related` (4.5) | yes | `FormatId::Mhtml`, root HTML part read, pictures and style sheets from the parts |
| Safari web archive (`.webarchive`) | binary plist with `WebMainResource` | detected, not read | `FormatId::Webarchive`, no reader; the pipeline's unsupported-format answer (4.2, 4.6) |
| WARC, MAFF, HAR | | no | not detected specially (4.6) |
| An HTML fragment (starts with `<div>`, `<p>`, `<table>`) | not HTML unless 4.2 says so | as today | text or Markdown, as today |

### 4.2 Detection changes

Today `text.rs` calls a text HTML when, after trimming, it starts with `<!doctype html` or
`<html` (Certain), or starts with `<` and holds `<html` or `<!doctype html` in its first 1,024
characters (Likely). This misreads three cases: an XSLT or other XML file whose first
kilobyte holds an `<html>` output template, an SVG with `<foreignObject><html ...>`, and a
page whose doctype comes after a long license comment. Rezzer's call 2 replaces the rule with
a prolog walk on the decoded sniff text:

1. Skip, in any order and up to 64 KiB: white space, a BOM, an XML declaration, processing
   instructions, comments (closed by `-->`; an unclosed comment ends the walk with no
   result), and one DOCTYPE
2. The DOCTYPE, when present and its name is `html` (any case): HTML, Certain, evidence
   "html doctype" (or "xhtml doctype" when its public id names XHTML)
3. Else the first element decides. Its local name `html` (any case, with or without a
   prefix whose namespace is XHTML): HTML, Certain, evidence "html root element". `head` or
   `body` as the first element: HTML, Likely, evidence "html document without html element"
   (these elements exist only in HTML documents)
4. Any other first element (`svg`, `math`, `rss`, `feed`, `xsl:stylesheet`, `div`, `p`):
   not HTML by this rule. The other checks continue as today (a Markdown README that starts
   with `<p align="center">` stays Markdown; an SVG file stays text until an SVG reader
   exists)

Markdown with inline HTML: Markdown frontmatter and the reference definition check already
run before HTML and stay first. A `.md` file that starts with `<!DOCTYPE html>` or `<html>`
is HTML: the content wins over the extension, as AGENTS.md says.

MHTML before mail (Rezzer's call 3): Chrome writes `From: <Saved by Blink>`, `Subject`,
`Date` and `MIME-Version` at the top of an MHTML file, so the existing `eml()` check takes it
as a mail. A new `mhtml()` check runs before `eml()`. It reads the same header block and
needs a `Content-Type` of `multipart/related`, plus one of: a `type="text/html"` parameter,
a `Snapshot-Content-Location` header, or a `From` value `<Saved by Blink>`. Result
`FormatId::Mhtml`, Certain with `Snapshot-Content-Location`, else Likely, evidence
"mime multipart/related with an html root". Internet Explorer and Word files without `From`
fail `eml()` today and fall to text; the new check reads them too. A `multipart/related`
mail with an HTML body and a `Received` or `Message-ID` header and no `type="text/html"` stays
a mail: those headers are positive evidence of a sent message.

Safari web archive (Rezzer's call 4): in `magic.rs`, `bplist00` at the start and the ASCII
key `WebMainResource` in the first 64 KiB gives `FormatId::Webarchive`, Likely, evidence
"binary plist with WebMainResource". Rezzer's call 61 (revises call 4): no reader claims a
format only to fail it. Webarchive is a detected format with no reader, and the pipeline's
existing unsupported-format path answers. The builder checks that this answer names the
format and says it is detected but not read ("Safari web archive (webarchive): detected,
not read in this version"), and that `rezzer formats` lists it the same way (section 24).

MIME hints: `mime_format()` learns `text/html` and `application/xhtml+xml` (HTML) and
`multipart/related` and `application/x-mimearchive` (MHTML). As for CSV and Markdown, a hint
only raises the confidence of a matching content result and never replaces content
evidence: a file sent as `text/html` that holds a PDF stays a PDF.

New format ids (Rezzer's call 5, revised by call 61): `FormatId::Mhtml` and
`FormatId::Webarchive` (spelled so that the name is `webarchive`). Adding enum variants is
additive: JSON written before still reads (section 20). `format_name` gives
`mhtml` and `webarchive`. MHTML gets its own id, not `Html` with container evidence, because
the reader reads it differently (parts, transfer encodings, `cid:` references) and
`rezzer formats` should say that MHTML is read.

### 4.3 Which parser

Rezzer's call 6, following what a browser does with a local file and the EPUB reason
(XHTML's self-closing `<a id="x"/>` breaks an HTML parse):

- xml5ever when the root is `html` in the XHTML namespace and there is XML evidence: an XML
  declaration at the start, or a declared MIME type `application/xhtml+xml`, or (tie-break
  only, as the core design allows) the extension `.xhtml` or `.xht`
- html5ever in every other case, also for a page with an XHTML 1.0 doctype and
  `xmlns="http://www.w3.org/1999/xhtml"`. Such pages are almost always served as `text/html`
  and written with HTML habits (unclosed `<br>`, `&nbsp;`); a browser reads them as HTML
- Fallback: when xml5ever reports a parse error, the page is parsed again with html5ever and
  that result is used. One Info `Uncertain` loss says "the page is not well-formed XML (3
  errors); read as HTML". A browser would show an XML error page; the HTML parse is the
  closest to what the author meant. EPUB keeps its own rule (read with XML recovery), because
  a book's XHTML is XML by its package's media type

The DOCTYPE rule of EPUB call 21 holds for both parsers: an identifier-only DOCTYPE is a
marker, never fetched; an internal subset is dropped before parsing, its entities are not
expanded, with one Info `Damaged` loss. HTML has no entity declarations: html5ever resolves
named references only from its fixed table. A quirks-mode doctype (or none) is recorded in
the `page` facet; it changes nothing Rezzer reads.

### 4.4 Pages saved as "complete"

A browser's "Webpage, complete" writes `Page.html` and a folder `Page_files` with pictures,
style sheets and scripts, and rewrites their addresses to `./Page_files/x.png`.

Rezzer's call 7: in 0.2.0 Rezzer reads the HTML file only. Reasons:

- Reading only the input is how every Rezzer reader works. The cache key is the input's
  SHA-256, so output built from other files would go stale without anyone seeing it
- An input given as a `data:` URI (MCP `file`), an upload in server mode or a container member
  has no folder
- A folder read is file system access outside the input, which the EPUB lint bans in the
  HTML crates (section 21). It would need its own rules: one sibling folder only, no
  symbolic links, no `..`, no absolute or `file:` paths, the folder's bytes in the cache key

What the output says instead: each local picture becomes `Inline::Image { target }` with the
address as written, and is listed as `Embedded { kind: "local-resource" }` with the address
as written (percent-decoded in `detail`). The model holds no absolute path: the cache key
does not hold the file's path, so the same bytes at another place must give the same model.
The calling agent resolves the address against the page's folder and can open the picture
itself. Rezzer does not check that the file exists. One Info
`NotImplemented` loss per page: "12 pictures and 3 style sheets in the folder next to the page
are not read; their paths are listed". The controller confirmed this for 0.2.0 (Rezzer's
call 7, answer 1): every reader stays "the input only". A rule change for all readers is
Jordi's call later (section 31).

### 4.5 MHTML

An MHTML file is a MIME message (RFC 2557): a `multipart/related` body whose parts are the
page and its resources, each with `Content-Type`, `Content-Transfer-Encoding`
(`quoted-printable`, `base64`, `7bit`, `8bit`, `binary`), `Content-Location` (the original
address) and often `Content-ID`. Chrome writes the top-level page first, frames as further
HTML parts with `cid:` addresses, and leaves out `script` and `noscript` when it saves.

Reading (Rezzer's call 8):

- The root part: the `start` parameter's `Content-ID` when given, else the first part whose
  type is `text/html` (or the `type` parameter's type). No HTML root: the read fails with
  one `Damaged` loss
- The root is read as an HTML page (section 8). Its base address is its `Content-Location`,
  else `Snapshot-Content-Location`, unless the page has a `base` element (section 11)
- References from the page (`img src`, `link rel=stylesheet`, `srcset`, CSS `url()` is not
  read) resolve to parts by exact `Content-Location` match after resolution, or by
  `cid:<Content-ID>`. A matched picture part is an asset (section 12); a matched style sheet
  part feeds the hidden check (section 14); a matched HTML part that a frame points at is
  listed, not read (section 12.6)
- Charset: the part's `Content-Type` `charset` parameter is the transport encoding (section
  5)
- Parts no reference uses are counted in the `page` facet ("4 parts not used by the page")
- Nested `multipart/*` parts are followed up to 4 levels; deeper ones get an Info `Limit`
  loss
- Header facts: `Snapshot-Content-Location` (source URL, 6.2), `Subject` (a title
  fallback), `Date` (the save date), `From` (the saving tool, `<Saved by Blink>` gives
  "Chromium")
- The MIME layer is mail-parser 1.0.0 behind a small format crate `mhtmlparts` (section 22).
  It is the crate the later mail reader is planned on (docs/formats/mail.md), so Rezzer
  carries one MIME parser

### 4.6 Not in 0.2.0, with reasons

- Safari `.webarchive` (Rezzer's call 4): a binary property list. Reading it needs a plist
  parser (a new crate or a clean-room one), and only Safari writes it. Detected so the
  agent gets a clear answer from the pipeline's unsupported-format path (call 61). A
  follow-up
- WARC (ISO 28500): a crawler archive of many pages and responses. It is an archive format,
  which Rezzer plans with the other archives (docs/formats/README.md, "Archives"). Not
  detected specially; it stays text
- MAFF (a dead Firefox zip format) and HAR (a JSON request log): not detected specially
- A web address as input: Rezzer does not fetch. Section 24 says what the MCP tool and the
  CLI answer

## 5. Encoding

Rezzer's call 9: the WHATWG encoding sniffing algorithm, as facts from the standard,
implemented in htmlparts with encoding_rs for labels and decoding:

1. A BOM (UTF-8, UTF-16LE, UTF-16BE) wins. Evidence `bom`
2. Else the transport encoding: the `charset` parameter of a declared MIME type (an MCP
   `data:` URI `data:text/html;charset=shift_jis;...`, an MHTML part's `Content-Type`).
   Evidence `transport`. This needs the declared type with its parameters on `Source`
   (section 20)
3. Else the prescan of the first 1,024 bytes: `<meta charset>` and `<meta http-equiv=
   "Content-Type" content="...; charset=...">`, by the standard's byte rules (comments
   skipped, attributes read without a full parse). Evidence `meta`
4. Else, for a page read with xml5ever, the XML declaration's `encoding`. Evidence
   `xml-declaration`
5. Else strict UTF-8 over the whole file. Evidence `utf-8`
6. Else textenc's detector (chardetng). Evidence `detected`, not confident

Label rules from the Encoding standard: labels map with encoding_rs's `for_label`; a
declared UTF-16 or UTF-16BE without a BOM means UTF-8 (the bytes would not have parsed the
meta otherwise); `x-user-defined` means windows-1252; `replacement` and unknown labels are
ignored and the next step runs, with one Info `Damaged` loss naming the label.

A wrong declaration (Rezzer's call 10): pages are often re-saved in UTF-8 and keep an old
`charset=iso-8859-1`. When the chosen encoding came from step 2 or 3, is a single-byte legacy
encoding, and the whole file is valid UTF-8 with at least one multi-byte sequence, Rezzer
reads UTF-8 and gives one Info `Uncertain` loss: "the page declares windows-1252, but its
bytes are valid UTF-8; read as UTF-8". Valid multi-byte UTF-8 is strong positive evidence;
legacy text almost never forms it by chance. In every other case the declaration wins, and
bytes that do not decode become U+FFFD, counted in one Info `Damaged` loss.

`SourceInfo.encoding` holds the WHATWG name used; the `page` facet holds the evidence, the
declared label as written and any conflict. Output is always UTF-8.

## 6. Page metadata

Everything here is a fact the file states. Nothing is fetched, nothing is guessed. Values
are kept as written (trimmed, white space folded, cut to 2,000 characters each); addresses
are resolved against the base (section 11.1) and kept in both forms in the `page` facet.

### 6.1 Head facts

| What | From | Goes to |
|---|---|---|
| Title | `title` element (the first; text folded) | `properties.title`, `title_from` left empty (call 63) |
| Description | `meta name=description` | `properties.description` |
| Authors | `meta name=author` (each one) | `properties.authors` (6.6) |
| Keywords | `meta name=keywords` (split at commas) | `properties.keywords` |
| Language | `xml:lang` on the root when parsed as XML, else `lang` on `html`; else `meta http-equiv=Content-Language` (call 60) | `properties.language`, `languages` facet (17) |
| Dates | 6.6 | `properties.created`, `properties.modified` |
| Canonical address | `link rel=canonical` | `page.canonical`, frontmatter `canonical_url` (26) |
| Base address | `base href` (the first with `href`), `base target` | `page.base` (11.1) |
| Open Graph | `meta property="og:*"` and `article:*`, `book:*`, `profile:*`, `music:*`, `video:*` | `page.open_graph` (name, value in file order) |
| Twitter card | `meta name="twitter:*"` | `page.twitter` |
| Dublin Core, Highwire (`citation_*`), PRISM | `meta name="DC.*"`, `"dcterms.*"`, `"citation_*"`, `"prism.*"` | `page.meta` and 6.6 |
| Other meta | `generator`, `robots`, `referrer`, `theme-color`, `application-name`, `color-scheme`, `viewport`, any other name or `http-equiv` | `page.meta` (name, value), at most 200 entries |
| Refresh | `meta http-equiv=refresh content="5; url=..."` | `page.refresh` (seconds, target); Overview "The page redirects to ... after 5 seconds" |
| Head links | `link rel` `alternate` (with `hreflang`, `type`; feeds `application/rss+xml`, `application/atom+xml`, `application/feed+json`), `license`, `author`, `prev`, `next`, `search`, `manifest`, `me`, `amphtml` | `page.links` (rel, href, type, hreflang, title); never fetched |
| Icons, preload, preconnect, dns-prefetch, modulepreload | `link rel=icon` and friends | counted, not listed (no meaning for an agent) |
| Style sheets | `link rel=stylesheet` | section 14 |
| Content-Security-Policy, `X-UA-Compatible` | `meta http-equiv` | `page.meta`, no effect |

Rezzer's call 11: the title is the `title` element; else `og:title`; else the first `h1` in
the main content; else the MHTML `Subject`; else the file name. Rezzer's call 63 (revises
call 11): `title_from` keeps plan 6's meaning (where a title was found when the document
states none): it is left empty when the title is the `title` element, and says `og:title`,
`first heading` or `mhtml subject` otherwise. A site suffix
("... - Wikipedia") is kept: removing it would be a guess. `og:site_name` is in the Overview.

### 6.2 Source address and provenance

Pages carry several claims about their address. Rezzer's call 12 keeps them apart:

- Saved-from address, in this order: the MHTML `Snapshot-Content-Location`, else the root
  part's `Content-Location`; the `<!-- saved from url=(NNNN)https://... -->` comment
  (Microsoft's Mark of the Web form, written by Chromium and Firefox browsers on save; it must
  stand in the first 2,048 bytes); the SingleFile banner comment (`Page saved with
  SingleFile`, with `url:` and `saved date:` lines). Only `http` and `https` values count
  (`about:internet` and `file:` do not). Userinfo (`user:password@`) is removed, as
  `downloaded_from` does. The query is kept as written: telling tracking parameters from
  meaningful ones would be a guess. This is frontmatter `source_url` with
  `source_url_from` (`mhtml`, `saved-from comment`, `singlefile comment`)
- The page's own claim of its address: `link rel=canonical`, else `og:url`. Frontmatter
  `canonical_url`. A page may name another address as canonical (a print version naming the
  article, a mirror naming the original)
- `downloaded_from`: unchanged, the file system's record (macOS `kMDItemWhereFroms`,
  `user.xdg.origin.url`). It can name the address of the HTML file itself or of a zip it came
  from
- The save tool and date (`page.saved`): from the MHTML `From` and `Date`, the SingleFile
  banner, or nothing. `meta name=generator` is a separate fact (the tool that made the page,
  not the one that saved it)

The comments are found by one bounded byte scan of the first 4 KiB, before parsing, as the
encoding prescan works. The two windows differ on purpose: a `saved from url` comment counts
only when it starts within the first 2,048 bytes (Microsoft's rule; one later in the file is
ignored), the SingleFile banner anywhere in the first 4 KiB (it follows the doctype and the
`html` start tag, so it can start later). No tree change is needed: htmlparts drops comments (EPUB 16.2).

### 6.3 JSON-LD

`script type="application/ld+json"` elements (in head or body) are data, not scripts.
Rezzer's call 13:

- Each block is parsed with serde_json (already in the workspace) under the caps of section
  21. A block that does not parse is kept as raw text in `page.json_ld_raw` (cut at 64 KiB)
  with one Info `Damaged` loss per page
- Only the compact form is read, by its keywords: `@context` (named, never fetched or
  resolved), `@type` (one or a list), `@id`, `@graph`, nested objects, arrays, `@value`,
  `@language`. No JSON-LD expansion: it needs the context documents, which would be a fetch.
  Keys are kept as written; schema.org terms read the same with or without the
  `https://schema.org/` prefix
- Every object with an `@type` is an entity: its types, `@id`, a name (`name`, else
  `headline`, else `alternateName`), and its other properties as (key, value) pairs, where a
  value is text, a number, a boolean, an address, or a reference to another entity (a nested
  typed object, or an object with only `@id` that names an entity of the page)
- Relations: a property whose value is an entity is an edge from the holder to it, kind the
  property name (`author`, `publisher`, `about`, `itemListElement`, `mainEntity`). The
  entities and edges form `Graph { id: "entities", kind: "entity" }` (section 19.3)
- A context other than schema.org is named in the Overview ("JSON-LD context
  https://example.org/ctx not resolved; keys as written")

### 6.4 Microdata

Rezzer's call 14: the WHATWG microdata model, Rezzer's own walker over the htmlparts tree:

- An item is an element with `itemscope`; `itemtype` (one or more absolute addresses),
  `itemid`, `itemref` (ids of further property holders). Top-level items are those not the
  value of another item's property
- Properties: `itemprop` names (several per element); the value by the standard's rules:
  `content` on `meta`; `src` on `audio`, `embed`, `iframe`, `img`, `source`, `track`,
  `video`; `href` on `a`, `area`, `link`; `data` on `object`; `value` on `data` and `meter`;
  `datetime` on `time` (else its text); a nested `itemscope` gives an item; else the text
- `itemref` is followed with a visited set: an element is never read twice for one item,
  so a cycle ends (one Info `Damaged` loss per page when one was cut)
- Microdata items join JSON-LD entities in the same facet list with `source: microdata`, and
  in the same graph. The type name shown is the last path segment of the `itemtype`
  (`https://schema.org/BlogPosting` gives `BlogPosting`), the full address kept
- Item property text that is also visible body text stays in the body; the entity holds a
  copy (cut at 500 characters)

### 6.5 RDFa

Rezzer's call 15: RDFa is not read in 0.2.0, except the Open Graph `meta property` tags of
6.1 (Open Graph is written in RDFa syntax, but readers treat it as fixed names). A page with
`vocab` or `prefix` attributes (the marks of an RDFa author) gets one Info `NotImplemented`
loss: "RDFa attributes on 40 elements are not read". `typeof`, `property` and `about`
without `vocab` or `prefix` give no loss: Wikipedia's Parsoid markup uses them for its own
bookkeeping (`typeof="mw:Extension/math"`), and a loss on every Wikipedia page would be
noise. A follow-up.

### 6.6 From facts to properties

Rezzer's call 16, each in this order, the first that gives a value wins, all values kept in
the `page` facet with their source:

- `authors`: `meta name=author`; else `citation_author` (each); else the `author` names of
  the main entity (the JSON-LD or microdata entity whose type is an article, blog posting,
  news article, web page, report or other `CreativeWork` type, the first such); else
  `DC.creator`. A value that is an absolute address (Open Graph `article:author` often is)
  is not a name and is not used for `authors`
- `created`: `article:published_time`; else the main entity's `datePublished`; else
  `citation_publication_date` or `citation_date`; else `DC.date` or `dcterms.created`; else
  `meta name=date`
- `modified`: `article:modified_time`; else the main entity's `dateModified`; else
  `dcterms.modified`; else `meta http-equiv=last-modified`
- Dates are kept as written and parsed as the core does (ISO 8601 and RFC 3339 only).
  A date in another form stays text in the facet and is not used for `created` or
  `modified`. When two sources give different dates for one key, the Overview names both
  ("published 2026-10-01 (Open Graph); 2026-09-30 (JSON-LD)"); this is a fact, not a loss
- `description`: `meta name=description`; else `og:description`; else the main entity's
  `description`; else the template (section 26)
- `keywords`: `meta name=keywords`; then `article:tag` values, without duplicates

## 7. Main content and page chrome

Rezzer's call 17: the main content is told from the site around it only by HTML elements and
ARIA roles. No text density, no link density, no class or id names ("cookie", "nav",
"sidebar"), no Readability-style scoring. The spike's suggestion to use dom_smoothie is
dropped for this reason (section 22). An honest "this page does not say" is better than a
guess the agent cannot check.

### 7.1 Regions

Landmark kinds, from HTML-AAM and WAI-ARIA:

| Kind | Elements and roles |
|---|---|
| main | `main` (not hidden), `role="main"` |
| banner | `header` whose nearest sectioning ancestor is `body` (not inside `article`, `aside`, `main`, `nav`, `section`), `role="banner"` |
| navigation | `nav`, `role="navigation"` |
| contentinfo | `footer` with the same scoping rule as `header`, `role="contentinfo"` |
| complementary | `aside` or `role="complementary"` that is not inside `main`, `article` or `section` |
| search | `search`, `role="search"` |
| dialog | `dialog` with `open`, `role="dialog"`, `role="alertdialog"` |
| region, form | `section` or `form` with an accessible name, `role="region"`, `role="form"`: not chrome, read in place |

A `header` or `footer` inside an `article` or `section` is that article's header or footer:
content, read in place. An `aside` inside `main` is content (a sidebar of the article,
section 8). The label of a region is its `aria-label`, else the text of its
`aria-labelledby` targets, else none.

### 7.2 What moves

- One visible `main` (or `role="main"`): its content is the body, in document order. The
  chrome regions outside it (banner, navigation, contentinfo, complementary, search, dialog,
  each at the top level of the chrome, not nested in another chrome region) are moved, each as
  `Section { kind: Other, title: "Navigation: Main menu" }` (the kind in words, then the
  label), into one trailing `Section { kind: Other, title: "Outside the main content" }`
  before the Footnotes section. Each moved section starts with a paragraph with role
  `place`: "Before the main content" or "After the main content". Content outside `main`
  that is in no landmark (a loose `div` before `main`) is moved the same way under the title
  "Other content outside the main region"
- No `main`, or more than one visible `main`: nothing moves. Chrome regions stay in place,
  each wrapped as a `Section { kind: Other, title: "Navigation: Main menu" }`, so the agent
  still sees where the site's navigation is. More than one visible `main` gives one Info
  `Uncertain` loss ("the page has 2 main regions; none is taken as the main content")
- The chrome sections carry the anchors `chrome:outside` (the trailing section) and
  `chrome:1`, `chrome:2` and so on in page order (call 47, section 20)
- Nothing is dropped. The Overview says what moved: "Main content: the main element (18,400
  characters). Moved after it: 1 banner, 3 navigation regions, 1 footer (2,100 characters)"
- The chrome is its own section, so the splitter puts it in its own part (section 19.4), and
  an agent can skip it

Why moved and not left in place: an agent reads from the top, and on Wikipedia the menus and
the language list come before the first sentence of the article. Moving keeps every word and
says so; leaving it would put several thousand tokens of menus first (engram "Rezzer Output
Must Fit an Agent").

Cookie and consent banners: they have no positive mark of their own. When they are a
`dialog`, `role="dialog"` or `role="alertdialog"`, they move as dialogs. A closed `dialog` (no
`open`) is hidden by the browser's default style and is left out with the hidden loss
(section 14). A banner in a plain `div` stays content where it is. This is the price of not
guessing; the Overview's chrome line lets the agent see it.

## 8. Content to the model

### 8.1 Parsing

The page is parsed into the htmlparts tree as EPUB 6.1 says, with two settings that matter
for web pages (Rezzer's call 18):

- html5ever's `TreeBuilderOpts.scripting_enabled` is set to false. Its default is true, and
  with scripting on the parser reads the content of a body `noscript` as raw text, so
  `noscript` markup would reach Rezzer as tag soup. With scripting off, `noscript` content
  is parsed as elements, which is what a browser without scripts shows (section 13.3). This
  setting is part of htmlparts, so it applies to EPUB's `text/html` path too (call 56,
  section 22.4)
- Declarative shadow roots: the htmlparts sink answers `allow_declarative_shadow_roots` with
  true and keeps the shadow tree under its host (section 13.5)
- `iframe_srcdoc` stays false (the page is a top-level document)
- The bytes are fed to the tokenizer in chunks of 64 KiB; between chunks the reader checks
  the budget's time and stop flag, so a slow page can be stopped (section 21)

### 8.2 The walk

The semantic walk of htmlparts and the mapping of rezzer-html are EPUB's (EPUB 6.2, 6.3, 6.6,
6.7): headings, paragraphs, lists, definition lists as "term: definition" items (EPUB call
23), tables (section 9 adds layout tables), figures with captions, quotes, code, rules, line
breaks, emphasis, strong, strike, `sub` and `sup` as Unicode where possible (EPUB call 24),
ruby with the reading in parentheses (EPUB call 25), `details` as a folded callout,
`abbr`, `bdi` and `bdo`, unknown elements by their content. White space as HTML renders it.

What web pages add or change:

| HTML | Model | Notes |
|---|---|---|
| `h1` to `h6` | `Heading { level }` | levels as written; `hgroup` keeps its headings and paragraphs; the first `h1` may give the title fallback (6.1), it is still written |
| `time datetime` | the text, then the machine value in parentheses when it differs from the text: "last Tuesday (2026-10-20)" | Rezzer's call 19. EPUB does not keep it (EPUB 6.2); HTML pages use `time` for dates an agent needs. rezzer-html gets a hook for it; EPUB keeps its choice |
| `data value` | the text, then the value in parentheses when it differs | same rule |
| `abbr title` | the text, the full form after it in parentheses on first use | Rezzer's call 58: the first use is counted through a rezzer-html hook with the scope the reader gives: the page for HTML, the chapter for EPUB |
| `mark` | strong | `mark` is a highlight of relevance |
| `q` | the text in quotation marks `"..."` | browsers add the marks |
| `kbd`, `samp`, `code`, `var` | inline code (`var` emphasis, as EPUB) | |
| `pre` | `Code { lang }` (8.3) | |
| `address` | its blocks, first paragraph role `address` | |
| `figure` with `figcaption` | as EPUB | |
| `details`, `summary` | `Callout { kind: Details, title, folded }`, `folded` false when `open` | for EPUB too (call 56) |
| `dialog` | chrome (section 7) when open; hidden when closed (section 14) | |
| `search` | chrome (section 7) | |
| `menu` | a list | |
| `meter`, `progress` | the text, else "value of max" in words | |
| `output` | its text | |
| `wbr` | nothing | |
| `marquee`, `blink`, `center`, `font`, `big`, `small`, `tt` | their content | old presentational elements |
| `noscript` | content (13.3) | |
| `template` | not content (13.4) | |
| `slot` | the host's assigned content (13.5) | |
| `iframe`, `object`, `embed`, `canvas`, `audio`, `video`, `picture`, `img`, `svg`, `math` | section 12 | |
| `form`, `input`, `select`, `textarea`, `button`, `fieldset`, `legend`, `label`, `datalist`, `optgroup`, `option` | section 10 | |
| `script`, `style`, `link` | section 13 and 14 | |
| `nav`, `header`, `footer`, `aside`, `main` | section 7; an `aside` inside the main content is `Callout { kind: Note, title: "Sidebar" }` as in EPUB | |
| `section`, `article`, `div`, `span` | their content | an `article` inside a feed page does not get a section: headings carry the structure |

The page's sections are not turned into `Section` blocks: a web page is one document, its
structure is its headings. The outline facet is not filled from headings (Rezzer's call 20):
the headings are already in the body, and the outline facet stays for files that carry an
outline of their own (PDF bookmarks, an EPUB table of contents). A page's table of contents
(`nav` with in-page links, Wikipedia's "Contents") is chrome and is moved with the rest.

### 8.3 Code

Rezzer's call 21: the language of a code block comes from a `language-<name>` class on the
`code` element, else on the `pre`. This is the convention the HTML standard's own example
suggests, and the one mdBook, Hugo, Jekyll and Prism write. Other forms (`lang-js`,
`brush: js`, `highlight-source-rust` on a wrapper) are vendor conventions and are not read:
the block has no language, which is a lost hint, never a wrong one. Syntax-highlighting spans
inside `pre` are unwrapped; their text is kept exactly, white space included. A line-number
gutter that is its own element (a table column or a `span` per line) is content of the page
and stays: removing it would be a guess.

## 9. Tables

### 9.1 Data tables

As EPUB 6.2: `Table { caption, header_rows, rows }`, `colspan` and `rowspan` as cell spans
(capped at 1,000 columns and 65,534 rows as the standard caps them), `caption` as the
caption, header rows from `thead`, else the leading rows whose cells are all `th`. Cell
content flattens to inlines with line breaks between blocks.

Web pages add (Rezzer's call 22):

- A header column: when every body row starts with a `th` (or a cell with
  `scope="row"`), the table is noted as having a header column in the `page` facet; the
  model has no field for it, and the Markdown table stays as it is
- `headers` and `scope` attributes are read only for that check; complex header
  associations are not resolved
- Hidden values per cell: a `data-sort-value` (Wikipedia) or a `data value` inside a cell
  that differs from the cell's text is kept in the `page` facet's table notes (table anchor,
  column, count) and the Overview says "Table 3 has sort keys that differ from its text in
  column Born (82 cells)". The values themselves are not written into the table: the visible
  text is the content. This keeps the spike's finding without doubling the table
- `summary` (obsolete attribute) and `aria-describedby` text: the table's description in
  the facet

### 9.2 Layout tables

Rezzer's call 23: a table is a layout table only on positive evidence:

- `role="presentation"` or `role="none"` on the `table`, or
- the table has no data mark (`caption`, `thead`, `th`, `scope`, `headers`, `summary`,
  `role="table"` or `role="grid"`) and a cell holds block structure that a data cell does
  not hold: a heading, a nested table, a form, or a list next to other blocks

A layout table is unwrapped: its cells' content is read as blocks, row by row, cell by cell,
in document order. No table block is written. Nested layout tables unwrap the same way, so
the EPUB rule for nested tables (cells joined with ` / `, EPUB 6.2) applies only to a data
table inside a data table. One Info `Uncertain` loss per page counts the unwrapped tables
taken by the second rule ("3 tables without header cells hold headings or forms; read as page
layout"). A table with no marks and only text cells stays a data table without header rows:
keeping the grid loses nothing.

> Revision note (controller ruling 2026-12-05): Rows in shown order: thead first, the first
> tfoot last (controller ruling 2026-12-05). Other row groups, later theads and tfoots too,
> stay in document order, as CSS 2.1 17.2 shows them. This holds for data tables and layout
> tables alike.

## 10. Forms

### 10.1 Fields

Rezzer's call 24: HTML form controls fill the existing `FormField` facet, so the existing
`### Form` table of the Logic section (`rezzer-render/src/form.rs`) shows them, as it shows
PDF form fields. Nothing is ever submitted: `action` is a listed address.

| Control | `kind` | `value` | `options` | `format` (in words) |
|---|---|---|---|---|
| `input` `text`, `search`, `tel`, `url`, `email`, `password` and no type | `text` | the `value` attribute | `datalist` options when `list` names one | the type in words ("email address", "web address"); `password` adds the flag `password` |
| `input` `number`, `range` | `text` | `value` | | "number from 0 to 100 in steps of 5" from `min`, `max`, `step` |
| `input` `date`, `time`, `datetime-local`, `month`, `week` | `text` | `value` | | "date from 2026-01-01" from `min`, `max` |
| `input` `color` | `text` | `value` | | "colour" |
| `input` `checkbox` | `checkbox` | `checked` gives the `value` (or `on`), else none | | |
| `input` `radio` | `radio`, one field per group (same `name` in one form) | the checked button's `value` | each button's `value` with its label | |
| `input` `file` | `text` | none | | "file upload" with `accept` |
| `input` `hidden` | `text` | withheld (10.4) | | "hidden field" |
| `input` `submit`, `reset`, `button`, `image`; `button` | `button` | its text or `value` | | `formaction` listed |
| `select` | `combo` (single), `list` (with `multiple` or `size` over 1) | the selected options | options with `optgroup` labels as "Group: Option" | |
| `textarea` | `text` with flag `multiline` | its text | | |
| `output` | `text` with role `result` | its text | | `for` names the inputs |

- `name`: the `name` attribute, else the `id`, else `field<n>`. Anchor (Rezzer's call 25):
  `field:form<k>/<name>` with `k` the form's 1-based position on the page, or
  `field:<name>` for controls outside any form (and for controls whose `form` attribute names a
  form, the named form's `k`). A second control with the same name in one form (not a radio
  group) gets `#2`, `#3`. This keeps anchors unique across forms
- `label`: the `label` element whose `for` names the control, else the `label` that holds it,
  else `aria-label`, else the `aria-labelledby` text, else `placeholder` (with the flag
  `placeholder-label`), else `title`. Text folded, cut at 200 characters
- `flags`: `required`, `read-only` (`readonly`), `disabled`, `multiple`, `password`,
  `multiline`, `autofocus`, `placeholder-label`
- Constraints: `pattern`, `minlength`, `maxlength`, `min`, `max`, `step`, `accept` go into
  `format` in words, the pattern as written in backticks. They are rules the page states;
  Rezzer does not check values against them
- `autocomplete` tokens (`email`, `cc-number`, `postal-code`) are kept in `format` too: they
  say what a field is for
- Group (Rezzer's call 26): a new optional field `FormField.group` holds the `legend` text
  of the enclosing `fieldset` (nested fieldsets joined with " > "). The Form table gets a
  Group column when any field has one

### 10.2 The form itself

Each `form` is listed as `Embedded { kind: "form", name: <name or id or "form <k>">, target:
<action resolved>, detail: "post, multipart/form-data, 6 fields" }`. A `formaction` on a
button is listed in the same entry's detail. `method="dialog"` says "closes a dialog".
Forms with no fields are not listed.

### 10.3 In the body

The visible text stays where it is: legends, labels, help text, button labels. A control is
an `Inline::AnchorMark { anchor: <its field anchor> }` at its place, so the Form table row can
be found from the text. Option lists, the text of a `textarea` and field values are not
written into the body; they are in the Form table. A `select` inside a sentence ("Show [10]
entries") keeps the sentence.

### 10.4 Values that may be secrets

Rezzer's call 27: the `value` of a `password` field and of a `hidden` field is never written
to the model or the output. The field is listed with "value withheld (24 characters)" in
`format`. A saved page can carry a typed password, a CSRF token or a session id, and the
output goes to a language model. One Info `Unsupported` loss per page counts the withheld
values. Everything else the page states is kept. The controller confirmed this line (answer
2, with call 35); Jordi reviews it.

## 11. Links and anchors

### 11.1 Addresses

Rezzer's call 28: addresses are resolved with Rezzer's own RFC 3986 section 5.2 resolver in
htmlparts (a pure string function: merge paths, remove dot segments), not the `url` crate
(which brings IDNA and Unicode tables for host handling Rezzer does not need). The WHATWG URL
quirks that matter for resolution are added as facts: a backslash in a path of a special
scheme counts as a slash, leading and trailing C0 control and space characters are removed,
tab and newline characters are removed. Hosts are lowercased; nothing else is normalised.

The base address, in order: the first `base href` (resolved against the next item when it
is relative), else the MHTML root part's `Content-Location` (else `Snapshot-Content-Location`),
else none. Without a base, relative addresses stay relative. The saved-from address of 6.2 is
never a base: a browser resolves a local file against the file's own place, and a page saved
as "complete" has its pictures rewritten to `./Page_files/x.png`; resolving those against the
saved-from address would turn them into wrong remote addresses. The saved-from address is a
provenance fact only (Rezzer's call 28).

- The model keeps the written href in the `page` facet's link list and writes the resolved
  address as `Inline::Link.target` (absolute when a base exists, else as written)
- `javascript:` addresses are not links: the link text stays as text, counted with the
  scripts (13.1). `data:` links: text, the target listed (`Embedded { kind: "data-link" }`).
  `mailto:`, `tel:`, `sms:`, `geo:` stay links when the renderer's scheme rule allows them,
  else text
- `target`, `rel` (`nofollow`, `sponsored`, `ugc`, `noopener`), `download`, `hreflang`,
  `ping` are facts in the link list, not in the body. `ping` addresses are listed, never
  contacted

### 11.2 In-page links

Rezzer's call 29, the HTML hooks of EPUB 16.3:

- Anchor naming: an element id is the anchor `id:<id>` (one document). The prefix keeps a
  page's ids apart from Rezzer's own anchor names (`fn:`, `field:`, `chrome:`, `p<n>`,
  `c<n>`), which an id may legally spell; a test gives a page the ids `fn:1`, `chrome:1`,
  `field:x` and `p3`. A control character becomes `_`, an id over 200 bytes is cut and
  numbered (EPUB call 15). `name` on an `a` counts as an id (old pages write
  `<a name="top">`). The anchor never shows in the Markdown: the renderer writes the
  nearest heading's fragment (EPUB call 18)
- Only ids something points at get an anchor: in-page links (`#id`), links whose resolved
  address is the page's own address plus a fragment, `label for` (no anchor needed), the
  `headers` attribute (no anchor needed), `aria-describedby` targets used as captions (no
  anchor needed), note references (section 15)
- `#` and `#top` with no element of that id: the top of the page, written as a link to the
  first heading's fragment, no loss (browsers scroll to the top)
- A fragment that names no element: the link text stays as text; one Info `Damaged` loss per
  page counts them and names the first five ("10 in-page links point at anchors that do not
  exist, first: #cite_note-12"). Text fragments (`#:~:text=`) are not anchors and give no
  loss

### 11.3 Link facts

The `page` facet's link statistics (Rezzer's call 30): internal links, external links,
broken in-page links, links by scheme, and the 10 most linked external hosts with counts.
The Overview shows them in one line each. No link graph: a page has one node, and a graph of
hosts says no more than the list. The full link list (written href, resolved target, text,
rel, place anchor) is in the facet, capped at 100,000 entries with a count of the rest.

## 12. Pictures, SVG, MathML, media and embeds

### 12.1 Pictures

`img`, `picture`, `input type=image`, `svg image`, `object` with an image type, CSS
`background-image` is not read. Rezzer's call 31:

- The address: `src`; else, in a `picture`, the `img` inside it (its `source` elements are
  listed as alternatives in the facet, not read); `srcset` candidates are listed, not used,
  unless `src` is missing, then the first candidate. `data-src` and other `data-*` lazy
  loading attributes are a site convention, not HTML: not read (the picture keeps its `src`,
  which is often a placeholder; see 12.2)
- Alt text: `alt`, else `aria-label`, else `title`. Caption: the enclosing `figure`'s
  `figcaption`, else `aria-describedby` text (as EPUB 9.1)
- `needs_vision`: true unless decorative (`alt=""`, `role="presentation"` or `none`,
  `aria-hidden="true"` on the picture itself), a barcode was read, or it is a math fallback
  (12.4)
- Place: a `Media` block where the picture stands; a picture inside a paragraph splits the
  paragraph as EPUB 9.1 does
- `width` and `height` attributes are kept on the facet entry (they help an agent decide
  whether a remote picture is worth fetching)

### 12.2 Where the bytes come from

- `data:` URLs (RFC 2397, base64 or percent-encoded) with an image type: decoded into an
  asset under the existing asset limits (EPUB call 31). The type is checked against the bytes
  (PNG, JPEG, GIF, WebP, AVIF, JPEG XL, SVG, BMP, ICO). Spacers (Rezzer's call 32): a
  decoded PNG, GIF, WebP or BMP whose header gives a width or height of 2 pixels or less is a
  spacer or tracking pixel: counted in one Info loss, not extracted, not marked as needing
  vision. The size comes from the picture's own header, which is positive evidence
- MHTML parts: as `data:` pictures, from the part (4.5)
- Local addresses (relative, or `file:`): listed, not read (4.4)
- Remote addresses (`http`, `https`, protocol-relative `//host`): `Inline::Image { target,
  alt, title }`, listed as `Embedded { kind: "remote-resource" }`, never fetched. A remote
  picture with `width` and `height` of 1 (a tracking pixel) is counted, not listed one by one
- PNG and JPEG assets are scanned for barcodes as PPTX and EPUB do

### 12.3 SVG

Inline `svg` and SVG pictures: EPUB call 28 (title and desc as alt and caption, text kept as
"Text in the picture: ...", `needs_vision` true, one raster `image` inside is that picture).
SVG `a` links inside an inline SVG are counted with the links. SVG `use` with an in-page
target is resolved inside the serialised SVG only when the target is inside the same `svg`;
others are listed. SVG `foreignObject` HTML is read in place (EPUB 9.2).

### 12.4 MathML

EPUB 6.7 and call 26: LaTeX when the file gives it (`annotation encoding="application/x-tex"`,
an `alttext` that looks like LaTeX), else the characters in a code span with a loss.

Web pages add one rule (Rezzer's call 33), found on the Wikipedia corpus pages: MediaWiki
writes each formula as `<span class="mwe-math-mathml-a11y" style="display: none;"><math
alttext="{\displaystyle a^{2}+b^{2}=c^{2}.}">...</math></span>` followed by a visible
`<img class="mwe-math-fallback-image-inline" alt="{\displaystyle a^{2}+b^{2}=c^{2}.}">` that
points at a remote SVG. EPUB's hidden rule would drop the formula and keep a picture that
needs vision. So:

- A `math` element and its ancestors up to the nearest block are never left out as hidden
  (added to EPUB 8's "never hidden" list; it changes nothing for books, where hidden MathML is
  rare and would also be a formula)
- The fallback picture is de-duplicated: an `img` whose `alt` text equals the LaTeX of a
  `math` element in the same parent, or the next sibling of that `math` element's hidden
  wrapper, is the formula's fallback. It is not a `Media` block and not an asset; its address
  is kept as the formula's `altimg` in the facet. Equal text is the positive evidence
- `{\displaystyle ...}` and `{\textstyle ...}` wrappers are removed from the LaTeX: they are
  MediaWiki's display hints, not part of the formula. Display (block) comes from
  `display="block"`

### 12.5 Audio and video

As EPUB 9.3 and the PPTX media rule: `audio`, `video` and their `source` and `track`
elements are listed with their addresses; a `data:` or MHTML-part media file is an asset with
`needs_vision` true; `poster` is a picture; remote sources are listed, never fetched. One
Info `NotImplemented` loss per page. Embedded players (`iframe` to a video host) are frames
(12.6).

### 12.6 Frames, objects and embeds

Rezzer's call 34:

- `iframe` and `frame`: listed as `Embedded { kind: "iframe", target, detail: title or name,
  width and height }`, never loaded. Their fallback content (an `iframe` has none in HTML; a
  `noframes` body has) is read. A frameset page reads its `noframes` content and lists its
  frames
- `iframe srcdoc`: the attribute holds a whole HTML document. It is listed with its length,
  and its text is not read in 0.2.0: one Info `NotImplemented` loss. Reading it would make the
  reader recursive for one rare case. A follow-up
- An MHTML frame part (`cid:` address of an HTML part): listed with its `Content-Location`,
  not read, same loss. Each frame is its own document
- `object`: fallback content read in place, the `data` address listed. `embed`: listed.
  `canvas`: fallback content read, listed (EPUB 9.4)
- `portal`, `fencedframe`: listed as frames
- One Info `NotImplemented` loss per kind per page: "3 frames are not loaded; their
  addresses are listed"

## 13. Scripts, comments, templates, custom elements and shadow DOM

### 13.1 Scripts

Scripts are never run. Each `script` is listed as `Embedded { kind: "script" }` with its
type, its `src` or the size of its inline source, and its place. The inline source is not
kept (Rezzer's call 35, revised by call 57, which makes EPUB call 30 match: neither reader
keeps inline script text): on web pages inline scripts and state blocks
often carry session data, user data and tokens, which cannot be told apart by name without
guessing, and the output goes to a language model. Event handler attributes (`onclick`, `onload`) and `javascript:` links are
counted in the same loss, never kept as code. One Info `NotImplemented` loss per page: "the
page has 23 scripts; content they build when the page is shown is not here".

Data blocks are not scripts (same call): a `script` whose `type` is not a JavaScript type and
not `module` (WHATWG: a data block) is listed as `Embedded { kind: "data-block" }` with its
type, id and size. `application/ld+json` is read (6.3): it is published metadata by
design. `importmap` and `speculationrules` are listed as data blocks. A framework state block
(`<script id="__NEXT_DATA__" type="application/json">`) often holds the page's content as
JSON; it is listed with its size and not interpreted (interpreting a framework's private JSON
would be guessing its schema). The Overview says so when it is large ("a data block of 240 KB
(__NEXT_DATA__) may hold content a script would show"). The controller confirmed that such
text is not kept (answer 2).

### 13.2 Script-built pages

No guess about how much content is missing. The Overview shows the facts side by side
("Text: 340 characters. Scripts: 41, not run. Custom elements: 12 empty"), and a page with
`noscript` text keeps that text in the body ("You need to enable JavaScript to run this
app."), which says it in the page's own words.

### 13.3 noscript

Rezzer's call 36: `noscript` content is read as content, in place. Scripts never run, so it
is what the page shows to a reader without scripts, and html5ever parses it as markup with
`scripting_enabled` false (8.1). A `noscript` inside `head` holds only `link`, `style` and
`meta`: those are read as head content. Chromium leaves `noscript` out when it saves MHTML;
then there is none.

### 13.4 Templates

`template` content is inert (WHATWG: a document fragment that is not rendered). It is not
content. Templates are counted in the `page` facet ("8 templates, not shown"), no loss: a
template is a part for a script to clone, and its text is usually placeholders. A
`template` with `shadowrootmode` is a declarative shadow root (13.5), not an inert template.

### 13.5 Shadow DOM

Rezzer's call 37:

- A declarative shadow root (`template shadowrootmode="open"` or `"closed"` as the first
  child of its host, html5ever 0.40 attaches it through the sink) is in the file, and a
  browser renders it. It is read: the host's content is its shadow tree, in which each
  `slot` element is replaced by the host's light children assigned to it (`slot="name"`
  matches `slot name="name"`; children without `slot` go to the first unnamed slot). A
  `slot` with no assigned children shows its own content (its fallback)
- Light children assigned to no slot are not rendered by a browser; they are left out like
  hidden content, counted in the hidden loss (section 14)
- Shadow trees that a script would attach (`attachShadow`) are not in the file: nothing to
  read. That is the "shadow DOM is not visible" case
- Styles inside a shadow root apply only inside it for the hidden check

### 13.6 Custom elements

An element whose name has a hyphen is a custom element. Its content in the file is read like
any unknown element's (its children). A custom element with no children and no shadow root
is counted per name in the `page` facet: "12 custom elements hold no content in the file
(app-root, cookie-consent); scripts would build it". One Info `NotImplemented` loss per page
when any exists. The name of the element is a fact, not a hint about its purpose.

### 13.7 Source comments

Rezzer's call 38: HTML comments are not content and are left out, as htmlparts does for
EPUB. The provenance comments of 6.2 are read by the byte scan. Conditional comments
(`<!--[if IE]>`) are comments. The number of comments is a fact in the `page` facet and the
Overview ("Source comments: 14, not shown"). No loss: a browser shows no comment, and their
text (build stamps, commented-out markup) is not what the page says to a reader.

## 14. CSS: only what hides

EPUB call 22 holds unchanged: the `hidden` attribute, inline `style` and style sheet rules
with `display: none` or `visibility: hidden` or `collapse`; Rezzer's own scanner and simple
selectors; unmatched rules keep content with one Info `Uncertain` loss; `aria-hidden` is
kept; hidden content left out with one Info `Unsupported` loss per page naming the first
passage. Web pages add (Rezzer's call 39):

- Style sheets read: `style` elements of the page and, in an MHTML file, style sheet parts a
  `link rel=stylesheet` resolves to (4.5). Local and remote style sheets are listed, not read
  (4.4). `@import` follows MHTML parts only, at most 4 levels, never twice
- The browser's default hidden elements, from the WHATWG rendering section: `[hidden]`
  (except `hidden="until-found"`, which is findable content and is kept), `dialog:not([open])`,
  `input[type=hidden]`, `area`, `datalist`, `noembed`, `param`, `rp` (EPUB drops it
  already), `template`, `script`, `style`, `head`. `noframes` is hidden too, except in a
  frameset page, where it is the only readable content (12.6). The closed `dialog` is the
  only one of these that holds text a reader would see when it opens; it gets the hidden
  loss
- `@media` rules as EPUB (all, screen or none; `print` skipped). `prefers-color-scheme` and
  width queries are skipped: their rules apply only on some screens, so the content is kept
- Never hidden, in addition to EPUB's list: `math` (12.4), the target of an in-page link
  that a visible link points at (a "skip to content" target is often visually hidden but
  is where the content starts; it is kept), and `noscript` content (13.3)
- Rezzer's call 56 (ruling 1): these corrections follow HTML semantics, so they live in the
  shared walk and apply to EPUB and HTML alike: scripting off (8.1), `math` never hidden,
  `details open` gives `folded` false, the browser's default hidden elements (a `dialog`
  without `open`, `noframes`, `area`, `datalist`; `hidden="until-found"` kept), skip-link
  targets and `noscript` never hidden. Each change that moves EPUB output is its own commit,
  with the EPUB golden change explained (section 22.4)
- The common visually-hidden pattern for screen readers (clip, 1px size, `position:
  absolute`) is not `display: none`: it is kept, as `aria-hidden` is

## 15. Footnotes

Rezzer's call 40: as EPUB call 16, a note is a note only when marked. On web pages that
means DPUB-ARIA: `role="doc-noteref"` on the reference, `role="doc-footnote"` or
`doc-endnote` on the note, or an `li` inside `role="doc-endnotes"`; `epub:type` attributes
count too (Standard Ebooks and pandoc pages carry them). Marked notes become Markdown
footnotes at their references, back links (`role="doc-backlink"`) removed, the endnote list
replaced by a count line, as EPUB 7.2 says.

Unmarked note patterns stay links: Wikipedia's `<sup class="reference"><a
href="#cite_note-...">[12]</a></sup>` and its `ol class="references"` are an internal link
and a list in place. Class names are not marks. The references list stays in the body where
the page has it, so nothing is lost; the link resolves to its anchor (11.2). Labels: the note
id when unique and valid, else `note-<n>`.

## 16. Reading order

Rezzer's call 41: document order, with one exception: the main content moves before the
chrome (section 7.2). CSS `order`, flex and grid placement, `position`, `float`, `z-index`
and `direction` are not applied: Rezzer does not lay out CSS. `tabindex` does not change the
order. Right-to-left text keeps its logical order (EPUB 6.6). When a page's own style sheets
position elements absolutely (`position: absolute` or `fixed` on an element with text in a
matching rule or inline style), one Info `Uncertain` loss counts them, as EPUB does for
fixed layout ("8 elements are positioned by the page's style sheet; they are read in document
order").

## 17. Language facts

As the languages spec 8.5 says ("HTML: as EPUB") and EPUB section 11, in the `languages`
facet with `primary` from `langfacts` (Rezzer's call 42):

- Document scope: `lang` on `html` (source `lang`), `xml:lang` on `html` when parsed as XML
  (source `xml:lang`; it wins over `lang` when both differ, with EPUB's Info loss), and
  `meta http-equiv=Content-Language` (source `content-language`, every listed tag). The first
  of these is `properties.language`, by the order of 6.1: `xml:lang` on the root when the
  page was parsed as XML, else `lang` on `html`, else the first `Content-Language` tag (call
  60). An MHTML part's `Content-Language` header counts as
  `content-language` too
- Section scope (Rezzer's call 60, ruling 3): the first block of the main content carries
  the reserved anchor `main` (as a PPTX shape's first block carries the shape anchor). A
  section-scope mark with anchor `main` covers the main content when its `lang` differs from
  the document's, and the part frontmatter rule reads it like a section's mark. Each chrome
  section gets a section-scope mark with its `chrome:<n>` anchor when its `lang` differs (a
  language menu)
- Block scope: a block whose `lang` differs from its parent's (a quoted paragraph), with the
  block's anchor (the reader gives it one)
- Span scope: inline elements with another `lang`, counted per section and language, not
  anchored
- `hreflang` on alternate links is not a language of this page: it goes to `page.links`
- `dir` (`ltr`, `rtl`, `auto`) on the marks when declared
- Enrich always runs detection as well (languages spec call 44); a conflict with the declared
  tag is a fact in the Overview. The detection sample is the main content's text when the
  page has a main region, else all text, so menus in many languages do not skew it. For
  HTML and MHTML documents only, enrich's sample walk skips the chrome sections, which it
  finds by the reserved anchors `chrome:outside` and `chrome:<n>` (section 20). Other
  formats are not affected

## 18. Losses

Partial rule (Rezzer's call 43, PPTX call 33 and EPUB call 42; revised by call 64): a read is
partial only when content the page shows is not in the output: an MHTML root part that could
not be decoded, or a cap that cuts shown content (HTML bytes, tree nodes, tree depth, form
fields and options in the body). Caps on lists (links in the facet, meta entries, entities,
properties, JSON-LD blocks, microdata steps, MHTML parts not used by the page) are Info and
do not make the read partial. Listing losses do not make it partial either: scripts,
frames, local or remote resources not read, media, RDFa, MathML structure, hidden content,
withheld secret values, unmatched style rules, and every `Uncertain` loss.

| Case | Reason | Severity | Partial |
|---|---|---|---|
| Not HTML after all (no element at all, binary) | Damaged | Error | failed |
| MHTML without an HTML root part, or the root not decodable | Damaged | Error | failed |
| Safari web archive | Unsupported | Error | failed |
| A cap that cuts shown content (bytes, nodes, depth, fields, options) | Limit | Warning | yes |
| A cap on a list (links, meta, entities, properties, JSON-LD blocks, microdata steps) | Limit | Info | no |
| Encoding label unknown or `replacement` | Damaged | Info | no |
| Declared legacy encoding, bytes are UTF-8 | Uncertain | Info | no |
| Bytes that do not decode | Damaged | Info | no (Warning and partial over 1% of the text) |
| XHTML not well-formed, read as HTML | Uncertain | Info | no |
| Internal DTD subset ignored | Damaged | Info | no |
| More than one main region | Uncertain | Info | no |
| Layout tables taken by the block rule | Uncertain | Info | no |
| Nested data tables flattened | NotImplemented | Info | no |
| Broken in-page links | Damaged | Info, once per page | no |
| Local resources in the saved folder not read | NotImplemented | Info | no |
| Remote resources not fetched | NotImplemented | Info, once per page | no |
| Spacers and tracking pixels | Unsupported | Info | no |
| Pictures of a kind not scanned for codes | Unsupported | Info | no |
| Frames, objects, embeds, `srcdoc` | NotImplemented | Info, per kind | no |
| Audio and video | NotImplemented | Info | no |
| Scripts, handlers, `javascript:` links | NotImplemented | Info | no |
| Empty custom elements | NotImplemented | Info | no |
| Withheld password and hidden values | Unsupported | Info | no |
| JSON-LD block that does not parse | Damaged | Info | no |
| `itemref` cycle cut | Damaged | Info | no |
| RDFa not read | NotImplemented | Info | no |
| MathML structure not converted | NotImplemented | Info | no |
| Hidden content left out (also closed dialogs, unslotted light children) | Unsupported | Info | no |
| Style rules not matched that may hide content | Uncertain | Info | no |
| Positioned elements read in document order | Uncertain | Info | no |
| `xml:lang` and `lang` differ | Uncertain | Info | no |
| MHTML nesting over 4 levels | Limit | Info | no |
| A panic inside the reader | Internal | Error | failed |

Not losses: source comments (counted), templates (counted), unused MHTML parts (counted),
icons and preload links, text fragments in links, CSS beyond hiding, `aria-hidden` content
(kept), `data-*` attributes other than the table sort keys.

## 19. Output

### 19.1 Body

- The main content (or the whole page without a main region) in document order
- Then `Outside the main content` with the moved chrome sections (7.2)
- Then the `Footnotes` section when the page has marked notes (15)
- Then the existing Annotations, Logic, Embedded and Not read sections

### 19.2 Overview

Rezzer's call 44: enrich's overview pass gets an HTML branch that maps the `page` facet, as
EPUB's maps `book`:

- Page: title with its source, site name, canonical address, source address with its source,
  saved by and when, generator, robots, refresh
- Description, authors, dates with their sources and any disagreement
- Languages; encoding and how it was found; parser (HTML or XML) and doctype
- Main content and chrome (7.2), with character counts
- Structure: headings by level, tables (data and layout), lists, figures, formulas, code
  blocks by language
- Forms: count, fields, required fields, withheld values
- Entities: count by type, with the main entity named ("Article: The Highway Code,
  publisher Department for Transport")
- Links (11.3), feeds and alternates (`hreflang` list)
- Pictures: extracted, needing vision, local, remote, spacers
- Scripts, data blocks, frames, templates, custom elements, comments
- Parts (Rezzer's call 59, ruling 2, revises call 44): the shared parts branch (EPUB call
  52) learns a third source next to body sections and facet entries: body headings. For HTML
  these are the `h1` and `h2` of the main content. The reader gives each of them a reserved
  anchor `h:<n>` (`n` counts them in document order); ids from the page stay `id:<id>`, so a
  heading with an id has both. The chrome section is listed as the last part, "Outside the
  main content", with its anchor `chrome:outside`. Capped at `MAX_PARTS`

### 19.3 Logic: entities

Rezzer's call 45: a new `### Entities` part of `## Logic` (rendered from the facet, like
`### Form`): one table row per entity (type, name, source, key properties: up to 6
property=value pairs, the rest counted), and the `entities` graph as Mermaid under the
existing graph caps. Example (from the spike's GOV.UK page, shortened):

````markdown
### Entities

| Type | Name | Source | Properties |
|---|---|---|---|
| Article | The Highway Code | json-ld | datePublished=2015-10-01, inLanguage=en |
| Organization | Department for Transport | json-ld | url=https://www.gov.uk/... |
| BreadcrumbList | | json-ld | 3 items |

```mermaid
flowchart LR
    e1["Article: The Highway Code"]
    e2["Organization: Department for Transport"]
    e1 -->|"publisher"| e2
```
````

### 19.4 Splitting

The page splits as Markdown does today, at headings. The `Outside the main content` section
is a natural border: it becomes its own part ("page chrome") when the page is split, and the
main document keeps a line pointing at it. The `Footnotes` definitions follow the parts that
cite them (existing behaviour).

## 20. Model changes

`MODEL_VERSION` stays 1 (Rezzer's call 46): every change adds an enum variant, an optional
field or a new facet; JSON written before still reads.

- `FormatId::Mhtml` and `FormatId::Webarchive` (4.2, call 61)
- `Facets.page: Option<Page>`, an additive facet like `book` and `deck`: the facts only the
  HTML reader knows.

  ```rust
  pub struct Page {
      pub parser: String,                       // html, xml, xml-then-html
      pub doctype: Option<String>,              // as written; none means quirks mode
      pub encoding_from: String,                // bom, transport, meta, xml-declaration, utf-8, detected
      pub declared_encoding: Option<String>,    // the label as written, when it differs
      pub title: Option<String>,                // the title element as written
      pub base: Option<String>,
      pub canonical: Option<String>,
      pub source_url: Option<SourceUrl>,        // url, from (mhtml, saved-from comment, singlefile comment)
      pub saved: Option<SavedBy>,               // tool, date
      pub meta: Vec<(String, String)>,          // name or http-equiv, content; at most 200
      pub open_graph: Vec<(String, String)>,
      pub twitter: Vec<(String, String)>,
      pub refresh: Option<Refresh>,             // seconds, target
      pub links: Vec<HeadLink>,                 // rel, href, resolved, type, hreflang, title
      pub dates: Vec<PageDate>,                 // key (published, modified), value as written, source
      pub entities: Vec<Entity>,                // types, id, name, source (json-ld, microdata), properties, anchor
      pub json_ld_raw: Vec<String>,             // blocks that did not parse, cut at 64 KiB
      pub landmarks: Vec<Landmark>,             // kind, label, anchor, moved, place, characters
      pub link_list: Vec<PageLink>,             // href as written, target, text, rel, anchor of the place
      pub link_stats: LinkStats,                // internal, external, broken, by scheme, top hosts
      pub tables: Vec<TableNote>,               // table anchor, header column, sort keys that differ, layout
      pub mhtml: Option<MhtmlFacts>,            // parts, unused parts, root content location
      pub counts: PageCounts,                   // scripts, data blocks, handlers, comments, templates, frames, custom elements by name
  }
  ```

- `FormField.group: Option<String>` (10.1)
- Anchors (Rezzer's call 47): the `Outside the main content` section has the reserved
  anchor `chrome:outside`, its sections `chrome:1`, `chrome:2` in page order; a chrome
  section wrapped in place (no main region) has `chrome:<n>` too. The first block of the
  main content has the reserved anchor `main` (call 60); the `h1` and `h2` of the main
  content have `h:<n>` (call 59). Element anchors are `id:<id>` (11.2), so no page id can
  take a reserved name. Enrich's language sample (HTML only), the parts branch, the part
  frontmatter rule and the splitter use these anchors
- `Source.mime: Option<String>`: the declared MIME type with its parameters, as the sender
  gave it (MCP `data:` URI, later server uploads). `Source` is not serialized, so this is no
  model JSON change. The detector keeps its normalised copy; the HTML reader reads the
  `charset` parameter from it (section 5). Because the same bytes with another `charset`
  give other text, the pipeline's cache key material (`rezzer-pipeline/src/cache.rs`, today
  sha256, name, format, reader, limits and versions) gains the declared MIME type with its
  parameters (Rezzer's call 46)
- No new block or inline variant. Chrome regions are `Section { kind: Other }`; form fields
  in the body are `AnchorMark`; notes use the footnote form; the place of a moved region is a
  paragraph with role `place`
- Renderer: the `### Entities` part (19.3), the Group column of `### Form`, the new
  frontmatter keys (26), the description template (26). The internal link fragment rule
  comes with EPUB
- Enrich: the HTML branch of the overview facts (19.2), the language sample rule (17)

## 21. Limits and hostile pages

On top of the core limits (file 2 GB, time, memory, elements, text bytes, depth 256):

| What | Cap (Rezzer's call 48, severities by call 64; tests pin them) |
|---|---|
| HTML bytes before parsing (the root part for MHTML) | 128 MiB (SingleFile pages carry all pictures as `data:` text) |
| Tree nodes per page | 1,000,000 (and the element budget) |
| Tree depth | the core 256; deeper content is appended to the deepest allowed element, text kept (EPUB) |
| Attributes per element | 256 |
| Attribute value bytes | 1 MiB, except `src`, `href`, `srcset`, `data`, `poster` holding a `data:` URL, which may reach the per-asset limit |
| `data:` URL pictures | the existing asset limits; the decoded size is computed before decoding |
| MHTML parts, nesting, decoded bytes per part | 10,000; 4 levels; 64 MiB |
| JSON-LD bytes per block, blocks per page, nesting depth | 4 MiB, 100, 64 (checked by a bracket count before serde_json, whose own limit is 128) |
| Entities per page, properties per entity | 10,000 and 200 |
| Microdata items, `itemref` steps per item | 10,000 and 1,000 |
| Forms, fields, options per field | 1,000, 10,000, 10,000 |
| Links in the facet list | 100,000 (more counted) |
| Internal links checked | 1,000,000 |
| CSS bytes, rules, `@import` depth | 8 MiB, 50,000, 4 (EPUB) |
| Meta entries | 200 |
| Prolog walk in detection | 64 KiB |
| Tokenizer chunk between budget checks | 64 KiB |

Hostile pages and what holds them:

- Huge DOMs: the node cap and the element budget stop the build, with a `Limit` loss; what
  was built is mapped (a partial read)
- Deep nesting (a million unclosed `div`s, nested tables, `<a>` misnesting): the sink caps
  depth, but html5ever's own stack of open elements and its scope checks grow with the input
  and can take quadratic time. Rezzer's call 49: the reader feeds the parser in 64 KiB
  chunks and checks the time budget and the stop flag between chunks; the byte cap bounds the
  worst case; a hostile test measures a million nested `div`s, 100,000 nested `table`s and
  100,000 misnested `<a><b>` pairs and pins the time under the default time limit
- Entity bombs: HTML has no entity declarations; html5ever resolves named references from
  its fixed table only. In XHTML, the internal subset is dropped before parsing (4.3). A
  hostile test with a billion-laughs subset in an XHTML file and one in an HTML file proves
  the literal `&lol9;` stays text
- External entities and DTDs: never fetched; there is no network or file code (below)
- `data:` bombs: a 100 MiB base64 picture over the asset limit is not decoded (size
  computed from the length first)
- MHTML: quoted-printable and base64 cannot expand more than a few bytes per byte; the
  per-part and total caps hold anyway; a boundary string that never ends, a part with no
  headers, 10,001 parts, nesting 5 deep
- JSON-LD: a block nested 100,000 deep, a 5 MiB block, 101 blocks, an `@id` cycle between
  entities (entities are a list with references, so a cycle is two edges, not a loop)
- Microdata: an `itemref` cycle, an `itemref` to its own ancestor
- CSS: an `@import` loop between MHTML parts; a 9 MiB style element
- Forms: a `select` with 100,001 options
- Links: 1,000,001 in-page links; an id of 1 MiB
- URLs: `javascript:`, `data:text/html`, `file:///etc/passwd`, `\\server\share`, a 1 MiB
  href; none is opened
- Encoding: a `meta charset` after 1,024 bytes (ignored, as the standard says); a UTF-16
  label without BOM; `x-user-defined`; a label that is 10,000 bytes long
- No network and no file access: a `clippy.toml` with `disallowed-types` and
  `disallowed-methods` for `std::net` and `std::fs` in htmlparts, rezzer-html, mhtmlparts and
  rezzer-read-html (EPUB's lint, extended), and cargo-deny `bans` for network crates in their
  dependency tree
- One fuzz target for mhtmlparts on bytes; htmlparts' fuzz targets (EPUB) get the encoding
  prescan and the URL resolver as further targets

## 22. Crate choice

### 22.1 Candidates (checked 2026-10-28, crates.io API)

| Crate | Version, date | License | Verdict |
|---|---|---|---|
| html5ever, xml5ever, markup5ever | 0.40.1 (2026-09-14), 0.40.0, 0.40.0 | MIT OR Apache-2.0 | used, from the EPUB work |
| mail-parser | 1.0.0, 2026-10-24 | Apache-2.0 OR MIT | used for MHTML (call 50); deps encodify, hashify, memchr, simdutf8, optional encoding_rs; MSRV 1.98 |
| dom_smoothie | 0.19.0, 2026-10-27 | MIT | not used: Readability scoring is a guess by text density (section 7) |
| scraper | 0.29.0, 2026-10-21 | ISC | not used: Rezzer has its own tree (EPUB call 20) |
| html-to-markdown-rs | 3.x | MIT | not used; a black-box comparison in tests only (spike) |
| url | 2.5.8, 2026-01-05 | MIT OR Apache-2.0 | not used: brings IDNA and Unicode tables; resolution is RFC 3986 string work (call 28) |
| plist | 1.10.3, 2026-10-21 | MIT | not now: only for Safari web archives, which are out of 0.2.0 |
| cssparser, selectors | | MPL-2.0 | not used (EPUB call 22) |
| serde_json, encoding_rs, base64, percent-encoding | pinned already | | reused |

Rezzer's call 50: MHTML through mail-parser 1.0.0 (pinned exactly), behind the new format
crate `mhtmlparts`, which exposes the root part, the parts by `Content-Location` and
`Content-ID`, decoded bytes and the header facts, with its own caps and error type and no
Rezzer model. Reasons: mail-parser is the MIME parser docs/formats/mail.md already plans
for the mail reader, so Rezzer carries one; it is maintained by Stalwart, fuzzed upstream,
and has a permissive licence. Risks: 1.0.0 is four days old (a major version); the builder
reads its changelog, checks the size (expected well under 1 MB), that encodify adds no
duplicate of encoding_rs, and that its handling of a never-ending boundary is bounded. If a
check fails, `mhtmlparts` gets a small clean-room MIME splitter (RFC 2045, 2046, 2557 only:
headers, boundaries, two transfer encodings), written from the RFCs. The builder's checks decide; the result is recorded in the plan.

The builder also checks that the HTML work adds no second version of any crate and that the
phf question of EPUB call 56 is closed by then.

### 22.2 Crates

- `htmlparts` (from EPUB) gains: the encoding prescan (5), the provenance comment scan
  (6.2), head metadata extraction (6.1), the JSON-LD block reader (6.3, with serde_json),
  the microdata walker (6.4), landmark classification (7.1), the layout table rule (9.2),
  form extraction (10), the RFC 3986 resolver (11.1), the math fallback rule (12.4), the
  default hidden elements and the extra never-hidden cases (14), declarative shadow roots and
  slots (13.5), a fragment parse entry point for the Markdown reader (23). All with its own
  types and no Rezzer model
- `mhtmlparts` (new format crate; name free on crates.io 2026-10-28): 4.5 and 22.1
- `rezzer-html` (from EPUB) gains: the chrome sections (7.2), forms into `FormField`, the
  `page` facet, the entities graph, the `time` and `data` value hook (8.2), the withheld
  values (10.4)
- `rezzer-read-html` (new reader adapter, id `html`, name free 2026-10-28): formats `Html`
  and `Mhtml`; drives the parser choice, encoding, htmlparts and rezzer-html for one page,
  owns MHTML part resolution through mhtmlparts, the asset callback (`data:` and parts), the
  losses. Behind the `fmt-html` feature of the `rezzer` crate, on by default. Format crate
  names are fixed at first publish; publishing only with Jordi's go
- `rezzer-detect`: the prolog walk, `mhtml()`, the web archive magic, MIME hints (4.2)
- `rezzer-enrich`: the HTML overview branch, the language sample rule
- `rezzer-render`: entities, form group, frontmatter keys

### 22.3 One pass

A page is one document, so the reader does not need EPUB's two passes (EPUB call 47): it
parses once, walks once, collects the ids links point at during the walk, and maps after the
walk, when all targets are known. The tree is dropped after the walk.

### 22.4 Changes needed in the EPUB spec

This spec does not edit the EPUB spec. The EPUB spec needs these changes before the EPUB plan
builds htmlparts and rezzer-html, so that the shared pieces do not move twice:

- EPUB call 30 (scripts): inline script source is no longer kept in `Embedded.text`; scripts
  are listed with type, `src` and size only (call 57). EPUB 9.6 and its call list change to
  match
- EPUB 6.1 and 6.2: html5ever runs with `scripting_enabled` false on the `text/html` path, so
  `noscript` content is parsed as markup (calls 18 and 56)
- EPUB 8 (CSS): `math` joins the "never hidden" list; the browser's default hidden elements
  (a `dialog` without `open`, `noframes`, `area`, `datalist`) are hidden;
  `hidden="until-found"` is kept; skip-link targets and `noscript` are never hidden (call 56)
- EPUB 6.2 (`details`): `folded` is false when `open` is set, not always true (call 56)
- EPUB 6.2 (`abbr`): the first use is counted through a rezzer-html hook whose scope the
  reader gives; EPUB gives the chapter, so EPUB output does not change (call 58)
- EPUB 13.1 (parts): the shared parts branch gains a third source, body headings (call 59).
  EPUB does not use it; the change is additive
- Each change that moves EPUB output is its own commit in the HTML or EPUB plan, with the
  EPUB golden file change explained

## 23. The Markdown reader and inline HTML

Today (`rezzer-read-markdown/src/builder.rs`): an HTML block becomes `Code { lang: "html" }`
with its source; inline HTML is kept as literal text. So a README's `<img>` logo, its
`<details>` sections, its HTML tables and its `<br>` reach the agent as source code.

Rezzer's call 51 (revised by call 62): the Markdown reader uses htmlparts for HTML blocks, in
a closed way, as the last part of the HTML work (its own commit and golden file diff). It
lands in 0.2.0 (controller answer 3). It sits behind the `fmt-html` feature: without the
feature the Markdown reader behaves as today. The release notes say that Markdown files with
HTML blocks read differently:

- An HTML block is parsed with htmlparts' fragment entry point (html5ever fragment parsing
  with `body` as context, scripting off) and mapped with rezzer-html into blocks in place,
  when the block is balanced: every element it opens it also closes. Balanced blocks are the
  common case (`<p align="center"><img ...></p>`, a whole `<table>`, a `<details>` written in
  one block)
- An unbalanced block (the `<details>` / Markdown / `</details>` pattern, where blank lines
  split the HTML into several blocks with Markdown between them) stays as today: a code block.
  Joining HTML across Markdown would need the Markdown parser and the HTML parser to share a
  tree; a follow-up
- Inline HTML: only `<br>` (a line break) and a single `<img ...>` tag (an `Inline::Image`)
  are mapped. Every other inline tag stays literal text as today, because pulldown-cmark gives
  `<kbd>`, the text and `</kbd>` as separate events and a tag stack across events is a larger
  change
- An HTML comment block (`<!-- ... -->`, common in READMEs as author notes and markers) is not
  content: it is left out, consistent with section 13.7. Today it is a code block. Rezzer's
  call 62: no comment count for Markdown in 0.2.0, since enrich has no Overview branch for
  Markdown page facts
- Scripts and styles in a Markdown file's HTML are listed, never run, as in section 13
- The hidden check applies (`<div hidden>`); pictures in HTML blocks follow section 12
  (remote listed, `data:` decoded)

This changes 0.1.0 output for Markdown files with HTML blocks (with `fmt-html` on, the
default). The Markdown corpus golden files change in that commit, each change explained. The
HTML reader does not depend on it.

## 24. MCP and CLI

A saved web page is a common agent input. What changes (Rezzer's call 52):

- `rez` with `file`: `data:text/html;charset=windows-1252;name=page.html;base64,...` keeps
  the charset parameter on `Source.mime` (section 20), so the transport encoding works. An
  MHTML file can be sent the same way (`data:multipart/related;name=page.mhtml;base64,...`)
- `rez` with `path` or `rezzer read` given a web address (`http://`, `https://`): today the
  path is not found. The answer becomes a failed result with the message "Rezzer does not
  fetch web addresses. Save the page as HTML or MHTML and give the file, or pass its bytes as
  a data: URI". No request is made
- The `formats` tool and `rezzer formats` list HTML (with XHTML) and MHTML as read, and the
  Safari web archive as detected but not read, through the unsupported-format path (call
  61)
- The `rez` tool description names the HTML-specific facts briefly (forms, entities, page
  chrome after the main content), so a calling agent knows to ask for `sections: ["content"]`
  when it wants only the article. The `sections` filter needs no change
- Output files: pictures from `data:` URLs and MHTML parts go to `<file name>.assets` as
  for other formats. The `_files` folder is never written to or read

## 25. Derez

A web page has no pages and no geometry: the reader fills no `Document.geometry`. Derez gives
every document without geometry its generic plan from the block tree
(`rezzer-derez/src/plan/source.rs`), so a page gets plans from its headings, tables and
pictures, like EPUB's reflowable chapters. Nothing changes in derez (Rezzer's call 53).

## 26. OKF frontmatter

The existing order and rules (OKF keys first, then Rezzer's keys; values from the file
double-quoted and escaped; no `permalink`, `recorded_at` or `verified`), with (Rezzer's call
54):

- `type: source`, `status: stable`
- `title`: 6.1; `title_from` (plan 6 field) only when the title is not the `title` element
  (call 63)
- `description`: 6.6, else the template built from the counts that are not zero, for example
  `HTML page, 12 headings, 3 tables, 1 form. 4 pictures that need vision.` A page with none of
  these gets `HTML page, 1,240 characters of text.` (`MHTML page, ...` for MHTML). A web page
  has no sections in the model, so headings are counted, not sections
- `resource`: the file path or name, as today (never the web address: the resource is the
  file Rezzer read)
- `tags`: `rezzer`, `html` or `mhtml`, the folded keywords (at most 10), the file system tags
- `source_date` and `temporal_confidence`: from `modified`, else `created` (6.6), `explicit`;
  else the save date of an MHTML or SingleFile page, `inferred` (it says when the copy was
  made, not when the content dates from); else the file system, `inferred`
- `downloaded_from`: unchanged (file system)
- New Rezzer keys after the existing source keys: `source_url` (6.2, quoted) and
  `source_url_from` (token), then `canonical_url` (quoted), each only when present. They
  are snake_case extra keys after the OKF keys, which Crystalline's engram frontmatter allows;
  the builder checks them against the engram rules before they land
- `authors`, `language`, `keywords`, `created`, `modified` as today, from 6.6 and 17; in a
  split part, `language` when the part's marks differ (languages spec 8.5)
- No new file facts. The page counts stay in the Overview and the facet

## 27. Docs to change

- `docs/formats/html.md`: "Built on" changes from scraper and dom_smoothie to htmlparts,
  html5ever, xml5ever and Rezzer's own reader; the main content finder paragraph changes to
  landmarks only; MHTML added; the folder rule and the withheld values in Known limitations
- `docs/formats/README.md`: MHTML in the table; the sentence "Release 0.2.0 brings HTML
  first, then the office formats, then EPUB, then Atlassian Document Format" is out of date
  (the 2026-10-27 order) and is fixed with the first 0.2.0 docs change
- `docs/formats/markdown.md`: HTML blocks (if call 51 lands)
- Release notes in Jordi's release-notes voice; they say that Markdown files with HTML blocks
  read differently (call 62)

## 28. Test corpus

All files public with a redistributable licence, each with a MANIFEST row (source URL,
licence, SHA-256, fetch date) and a facts file, in `tests/corpus/html/`; never executed or
opened in a browser by a test. Rezzer's call 55: a Wikipedia `oldid` does not reproduce the
same HTML after skin or parser changes, so the stored bytes are pinned by SHA-256 and the
fetch date, and the `oldid` is recorded as provenance only. Fixtures the corpus lacks are
built in code by a small Rust test helper (MHTML wrapping per RFC 2557 from corpus pages and
their pictures, a saved-folder page, hostile pages), as the EPUB work packs its folders. No
script from a downloaded file is ever run; downloads and scripts live in different folders.

| File | Source | Licence | What it proves |
|---|---|---|---|
| wikipedia-pythagorean-theorem.html | `https://en.wikipedia.org/w/index.php?title=Pythagorean_theorem&oldid=1379898070` (2026-10-12) | CC BY-SA 4.0 | hidden MathML with TeX and fallback pictures (12.4), main and chrome, references as links (15), JSON-LD, Open Graph, canonical |
| wikipedia-periodic-table.html | `...title=Periodic_table&oldid=1381469771` (2026-10-22) | CC BY-SA 4.0 | large tables with spans and captions, `data-*` in tables |
| wikipedia-nobel-physics.html | `...title=List_of_Nobel_laureates_in_Physics&oldid=1381788123` (2026-10-24) | CC BY-SA 4.0 | 256 row spans, `data-sort-value` (9.1), broken in-page anchors |
| ko-wikipedia-pythagoras.html | `https://ko.wikipedia.org/w/index.php?title=피타고라스_정리&oldid=41768717` | CC BY-SA 4.0 | Korean, `lang` facts, detection sample without chrome |
| mdn-details-element.html | MDN, `/en-US/docs/Web/HTML/Reference/Elements/details` | CC BY-SA 2.5 (prose), CC0 (code) | `details`, `time`, `aside`, code examples |
| govuk-highway-code.html | `https://www.gov.uk/guidance/the-highway-code` | Open Government Licence v3.0 | JSON-LD Article and BreadcrumbList, Open Graph, `govuk:*` dates, forms, main |
| whatwg-tables.html | `https://html.spec.whatwg.org/multipage/tables.html` (commit pinned) | CC BY 4.0 | example tables with captions, spans, `thead`; dense in-page anchors |
| w3c-blog-post.html | the spike's W3C blog post | W3C Document License | `article`, `time`, `abbr`, Open Graph, Twitter |
| w3c-wai-forms-validation.html, w3c-wai-forms-grouping.html | W3C WAI tutorials | W3C Software and Document License | required, pattern, types, min and max, fieldset groups, radio groups, `optgroup` |
| schemaorg-microdata-blogposting.html | the spike's derived file from the schema.org examples | CC BY-SA 3.0 | microdata items, nested `itemscope` |
| rust-book-chapter.html | `https://doc.rust-lang.org/book/` one chapter (mdBook output) | MIT OR Apache-2.0 | `language-rust` code classes, nav and sidebar chrome |
| aozora-botchan.html | Aozora Bunko, Natsume Soseki "Botchan" HTML edition | public domain text; Aozora Bunko allows free redistribution of such files (the builder checks the file's own terms) | Shift_JIS declared by `meta`, Japanese ruby, `lang` |
| a page with DPUB-ARIA footnotes (chosen by the builder, for example a Standard Ebooks single-page HTML edition) | standardebooks.org | CC0 1.0 | `doc-noteref`, `doc-endnotes`, back links (15) |
| html5lib-tests encoding and tree-construction cases | `https://github.com/html5lib/html5lib-tests` (commit pinned) | MIT | the encoding prescan (5) and the sink on hard parse cases |
| WPT encoding sniffing, microdata and declarative shadow DOM tests (a selection) | `https://github.com/web-platform-tests/wpt` (commit pinned) | BSD-3-Clause | 5, 6.4, 13.5 |
| Fixtures built in code | | | MHTML in Chrome form (`Saved by Blink`, quoted-printable root, base64 pictures, a frame part) and in Word form (no `From`); a page saved as "complete" with a `_files` folder and the `saved from url` comment (its pictures must stay local, not become remote addresses); a SingleFile-style page with `data:` pictures and a spacer; an XHTML page with an XML declaration and self-closing `a`; an XHTML page that is not well-formed; a legacy charset declaration on UTF-8 bytes; a layout-table page; declarative shadow root with slots; empty custom elements; a closed `dialog`; a Next.js data block; a frameset; `iframe srcdoc`; password and hidden values; the hostile pages of section 21; a Markdown README with balanced and unbalanced HTML blocks (23); an SVG file and an XSLT file with `<html>` in the first kilobyte (must not be HTML); a Markdown file starting with `<p align="center">` (must stay Markdown) |

Not used: MDN's live pages without a pinned copy (they change; the copy is pinned by hash),
any page under a non-commercial or unclear licence, any page saved from a logged-in session,
and private pages (engram "Rezzer Private Test Documents Stay Local").

Tests, as in the core design: fact tests per corpus file (title and its source, dates and
sources, landmarks moved, tables with spans and layout tables, form fields with groups and
withheld values, entities and edges, links and broken anchors, pictures and their kinds,
languages, encoding and its evidence, losses), golden model JSON and Markdown snapshots,
html-to-markdown-rs as a black-box text comparison on the corpus (differences explained in
the test, never a dependency of the binary), unit tests in htmlparts and mhtmlparts against
their own API, hostile tests per cap, the detection cases of 4.2 as unit tests in
rezzer-detect (including every existing detection test unchanged), the EPUB corpus unchanged
after the htmlparts additions, and the Markdown corpus diff of call 51 reviewed line by line.

## 29. Follow-ups (not in this work)

- Reading files next to the input (a saved page's `_files` folder), if Jordi changes the
  rule for all readers (4.4)
- Safari web archives (plist), WARC as an archive format
- `iframe srcdoc` and MHTML frame parts as nested documents
- RDFa (vocab, typeof, property) as entities
- Unbalanced HTML across Markdown blocks, and inline HTML tags beyond `br` and `img`, in the
  Markdown reader
- A marked main-content guess for pages without landmarks, if real pages show the need: it
  would be its own region kind ("Rezzer's guess"), never a move or a drop
- MathML to LaTeX (the converter EPUB and OMML share), after 0.2.0
- Mail (EML, MBOX) on the same mhtmlparts and mail-parser layer, with HTML parts through
  rezzer-html

## 30. Rezzer's calls (for Jordi to check)

1. Built on main after the EPUB work merges; htmlparts, rezzer-html, the languages facet and
   the shared enrich and renderer pieces are reused, not redesigned (base note)
2. Detection by a prolog walk: the DOCTYPE or the first element decides; `head` or `body`
   first is Likely HTML; any other first element is not HTML by this rule (4.2)
3. An MHTML check before the mail check, on `multipart/related` with an HTML root mark
   (4.2)
4. Safari web archives detected by magic and key, not read in 0.2.0 (revised by call 61:
   no reader claims them) (4.2, 4.6)
5. New format ids `Mhtml` and `Webarchive` (revised by call 61) (4.2)
6. xml5ever only with an XHTML root and XML evidence; html5ever otherwise; fallback to
   html5ever on any XML parse error, with a loss (4.3)
7. Only the HTML file is read; the `_files` folder's files are listed by address as
   written, not read; no absolute paths in the model; confirmed by the controller for all
   readers in 0.2.0 (4.4)
8. MHTML: the root part by `start` or the first HTML part; references resolved to parts by
   `Content-Location` or `cid:`; frames listed; nesting up to 4 (4.5)
9. The WHATWG encoding sniffing order (BOM, transport, prescan, XML declaration, UTF-8,
   detector) and its label rules (5)
10. A declared legacy encoding on bytes that are valid multi-byte UTF-8 is read as UTF-8 with
    a loss; otherwise the declaration wins (5)
11. Title order: title element, `og:title`, first `h1`, MHTML subject, file name; site
    suffixes kept; `title_from` as call 63 says (6.1)
12. Source address only from save records (MHTML, saved-from comment, SingleFile); canonical
    separate; `downloaded_from` unchanged; userinfo removed, query kept (6.2)
13. JSON-LD read in compact form only, contexts never fetched, entities and relations from
    `@type` objects (6.3)
14. Microdata by the WHATWG model, own walker, `itemref` with a visited set (6.4)
15. RDFa not read beyond Open Graph; a loss only when `vocab` or `prefix` is present (6.5)
16. The source order for authors, dates, description and keywords; addresses are never
    author names; date disagreements shown as facts (6.6)
17. Main content only from `main` and landmark roles; no density or class-name guessing; no
    dom_smoothie (7, 22)
18. html5ever with `scripting_enabled` false (also for EPUB's HTML path), declarative shadow
    roots allowed, input fed in 64 KiB chunks (8.1)
19. `time` and `data` machine values kept in parentheses when they differ from the text
    (8.2)
20. No outline facet from headings (8.2)
21. Code language only from a `language-*` class (8.3)
22. Table header columns and differing sort keys as facts, not written into the table (9.1)
23. Layout tables only on `role=presentation` or `none`, or no data marks plus block
    structure in a cell; unwrapped into blocks (9.2)
24. HTML form controls fill the existing `FormField` facet and the `### Form` table (10.1)
25. Field anchors `field:form<k>/<name>`, numbered on repeats (10.1)
26. `FormField.group` from `fieldset` legends (10.1)
27. Password and hidden field values withheld, with their length and a loss; confirmed by
    the controller (10.4)
28. Own RFC 3986 resolver with the WHATWG resolution quirks; no `url` crate; base from
    `base href` or MHTML only, never from the saved-from address; resolved address in the
    link, the written href in the facet (11.1)
29. Element anchors `id:<id>` (also for `a name`), apart from Rezzer's reserved names;
    only targets of links get anchors; `#top` without an element is the top; broken anchors
    counted (11.2)
30. Link statistics and a capped link list in the facet; no link graph (11.3)
31. Pictures: `src` first, `srcset` and `picture` sources listed, `data-*` lazy attributes
    not read; decorative and math fallback pictures do not need vision (12.1)
32. Spacers (2 pixels or less by their own header) and remote 1 by 1 pictures counted, not
    extracted (12.2)
33. `math` is never hidden; its fallback picture with equal TeX is de-duplicated; MediaWiki
    display wrappers removed (12.4)
34. Frames, objects and embeds listed, never loaded; `srcdoc` and MHTML frame parts not read
    in 0.2.0 (12.6)
35. Inline script and data block text is not kept (type, `src`, size only); data blocks are
    not scripts; JSON-LD is read; confirmed by the controller, and made shared by call 57
    (13.1)
36. `noscript` read as content (13.3)
37. Declarative shadow roots read with slot assignment; unslotted children treated as hidden
    (13.5)
38. Source comments left out and counted, no loss (13.7)
39. CSS hidden check as EPUB plus the browser's default hidden elements; `hidden=until-found`
    kept; skip-link targets and `noscript` never hidden (14)
40. Footnotes only when marked by DPUB-ARIA or `epub:type`; Wikipedia references stay links
    (15)
41. Reading order is document order, main content first; no CSS layout; positioned elements
    counted in a loss (16)
42. Language marks as EPUB; `Content-Language` as a document source; enrich's sample skips
    the chrome; the main content's mark and `properties.language` as call 60 says (17)
43. Partial only when content the page shows is missing; caps as call 64 says (18)
44. An HTML branch in enrich's overview from the `page` facet; parts as call 59 says (19.2)
45. An `### Entities` part of the Logic section with a table and the entities graph (19.3)
46. `MODEL_VERSION` stays 1: new format ids, the `page` facet, `FormField.group`,
    `Source.mime` (also in the cache key); no new block or inline variant (20)
47. Reserved chrome anchors `chrome:outside` and `chrome:<n>`, with `main` (call 60) and
    `h:<n>` (call 59); enrich's sample rule for HTML only (20)
48. The caps of section 21, with the severities of call 64
49. Chunked parsing with budget checks between chunks against quadratic parser cases (21)
50. MHTML through mail-parser 1.0.0 behind a new `mhtmlparts` crate, with a clean-room MIME
    splitter as the fallback if the builder's checks fail (22)
51. The Markdown reader maps balanced HTML blocks, `<br>` and single `<img>` through htmlparts;
    unbalanced blocks stay code; comment blocks left out; in 0.2.0, behind `fmt-html` (revised
    by call 62) (23)
52. MCP and CLI: charset parameter kept; a clear message for web addresses; formats listed
    (24)
53. Derez unchanged (25)
54. Frontmatter: `source_url`, `source_url_from`, `canonical_url`; the save date as an
    inferred source date when the page states no date; a description template from the
    counts that are not zero (headings, not sections); `title_from` as call 63 says (26)
55. Corpus pages pinned by SHA-256 and fetch date, `oldid` as provenance; MHTML and saved
    folder fixtures built in code (28)

Revision 1, from the controller's rulings on the builder check (2026-10-28):

56. The walk corrections that follow HTML semantics are shared by EPUB and HTML: scripting
    off, `math` never hidden, `details open` gives `folded` false, the browser's default
    hidden elements with `hidden="until-found"` kept, skip-link targets and `noscript` never
    hidden; each change that moves EPUB output is its own commit (8.1, 14, 22.4)
57. Neither reader keeps inline script text (type, `src` and size only); EPUB call 30 is
    revised to match (13.1, 22.4)
58. `abbr` first use counted through a hook with the scope the reader gives (page or chapter)
    (8.2)
59. Overview parts from a third source in the shared parts branch, body headings: the `h1` and
    `h2` of the main content with reserved anchors `h:<n>`; the chrome section is the last
    part (19.2, 20)
60. The first block of the main content carries the reserved anchor `main`; a section-scope
    language mark with that anchor covers the main content; `properties.language` from
    `xml:lang` on the root when parsed as XML, else `lang` on `html` (6.1, 17, 20)
61. The variant is `Webarchive` (name `webarchive`); no reader claims a format only to fail
    it; the unsupported-format path answers, and its message and `rezzer formats` name it as
    detected, not read (4.2, 4.6, 24)
62. The Markdown inline HTML change lands in 0.2.0 behind `fmt-html` (without it, today's
    behaviour); no comment counts for Markdown; the release notes say it (23, 27)
63. `title_from` is empty when the title is the `title` element (plan 6's meaning), else it
    names the source (6.1, 26)
64. Partial only for caps that cut content the page shows (bytes, nodes, depth, fields and
    options in the body); caps on lists are Info (18, 21)

## 31. Open for Jordi

The controller answered the three open questions for now (2026-10-28); Jordi reviews the
answers later:

1. Files next to the input: every reader stays "the input only" in 0.2.0; the `_files`
   folder's files are listed by their address (call 7)
2. Secret-looking content: as the spec says. Password and hidden field values are withheld,
   inline script and data block text is not kept, everything else as written (calls 27, 35
   and 57)
3. Markdown inline HTML through htmlparts: lands in 0.2.0, and the release notes say that
   Markdown files with HTML blocks read differently (calls 51 and 62)

Still open for Jordi:

1. Whether a later release changes the rule for all readers so that files next to the input
   (a saved page's own folder) may be read, with strict limits and those files in the cache
   key

Timing: only specs are written before the 0.1.0 tag; HTML is built after EPUB merges.
