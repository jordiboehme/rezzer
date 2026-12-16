// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Bounded reading of HTML documents into a tree of facts, for untrusted files.
//!
//! # Known limits past the list caps
//!
//! A page that keeps more than about 4,090 elements open (or fills the list of open
//! formatting elements) passes the point where start tags are dropped (see [`parse_html`]).
//! No real page comes near it. Past that point the read keeps the text, but it is not the
//! tree html5ever would build:
//!
//! - The structure is approximate. Dropped elements are missing, and their text goes into
//!   the element that is open at that moment.
//! - An end tag that does not match the last dropped start tag reaches html5ever and may
//!   close an element that was kept. For example, `</span>` can close a kept `span` that
//!   html5ever would have left open inside a dropped `div`.
//! - A dropped `svg` or `math` is skipped up to its own end tag. Rezzer does not model how
//!   an HTML tag such as `<p>` or `<div>` ends SVG or MathML content early, nor the HTML parts
//!   inside it (`foreignObject`, `desc`, `title`). Content after such a tag is skipped and
//!   counted in [`CapHit::skipped`]. Inside a skipped `template`, a `style` or `script` under
//!   such an HTML part does not switch the tokenizer, so the skip can end early and the rest
//!   of the inert template content is read as text.
//! - A dropped `template`, `svg` or `math` that is never closed skips everything to the end
//!   of the text. These bytes are counted in [`CapHit::skipped`].
//!
//! Each of these is named in [`ParseFacts::cut`] by a [`CapHit`] with the place where the
//! dropping began.

#![forbid(unsafe_code)]

mod css;
mod encoding;
mod forms;
mod head;
mod hidden;
mod jsonld;
mod landmarks;
mod microdata;
mod page_ids;
mod parse;
mod probe;
mod prolog;
mod provenance;
mod scan;
mod sink;
mod tree;
mod url;
mod walk;
mod work;
mod xml;
mod xmlscan;

pub use css::{
    CSS_BYTES_PER_CHECK, CssFacts, HideCheck, StyleSheet, decode_css, inline_style_hides,
    sheet_end, style_sheet,
};
pub use encoding::{
    Decoded, EncodingFrom, EncodingNote, Sniffed, charset_param, decode, prescan, sniff,
};
pub use forms::{Forms, HControl, HForm, forms};
pub use head::{Head, HeadLinkRaw, WITHHELD, address_form, head};
pub use hidden::{Hidden, ScopedSheet, frameset_page, hidden, hidden_with};
pub use jsonld::{HEntity, HValue, JsonLd, json_ld, schema_term};
pub use landmarks::{LABEL_CHARS, LABEL_READ, LABEL_TARGETS, LandmarkKind, Landmarks, landmark};
pub use microdata::{MICRODATA_VALUE_CHARS, MICRODATA_VALUE_NODES, Microdata, microdata};
pub use parse::{
    ParseFacts, Parsed, ParserUsed, WORK_ALLOWANCE, parse_fragment, parse_html, parse_page,
    token_work_bound,
};
pub use probe::{Probe, parser_steps, probe, xml_parser_steps};
pub use prolog::{PROLOG_BYTES, Prolog, prolog, wants_xml};
pub use provenance::{Provenance, SingleFile, provenance};
pub use tree::{DataCut, Element, NodeId, NodeKind, Ns, Tree};
pub use url::{
    Base, DataUrl, DataUrlError, Unusable, data_url, decode_data_url, fragment, host, host_invalid,
    login_in_relative_path, login_in_relative_path_with, needs_base, resolve, resolve_checked,
    resolve_checked_with, resolve_with, same_document, scheme, stored_href, stored_written_href,
    stored_written_href_with, without_userinfo,
};
pub use walk::{
    ControlMap, ControlRef, ENDNOTES_CLIMB, HBlock, HCell, HInline, HPicture, HTable, Listed,
    MAX_CUSTOM_NAME_BYTES, MAX_CUSTOM_NAMES, MAX_REL_WORD_BYTES, MAX_REL_WORDS, NoteMark, SvgFacts,
    SvgFile, WRAPPER_DEPTH, WRAPPER_SIBLINGS, WalkFacts, WalkOptions, Walked, clean_svg,
    shows_nothing, walk,
};
pub use work::work_steps;
pub use xml::xml_token_work_bound;

