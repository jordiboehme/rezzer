// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The losses of one `read_body` call, each with its place, and the `cut` flag.
//!
//! `cut` says that a cap or a stop removed content the page shows, so the caller's read is
//! partial (spec 18). How a cap is told apart from one that touched only content the page does
//! not show:
//!
//! - The walk's output holds only shown content (the hidden check ran before it), so every
//!   cap that acts on it (model elements, text size, a stop during the walk) cuts shown
//!   content.
//! - The parser's caps act before the hidden check, on text the reader has not seen. A cap
//!   that can drop or move text or elements (nodes, depth, work and the list gates) counts
//!   as a cut: the reader cannot know the text was hidden. A cap that drops only attributes
//!   keeps every text, so it is Info and no cut. `data_url_bytes` is one of them: the sink
//!   drops only the attribute, the element stays in the tree and goes through the hidden check.
//!   A shown picture whose address was dropped stays marked in the text with its type and alt
//!   text, and its note says so: the text is whole, so this is no cut either.
//! - The caps of the style sheet scan and of the hidden check, and the elements whose hiding
//!   was not checked, can only leave content shown that a browser would hide; they never drop
//!   text, so they are Info and no cut.
//! - Hidden content and content Rezzer does not read yet (`svg`, `math`, form controls) are
//!   listing losses, never a cut (spec 18).

use htmlparts::{CapHit, Decoded, EncodingNote, Sniffed, WalkFacts};
use rezzer_model::{Loss, LossReason, Severity};

/// The losses of one body, with the location prefix and the cut flag.
#[derive(Debug, Default)]
pub(crate) struct Losses {
    prefix: String,
    list: Vec<Loss>,
    cut: bool,
    /// A limit or a stop cut shown content (a Limit Warning was written).
    limit_cut: bool,
    /// What stopped the read (`time` or `cancelled`), once it stopped.
    stop: Option<&'static str>,
    stop_told: bool,
}

/// Where losses of these kinds are.
pub(crate) const ENCODING: &str = "encoding";
pub(crate) const MARKUP: &str = "markup";
/// The page's own facts: its title, its language.
pub(crate) const HEAD: &str = "head";
pub(crate) const STYLES: &str = "style sheets";
pub(crate) const BODY: &str = "body";
pub(crate) const TABLES: &str = "tables";
pub(crate) const LINKS: &str = "links";
pub(crate) const FORMS: &str = "forms";
/// The page as a whole: what holds for its head and its body together (withheld values).
pub(crate) const PAGE: &str = "page";

impl Losses {
    pub(crate) fn new(prefix: &str) -> Self {
        Losses {
            prefix: prefix.to_string(),
            ..Losses::default()
        }
    }

    /// A loss at `place`, its location prefixed when the prefix is not empty.
    pub(crate) fn push(&mut self, place: &str, what: String, why: LossReason, severity: Severity) {
        let location = if self.prefix.is_empty() {
            place.to_string()
        } else {
            format!("{}: {place}", self.prefix)
        };
        self.list.push(Loss {
            location,
            what,
            why,
            severity,
        });
    }

    /// A Limit Warning for a cap or stop that cut shown content.
    pub(crate) fn cut(&mut self, place: &str, what: String) {
        self.cut_for(place, what, LossReason::Limit);
    }

    /// A Warning with its own reason for shown content that is lost.
    pub(crate) fn cut_for(&mut self, place: &str, what: String, why: LossReason) {
        self.cut = true;
        self.limit_cut |= why == LossReason::Limit;
        self.push(place, what, why, Severity::Warning);
    }

    /// An Info loss that makes nothing partial.
    pub(crate) fn info(&mut self, place: &str, what: String, why: LossReason) {
        self.push(place, what, why, Severity::Info);
    }

    /// Notes what stopped the read: the budget's limit name (`time` or `cancelled`).
    pub(crate) fn note_stop(&mut self, limit: &'static str) {
        self.stop = Some(limit);
    }

    /// The one loss for a stop, whichever step it hit first.
    pub(crate) fn stopped(&mut self, step: &str) {
        self.stopped_losing(step, "the content after that point was not read");
    }

