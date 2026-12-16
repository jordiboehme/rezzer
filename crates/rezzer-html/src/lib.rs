// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Maps the facts of an HTML document into Rezzer's document model.
//!
//! [`read_body`] is the one entry point: the HTML reader calls it for a page, the mail reader
//! for an HTML body part. It runs the `htmlparts` pipeline (prolog, encoding, parse, hidden
//! check, walk), maps the neutral blocks into model blocks, says what it could not read as
//! losses and ends with one final pass over the blocks in output order.

#![forbid(unsafe_code)]

mod assets;
mod chrome;
#[doc(hidden)]
pub mod codes;
mod entities;
mod finish;
mod forms;
mod links;
mod losses;
mod map;
mod notes;
mod page;
pub mod plural;
mod sniff;
mod styles;
mod work;

#[doc(hidden)]
pub use map::{CUSTOM_NAMES_SHOWN, LINK_TIME_EVERY, LISTED_VALUE_BYTES};
#[doc(hidden)]
pub use notes::{MAX_LABEL_BYTES, MAX_MARKER_CHARS};
pub use work::work_steps;

use std::cell::Cell;

use htmlparts::WalkOptions;
use rezzer_model::LossReason;

use finish::finish;
use links::IdTargets;
use losses::Losses;

use rezzer_limits::Budget;
use rezzer_model::text::SlugState;
use rezzer_model::{Asset, Blob, Block, Embedded, FormField, Graph, Loss, Page};

use crate::plural::{count, is, its, pick, was};

/// State a caller owns across `read_body` and `read_fragment` calls, so heading slugs and
/// picture numbers stay unique in one document.
#[derive(Debug, Clone, Default)]
pub struct BodyState {
    /// Unique heading slugs handed out so far.
    pub slugs: SlugState,
    /// Pictures numbered so far.
    pub pictures: u32,
    /// `data:` links listed so far (`data link <n>`).
    pub data_links: u32,
    /// Video and audio elements listed so far (`video <n>`, `audio <n>`).
    pub videos: u32,
    pub audios: u32,
    /// Scripts, data blocks and frames met so far, by entry kind (`script <n>`, `data block
    /// <n>`, `iframe <n>` ...).
    pub listed: std::collections::BTreeMap<&'static str, u32>,
    /// The `id:`, `field:` and `table:` anchors handed out so far, with their prefixes: no
    /// later body takes one of them.
    pub anchors: std::collections::BTreeSet<String>,
    /// The footnote labels taken so far, each as `<anchor_prefix><label>` with ASCII letters
    /// lowercased (Markdown compares labels with their case folded): no later body gives one of
    /// them to a note. A caller whose document has footnotes of its own (a Markdown file)
    /// adds their labels before the first read.
    pub note_labels: std::collections::BTreeSet<String>,
    /// The slug of the last heading before the next body, in output order: the read of a
    /// fragment sets it to its own last heading, a caller sets it for headings of its own (a
    /// Markdown file's). A link in a fragment to an element before the fragment's first heading
    /// lands on it.
    pub heading_before: Option<String>,
}

/// What happens to the page chrome (navigation, header, footer, sidebars).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Chrome {
    /// The main content first, the chrome after it in sections.
    #[default]
    Move,
    /// The regions stay in place, without sections.
    Off,
}

/// A part of an archive or mail that a page refers to (a picture, a style sheet, a frame).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartRef<'a> {
    /// The id the caller lists in [`Body::used_parts`] when the part is used.
    pub id: String,
    pub media_type: String,
    pub charset: Option<String>,
    pub bytes: &'a [u8],
    /// The part's own address (`Content-Location`) as written, when it has one: a frame
    /// part is listed by it.
    pub location: Option<&'a str>,
}

/// Why a [`PartResolver`] gave no part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PartMiss {
    /// No part has this address.
    NotFound,
    /// The part exists but its bytes were not kept: it is over the part cap (`size` is its
    /// decoded size). `part` is its id, so two addresses of one part count as one part.
    Cut { size: u64, part: String },
    /// The part exists but its bytes were not kept for another reason. `part` is its id, so
    /// two addresses of one part count as one part; a part inside a multipart that was not
    /// opened has the multipart's id and its header block (`1.2/3`), so the parts of one such
    /// multipart count apart.
    Unread { why: PartCut, part: String },
}

/// Why a part that exists has no bytes, when it is not its size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PartCut {
    /// Its transfer encoding is unknown, or it does not decode.
    Undecodable,
    /// It sits in a multipart that was not opened: the boundary search reached its budget.
    NotOpened,
    /// Its header block passed the header limit, so its body was not read.
    HeaderOver,
    /// It sits in a multipart nested deeper than `levels` levels, which was not opened.
    TooDeep { levels: u32 },
}

impl PartCut {
    /// What the reason says after "parts" in a loss ("3 pictures name 2 parts ..."), for one
    /// part or more; `container` names what holds the parts (`archive`, `mail`).
    pub(crate) fn says(self, one: bool, container: &str) -> String {
        let (they, their) = if one {
            ("it", "its body was")
        } else {
            ("they", "their bodies were")
        };
        match self {
            PartCut::Undecodable => format!(
                "whose transfer encoding is unknown or damaged, so {they} cannot be decoded"
            ),
            PartCut::NotOpened => "whose multipart was not opened (the search for boundaries \
                                   reached its budget)"
                .into(),
            PartCut::HeaderOver => {
                format!("whose header block is over the header limit, so {their} not read")
            }
            PartCut::TooDeep { levels } => format!(
                "nested deeper than {levels} levels in the {container} (multiparts that deep are \
                 not opened)"
            ),
        }
    }

    /// The reason of a loss: damage for a part that does not decode, else a limit.
    pub(crate) fn reason(self) -> LossReason {
        match self {
            PartCut::Undecodable => LossReason::Damaged,
            _ => LossReason::Limit,
        }
    }

    /// The reason in a few words, for a listed entry.
    pub(crate) fn short(self) -> &'static str {
        match self {
            PartCut::Undecodable => "part cannot be decoded",
            PartCut::NotOpened => "part in a multipart not opened",
            PartCut::HeaderOver => "part header block over the limit",
            PartCut::TooDeep { .. } => "part nested too deep",
        }
    }
}

/// Finds the parts a page refers to, by the address as written and as resolved.
pub trait PartResolver {
    fn resolve(&self, written: &str, resolved: &str) -> Result<PartRef<'_>, PartMiss>;
}