/// The caps on what one page may make Rezzer build. HTML is untrusted: every cap stops growth
/// where it is reached and is reported in [`ParseFacts::cut`] as a [`CapHit`]; nothing panics
/// and nothing grows past a cap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caps {
    /// Nodes in the tree, the document and template contents included (the document is always
    /// there). Reason: the largest real pages (long single-page manuals, SingleFile saves)
    /// have a few hundred thousand nodes; a million keeps them whole and bounds the memory of
    /// a hostile page to some hundred MiB. At the cap the tree is frozen as it is: later
    /// nodes, text and moves are dropped. Reason for freezing instead of dropping only the new
    /// nodes: html5ever moves kept nodes into elements it makes later (misnested formatting),
    /// so a dropped target would orphan kept text, and text after a gap would join text
    /// before it. Frozen, the kept text is an in-order prefix of the page's text.
    pub max_nodes: usize,
    /// Depth of a node below the document (the document is 0, `html` 1, `body` 2). Reason:
    /// the core depth limit of Rezzer; real pages stay below 64, and every later walk may
    /// rely on this bound. Deeper content becomes children of the deepest allowed element
    /// (its ancestor at `max_depth - 1`), in document order, with its text kept. This is done
    /// in one pass after the build, as html5ever moves whole subtrees. A value
    /// below 1 is read as 1.
    pub max_depth: u32,
    /// Attributes kept per element; the first ones in source order are kept. Reason: real
    /// elements carry a few dozen at most (framework pages with many `data-` attributes);
    /// 256 keeps them all and bounds the work of the attribute lookups per element.
    pub max_attrs: usize,
    /// Bytes of one attribute name or value. Reason: real values (a long `style` or
    /// `srcset`, JSON in a `data-` attribute) stay well below 1 MiB. A longer attribute is
    /// dropped, not cut: a cut address or value would be a wrong value.
    pub max_attr_bytes: usize,
    /// Bytes of a `src`, `href`, `srcset`, `data` or `poster` value holding a `data:` URL.
    /// Reason: pages saved as one file (SingleFile) carry every picture inline; equal to the
    /// MHTML part cap, so an inline picture may be as large as a picture part.
    pub max_data_url_bytes: usize,
    /// Bytes fed to html5ever between two calls of the `tick` callback, cut at a character
    /// boundary. Reason: the parser's own work can grow faster than the input on hostile
    /// nesting; at 64 KiB the caller checks its time budget and stop flag often enough while
    /// the cost per call stays negligible. A value below 1 is read as 1, a value above 1 GiB
    /// as 1 GiB (html5ever's text buffers hold at most 4 GiB). Pieces also end where the
    /// tree builder decides the tokenizer's state (after a `script`, `style`, `title` or
    /// similar start tag, before `<![CDATA[`). The work allowance for a piece is granted
    /// when it is fed, so for a page near [`Caps::max_work_per_byte`] the point where the
    /// work cap freezes the tree depends on this size; a page under every cap reads the same
    /// with any size.
    pub chunk_bytes: usize,
    /// Attributes in one tag, counted by a byte pre-scan before html5ever's tokenizer sees
    /// the tag. The tokenizer compares each attribute name with all earlier ones, so a tag
    /// with k attributes costs about k * k / 2 steps before any token reaches Rezzer. Over
    /// the cap, nothing from that tag on is fed (`CapHit "tag_attrs"`). Reason: an attribute
    /// takes at least 2 bytes, so a tag at the cap of 256 costs at most 32,896 checks for at
    /// least 512 bytes, about the 64 steps per byte of the work cap: even a page of such tags
    /// stays within it. Real tags have a few dozen attributes at most; the value equals
    /// `max_attrs`.
    pub max_tag_attrs: usize,
    /// Attributes passed on per formatting start tag (`a`, `b`, `big`, `code`, `em`, `font`,
    /// `i`, `nobr`, `s`, `small`, `strike`, `strong`, `tt`, `u`), the first ones kept
    /// (`CapHit "formatting_attrs"`). Reason: html5ever keeps these tags in its list of
    /// active formatting elements, copies their attributes each time it reopens one and
    /// clones and sorts them when it compares two; real formatting tags carry a few
    /// (`href`, `title`, `class`, `style`, `rel`), 16 keeps them all.
    pub max_formatting_attrs: usize,
    /// Total attribute bytes passed on per formatting start tag; attributes that would go
    /// over are dropped (`CapHit "formatting_attr_bytes"`). Reason: bounds the cost of each
    /// reopening and comparison to a constant; real links and their titles stay well below
    /// 4 KiB (long tracking addresses are about 1 to 2 KiB). Other elements keep the general
    /// caps, so an `img` with a large `data:` picture is read whole.
    pub max_formatting_attr_bytes: usize,
    /// Work steps per byte fed, on top of [`WORK_ALLOWANCE`]: the sink's calls and child
    /// scans (see [`work_steps`]), 8 steps per attribute byte it copies, and html5ever's own
    /// counter of elements visited in its list walks and of attributes and attribute bytes
    /// compared (see
    /// [`parser_steps`] and [`parse_html`]). Reason, measured 2026-11-24: the ten real pages
    /// of the web-text spike corpus (GOV.UK, MDN, W3C, WHATWG, schema.org and three Wikipedia
    /// articles, 3 KB to 2.2 MB) peak at 6.3 steps per byte (Wikipedia, mostly the attribute
    /// copy charge). Deep pages from real life cost more, because html5ever walks the open
    /// elements for every list item and paragraph: a Hacker News like page in 8 nested tables
    /// takes 4.2, a data table under 150 divs 1.9, links in table cells under 100 divs 2.7, a
    /// list of 5,000 links under 200 divs 16.9 and under 250 divs 20.2 (the depth cap is 256).
    /// 64 is three times the deepest of these, so only pages whose work grows faster than
    /// their bytes reach it; a wrong freeze loses content, while a higher cap only costs
    /// linear time.
    pub max_work_per_byte: u64,
    /// Elements on html5ever's stack of open elements. Once the stack plus the formatting list
    /// plus 6 would pass the cap, the gate drops start tags (all but those of void elements and
    /// of raw text elements such as `script`), so the text after them flows into the current
    /// element; `CapHit "open_elements"` names the first dropped tag and the count. If the
    /// stack still passes the cap (the gate checks before every token), no further token
    /// reaches the tree builder, the tree is frozen as it is and the hit records where the
    /// reading stopped. Reason: html5ever walks and shifts this stack inside one token (the
    /// adoption agency removes nodes from the middle of it one by one), so its length bounds
    /// the work of one token ([`token_work_bound`]); the work cap is checked only between
    /// tokens. Measured 2026-11-24: the ten real pages of the web-text spike corpus peak at 31
    /// (Wikipedia), the deep pages from real life cited at [`Caps::max_work_per_byte`] at 257
    /// (data and link tables under 250 divs, near the depth cap). 4096 is 16 times that. A
    /// broken page that leaves one `div` open per item keeps its text past the cap; with
    /// about 200 bytes per item the work cap stops such a page near 4,900 items anyway (scope
    /// walks over the deep stack). Higher costs more per token: the bound grows with the square
    /// of this value.
    pub max_open_elements: usize,
    /// Entries in html5ever's list of active formatting elements, markers included. When the
    /// list is full, the gate drops the start tags that add to it (formatting elements and the
    /// marker elements `td`, `th`, `caption`, `object`, `applet`, `marquee`, `template`) and
    /// records `CapHit "formatting_entries"`; a list longer than the cap would stop the reading
    /// like [`Caps::max_open_elements`]. Reason: html5ever
    /// walks this list for every reopened element, every adoption agency step and every new
    /// formatting tag (the Noah's Ark check compares the tag with each entry), so its length
    /// bounds the work of one token too. Measured 2026-11-24: the spike corpus peaks at 4,
    /// the deep pages at 10 (a Hacker News like page in 8 nested tables: one marker per open
    /// cell). 256 is 25 times that, room for old pages that never close their `font` tags.
    /// Only hostile pages fill it: distinct formatting tags left open, or `object` markers
    /// that a table leaves behind.
    pub max_formatting_entries: usize,
    /// Pieces of text html5ever holds back in a table, where text is not allowed (its "in table
    /// text" mode). Checked like [`Caps::max_open_elements`] (`CapHit "pending_table_text"`).
    /// Reason: html5ever stores these pieces without work and the next tag or comment inserts
    /// them all, each with a walk over the stack, so their number bounds the work of that one
    /// token ([`token_work_bound`]). The tokenizer starts a new piece at every newline,
    /// character reference and NUL, so one line of text with two entities is about 6 pieces.
    /// Measured 2026-11-24: the ten real pages of the web-text spike corpus peak at 2
    /// (whitespace between table tags, MDN and Wikipedia), the deep pages cited at
    /// [`Caps::max_work_per_byte`] and an e-mail like page in 10 nested tables at 0. A broken
    /// page with a text of 300 lines straight in a table (a lost `<td>`), each line with two
    /// entities, holds back 1,802 pieces, and 1,000 such lines 6,003. 8192 keeps about 1,360
    /// such lines; a page that holds back more without a single tag is hostile or very broken.
    /// A higher cap costs the bound linearly: about 39,000 steps per piece with the default
    /// caps.
    pub max_pending_table_text: usize,
    /// Bytes of a namespace prefix on the XML path ([`parse_page`]): the prefix of a tag or
    /// attribute name, and the name a tag declares with `xmlns:NAME`. xml5ever compares
    /// prefixes as strings in every namespace scope it searches, so this bounds the work of
    /// one lookup ([`xml_token_work_bound`]). A longer prefix stops the XML read as one XML
    /// error (`CapHit "xml_prefix_bytes"`) and the page is read with html5ever, which has no
    /// namespaces. Reason, measured 2026-11-24: the prefixes the specs and editors use are
    /// short. Spec prefixes: EPUB 3 and OPF `epub` (4), `opf` (3), `ssml` (4), Dublin Core
    /// `dc` (2) and `dcterms` (7), SVG `svg` (3) with Inkscape's `inkscape` (8) and Sodipodi's
    /// `sodipodi` (8), MathML `m` and `mml` (3), XLink `xlink` (5), RDF `rdf` (3) and `rdfs`
    /// (4), XHTML `xhtml` (5). Declared in the XML of the spike corpus's 6 EPUBs and its
    /// LibreOffice and Microsoft Office files (EPUB, ODF, OOXML): the longest is ODF's
    /// `presentation` (12), then `officeooo` (9), `dcmitype`, `manifest`, `tableooo` and
    /// `w16sdtdh` (8). 32 is more than twice the longest, and the bound of one token grows
    /// linearly with it.
    pub max_xml_prefix_bytes: usize,
    /// Bytes of an encoding label kept in an [`EncodingNote`]. Reason: every label of the
    /// WHATWG Encoding standard is under 20 bytes, so a longer one is not a label; 64 keeps
    /// any near miss readable and bounds what a hostile page can put into a note. A cut
    /// label is only for the note; the encoding is never chosen from it.
    pub max_label_bytes: usize,
    /// Bytes of one style sheet that the scanner reads (`CapHit "css_bytes"`; the rest is
    /// not read). Reason: real sheets are tens of KiB, the largest bundled ones a few MiB;
    /// 8 MiB keeps them whole and bounds the work.
    pub max_css_bytes: usize,
    /// Style rules the scanner reads and hiding selectors it keeps, each counted against this
    /// cap (`CapHit "css_rules"`; the scan stops there). Reason: big sites ship some thousand
    /// rules; 50,000 is ten times a very large bundle and bounds the index to a few MiB.
    pub max_css_rules: usize,
    /// Levels of `@import` that are followed through parts of an archive. Reason: real
    /// sheets import one or two levels; 4 leaves room and ends chains (the reader also
    /// never follows a sheet twice).
    pub max_import_depth: u32,
    /// Nesting depth of blocks and brackets the style scanner tracks (`CapHit "css_depth"`).
    /// Reason: real sheets nest a few levels (`@media` in `@supports`, a function in a
    /// function); 32 is about eight times that and bounds the scanner's stack. Deeper blocks
    /// are skipped; deeper brackets are matched by count.
    pub max_css_depth: u32,
    /// Class and attribute tests in one compound selector of a style sheet (`CapHit
    /// "css_parts"`; a compound over it is not read). Reason: real compounds hold a few
    /// (`.btn.btn-primary[disabled]`); 16 is several times that, and the cost of testing a
    /// candidate rule against an element grows with it.
    pub max_css_parts: usize,
    /// Rules the style scanner keeps under one index key (`CapHit "css_bucket"`; the rest of
    /// that bucket are not applied and count as unmatched hiding rules). Reason: matching an
    /// element tests every rule under the element's keys, so the bucket size bounds the work
    /// per element. Real sheets put a handful of hiding rules under one key (`.hidden`,
    /// `[hidden]`, `a`), while thousands under one attribute name (`[href^=...]` x 40,000)
    /// are hostile; 256 is a round bound well above a handful, and keeps the checks per
    /// element at a few hundred. (Not measured on a corpus: the hiding rules of real pages
    /// are few.)
    pub max_css_bucket: usize,
    /// Class words and attribute names of one element that a style sheet looks up (`CapHit
    /// "css_keys"`; the rest are not looked up and are counted in the answer). Reason: real
    /// elements carry a few classes and a few attributes (a utility-class page has up to
    /// about 30 classes); 64 is twice that, and each key can reach a full bucket, so this
    /// bounds the work of one element together with [`Caps::max_css_checks`].
    pub max_css_keys: usize,
    /// Checks (keys looked up plus rules tested) for one element against a style sheet
    /// (`CapHit "css_checks"`). An element that reaches it is reported as "hiding not
    /// checked", never as visible. Reason: the bucket cap bounds one bucket (256 rules), not
    /// the buckets an element reaches; 2,048 is ten times the checks of an ordinary element
    /// with two full buckets (about 520) and costs a few microseconds. The bucket number 256
    /// is a round bound, not measured on a corpus; the measure task checks it against the
    /// hiding rules per key of the corpus pages. An element that reaches the cap costs about
    /// 50 microseconds, so a page of N elements costs at most N times that: the caller
    /// charges the checks of each element to its work budget, not once per page.
    pub max_css_checks: usize,
    /// The largest `colspan` of a table cell; a larger one is clamped to it. Reason: the HTML
    /// standard's own clamp (1,000), which browsers apply, so a cell spans what a browser
    /// shows. The walk never builds a grid of span slots: its work is linear in the cells, and
    /// the size of a table is bounded by [`Caps::max_nodes`] only.
    pub max_col_span: u32,
    /// The largest `rowspan` of a table cell; a larger one is clamped to it, and every span
    /// ends at the end of its row group (`rowspan=0` runs to it). Reason: the HTML standard's
    /// own clamp (65,534), which browsers apply. It is a span clamp, not a table size: a table
    /// of 70,000 rows is kept whole.
    pub max_row_span: u32,
    /// Entries in the page's link list. Reason: the spec's own cap (11.3). Real pages have a
    /// few hundred to a few thousand links (a long Wikipedia article about 3,000, an index or
    /// a sitemap page some tens of thousands); 100,000 keeps those whole and bounds the facet
    /// to some ten MiB. Links over it are counted, not listed, and a loss says so.
    pub max_links: usize,
    /// In-page links the reader checks against the ids of the page. Reason: each check is a
    /// map lookup, linear in the links; 1,000,000 equals [`Caps::max_nodes`], so a page cannot
    /// hold more `a` elements than that, and the cap only ends a flood the node cap would
    /// also stop. Links over it are counted unchecked, written as text, and a loss says so.
    pub max_internal_links: usize,
    /// Bytes of one address (written or resolved) in the link list. Reason: browsers stop at
    /// 2 KiB to 64 KiB; 8 KiB keeps every real address, and a hostile page cannot copy a
    /// megabyte per link into 100,000 entries. A longer address is not cut (a cut address is
    /// a wrong address): the link is counted with the unlisted ones.
    pub max_link_bytes: usize,
    /// Bytes of all the addresses one page stores in its body, added up in page order: link
    /// targets, quote cites and picture addresses, each counted with its length plus a fixed
    /// cost for the string that holds it (see the reader). Once an address would pass the
    /// total, it and every later one
    /// is not stored (the text stays) and a loss counts them. Reason: each relative address
    /// copies the base, up to [`Caps::max_link_bytes`], so a few megabytes of short links on a
    /// long base would make the reader hold gigabytes (330,000 links on an 8 KiB base: 2.7 GB);
    /// a cap per address does not help, the sum does. Real pages store a few hundred KiB (a
    /// long Wikipedia article: about 3,000 links of about 100 bytes) and an index or sitemap
    /// page some MiB (50,000 links of 100 bytes: 5 MB); 16 MiB keeps those whole, three times
    /// over, and is the most a page can make the body hold in addresses.
    pub max_address_bytes: usize,
    /// Bytes of all the captions one page gives its pictures' assets, added up in page
    /// order. Each asset holds its own copy of its caption, so one long figure caption over
    /// many distinct pictures would be held once per picture (1,600 pictures and a 1 MB caption:
    /// 1.6 GB). Past the total a caption is left off its asset (the caption paragraph in the
    /// text stays) and a loss counts them. Reason: real pages caption a picture with a sentence
    /// or two; 16 MiB keeps thousands of long captions whole and, as
    /// [`Caps::max_address_bytes`], is the most a page can make the assets hold.
    pub max_caption_bytes: usize,
    /// Bytes of all the inline SVG pictures one page serialises into assets, added up in page
    /// order. Past the total a picture keeps its alt text, caption and drawn text, not its
    /// bytes, and a loss counts it. Reason: a serialised picture is at most a few times the
    /// markup it comes from (escaping `<` and `&` in text), and the markup is bounded by
    /// `Limits::max_markup_bytes`; without a total a page of many large inline drawings would
    /// hold their copies besides the tree. Real pages inline icons and charts of a few KiB to
    /// some hundred KiB; 16 MiB keeps hundreds of charts whole and, as
    /// [`Caps::max_caption_bytes`], is the most a page can make the assets hold of it.
    pub max_svg_bytes: usize,
    /// Entries kept in each of the page's head lists: `meta` pairs, Open Graph pairs, Twitter
    /// card pairs and head links, the first ones in document order. Reason: the spec's own cap
    /// (6.1); real pages carry a few dozen `meta` tags (a news page with every social and
    /// Highwire tag about 80), so 200 keeps them all, and a hostile page cannot make the facet
    /// hold a list per element. Entries over it are counted and a loss says so.
    pub max_meta: usize,
    /// Characters of one text value of the head (a `meta` content, the title, a link title).
    /// Reason: the spec's own cap (6); real descriptions and titles stay below a few hundred
    /// characters. A longer text is cut there and a loss counts it. An address is never cut (a
    /// cut address is a wrong address): one whose stored form is over [`Caps::max_link_bytes`]
    /// is left out. So each head list holds at most [`Caps::max_meta`] entries of at most
    /// 2,000 characters or [`Caps::max_link_bytes`] bytes each.
    pub max_value_chars: usize,
    /// `form` elements listed per page, the first ones in document order (`CapHit "forms"`).
    /// The controls of a form over the cap are not read: listed without their form they would
    /// read as controls outside any form. Reason: real pages hold a few forms (a search box,
    /// a log-in, a newsletter box); a very long admin page some hundred. 1,000 keeps those
    /// whole and bounds the form list.
    pub max_forms: usize,
    /// Form controls read per page, the first ones in document order (`CapHit "fields"`).
    /// Reason: real forms have a few dozen fields, long survey or admin pages some thousand
    /// (a table of rows with a checkbox and an input each); 10,000 keeps those whole and
    /// bounds the field list to some MiB.
    pub max_fields: usize,
    /// Options kept per page, over all `select` and `datalist` lists, the first ones in
    /// document order (`CapHit "options"`). Reason: a country list has about 250 options, a
    /// long product or time zone list some thousand; 10,000 keeps those whole, and a
    /// `select` with a hundred thousand options cannot make the reader copy them all (each
    /// is also cut at [`Caps::max_value_chars`]).
    pub max_options: usize,
    /// Bytes of one JSON-LD block (`CapHit "json_ld_bytes"`; a larger block is not read and
    /// not kept). Reason: the spec's own cap (21); real blocks are a few KiB (an article with
    /// its breadcrumbs and publisher), a large product or recipe page some hundred KiB. 4 MiB
    /// keeps those whole and bounds the parsed tree of one block to some ten MiB.
    pub max_json_ld_bytes: usize,
    /// JSON-LD blocks read per page, the first ones in page order (`CapHit "json_ld_blocks"`).
    /// Reason: the spec's own cap (21); real pages carry one to a few blocks (an article, its
    /// breadcrumbs, the site search box), 100 is far above that and bounds the work of a page
    /// of many blocks.
    pub max_json_ld_blocks: usize,
    /// Nesting depth of one JSON-LD block, counted by its brackets before serde_json parses it
    /// (`CapHit "json_depth"`; a deeper block is not read). Reason: the spec's own cap (21);
    /// real blocks nest a few levels (an article, its author, the author's organisation, its
    /// logo). serde_json's own limit is 128, so 64 keeps every block that reaches it well away
    /// from that limit, and the count stops at the first bracket past the cap, so a block
    /// nested 100,000 deep costs no more than one nested 65 deep.
    pub max_json_depth: u32,
    /// Bytes kept of one JSON-LD block that is not valid JSON (`page.json_ld_raw`, R19), cut at
    /// a character boundary. Reason: the spec's own cut (6.3); a broken block is kept so a
    /// reader can see what the page meant, and 64 KiB holds every real block whole while a
    /// page of 100 broken blocks of 4 MiB keeps at most 6.4 MiB.
    pub max_json_ld_raw_bytes: usize,
    /// Entities read per page, the first ones in page order (`CapHit "entities"`). Reason: the
    /// spec's own cap (21); a real page describes a few to some hundred things (a product list
    /// with its offers), 10,000 keeps those whole and bounds the entity list.
    pub max_entities: usize,
    /// Properties kept per entity, the first ones in the order the block writes them (`CapHit
    /// "properties"`; the others are counted in `more_properties`), and types kept per entity
    /// (`CapHit "types"`). Reason: the spec's own cap (21); a real entity has a few dozen
    /// properties, 200 keeps them all and bounds one entity.
    pub max_properties: usize,
    /// Bytes of all the text the page's entities hold, added up in page order: each type, id,
    /// name, property key and text value with its length plus 40 bytes for the string that
    /// holds it (`CapHit "entity_bytes"`; past it a property is counted in `more_properties`,
    /// a type, id or name is left out). Reason: every value holds its own copy of its key, so
    /// 10,000 entities of 200 values under one key of 2,000 characters would hold 4 GB from
    /// some 24 MB of blocks, inside every other cap. Real pages hold a few KiB to some hundred
    /// KiB of structured data; 16 MiB keeps them whole many times over and, as
    /// [`Caps::max_address_bytes`], is the most a page can make the entities hold.
    pub max_entity_bytes: usize,
    /// Microdata items read per page, in the order they are reached (`CapHit "items"`; an item
    /// over it is no entity, and a property whose value it is gives no value). Reason: the
    /// spec's own cap (21), equal to [`Caps::max_entities`] for JSON-LD: a real page marks up
    /// a few to some hundred things (a product list with its offers and ratings), 10,000 keeps
    /// those whole and bounds the item list.
    pub max_items: usize,
    /// Elements one microdata item reaches through its `itemref` (each element below a named
    /// one counted; `CapHit "itemref_steps"`; the rest of what the references reach is not
    /// read, the item's own elements still are). Reason: the spec's own cap (21); real pages
    /// point `itemref` at a few small blocks (a shared author box, a price), while every item
    /// of a page may name the same large element, so without a cap the work would be the items
    /// times that element. 1,000 keeps real references whole. It bounds the crawl through
    /// `itemref`; the text the item reads is bounded by [`Caps::max_item_text_nodes`], so one
    /// item costs at most this plus that beyond its own elements, and a page at most
    /// [`Caps::max_items`] times that sum besides one pass over its elements.
    pub max_itemref_steps: usize,
    /// Nodes one microdata item reads for the text of all its values together (`CapHit
    /// "item_text_nodes"`; a value past it keeps what was read, or is left out when nothing
    /// was). Each value also stops at `MICRODATA_VALUE_NODES`, and a text read in full is
    /// read once per page, so items that share an element through `itemref` do not read it
    /// again. Reason: nested `itemprop` elements each read the text below them, so without a
    /// total one item of 200 nested properties reads the same subtree 200 times, and through
    /// `itemref` every item of a page could do so again. Real items have a few text values of
    /// a few nodes each; 8,192 is four values of the full budget. With it, one item costs at
    /// most [`Caps::max_itemref_steps`] plus this in its crawl through `itemref` and its text,
    /// and a page at most [`Caps::max_items`] times that, besides one pass over its own
    /// elements.
    pub max_item_text_nodes: usize,
}