    /// As [`Losses::stopped`], with what the stop lost in place of the content after it.
    pub(crate) fn stopped_losing(&mut self, step: &str, lost: &str) {
        if self.stop_told {
            return;
        }
        self.stop_told = true;
        let why = self.stop_reason();
        self.cut(BODY, format!("{why} while {step}; {lost}"));
    }

    /// What stopped the read, as the start of a sentence.
    pub(crate) fn stop_reason(&self) -> &'static str {
        match self.stop {
            Some("cancelled") => "the read was cancelled",
            _ => "the read reached its time limit",
        }
    }

    /// True once a limit or a stop cut shown content.
    pub(crate) fn limit_cut(&self) -> bool {
        self.limit_cut
    }

    #[cfg(test)]
    pub(crate) fn is_cut(&self) -> bool {
        self.cut
    }

    pub(crate) fn into_parts(self) -> (Vec<Loss>, bool) {
        (self.list, self.cut)
    }
}

/// The losses the encoding sniff and the decoding give.
pub(crate) fn encoding(sniffed: &Sniffed, decoded: Option<&Decoded>, l: &mut Losses) {
    for note in &sniffed.notes {
        match note {
            EncodingNote::UnknownLabel(label) => l.info(
                ENCODING,
                format!(
                    "the encoding label \"{label}\" names no encoding Rezzer can read; the next \
                     evidence was used"
                ),
                LossReason::Damaged,
            ),
            EncodingNote::DeclaredButUtf8 { declared } => l.info(
                ENCODING,
                format!(
                    "the page declares {declared}, but its bytes are valid UTF-8; read as UTF-8"
                ),
                LossReason::Uncertain,
            ),
        }
    }
    let Some(d) = decoded else {
        return;
    };
    if d.replaced == 0 {
        return;
    }
    let what = format!(
        "{} byte sequences could not be decoded as {} and were replaced with U+FFFD",
        d.replaced,
        sniffed.encoding.name()
    );
    // Over 1% of the characters the text is no longer readable as a whole: a Warning and a
    // cut. Below it a reader still gets the text. A ramp would change only the severity word,
    // not what is written, so one step at 1% is enough.
    if d.replaced.saturating_mul(100) > d.chars {
        l.cut_for(ENCODING, what, LossReason::Damaged);
    } else {
        l.info(ENCODING, what, LossReason::Damaged);
    }
}

/// The loss of one parser cap. Each cap name is classed here; a new cap falls to the
/// default arm, a Warning and a cut, so it can never pass as Info by mistake.
pub(crate) fn parse_cap(hit: &CapHit, l: &mut Losses) {
    let CapHit {
        cap,
        value,
        max,
        at,
        unread,
        dropped,
        skipped,
    } = *hit;
    let mut where_ = String::new();
    if let Some(at) = at {
        where_.push_str(&format!(" from byte {at}"));
    }
    let mut tail = String::new();
    if dropped > 0 {
        tail.push_str(&format!(
            "; {dropped} start tags were dropped and their text joined the element around them"
        ));
    }
    if skipped > 0 {
        tail.push_str(&format!(
            "; {skipped} bytes of template, SVG or MathML content were skipped"
        ));
    }
    if unread > 0 {
        tail.push_str(&format!("; the last {unread} bytes were not read"));
    }
    match cap {
        "attrs" | "formatting_attrs" => l.info(
            MARKUP,
            format!(
                "elements with more than {max} attributes (up to {value}) kept only the first \
                 {max}; the text is kept"
            ),
            LossReason::Limit,
        ),
        "attr_bytes" => l.info(
            MARKUP,
            format!(
                "attributes over {max} bytes each (up to {value}) were dropped; the text is kept"
            ),
            LossReason::Limit,
        ),
        // A running total over all attributes of one formatting start tag.
        "formatting_attr_bytes" => l.info(
            MARKUP,
            format!(
                "attributes of formatting elements (a, b, i, em ...) past {max} bytes in total \
                 on one element (up to {value}) were dropped; the text is kept"
            ),
            LossReason::Limit,
        ),
        "xml_prefix_bytes" => l.info(
            MARKUP,
            format!(
                "a namespace prefix of {value} bytes is over the cap of {max}; the page was \
                 read as HTML"
            ),
            LossReason::Limit,
        ),
        "data_url_bytes" => l.info(
            MARKUP,
            format!(
                "a picture or address stored in the page (data: URL) of {value} bytes is over \
                 the cap of {max} bytes and was dropped; its element and text are kept"
            ),
            LossReason::Limit,
        ),
        "nodes" => l.cut(
            MARKUP,
            format!(
                "the page makes {value} nodes, more than the cap of {max}; the nodes after the \
                 cap were not read{tail}"
            ),
        ),
        "depth" => l.cut(
            MARKUP,
            format!(
                "elements are nested {value} levels deep, deeper than the cap of {max}; the \
                 deeper content is read as flat text, its structure is approximate{tail}"
            ),
        ),
        "work" => l.cut(
            MARKUP,
            format!("the parser's work reached its cap ({value} of {max} steps){where_}{tail}"),
        ),
        "open_elements" | "formatting_entries" | "pending_table_text" | "tag_attrs" => l.cut(
            MARKUP,
            format!(
                "the parser's cap {cap} was reached ({value} of {max}){where_}; the structure \
                 after it is approximate{tail}"
            ),
        ),
        _ => l.cut(
            MARKUP,
            format!("the parser's cap {cap} was reached ({value} of {max}){where_}{tail}"),
        ),
    }
}