/// The parts of a MIME message (an MHTML file, a mail), found by [`mimeparts::Message::lookup`]:
/// a `cid:` address by its Content-ID, any other by its resolved address against the parts'
/// Content-Location. Nothing is looked up outside the message: no file, no network.
#[derive(Debug, Clone, Copy)]
pub struct MimeResolver<'a> {
    pub message: &'a mimeparts::Message,
}

impl PartResolver for MimeResolver<'_> {
    fn resolve(&self, written: &str, resolved: &str) -> Result<PartRef<'_>, PartMiss> {
        let found = self
            .message
            .find(written, resolved)
            .ok_or(PartMiss::NotFound)?;
        let part = found.part;
        let Some(bytes) = part.bytes() else {
            // A part inside a multipart that was not opened is told apart by its header block.
            let id = match found.inner {
                Some(block) => format!("{}/{block}", part.id),
                None => part.id.clone(),
            };
            let unread = |why| PartMiss::Unread {
                why,
                part: id.clone(),
            };
            return Err(match part.cut {
                Some(mimeparts::Cut::Undecodable) => unread(PartCut::Undecodable),
                Some(mimeparts::Cut::NotOpened) => unread(PartCut::NotOpened),
                Some(mimeparts::Cut::HeaderOver) => unread(PartCut::HeaderOver),
                Some(mimeparts::Cut::TooDeep) => unread(PartCut::TooDeep { levels: part.depth }),
                Some(mimeparts::Cut::TooLarge) | None => PartMiss::Cut {
                    size: part.decoded_len,
                    part: id.clone(),
                },
            });
        };
        Ok(PartRef {
            id: part.id.clone(),
            media_type: part.media_type.clone(),
            charset: part.charset.clone(),
            bytes,
            location: part.content_location.as_deref(),
        })
    }
}

/// The input of [`read_body`].
#[derive(Clone, Copy)]
pub struct BodyInput<'a> {
    pub bytes: &'a [u8],
    /// The file name: only the `.xhtml` tie-break of the parser choice reads it.
    pub name: &'a str,
    /// The `charset` parameter of the MIME type the bytes came with.
    pub transport_charset: Option<&'a str>,
    /// The MIME type the bytes came with, with its parameters.
    pub declared_mime: Option<&'a str>,
    /// A part's `Content-Location`, else `None`.
    pub base: Option<&'a str>,
    pub resolver: Option<&'a dyn PartResolver>,
    /// What holds the resolver's parts, as losses name it: `"archive"` for an MHTML file,
    /// `"mail"` for a mail.
    pub container: &'a str,
    /// `""` for a page; it goes before `id:`, `field:` and `fn:` anchors, never `h:` ones.
    pub anchor_prefix: &'a str,
    /// `""`, or `[a-z0-9-]+` ending in `-`: it goes before asset ids.
    pub asset_prefix: &'a str,
    /// `""` for a page; else every loss location starts with it and `": "` (for example
    /// `"body/html"`).
    pub loss_prefix: &'a str,
    pub chrome: Chrome,
    pub extract_assets: bool,
    pub caps: &'a htmlparts::Caps,
}

/// What [`read_body`] read.
#[derive(Debug, Clone, Default)]
pub struct Body {
    pub blocks: Vec<Block>,
    pub assets: Vec<Asset>,
    pub blobs: Vec<Blob>,
    pub losses: Vec<Loss>,
    pub embedded: Vec<Embedded>,
    pub fields: Vec<FormField>,
    pub graphs: Vec<Graph>,
    pub page: Page,
    /// The ids of the parts the page used, sorted, each once.
    pub used_parts: Vec<String>,
    /// The WHATWG name of the encoding the bytes were decoded with.
    pub encoding: String,
    /// A cap or a stop cut content the page shows: the caller's read is partial.
    pub cut: bool,
    /// What the page says about itself, for the caller's document properties.
    pub props: PageProps,
}

/// What a page says about itself that a reader turns into document properties. The reader
/// chooses among them: the title element before the first heading, the language by the parser
/// used ([`Page::parser`]). Each text is trimmed and never empty; a text over
/// [`rezzer_limits::Limits::max_text_bytes`] is left out with an Info Limit loss.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PageProps {
    /// The text of the first HTML `title` element in `head`, white space folded as a browser
    /// folds it.
    pub title: Option<String>,
    /// The text of the first level 1 heading of the main content (the chrome left out), white
    /// space folded.
    pub first_heading: Option<String>,
    /// `lang` on the root `html` element.
    pub lang: Option<String>,
    /// `xml:lang` on the root element. It means something only when the page was parsed as
    /// XML.
    pub xml_lang: Option<String>,
    /// The first tag of the first `meta http-equiv=Content-Language`.
    pub content_language: Option<String>,
    /// The page was parsed to its end and its tree holds no element: it is no HTML after all.
    pub no_element: bool,
}

/// Reads one HTML page or body part into model blocks, page facts and losses. Never panics on
/// any input; every cap or stop it meets is a loss.
///
/// The run order: the prolog decides the parser; the encoding is sniffed and the save records
/// read; bytes over [`rezzer_limits::Limits::max_markup_bytes`] are not decoded or parsed (a
/// Limit Warning and a cut); the text is decoded and parsed, the tree is scanned for the base
/// address, the in-page link targets and the style sheets; the hidden check and the walk run;
/// the walk is mapped into blocks; the final pass gives the anchors. The budget's time is
/// checked between the parser's pieces and before each node of the walk.
pub fn read_body(input: &BodyInput<'_>, state: &mut BodyState, budget: &Budget) -> Body {
    let caps = input.caps;
    let mut out = Body::default();
    let mut l = Losses::new(input.loss_prefix);

    let view = page::prolog_view(input.bytes);
    let first = htmlparts::wants_xml(&htmlparts::prolog(&view), input.declared_mime, input.name);
    let sniffed = htmlparts::sniff(input.bytes, input.transport_charset, first, caps);
    out.encoding = sniffed.encoding.name().to_string();
    out.page.encoding_from = sniffed.from.name().to_string();
    out.page.declared_encoding = sniffed.declared.clone();
    page::provenance(&htmlparts::provenance(input.bytes), &mut out.page);
    let bases = input_base(input.base, caps, &mut out, &mut l);

    // Checked before decoding, so an oversized page is never copied as text.
    if over_markup(input.bytes.len(), budget, &mut l, Some(&sniffed)) {
        return done(out, l);
    }
    let decoded = htmlparts::decode(input.bytes, &sniffed);
    losses::encoding(&sniffed, Some(&decoded), &mut l);
    // The parser follows the decoded text, which is the page as a browser reads it.
    let xml = htmlparts::wants_xml(
        &htmlparts::prolog(&decoded.text),
        input.declared_mime,
        input.name,
    );

    let stop: Cell<Option<&'static str>> = Cell::new(None);
    let mut tick = || match budget.check_time() {
        Ok(()) => true,
        Err(hit) => {
            stop.set(Some(hit.limit));
            false
        }
    };
    let (parsed, used) = htmlparts::parse_page(&decoded.text, xml, caps, &mut tick);
    drop(decoded);
    out.page.parser = used.name().to_string();
    if let htmlparts::ParserUsed::XmlThenHtml { errors } = used {
        l.info(
            losses::MARKUP,
            format!(
                "the page is XHTML but not well-formed XML ({errors} errors before the read \
                 stopped); read as HTML"
            ),
            LossReason::Uncertain,
        );
    }
    if parsed.facts.subset_dropped {
        l.info(
            losses::MARKUP,
            "the internal subset of the doctype was ignored; its entities are not expanded".into(),
            LossReason::Damaged,
        );
    }
    read_tree(input, &parsed, bases, &stop, (out, l), state, budget, false)
}