impl Default for Caps {
    fn default() -> Self {
        Self {
            max_nodes: 1_000_000,
            max_depth: 256,
            max_attrs: 256,
            max_attr_bytes: 1 << 20,
            max_data_url_bytes: 64 << 20,
            chunk_bytes: 64 << 10,
            max_tag_attrs: 256,
            max_formatting_attrs: 16,
            max_formatting_attr_bytes: 4 << 10,
            max_work_per_byte: 64,
            max_open_elements: 4096,
            max_formatting_entries: 256,
            max_pending_table_text: 8192,
            max_xml_prefix_bytes: 32,
            max_label_bytes: 64,
            max_css_bytes: 8 << 20,
            max_css_rules: 50_000,
            max_import_depth: 4,
            max_css_depth: 32,
            max_css_parts: 16,
            max_css_bucket: 256,
            max_css_keys: 64,
            max_css_checks: 2048,
            max_col_span: 1_000,
            max_row_span: 65_534,
            max_links: 100_000,
            max_internal_links: 1_000_000,
            max_link_bytes: 8 << 10,
            max_address_bytes: 16 << 20,
            max_caption_bytes: 16 << 20,
            max_svg_bytes: 16 << 20,
            max_meta: 200,
            max_value_chars: 2_000,
            max_forms: 1_000,
            max_fields: 10_000,
            max_options: 10_000,
            max_json_ld_bytes: 4 << 20,
            max_json_ld_blocks: 100,
            max_json_depth: 64,
            max_json_ld_raw_bytes: 64 << 10,
            max_entities: 10_000,
            max_properties: 200,
            max_entity_bytes: 16 << 20,
            max_items: 10_000,
            max_itemref_steps: 1_000,
            max_item_text_nodes: 8_192,
        }
    }
}