/// The loss of a cap of the style sheet scan or the hidden check: hiding is less sure, no
/// text is dropped.
pub(crate) fn style_cap(hit: &CapHit, l: &mut Losses) {
    if hit.cap == "stopped" {
        let why = l.stop_reason();
        l.info(
            STYLES,
            format!(
                "{why} during the hiding check; {} elements were not checked against the style \
                 sheets and are kept",
                hit.dropped
            ),
            LossReason::Limit,
        );
        return;
    }
    let CapHit {
        cap,
        value,
        max,
        dropped,
        ..
    } = *hit;
    let count = if dropped > 0 {
        format!(" ({dropped} times)")
    } else {
        String::new()
    };
    l.info(
        STYLES,
        format!(
            "the hiding check reached its cap {cap} ({value} of {max}){count}; content it may \
             hide is kept"
        ),
        LossReason::Limit,
    );
}

/// The Info loss for a base address that was not used; `what` names it ("the base address",
/// "the input base address"). The address itself is not named: it may hold login text.
pub(crate) fn base_dropped(
    why: &crate::page::BaseDrop,
    what: &str,
    caps: &htmlparts::Caps,
    l: &mut Losses,
) {
    match why {
        crate::page::BaseDrop::Unusable => l.info(
            LINKS,
            format!(
                "{what} held login details in its path or named an invalid host; it was not \
                 used"
            ),
            LossReason::Unsupported,
        ),
        crate::page::BaseDrop::TooLong { .. } => l.info(
            LINKS,
            format!(
                "{what} is longer than the limit of {} bytes; it was not used",
                caps.max_link_bytes
            ),
            LossReason::Limit,
        ),
    }
}

/// What the SVG serialiser left out of the inline SVG pictures and the SVG files the page
/// carries, added up (one loss per kind).
pub(crate) fn svg(scripts: u32, refs_out: u32, left_out: u32, l: &mut Losses) {
    if scripts > 0 {
        l.info(
            crate::assets::PICTURES,
            format!(
                "{scripts} scripts, event handlers, script addresses and style code that \
                 imports other style sheets or may run code were left out of the SVG \
                 pictures; they are not run"
            ),
            LossReason::NotImplemented,
        );
    }
    if refs_out > 0 {
        l.info(
            crate::assets::PICTURES,
            format!(
                "{refs_out} references to shapes outside the picture, to pictures at other \
                 addresses or to data: addresses were left out of the SVG pictures; what they \
                 show is missing there"
            ),
            LossReason::NotImplemented,
        );
    }
    if left_out > 0 {
        l.info(
            crate::assets::PICTURES,
            format!(
                "{left_out} parts of the SVG pictures that Rezzer does not write into a picture \
                 file (style sheets, style and class attributes, url() values naming other \
                 files, unknown elements and attributes) were left out; the drawing may look \
                 different"
            ),
            LossReason::NotImplemented,
        );
    }
}