/// The input of [`read_fragment`] (R35): a piece of HTML in a larger document, read with the
/// chrome left in place and no anchor, asset or loss prefix.
#[derive(Clone, Copy)]
pub struct FragmentInput<'a> {
    pub html: &'a str,
    /// The document's base address, else `None`: relative addresses stay relative.
    pub base: Option<&'a str>,
    pub caps: &'a htmlparts::Caps,
    pub extract_assets: bool,
}

/// Reads a fragment of HTML (an HTML block of a Markdown file, spec 23) as [`read_body`]
/// reads a page: parsed with `body` as its context ([`htmlparts::parse_fragment`]), with no
/// encoding to sniff, no prolog and no resolver (nothing outside the text is read). `state`
/// is the document's: its heading slugs, picture numbers, anchors and footnote labels go on
/// across fragments. A link whose fragment names no element of the text is left as written
/// (the document around it may hold its target).
///
/// `None` when the text does not close every element it opens ([`htmlparts::ParseFacts::
/// balanced`]), when a cap or a stop cut its parse, or when it is over
/// [`rezzer_limits::Limits::max_markup_bytes`]: the caller keeps the source as it is.
pub fn read_fragment(
    input: &FragmentInput<'_>,
    state: &mut BodyState,
    budget: &Budget,
) -> Option<Body> {
    let caps = input.caps;
    if input.html.len() as u64 > budget.limits().max_markup_bytes {
        return None;
    }
    let mut out = Body {
        encoding: "UTF-8".into(),
        ..Body::default()
    };
    out.page.encoding_from = "utf-8".into();
    out.page.parser = htmlparts::ParserUsed::Html.name().into();
    let mut l = Losses::new("");
    let bases = input_base(input.base, caps, &mut out, &mut l);
    let stop: Cell<Option<&'static str>> = Cell::new(None);
    let mut tick = || match budget.check_time() {
        Ok(()) => true,
        Err(hit) => {
            stop.set(Some(hit.limit));
            false
        }
    };
    let parsed = htmlparts::parse_fragment(input.html, caps, &mut tick);
    if parsed.facts.balanced != Some(true) {
        return None;
    }
    let body = BodyInput {
        bytes: input.html.as_bytes(),
        name: "",
        transport_charset: None,
        declared_mime: None,
        base: input.base,
        resolver: None,
        container: "file",
        anchor_prefix: "",
        asset_prefix: "",
        loss_prefix: "",
        chrome: Chrome::Off,
        extract_assets: input.extract_assets,
        caps,
    };
    Some(read_tree(
        &body,
        &parsed,
        bases,
        &stop,
        (out, l),
        state,
        budget,
        true,
    ))
}

/// The input's base address after the guard of a `base href`, and the scheme of one cut for
/// its length (the page's address is then unknown: an address that needs it gets no target).
fn input_base(
    base: Option<&str>,
    caps: &htmlparts::Caps,
    out: &mut Body,
    l: &mut Losses,
) -> (Option<htmlparts::Base>, Option<String>) {
    let mut input_unknown = None;
    let input_base = match base.map(|b| page::guarded_base(None, b, caps)) {
        Some(Ok(b)) => b,
        Some(Err(why)) => {
            losses::base_dropped(&why, "the input base address", caps, l);
            if let page::BaseDrop::TooLong { scheme } = why {
                input_unknown = Some(scheme);
            }
            None
        }
        None => None,
    };
    out.page.base = input_base
        .as_ref()
        .map(|b| htmlparts::stored_href(b.as_str()));
    (input_base, input_unknown)
}

/// True, with a Limit Warning and a cut, when `size` bytes of markup are over the limit: they
/// are not decoded or parsed.
fn over_markup(
    size: usize,
    budget: &Budget,
    l: &mut Losses,
    sniffed: Option<&htmlparts::Sniffed>,
) -> bool {
    let max = budget.limits().max_markup_bytes;
    let size = size as u64;
    if size <= max {
        return false;
    }
    if let Some(sniffed) = sniffed {
        losses::encoding(sniffed, None, l);
    }
    l.cut(
        losses::MARKUP,
        format!(
            "the page has {size} bytes of markup, more than the limit of {max}; it was not read"
        ),
    );
    true
}