/// A cap that was reached while reading one page. Each cap is recorded once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapHit {
    /// The cap: `"nodes"`, `"depth"`, `"attrs"`, `"attr_bytes"`, `"data_url_bytes"`,
    /// `"tag_attrs"`, `"formatting_attrs"`, `"formatting_attr_bytes"`, `"work"`,
    /// `"open_elements"`, `"formatting_entries"`, `"pending_table_text"` or
    /// `"xml_prefix_bytes"` (the XML read stopped at a longer prefix and the page was read as
    /// HTML; `value` is the prefix's length).
    pub cap: &'static str,
    /// What the page asked for. For `"nodes"` the number of nodes the whole page would have
    /// made (text after the cap counted once per run of text); for `"depth"` the deepest
    /// depth; for the attribute caps the largest count or length seen (for `"tag_attrs"` the
    /// count where the scan stopped); for `"work"` the steps spent when the gate closed; for
    /// `"open_elements"`, `"formatting_entries"` and `"pending_table_text"` the longest length
    /// seen when a start tag was dropped or the gate closed (below `max` when start tags were
    /// only dropped).
    pub value: u64,
    /// The cap's value; for `"work"` the steps allowed for the bytes fed at that point.
    pub max: u64,
    /// Where the loss from this cap begins, as a byte offset into the text: the first start tag
    /// dropped near a list cap, or else the first byte whose content reached no tree when the
    /// reading stopped (`"work"`, `"open_elements"`, `"formatting_entries"`,
    /// `"pending_table_text"`, `"tag_attrs"`). `None` for the caps that cut in place without
    /// a position (the attribute caps, `"nodes"`, `"depth"`). The offset is where html5ever's
    /// tokenizer had read to, so it is exact to about one token.
    pub at: Option<u64>,
    /// Bytes at the end of the text that reached no tree because the reading stopped at this
    /// cap: the stop is at the text's length less this. 0 when the reading went on (start tags
    /// near a list cap were dropped and the text after them kept). When tags were dropped
    /// first, the stop comes after [`CapHit::at`].
    pub unread: u64,
    /// Start tags dropped near [`Caps::max_open_elements`] or
    /// [`Caps::max_formatting_entries`], so the text after them flows into the current element
    /// (see [`parse_html`]); 0 for every other cap.
    pub dropped: u64,
    /// Bytes skipped with a dropped `template`, `svg` or `math` start tag: its content up to
    /// its matching end tag (or the end of the text) is read by no tree, because without the
    /// container it would become live HTML text. A named loss inside the text, not counted
    /// in [`CapHit::unread`]; 0 for every other cap.
    pub skipped: u64,
}

/// Records a cap hit once per cap, keeping the largest value, so the list stays as short as
/// the list of caps.
pub(crate) fn record(cut: &mut Vec<CapHit>, cap: &'static str, value: u64, max: u64) {
    record_at(cut, cap, value, max, None, 0, 0, 0);
}

/// Records a cap hit with the place of its loss: the first offset is kept, the unread bytes
/// are the largest seen, and the dropped tags and skipped bytes add up.
#[allow(
    clippy::too_many_arguments,
    reason = "one argument per field of the hit"
)]
pub(crate) fn record_at(
    cut: &mut Vec<CapHit>,
    cap: &'static str,
    value: u64,
    max: u64,
    at: Option<u64>,
    unread: u64,
    dropped: u64,
    skipped: u64,
) {
    match cut.iter_mut().find(|h| h.cap == cap) {
        Some(h) => {
            h.value = h.value.max(value);
            h.at = h.at.or(at);
            h.unread = h.unread.max(unread);
            h.dropped = h.dropped.saturating_add(dropped);
            h.skipped = h.skipped.saturating_add(skipped);
        }
        None => cut.push(CapHit {
            cap,
            value,
            max,
            at,
            unread,
            dropped,
            skipped,
        }),
    }
}