/// What the listing of scripts, data blocks, frames and custom elements found on one page,
/// for its losses ([`listing`]).
pub(crate) struct Listing {
    /// Entries met and listed, by entry kind.
    pub(crate) tallies: std::collections::BTreeMap<&'static str, crate::map::Tally>,
    pub(crate) handlers: u32,
    /// Links to script addresses, kept as text.
    pub(crate) script_links: u32,
    /// Frames and objects whose address is a script address.
    pub(crate) script_addresses: u32,
    pub(crate) srcdocs: u32,
    pub(crate) custom: Vec<(String, u32)>,
    pub(crate) custom_over: u32,
    /// Empty elements whose custom-looking name is no valid custom element name.
    pub(crate) custom_invalid: u32,
    /// Why entries were met but not listed (the address total or the element limit).
    pub(crate) why_cut: String,
}

impl Listing {
    /// Entries of `kind` met.
    pub(crate) fn met(&self, kind: &str) -> u32 {
        self.tallies.get(kind).map_or(0, |t| t.met)
    }

    /// Entries of the kinds met and listed, added up.
    fn tally(&self, kinds: &[&str]) -> (u32, u32) {
        kinds.iter().fold((0, 0), |(m, n), k| {
            let t = self.tallies.get(k).copied().unwrap_or_default();
            (m.saturating_add(t.met), n.saturating_add(t.listed))
        })
    }

    /// The clause that says how many of `met` entries are listed, when not all are.
    fn cut(&self, (met, listed): (u32, u32), what: &str) -> Option<String> {
        (listed < met).then(|| format!("{listed} of the {met} {what} are listed: {}", self.why_cut))
    }
}

/// The losses of the listing (spec 12.6, 13.1, 13.6, 18): one Info loss for the scripts, the
/// event handlers and the script addresses (links, frames and objects), one per kind of frame
/// or plug-in (frames, objects, embeds, canvas), one for `srcdoc` documents, one for empty
/// custom elements, and one when not every data block is listed. Templates and data blocks
/// are counted, not losses.
pub(crate) fn listing(f: &Listing, l: &mut Losses) {
    let scripts = f.tally(&["script"]);
    let mut what = Vec::new();
    if scripts.0 > 0 {
        what.push(format!(
            "the page has {} scripts; content they build when the page is shown is not here",
            scripts.0
        ));
    }
    what.extend(f.cut(scripts, "scripts"));
    if f.handlers > 0 {
        what.push(format!(
            "{} event handler attributes (onclick, onload and the like) are not run",
            f.handlers
        ));
    }
    if f.script_links > 0 {
        what.push(format!(
            "{} links point at script addresses (javascript:, vbscript:, livescript:); their \
             text is kept, the script is not run",
            f.script_links
        ));
    }
    if f.script_addresses > 0 {
        what.push(format!(
            "{} frames and objects name a script address; it is not run",
            f.script_addresses
        ));
    }
    if !what.is_empty() {
        l.info(BODY, what.join("; "), LossReason::NotImplemented);
    }
    let kinds: [(&[&str], &str, &str); 4] = [
        (
            &["iframe", "frame", "portal", "fencedframe"],
            "frames",
            "frames are not loaded; their addresses are listed",
        ),
        (
            &["object"],
            "object elements",
            "object elements are not loaded; their addresses are listed, their fallback \
             content is read",
        ),
        (
            &["embed"],
            "embed elements",
            "embed elements are not loaded; their addresses are listed",
        ),
        (
            &["canvas"],
            "canvas elements",
            "canvas elements are drawn by scripts, which are not run; their fallback content \
             is read",
        ),
    ];
    for (kinds, name, text) in kinds {
        let t = f.tally(kinds);
        if t.0 == 0 {
            continue;
        }
        let mut what = vec![format!("{} {text}", t.0)];
        what.extend(f.cut(t, name));
        l.info(BODY, what.join("; "), LossReason::NotImplemented);
    }
    if f.srcdocs > 0 {
        l.info(
            BODY,
            format!(
                "{} iframe srcdoc documents are not read; their lengths are listed",
                f.srcdocs
            ),
            LossReason::NotImplemented,
        );
    }
    if let Some(cut) = f.cut(f.tally(&["data-block"]), "data blocks") {
        l.info(BODY, cut, LossReason::Limit);
    }
    let custom = f
        .custom
        .iter()
        .fold(f.custom_over, |n, (_, k)| n.saturating_add(*k));
    if custom > 0 {
        let shown = crate::map::CUSTOM_NAMES_SHOWN;
        let mut names: Vec<String> = f
            .custom
            .iter()
            .take(shown)
            .map(|(n, _)| n.clone())
            .collect();
        let more = f.custom.len().saturating_sub(shown);
        if more > 0 {
            names.push(format!("and {more} more names"));
        }
        if f.custom_over > 0 {
            names.push(format!("and {} with names not kept", f.custom_over));
        }
        l.info(
            BODY,
            format!(
                "{custom} custom elements hold no content in the file ({}); scripts would build \
                 it",
                names.join(", ")
            ),
            LossReason::NotImplemented,
        );
    }
    if f.custom_invalid > 0 {
        l.info(
            BODY,
            format!(
                "{} empty elements have a hyphen in their name but no valid custom element \
                 name (a character the HTML standard does not allow there); their names are \
                 not shown",
                f.custom_invalid
            ),
            LossReason::Unsupported,
        );
    }
}