/// Everything after the parse: the head facts, the hidden check, the walk, the mapping and the
/// final pass. `stop` keeps the budget limit that stopped a step.
#[allow(clippy::too_many_arguments)]
fn read_tree(
    input: &BodyInput<'_>,
    parsed: &htmlparts::Parsed,
    (input_base, input_unknown): (Option<htmlparts::Base>, Option<String>),
    stop: &Cell<Option<&'static str>>,
    (mut out, mut l): (Body, Losses),
    state: &mut BodyState,
    budget: &Budget,
    fragment: bool,
) -> Body {
    let caps = input.caps;
    let mut tick = || match budget.check_time() {
        Ok(()) => true,
        Err(hit) => {
            stop.set(Some(hit.limit));
            false
        }
    };
    let tree = &parsed.tree;
    out.page.counts.comments = u64::from(parsed.facts.comments);
    for hit in &parsed.facts.cut {
        losses::parse_cap(hit, &mut l);
    }
    if parsed.stopped {
        if let Some(s) = stop.get() {
            l.note_stop(s);
        }
        l.stopped("parsing the page");
    }

    let root = tree
        .children(tree.document())
        .iter()
        .copied()
        .find(|&c| tree.element(c).is_some());
    // A stopped parse or a cap may have kept no element of a page that has some: that is a
    // cut, said by its own loss, not a page without elements.
    out.props.no_element = root.is_none() && !parsed.stopped && parsed.facts.cut.is_empty();
    let mut head = htmlparts::head(tree, caps);
    out.props.lang = page_prop(
        "the lang attribute of the page",
        head.lang.as_deref(),
        budget,
        &mut l,
    );
    out.props.xml_lang = page_prop(
        "the xml:lang attribute of the page",
        head.xml_lang.as_deref(),
        budget,
        &mut l,
    );

    let mut scan = page::scan(
        tree,
        input_base.as_ref(),
        input_unknown.as_deref(),
        caps,
        &mut tick,
    );
    out.page.doctype = scan.doctype.clone();
    out.props.title = page_prop(
        "the title of the page",
        head.title.as_deref(),
        budget,
        &mut l,
    );
    out.page.title = out.props.title.clone();
    out.props.content_language = page_prop(
        "the Content-Language of the page",
        head.content_language.first().map(String::as_str),
        budget,
        &mut l,
    );
    page::head_facts(
        &mut head,
        scan.base.as_ref(),
        scan.unknown_base.as_deref(),
        caps,
        &mut out.page,
        &mut l,
    );
    out.page.base = scan
        .base
        .as_ref()
        .map(|b| htmlparts::stored_href(b.as_str()));
    out.page.base_target = page_prop(
        "the base target of the page",
        head.base_target.as_deref(),
        budget,
        &mut l,
    );
    out.page.counts.browser_links = u64::from(head.counted_links);
    // One sheet per scope: the `style` elements and the style sheet parts the page links or
    // imports (spec 14, 13.5).
    let styles = styles::build(
        &scan.pieces,
        styles::PageStyle {
            encoding: Some(out.encoding.as_str()),
            default_style: scan.default_style.as_deref(),
            quirks: parsed.facts.quirks,
        },
        scan.base.as_ref(),
        scan.unknown_base.as_deref(),
        input.resolver,
        caps,
    );
    let sheets = &styles.sheets;
    let keep = &scan.keep;
    // The time limit stops what grows past the tree: reading more input, and probing the style
    // sheets, whose checks cost up to `max_css_checks` an element. After a stop the hidden
    // check still applies the `hidden` attribute, inline styles and not-content elements (linear
    // in the tree) and keeps each element unchecked against the sheets ("stopped").
    let hidden = htmlparts::hidden_with(tree, sheets, &|id| keep.contains(id), &mut tick);
    work::add(hidden.checks());
    if budget.is_cancelled() {
        l.note_stop("cancelled");
    } else if let Some(s) = stop.get() {
        l.note_stop(s);
    }
    style_losses(
        &styles.css,
        &hidden,
        scan.style_skipped.saturating_add(styles.skipped),
        &mut l,
    );
    // Once the time is out, the walk over the tree already built still runs, stopped only by a
    // cancel: its work is bounded by the nodes built (which the parse paid for), and what was
    // built is mapped (spec 21).
    let mut cancel_only = || !budget.is_cancelled();
    let late = parsed.stopped
        || hidden.cut().iter().any(|c| c.cap == "stopped")
        || budget.check_time().is_err();

    // Form controls are read before the walk (R11): the walk places them by this map.
    let (forms, controls) =
        htmlparts::forms(tree, caps, if late { &mut cancel_only } else { &mut tick });
    if forms.stopped {
        if budget.is_cancelled() {
            // A cancel stops the walk too: the content after this point is lost.
            l.note_stop("cancelled");
            l.stopped("reading the form controls");
        } else {
            if let Some(s) = stop.get() {
                l.note_stop(s);
            }
            // The walk still reads the page's text after this point; only the controls are
            // lost.
            l.stopped_losing(
                "reading the form controls",
                "the form controls after that point were not read as form controls (the \
                 page's text is still read)",
            );
        }
    }
    losses::forms(&forms, &mut l);
    // Time ran out while the forms were read: the fields and the walk run as after a late
    // stop, over the tree already built, stopped only by a cancel.
    let late = late || forms.stopped;
    let form_out = forms::fields(
        &forms,
        input.anchor_prefix,
        &mut state.anchors,
        &forms::Bases {
            base: scan.base.as_ref(),
            unknown: scan.unknown_base.as_deref(),
        },
        if late { &mut cancel_only } else { &mut tick },
    );
    if form_out.stopped {
        if budget.is_cancelled() {
            l.note_stop("cancelled");
            l.stopped("writing the form fields");
        } else {
            if let Some(s) = stop.get() {
                l.note_stop(s);
            }
            l.stopped_losing(
                "writing the form fields",
                "the form controls after that point are not written as form fields (the \
                 page's text is still read)",
            );
        }
    }
    let late = late || form_out.stopped;
    // One loss for the page's withheld values: the form's and the head's secret metas.
    losses::withheld(form_out.withheld, u64::from(head.withheld), &mut l);
    out.page.counts.withheld = out.page.counts.withheld.saturating_add(form_out.withheld);
    // Regions are read only when the chrome moves: with it off the page reads as it did.
    let regions = input.chrome == Chrome::Move;
    let walked = htmlparts::walk(
        tree,
        &hidden,
        &controls,
        &WalkOptions { regions },
        caps,
        if late { &mut cancel_only } else { &mut tick },
    );
    if budget.is_cancelled() {
        l.note_stop("cancelled");
    } else if let Some(s) = stop.get() {
        l.note_stop(s);
    }
    losses::walk(&walked.facts, &mut l);
    // The JSON-LD blocks the walk kept (spec 6.3), then the microdata items (6.4), which share
    // the page's total of entity bytes. A page without either asks the clock nothing more.
    let ld = if walked.json_ld.is_empty() {
        htmlparts::JsonLd::default()
    } else {
        htmlparts::json_ld(
            &walked.json_ld,
            caps,
            if late { &mut cancel_only } else { &mut tick },
        )
    };
    // A stop in the JSON-LD blocks ends the structured data: the microdata items are not read
    // (not even the passes over the page that find them), and the one stop loss says so.
    let md = if ld.stopped {
        htmlparts::Microdata {
            entity_bytes: ld.entity_bytes,
            ..htmlparts::Microdata::default()
        }
    } else {
        htmlparts::microdata(
            tree,
            caps,
            ld.entity_bytes,
            if late { &mut cancel_only } else { &mut tick },
        )
    };
    if ld.stopped || md.stopped {
        if budget.is_cancelled() {
            l.note_stop("cancelled");
        } else if let Some(s) = stop.get() {
            l.note_stop(s);
        }
    }
    entities::map(ld, md, caps, &mut out.page, &mut out.graphs, &mut l);
    let chrome_plan = regions.then(|| chrome::plan(&walked.blocks, &walked.facts));

    // The ids the page's in-page links point at: only these get anchors.
    let mut targets = IdTargets::new(
        std::mem::take(&mut scan.keep),
        std::mem::take(&mut scan.present),
        input.anchor_prefix,
    );
    targets.set_astray(std::mem::take(&mut scan.astray));
    targets.reserve(std::mem::take(&mut state.anchors));
    // The notes that become footnotes: a reference may point forward, so all are found first.
    let note_plan = notes::plan(
        &walked.blocks,
        tree,
        scan.base.as_ref(),
        scan.unknown_base.as_deref(),
        &targets,
        &state.note_labels,
        input.anchor_prefix,
        // Always on the clock, a late read too: each lookup may copy the base. A late read
        // then stops at the first reference and labels nothing.
        &mut tick,
    );
    for label in note_plan.labels.values() {
        state.note_labels.insert(format!(
            "{}{}",
            input.anchor_prefix,
            label.to_ascii_lowercase()
        ));
    }
    if note_plan.stopped {
        if budget.is_cancelled() {
            l.note_stop("cancelled");
        } else if let Some(s) = stop.get() {
            l.note_stop(s);
        }
        l.stopped_losing(
            "looking up the note references",
            "every note reference stays a link and every note stays in place",
        );
    }
    let book = links::LinkBook::new(caps, scan.base.as_ref());
    let mut mapper = map::Mapper::new(budget, scan.base.as_ref(), &mut targets, book);
    mapper.container = input.container;
    mapper.note_plan = note_plan;
    mapper.anchor_prefix = input.anchor_prefix.to_string();
    mapper.field_marks = form_out
        .field_of
        .iter()
        .map(|&at| (at, form_out.fields[at].anchor.clone()))
        .collect();
    mapper.max_addresses = caps.max_address_bytes;
    mapper.unknown_base = scan.unknown_base.take();
    let mut pics = assets::Pictures::new(
        input.resolver,
        caps,
        budget,
        input.asset_prefix,
        input.extract_assets,
        state.pictures,
    );
    pics.container = input.container.to_string();
    mapper.pics = Some(pics);
    if let Some(p) = &chrome_plan {
        mapper.region_nest = p.nest();
        mapper.region_place = *p == chrome::Plan::Move;
        if *p == chrome::Plan::Move {
            mapper.loose_nest = 2;
        }
    }
    // A scan stopped by the time has not looked at every in-page link: no link target is read.
    let scan_stopped = scan.links_stopped;
    if scan_stopped {
        mapper.link_stop = Some(stop.get().unwrap_or("time"));
    }
    let mut blocks = mapper.blocks(walked.blocks);
    for (remote, address) in &styles.listed {
        mapper.list_sheet(*remote, address.clone());
    }
    styles.losses(mapper.sheets_over_total, caps, input.container, &mut l);
    mapper.media_before = (state.videos, state.audios);
    mapper.listed_before = state.listed.clone();
    mapper.listing(walked.listed);
    state.videos = state.videos.saturating_add(mapper.videos);
    state.audios = state.audios.saturating_add(mapper.audios);
    for (kind, t) in &mapper.tallies {
        let n = state.listed.entry(kind).or_insert(0);
        *n = n.saturating_add(t.met);
    }
    let listing = losses::Listing {
        tallies: std::mem::take(&mut mapper.tallies),
        handlers: walked.facts.handlers,
        script_links: mapper.script_links,
        script_addresses: mapper.script_addresses,
        srcdocs: mapper.srcdocs,
        custom: walked.facts.custom_empty.clone(),
        custom_over: walked.facts.custom_names_over,
        custom_invalid: walked.facts.custom_names_invalid,
        why_cut: if mapper.stopped {
            format!(
                "the read reached the limit of {} model elements",
                budget.limits().max_elements
            )
        } else if let Some(limit) = mapper.listing_stop {
            l.note_stop(limit);
            format!("{} while listing them", l.stop_reason())
        } else {
            format!(
                "the addresses the page stores reached the limit of {} bytes",
                caps.max_address_bytes
            )
        },
    };
    out.page.counts.scripts = u64::from(listing.met("script"));
    out.page.counts.data_blocks = u64::from(listing.met("data-block"));
    out.page.counts.largest_data_block = mapper.largest_data_block.take();
    out.page.counts.frames = ["iframe", "frame", "portal", "fencedframe"]
        .iter()
        .map(|k| u64::from(listing.met(k)))
        .sum();
    out.page.counts.handlers = u64::from(walked.facts.handlers);
    out.page.counts.templates = u64::from(walked.facts.templates);
    out.page.counts.layout_tables = u64::from(walked.facts.layout_tables);
    out.page.counts.figures = u64::from(walked.facts.figures);
    out.page.counts.code_language_unread = u64::from(walked.facts.code_language_unread);
    // Each name is an entry of the facet: charged as an element (at most
    // `htmlparts::MAX_CUSTOM_NAMES` of them); past the limit the loss still counts them.
    for (name, n) in &walked.facts.custom_empty {
        if budget.add_elements(1).is_err() {
            break;
        }
        out.page
            .counts
            .custom_elements
            .push((name.clone(), u64::from(*n)));
    }
    losses::listing(&listing, &mut l);
    if mapper.stopped {
        l.cut(
            losses::BODY,
            format!(
                "the read reached the limit of {} model elements; the content after it was not \
                 read",
                budget.limits().max_elements
            ),
        );
    }
    if mapper.text_cut > 0 {
        l.cut(
            losses::BODY,
            format!(
                "{} over the limit of {} bytes (up to {}) and {} left out",
                count(mapper.text_cut, "text run is", "text runs are"),
                budget.limits().max_text_bytes,
                mapper.text_cut_max,
                was(mapper.text_cut)
            ),
        );
    }
    if mapper.targets_cut > 0 {
        l.info(
            losses::BODY,
            format!(
                "{} over the limit of {} bytes and {} left out; the link text is kept, {} \
                 left out of the link list and the link statistics",
                count(mapper.targets_cut, "link target is", "link targets are"),
                budget.limits().max_text_bytes,
                was(mapper.targets_cut),
                pick(mapper.targets_cut, "the link is", "the links are")
            ),
            LossReason::Limit,
        );
    }
    if mapper.targets_over_total > 0 || mapper.cites_over_total > 0 {
        l.info(
            losses::LINKS,
            format!(
                "{} and {} were not stored: the addresses the page stores reached the limit \
                 of {} bytes; their text is kept, the links are left out of the link list and \
                 the link statistics",
                count(mapper.targets_over_total, "link target", "link targets"),
                count(mapper.cites_over_total, "quote cite", "quote cites"),
                caps.max_address_bytes
            ),
            LossReason::Limit,
        );
    }
    if mapper.flattened > 0 {
        l.info(
            losses::BODY,
            format!(
                "{} nested deeper than {} levels {} written in place; {} text and item \
                 numbers are kept, {} nesting is not",
                count(
                    mapper.flattened,
                    "list, quote or box",
                    "lists, quotes or boxes"
                ),
                map::MAX_NEST,
                was(mapper.flattened),
                its(mapper.flattened),
                its(mapper.flattened)
            ),
            LossReason::Limit,
        );
    }

    let (mut svg_scripts, mut svg_refs_out, mut svg_left_out) = (
        walked.facts.svg_scripts,
        walked.facts.svg_refs_out,
        walked.facts.svg_left_out,
    );
    if let Some(pics) = mapper.pics.take() {
        svg_scripts = svg_scripts.saturating_add(pics.svg_scripts);
        svg_refs_out = svg_refs_out.saturating_add(pics.svg_refs_out);
        svg_left_out = svg_left_out.saturating_add(pics.svg_left_out);
        pics.losses(
            &mut l,
            assets::ListingNote {
                remote: mapper.remote_listed,
                local: mapper.local_listed,
                remote_cut: mapper.listing_cut.0,
                local_cut: mapper.listing_cut.1,
            },
        );
        out.page.counts.spacers = u64::from(pics.spacers);
        out.page.counts.tracking_pixels = u64::from(pics.tracking);
        state.pictures = pics.next;
        out.assets = pics.assets;
        out.blobs = pics.blobs;
        out.used_parts = pics.used.into_iter().collect();
    }
    // The style sheet parts read are used too.
    let mut used: std::collections::BTreeSet<String> =
        std::mem::take(&mut out.used_parts).into_iter().collect();
    used.extend(styles.used.iter().cloned());
    out.used_parts = used.into_iter().collect();
    out.page.pictures = std::mem::take(&mut mapper.notes);
    out.page.picture_sources = std::mem::take(&mut mapper.picture_lists);
    out.embedded = std::mem::take(&mut mapper.picture_embedded);
    losses::svg(svg_scripts, svg_refs_out, svg_left_out, &mut l);
    if mapper.formula_fallbacks > 0 {
        l.info(
            losses::BODY,
            format!(
                "{} of formulas with TeX (an img with the TeX as alt text, or an altimg) {} \
                 left out; the TeX is kept",
                count(
                    mapper.formula_fallbacks,
                    "fallback picture",
                    "fallback pictures"
                ),
                was(mapper.formula_fallbacks)
            ),
            LossReason::NotImplemented,
        );
    }
    if mapper.formulas_without_tex > 0 {
        l.info(
            losses::BODY,
            format!(
                "{} no TeX and {} MathML structure is not converted; {} characters are kept \
                 as code",
                count(
                    mapper.formulas_without_tex,
                    "formula gives",
                    "formulas give"
                ),
                its(mapper.formulas_without_tex),
                its(mapper.formulas_without_tex)
            ),
            LossReason::NotImplemented,
        );
    }
    if mapper.svg_over_total > 0 {
        l.info(
            assets::PICTURES,
            format!(
                "{} went past the limit of {} SVG bytes per page; {} not extracted, {} \
                 alt text and drawn text are kept",
                count(
                    mapper.svg_over_total,
                    "inline SVG picture",
                    "inline SVG pictures"
                ),
                caps.max_svg_bytes,
                pick(mapper.svg_over_total, "it was", "they were"),
                its(mapper.svg_over_total)
            ),
            LossReason::Limit,
        );
    }
    if mapper.svg_empty > 0 {
        l.info(
            assets::PICTURES,
            format!(
                "{} nothing the page holds ({}); no asset was made, {} alt text and drawn \
                 text are kept",
                count(
                    mapper.svg_empty,
                    "inline SVG picture draws",
                    "inline SVG pictures draw"
                ),
                pick(
                    mapper.svg_empty,
                    "it is empty, or holds only references to shapes outside it",
                    "they are empty, or hold only references to shapes outside them"
                ),
                its(mapper.svg_empty)
            ),
            LossReason::NotImplemented,
        );
    }
    if mapper.videos > 0 || mapper.audios > 0 {
        // Only the kinds the page has: "1 video element", "2 audio elements", "1 video and 1
        // audio elements".
        let kinds = [(mapper.videos, "video"), (mapper.audios, "audio")]
            .iter()
            .filter(|(n, _)| *n > 0)
            .map(|(n, kind)| format!("{n} {kind}"))
            .collect::<Vec<_>>()
            .join(" and ");
        let mut what = vec![format!(
            "the page has {kinds} {}; {} listed, not played",
            pick(
                mapper.videos.saturating_add(mapper.audios),
                "element",
                "elements"
            ),
            pick(
                mapper.videos.saturating_add(mapper.audios),
                "it is",
                "they are"
            )
        )];
        if mapper.media_unusable > 0 {
            what.push(format!(
                "{} be used (blob:, script and other schemes) and {} not listed",
                count(
                    mapper.media_unusable,
                    "media address cannot",
                    "media addresses cannot"
                ),
                is(mapper.media_unusable)
            ));
        }
        if mapper.media_unread > 0 {
            what.push(format!(
                "{} not read or not extracted (the reason is in the list)",
                count(mapper.media_unread, "media file was", "media files were")
            ));
        }
        if mapper.media_over_total > 0 {
            what.push(format!(
                "{} not listed: the addresses the page stores reached the limit of {} bytes",
                count(
                    mapper.media_over_total,
                    "media address was",
                    "media addresses were"
                ),
                caps.max_address_bytes
            ));
        }
        what.push(
            "their fallback content, which a browser shows only when it cannot play them, is \
             not read"
                .to_string(),
        );
        l.info(losses::BODY, what.join("; "), LossReason::NotImplemented);
    }
    if mapper.pictures_over_total > 0 {
        l.info(
            assets::PICTURES,
            format!(
                "{} not stored: the addresses the page stores reached the limit of {} bytes; \
                 {} alt text",
                count(
                    mapper.pictures_over_total,
                    "picture address was",
                    "picture addresses were"
                ),
                caps.max_address_bytes,
                pick(
                    mapper.pictures_over_total,
                    "the picture keeps its",
                    "the pictures keep their"
                )
            ),
            LossReason::Limit,
        );
    }
    let data_links = std::mem::take(&mut mapper.data_links);
    let mut book = std::mem::replace(&mut mapper.book, links::LinkBook::new(caps, None));
    out.page.tables = std::mem::take(&mut mapper.tables);
    let title_links = mapper.title_links;
    let found = std::mem::take(&mut mapper.regions);
    let cites_dropped = mapper.cites_dropped;
    let scan_base_dropped = scan.base_dropped.take();
    let (link_stop, links_unread, cites_unread) =
        (mapper.link_stop, mapper.links_unread, mapper.cites_unread);
    let (unknown_links, unknown_cites) = (mapper.unknown_links, mapper.unknown_cites);
    let note_refs_kept = mapper.note_refs_kept;
    let note_markers = std::mem::take(&mut mapper.note_markers);
    drop(mapper);
    if let Some(limit) = link_stop {
        l.note_stop(limit);
        let why = l.stop_reason();
        // A stop in the scan comes before any link: every link is unread.
        let (place, after) = if scan_stopped {
            ("while gathering the in-page links", "")
        } else {
            ("while mapping the links", " after that point")
        };
        let mut what = Vec::new();
        if links_unread > 0 || cites_unread == 0 {
            what.push(format!(
                "{}{after} {} text, {} not read, {} left out of the link list and the link \
                 statistics",
                count(links_unread, "link", "links"),
                pick(links_unread, "keeps its", "keep their"),
                pick(links_unread, "its target was", "their targets were"),
                pick(links_unread, "it is", "they are")
            ));
        }
        if cites_unread > 0 {
            what.push(format!(
                "{}{after} {} quote, {} not read",
                count(cites_unread, "quote cite", "quote cites"),
                pick(cites_unread, "keeps its", "keep their"),
                pick(cites_unread, "its address was", "their addresses were")
            ));
        }
        l.cut(losses::LINKS, format!("{why} {place}; {}", what.join("; ")));
    }
    for target in data_links {
        state.data_links = state.data_links.saturating_add(1);
        out.embedded.push(Embedded {
            kind: "data-link".into(),
            name: format!("data link {}", state.data_links),
            detail: None,
            target: Some(target),
            text: None,
        });
    }
    // The forms with fields, after the other entries.
    out.embedded.extend(form_out.embedded);
    // A hidden input has no place in the text by design: only the other fields are counted
    // when they get no mark.
    let mut placeable = vec![false; form_out.fields.len()];
    for (c, &at) in forms.controls.iter().zip(&form_out.field_of) {
        work::add(1);
        if c.input_type.as_deref() != Some("hidden") {
            placeable[at] = true;
        }
    }
    out.fields = form_out.fields;

    // The chrome move, before the final pass: the anchors and the in-page links follow the
    // order the reader sees.
    let mut chrome_moved = false;
    if let Some(p) = &chrome_plan {
        out.page.landmarks = chrome::apply(&mut blocks, &found, p, &mut l);
        chrome_moved = out.page.landmarks.iter().any(|m| m.moved);
    }
    // The footnotes go to the end, after the chrome: the final pass then gives their section
    // its slug and finds the ids inside them.
    let lifted = notes::lift(&mut blocks, &note_markers);
    if note_refs_kept > 0 {
        l.info(
            losses::BODY,
            format!(
                "{} no note that could become a footnote (no such element, a hidden one, or a \
                 note inside a table, a heading, a caption or another note); {}",
                count(
                    note_refs_kept,
                    "note reference names",
                    "note references name"
                ),
                pick(note_refs_kept, "it stays a link", "they stay links")
            ),
            LossReason::Uncertain,
        );
    }
    if lifted.items_kept > 0 {
        l.info(
            losses::BODY,
            format!(
                "{} of a list with notes that became footnotes {} no such note; {} in the \
                 list, and the items whose notes became footnotes point at {}",
                count(lifted.items_kept, "item", "items"),
                pick(lifted.items_kept, "holds", "hold"),
                pick(lifted.items_kept, "it stays", "they stay"),
                pick(lifted.items_kept, "it", "them")
            ),
            LossReason::Uncertain,
        );
    }
    // Read before the final pass, while the chrome sections still carry their reserved anchors.
    // A frameset page's content is its `noframes` content, which a browser that shows the
    // frames never shows: as its title, `og:title` and other head facts, its headings do not
    // name the page.
    if !htmlparts::frameset_page(tree) {
        out.props.first_heading = chrome::first_heading(&blocks)
            .and_then(|h| page_prop("the first heading of the page", Some(&h), budget, &mut l));
    }
    let plan = finish::Plan {
        max_internal: caps.max_internal_links,
        want: book.fragments.iter().map(|(_, f)| f.clone()).collect(),
        chrome_moved,
        outside: fragment,
        heading_before: state.heading_before.clone(),
    };
    let facts = finish(&mut blocks, &targets, state, input.anchor_prefix, &plan);
    state.anchors = targets.take_used();
    finish::unplaced_fields(&mut blocks, &out.fields, &placeable, &mut l);
    for m in &mut out.page.landmarks {
        if let Some(slug) = m.anchor.as_ref().and_then(|a| facts.sections.get(&a.0)) {
            m.section = Some(rezzer_model::Anchor(format!("h:{slug}")));
        }
    }
    for (at, fragment) in std::mem::take(&mut book.fragments) {
        if let Some(slug) = facts.landed.get(&fragment) {
            book.list[at].anchor = Some(rezzer_model::Anchor(format!("h:{slug}")));
        }
    }
    out.page.link_stats = book.stats(u64::from(facts.broken), &facts.first);
    out.page.more_links = book.unlisted;
    let capped = book.unlisted - book.over_total;
    if capped > 0 {
        l.info(
            losses::LINKS,
            format!(
                "{} not in the link list (it holds at most {} entries and addresses of at most \
                 {} bytes); the link statistics count {}",
                count(capped, "link is", "links are"),
                caps.max_links,
                caps.max_link_bytes,
                pick(capped, "it", "them")
            ),
            LossReason::Limit,
        );
    }
    if book.over_total > 0 {
        l.info(
            losses::LINKS,
            format!(
                "{} not in the link list: the addresses the link list stores reached the limit \
                 of {} bytes; the link statistics count {}",
                count(book.over_total, "link is", "links are"),
                caps.max_address_bytes,
                pick(book.over_total, "it", "them")
            ),
            LossReason::Limit,
        );
    }
    if facts.unchecked > 0 {
        l.info(
            losses::LINKS,
            format!(
                "{} not checked, past the limit of {} checked; {} text is kept and {} counted \
                 as internal",
                count(facts.unchecked, "in-page link was", "in-page links were"),
                caps.max_internal_links,
                its(facts.unchecked),
                pick(facts.unchecked, "it is", "they are")
            ),
            LossReason::Limit,
        );
    }
    if book.no_target > 0 {
        l.info(
            losses::LINKS,
            format!(
                "{} login details in {} path; {} not stored",
                count(book.no_target, "link held", "links held"),
                its(book.no_target),
                pick(book.no_target, "its target was", "their targets were")
            ),
            LossReason::Unsupported,
        );
    }
    if book.bad_host > 0 {
        l.info(
            losses::LINKS,
            format!(
                "{} an invalid host; {} not stored, {} left out of the link list and the link \
                 statistics",
                count(book.bad_host, "link names", "links name"),
                pick(book.bad_host, "its target was", "their targets were"),
                pick(book.bad_host, "it is", "they are")
            ),
            LossReason::Damaged,
        );
    }
    if cites_dropped > 0 {
        l.info(
            losses::LINKS,
            format!(
                "{} login details in {} path or named an invalid host; {} not stored",
                count(cites_dropped, "quote cite held", "quote cites held"),
                its(cites_dropped),
                pick(cites_dropped, "it was", "they were")
            ),
            LossReason::Unsupported,
        );
    }
    if let Some(why) = &scan_base_dropped {
        losses::base_dropped(why, "the base address", caps, &mut l);
    }
    if unknown_links > 0 || unknown_cites > 0 {
        l.info(
            losses::LINKS,
            format!(
                "{} and {} are relative to a base address that was not used; their targets \
                 are not known and were not stored, the links are left out of the link list and \
                 the link statistics",
                count(unknown_links, "link", "links"),
                count(unknown_cites, "quote cite", "quote cites")
            ),
            LossReason::Limit,
        );
    }
    if title_links > 0 {
        l.info(
            losses::LINKS,
            format!(
                "{} in captions and summaries {} not checked; {} text is kept and {} counted \
                 as internal",
                count(title_links, "in-page link", "in-page links"),
                was(title_links),
                its(title_links),
                pick(title_links, "it is", "they are")
            ),
            LossReason::Uncertain,
        );
    }
    if book.other_schemes > 0 {
        l.info(
            losses::LINKS,
            format!(
                "{} more than {} different schemes or a scheme of over {} bytes; {} counted \
                 together as \"{}\"",
                count(book.other_schemes, "link uses", "links use"),
                links::MAX_SCHEMES,
                links::MAX_SCHEME_BYTES,
                pick(book.other_schemes, "it is", "they are"),
                links::OTHER_SCHEMES
            ),
            LossReason::Limit,
        );
    }
    out.page.link_list = std::mem::take(&mut book.list);
    if facts.broken > 0 {
        l.info(
            losses::LINKS,
            format!(
                "{} at {} that {} not exist, first: {}",
                count(facts.broken, "in-page link points", "in-page links point"),
                pick(facts.broken, "an anchor", "anchors"),
                pick(facts.broken, "does", "do"),
                facts.first.join(", ")
            ),
            LossReason::Damaged,
        );
    }
    if facts.astray > 0 {
        l.info(
            losses::LINKS,
            format!(
                "{} {} whose section has no heading of its own; {} text is kept",
                count(facts.astray, "in-page link points", "in-page links point"),
                pick(facts.astray, "at a place", "at places"),
                its(facts.astray),
            ),
            LossReason::Uncertain,
        );
    }
    links::left_out_losses(&facts, tree, &hidden, &mut l);
    out.blocks = blocks;
    done(out, l)
}