/// The losses of the forms read before the walk: one per cap reached.
pub(crate) fn forms(f: &htmlparts::Forms, l: &mut Losses) {
    for hit in &f.cut {
        let what = match hit.cap {
            "forms" => format!(
                "the page has {} forms, more than the cap of {}; the controls of the others \
                 were not read",
                hit.value, hit.max
            ),
            "fields" => format!(
                "the page has {} form controls, more than the cap of {}; the others were not \
                 read",
                hit.value, hit.max
            ),
            "options" => format!(
                "the form controls have {} options, more than the cap of {}; the others were \
                 not read",
                hit.value, hit.max
            ),
            "value_chars" => format!(
                "form values, names or rules longer than {} characters were cut",
                hit.max
            ),
            "link_bytes" => format!("form addresses longer than {} bytes were left out", hit.max),
            "depth_names" => format!(
                "{} below the depth cap of {}: {} form is known, but the text of {} label or \
                 fieldset legend was moved out of it by the cap and is not read as a name",
                if hit.value == 1 {
                    "1 form control sits".to_owned()
                } else {
                    format!("{} form controls sit", hit.value)
                },
                hit.max,
                if hit.value == 1 { "its" } else { "their" },
                if hit.value == 1 { "its" } else { "their" },
            ),
            other => format!("a form cap was reached ({other})"),
        };
        // Controls and options not read are content lost; a cut value or a left-out address
        // is a fact of a field that is still read.
        if matches!(hit.cap, "forms" | "fields" | "options") {
            l.cut_for(FORMS, what, LossReason::Limit);
        } else {
            l.info(FORMS, what, LossReason::Limit);
        }
    }
}

/// The one loss of a page that counts the values withheld (spec 10.4, Global Constraints):
/// the secret form values (`form`) and the secret `meta` values (`meta`: CSRF tokens and
/// `set-cookie`), each counted. Never a value, never a length.
pub(crate) fn withheld(form: u64, meta: u64, l: &mut Losses) {
    const FORM_WHY: &str =
        "password, hidden and other secret form fields are listed without their values";
    const META_WHY: &str = "CSRF token and set-cookie meta tags are listed without their values";
    let what = match (form, meta) {
        (0, 0) => return,
        (n, 0) => format!("{}: {FORM_WHY}", were(n, "form value", "form values")),
        (0, n) => format!("{}: {META_WHY}", were(n, "meta value", "meta values")),
        (f, m) => format!(
            "{} values were withheld: {} ({FORM_WHY}) and {} ({META_WHY})",
            f.saturating_add(m),
            counted(f, "form value", "form values"),
            counted(m, "meta value", "meta values")
        ),
    };
    l.info(PAGE, what, LossReason::Unsupported);
}

/// `1 form value was withheld`, `2 form values were withheld`.
fn were(n: u64, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one} was withheld")
    } else {
        format!("{n} {many} were withheld")
    }
}

fn counted(n: u64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The losses of the walk's counts. Every field is named (no `..`), so a field added to
/// [`WalkFacts`] does not compile here until it has its loss.
pub(crate) fn walk(facts: &WalkFacts, l: &mut Losses) {
    let WalkFacts {
        hidden_first,
        hidden,
        noframes_raw,
        not_read,
        stopped,
        descriptions_left_out,
        table_model_errors,
        table_stray_text,
        layout_tables,
        // Counted in the page facet (`PageCounts::figures`): a figure's content is read.
        figures: _,
        // Counted in the page facet (`PageCounts::code_language_unread`): the code is read.
        code_language_unread: _,
        nested_tables,
        table_facts_left_out,
        landmarks_in_place,
        mains_in_place,
        // Said by the chrome step (`crate::chrome::plan`), with the main regions.
        empty_mains: _,
        pictures_in_code,
        foreign_parts,
        // Said with the SVG files the page carries ([`svg`]), from lib.rs.
        svg_scripts: _,
        svg_refs_out: _,
        svg_left_out: _,
        math_links,
        object_fallback_parts,
        // Said with the listing ([`listing`]): handlers with the scripts, custom elements on
        // their own. Templates are counted, not a loss (spec 13.4).
        handlers: _,
        templates: _,
        custom_empty: _,
        custom_names_over: _,
        custom_names_invalid: _,
        slotted_left_out,
        slotted_pictures,
        lifted_left_out,
        nameless_links,
    } = facts;
    if *nameless_links > 0 {
        l.info(
            LINKS,
            format!(
                "{nameless_links} links have no text and no name (no aria-labelledby, \
                 aria-label or title); their address is shown as their text"
            ),
            LossReason::Damaged,
        );
    }
    if *lifted_left_out > 0 {
        l.info(
            BODY,
            format!(
                "{lifted_left_out} runs of text, links or pictures below the depth limit stood \
                 in content that is not shown (such as a formula's annotation) and were left out"
            ),
            LossReason::Limit,
        );
    }
    if *slotted_left_out > 0 {
        l.info(
            BODY,
            format!(
                "{slotted_left_out} light children of shadow hosts ({slotted_pictures} \
                 pictures among them) are assigned to slots the read does not enter (in a \
                 select, a formula's annotation or the fallback of an object shown as a \
                 picture) or to no slot inside a formula, and were left out; \
                 their scripts and event handlers are listed"
            ),
            LossReason::Unsupported,
        );
    }
    if *noframes_raw > 0 {
        l.info(
            BODY,
            format!(
                "{noframes_raw} noframes elements inside noframes content were left out; their \
                 content is raw text that is not read as HTML"
            ),
            LossReason::Unsupported,
        );
    }
    if *math_links > 0 {
        l.info(
            BODY,
            format!(
                "{math_links} links inside formulas were left out; their text is kept in the \
                 formula"
            ),
            LossReason::NotImplemented,
        );
    }
    if *object_fallback_parts > 0 {
        l.info(
            BODY,
            format!(
                "{object_fallback_parts} links and pictures in the fallback of object pictures \
                 were not read; the fallback text is the picture's alt text"
            ),
            LossReason::NotImplemented,
        );
    }
    if *foreign_parts > 0 {
        l.info(
            BODY,
            format!(
                "{foreign_parts} parts of svg or math elements stood outside them (the depth \
                 limit lifted them out) and were left out"
            ),
            LossReason::Limit,
        );
    }
    if *pictures_in_code > 0 {
        l.info(
            BODY,
            format!(
                "{pictures_in_code} pictures inside preformatted text were left out; the text \
                 around them is kept"
            ),
            LossReason::NotImplemented,
        );
    }
    if *hidden > 0 {
        let what = match hidden_first {
            Some(first) => format!(
                "{hidden} hidden parts of the page were left out; the first with text: \
                 \"{first}\""
            ),
            None => format!("{hidden} hidden parts of the page, none with text, were left out"),
        };
        l.info(BODY, what, LossReason::Unsupported);
    }
    if *not_read > 0 {
        l.info(
            BODY,
            format!(
                "{not_read} select and textarea elements were not read as form controls; their \
                 values are not shown"
            ),
            LossReason::Limit,
        );
    }
    if *stopped {
        l.stopped("reading the body");
    }
    if *descriptions_left_out > 0 {
        l.info(
            TABLES,
            format!(
                "{descriptions_left_out} table descriptions and picture captions \
                 (aria-describedby text) were left out: the descriptions already copied as \
                 much text as the page holds"
            ),
            LossReason::Limit,
        );
    }
    if *table_model_errors > 0 {
        l.info(
            TABLES,
            format!(
                "{table_model_errors} tables have cell spans that overlap; their header column \
                 and sort keys are not read"
            ),
            LossReason::Damaged,
        );
    }
    if *table_stray_text > 0 {
        l.info(
            TABLES,
            format!(
                "{table_stray_text} blocks a table held outside its cells are shown before the \
                 table"
            ),
            LossReason::Uncertain,
        );
    }
    if *layout_tables > 0 {
        l.info(
            TABLES,
            format!(
                "{layout_tables} tables without header cells hold headings, tables, forms or \
                 lists, or have one row or one column; read as page layout"
            ),
            LossReason::Uncertain,
        );
    }
    if *nested_tables > 0 {
        l.info(
            TABLES,
            format!(
                "{nested_tables} data tables inside table cells were flattened into their cell \
                 (cells joined with \" / \", rows with \"; \")"
            ),
            LossReason::NotImplemented,
        );
    }
    if *table_facts_left_out > 0 {
        l.info(
            TABLES,
            format!(
                "{table_facts_left_out} tables read as layout or flattened into a cell lost \
                 their own facts (description, header rows or column, sort keys)"
            ),
            LossReason::NotImplemented,
        );
    }
    let in_place = (*landmarks_in_place).max(*mains_in_place);
    if in_place > 0 {
        let mains = if *mains_in_place > 0 {
            format!(", {mains_in_place} of them main content")
        } else {
            String::new()
        };
        l.info(
            BODY,
            format!(
                "{in_place} page regions (landmarks such as navigation or main content) were \
                 read in place, not as regions: table cells, list items, regions nested too \
                 deep, or regions inside headings or code{mains}"
            ),
            LossReason::Uncertain,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every field of the walk's facts set: a field added later breaks this literal until
    /// the test (and the mapping) name it.
    fn all_set() -> WalkFacts {
        WalkFacts {
            hidden_first: Some("first".into()),
            hidden: 1,
            not_read: 1,
            stopped: true,
            descriptions_left_out: 1,
            table_model_errors: 1,
            table_stray_text: 1,
            layout_tables: 1,
            figures: 1,
            code_language_unread: 1,
            nested_tables: 1,
            table_facts_left_out: 1,
            landmarks_in_place: 1,
            mains_in_place: 1,
            empty_mains: 1,
            pictures_in_code: 1,
            foreign_parts: 1,
            svg_scripts: 1,
            svg_refs_out: 1,
            svg_left_out: 1,
            math_links: 1,
            object_fallback_parts: 1,
            handlers: 1,
            templates: 1,
            custom_empty: vec![("x-a".into(), 1)],
            custom_names_over: 1,
            custom_names_invalid: 1,
            noframes_raw: 1,
            slotted_left_out: 1,
            slotted_pictures: 1,
            lifted_left_out: 1,
            nameless_links: 1,
        }
    }

    fn losses_of(f: &WalkFacts) -> Vec<Loss> {
        let mut l = Losses::new("");
        walk(f, &mut l);
        l.into_parts().0
    }

    #[test]
    fn every_walk_fact_becomes_a_named_loss() {
        assert!(losses_of(&WalkFacts::default()).is_empty());
        let full = all_set();
        let all = losses_of(&full);
        // `hidden` and `hidden_first` share one loss, as do the two landmark counts.
        // The three SVG counts are said by `svg` with the files' counts.
        assert_eq!(all.len(), 18, "{all:#?}");
        let mut seen = std::collections::BTreeSet::new();
        for l in &all {
            assert!(seen.insert(l.what.clone()), "{l:?}");
            assert!(!l.what.contains("  "), "two spaces: {l:?}");
        }
        // Each count on its own gives exactly one loss.
        let one = |f: fn(&mut WalkFacts)| {
            let mut w = WalkFacts::default();
            f(&mut w);
            losses_of(&w).len()
        };
        assert_eq!(one(|w| w.hidden = 1), 1);
        assert_eq!(one(|w| w.not_read = 1), 1);
        assert_eq!(one(|w| w.foreign_parts = 1), 1);
        assert_eq!(one(|w| w.svg_scripts = 1), 0);
        assert_eq!(one(|w| w.svg_refs_out = 1), 0);
        assert_eq!(one(|w| w.svg_left_out = 1), 0);
        assert_eq!(one(|w| w.math_links = 1), 1);
        assert_eq!(one(|w| w.object_fallback_parts = 1), 1);
        // Handlers and custom elements are said with the listing; templates are no loss.
        assert_eq!(one(|w| w.handlers = 1), 0);
        assert_eq!(one(|w| w.templates = 1), 0);
        assert_eq!(one(|w| w.custom_names_over = 1), 0);
        assert_eq!(one(|w| w.custom_names_invalid = 1), 0);
        assert_eq!(one(|w| w.noframes_raw = 1), 1);
        assert_eq!(one(|w| w.slotted_left_out = 1), 1);
        assert_eq!(one(|w| w.lifted_left_out = 1), 1);
        assert_eq!(one(|w| w.nameless_links = 1), 1);
        // Said with the light children it is a part of.
        assert_eq!(one(|w| w.slotted_pictures = 1), 0);
        assert_eq!(one(|w| w.stopped = true), 1);
        assert_eq!(one(|w| w.descriptions_left_out = 1), 1);
        assert_eq!(one(|w| w.table_model_errors = 1), 1);
        assert_eq!(one(|w| w.table_stray_text = 1), 1);
        assert_eq!(one(|w| w.layout_tables = 1), 1);
        assert_eq!(one(|w| w.nested_tables = 1), 1);
        assert_eq!(one(|w| w.table_facts_left_out = 1), 1);
        assert_eq!(one(|w| w.landmarks_in_place = 1), 1);
        assert_eq!(one(|w| w.mains_in_place = 1), 1);
        assert_eq!(one(|w| w.pictures_in_code = 1), 1);
        // An empty main is said by the chrome step, which reads it with the main regions.
        assert_eq!(one(|w| w.empty_mains = 1), 0);
        // The first hidden text is named.
        assert!(all.iter().any(|l| l.what.contains("\"first\"")));
    }

    #[test]
    fn only_the_stop_cuts() {
        let mut l = Losses::new("");
        walk(
            &WalkFacts {
                stopped: false,
                ..all_set()
            },
            &mut l,
        );
        assert!(!l.is_cut());
        let mut l = Losses::new("");
        walk(&all_set(), &mut l);
        assert!(l.is_cut());
    }

    fn hit(cap: &'static str) -> CapHit {
        CapHit {
            cap,
            value: 9,
            max: 8,
            at: None,
            unread: 0,
            dropped: 0,
            skipped: 0,
        }
    }

    #[test]
    fn each_attribute_byte_cap_names_its_own_limit() {
        // One attribute over the cap, against the attributes of one formatting element (`a`,
        // `b` ...) over the cap in total: the two read differently.
        let what = |cap| {
            let mut l = Losses::new("");
            parse_cap(&hit(cap), &mut l);
            l.into_parts().0.remove(0).what
        };
        assert_eq!(
            what("attr_bytes"),
            "attributes over 8 bytes each (up to 9) were dropped; the text is kept"
        );
        assert_eq!(
            what("formatting_attr_bytes"),
            "attributes of formatting elements (a, b, i, em ...) past 8 bytes in total on one \
             element (up to 9) were dropped; the text is kept"
        );
    }

    #[test]
    fn parse_caps_are_classed() {
        for (cap, cut) in [
            ("attrs", false),
            ("formatting_attrs", false),
            ("attr_bytes", false),
            ("formatting_attr_bytes", false),
            ("xml_prefix_bytes", false),
            ("data_url_bytes", false),
            ("nodes", true),
            ("depth", true),
            ("work", true),
            ("open_elements", true),
            ("formatting_entries", true),
            ("pending_table_text", true),
            ("tag_attrs", true),
            ("a_cap_added_later", true),
        ] {
            let mut l = Losses::new("p");
            parse_cap(&hit(cap), &mut l);
            assert_eq!(l.is_cut(), cut, "{cap}");
            let (list, _) = l.into_parts();
            assert_eq!(list.len(), 1);
            let sev = if cut {
                Severity::Warning
            } else {
                Severity::Info
            };
            assert_eq!(list[0].severity, sev, "{cap}");
            assert_eq!(list[0].why, LossReason::Limit, "{cap}");
            assert!(list[0].location.starts_with("p: "));
        }
        let mut l = Losses::new("");
        style_cap(&hit("css_checks"), &mut l);
        assert!(!l.is_cut());
    }
}