/// The losses of the style sheets and the hidden check.
fn style_losses(
    css: &htmlparts::CssFacts,
    hidden: &htmlparts::Hidden,
    skipped: u32,
    l: &mut Losses,
) {
    let unmatched = css
        .unmatched_hiding
        .saturating_add(css.conditional_skipped)
        .saturating_add(u32::from(hidden.page_root_hidden()))
        .saturating_add(skipped);
    if unmatched > 0 {
        l.info(
            losses::STYLES,
            format!(
                "{} of the page's style sheets {} not applied (selectors or conditions Rezzer \
                 does not read, or rules that would hide the whole page); content {} may hide \
                 is kept",
                count(unmatched, "hiding rule", "hiding rules"),
                was(unmatched),
                pick(unmatched, "it", "they")
            ),
            LossReason::Uncertain,
        );
    }
    if css.positioned > 0 {
        l.info(
            losses::STYLES,
            format!(
                "{} of the page's style sheets {} elements (absolute or fixed); they are read \
                 in document order",
                count(css.positioned, "rule", "rules"),
                pick(css.positioned, "positions", "position")
            ),
            LossReason::Uncertain,
        );
    }
    if hidden.not_checked() > 0 {
        l.info(
            losses::STYLES,
            format!(
                "{} not fully checked against the hiding rules (a cap was reached); {} kept",
                count(hidden.not_checked(), "element was", "elements were"),
                pick(hidden.not_checked(), "it is", "they are")
            ),
            LossReason::Uncertain,
        );
    }
    for hit in css.cut.iter().chain(hidden.cut()) {
        losses::style_cap(hit, l);
    }
}

/// White space stripped and collapsed: ASCII white space runs become one space (HTML "strip
/// and collapse ASCII whitespace").
pub(crate) fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for word in text.split(|c: char| c.is_ascii_whitespace()) {
        if word.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

/// A page property, trimmed: `None` when empty, and when over the text limit with an Info
/// Limit loss that says which one.
fn page_prop(what: &str, value: Option<&str>, budget: &Budget, l: &mut Losses) -> Option<String> {
    let value = value?.trim();
    if value.is_empty() {
        return None;
    }
    if budget.charge_text(value.len()).is_err() {
        l.info(
            losses::HEAD,
            format!(
                "{what} has {} bytes, more than the limit of {} for one text; it was left out",
                value.len(),
                budget.limits().max_text_bytes
            ),
            LossReason::Limit,
        );
        return None;
    }
    Some(value.to_string())
}

fn done(mut out: Body, l: Losses) -> Body {
    let (losses, cut) = l.into_parts();
    out.losses = losses;
    out.cut = cut;
    out
}
