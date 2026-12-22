// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The mapping of the neutral walk into model blocks (spec R41):
//!
//! | Walk | Model |
//! |---|---|
//! | `Heading` | `Heading` (its anchor is set by the final pass) |
//! | `Paragraph` | `Paragraph` with its role (`address`) |
//! | `List` | `List`; item numbers that do not count up become each item's first text |
//! | `Quote` | `Quote`, `cite` resolved and in its stored form |
//! | `Code` | `Code` |
//! | `Rule` | `Rule` |
//! | `Details` | `Callout { kind: Details, title: summary text, folded: Some(!open) }` |
//! | `Figure` | its blocks, then the caption as `Paragraph { role: "caption" }` |
//! | `Aside` | `Callout { kind: Note, title: "Sidebar" }` |
//! | `Note` | a footnote definition `Section` (`fn:<label>`) when a reference names it, else as its element (see [`crate::notes`]) |
//! | `Table` | `Table`, the caption as plain text |
//! | `Region` | `Section` with the anchor `region:<n>` (see [`crate::chrome`]), its own id inside |
//!
//! Ids: only an id an in-page link points at becomes an anchor (see [`crate::links`]): a
//! block's id is its anchor, a heading's id a mark at the start of its text (its anchor is its
//! slug), an id inside text a mark at its place. An id with no block slot free (a figure's,
//! or one in a summary or caption, which become plain titles) goes on the first block the
//! element gives, else into a paragraph of marks before it, so no targeted id is lost.
//!
//! Links: an address into the page itself keeps its fragment as `#<fragment>` with
//! `internal: true`, for the final pass to resolve; any other address is resolved and kept in
//! its stored form (no user information). A `javascript:` link and a `data:` link keep their
//! text only; the script links are counted, the `data:` links listed in their stored form.
//!
//! Every block, inline and cell is charged to the budget's element count, every text run to
//! its text size. Soft hyphens and zero width spaces are dropped (they would split a word for
//! search), and the white space at the start and end of each paragraph, heading, cell and
//! caption.

use htmlparts::{
    Base, HBlock, HCell, HInline, HPicture, HTable, Listed, NoteMark, SvgFacts, needs_base,
    resolve_checked_with, scheme, stored_href,
};
use rezzer_limits::Budget;
use rezzer_model::{
    Anchor, Block, CalloutKind, Cell, CellMedia, Embedded, Inline, PictureNote, SectionKind,
    TableNote, plain_text,
};

use crate::assets::{MediaFound, Outcome, Pictures, Unresolved};

use crate::chrome::{self, Found};
use crate::links::{IdTargets, Kind, LinkBook, Seen, page_fragment};
use crate::notes;

/// Levels of nested blocks (a list in a quote in a list) the model gets; deeper blocks are
/// written in the block at this level, after what it holds before them, so their text stays
/// and only the nesting is lost (counted). Reason: real pages nest a few levels; the renderer
/// writes each level as an indent or a `>`, so at 64 levels a line already starts with over
/// a hundred marks, and the model's consumers walk blocks by recursion. The walk's own bound
/// is the tree's depth cap (256), which is far above any nesting worth keeping.
pub(crate) const MAX_NEST: usize = 64;

/// The link pass reads the clock at the first link (or quote cite) and then once every this
/// many. Reason: a link costs at most a few passes over `Caps::max_link_bytes` (8 KiB) plus its
/// own text, so 64 links are at most a few megabytes of string work, well under a millisecond;
/// the stop comes that late at most, and a page of short links reads the clock 64 times less
/// often than once a link. The reading at the first link stops a read that is already late
/// before any target. With a counted clock every reading is a step, so the tests see the
/// cadence exactly. Public for the tests only.
#[doc(hidden)]
pub const LINK_TIME_EVERY: u64 = 64;

/// Bytes of a value of a listed script, data block or frame kept in its entry (a `type`, an
/// `id`, a `title`, a `width` or a `height`); a longer one is cut at a character boundary and
/// marked with `...`. Reason: real values are short (a media type is at most 255 bytes by RFC
/// 6838, a frame title a sentence, an id or a size a word); the attributes may hold a
/// megabyte each, and a listing is a fact about the page, not its text. Public for the tests.
#[doc(hidden)]
pub const LISTED_VALUE_BYTES: usize = 256;

/// Names of empty custom elements the loss shows; the others are counted ("and 3 more
/// names"). Reason: the loss is one line an agent reads; a few names say what kind of page it
/// is (`app-root`, `cookie-consent`), and the page facet holds them all. Public for the
/// tests.
#[doc(hidden)]
pub const CUSTOM_NAMES_SHOWN: usize = 8;

/// The listed entries of one kind of a page: met, and listed (the others were left out by
/// the address total or the element limit).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Tally {
    pub(crate) met: u32,
    pub(crate) listed: u32,
}

/// Where a listed address leads.
enum Lead {
    Remote(String),
    Local(String),
    /// A `data:` address, in its stored form (type and size).
    Data(String),
    /// A script address: never a target or a name.
    Script,
    /// Relative to a base that was not used.
    NoBase,
    Unusable,
    /// A part of the archive or mail the page came in, in its stored form: listed, never read.
    Part(String),
}

impl Lead {
    /// The word of a listed entry; `container` names what holds the parts (`archive`).
    fn word(&self, container: &str) -> String {
        match self {
            Lead::Remote(_) => "remote".into(),
            Lead::Local(_) => "local".into(),
            Lead::Data(_) => "data".into(),
            Lead::Script => "script address, not run".into(),
            Lead::NoBase => "relative to a base address that was not used".into(),
            Lead::Unusable => "address not usable".into(),
            Lead::Part(_) => format!("{container} part, not read"),
        }
    }

    /// The stored address, and whether it may name the entry (a `data:` address never does).
    fn target(self) -> (Option<String>, bool) {
        match self {
            Lead::Remote(t) | Lead::Local(t) | Lead::Part(t) => (Some(t), true),
            Lead::Data(t) => (Some(t), false),
            _ => (None, false),
        }
    }
}

/// True when an address runs a script (`javascript:`, `vbscript:`, `livescript:`), read as a
/// browser reads it (white space and tabs inside the scheme skipped).
fn script_address(written: &str) -> bool {
    crate::work::add(1 + written.len() as u64 / 64);
    let t = written.trim_matches(|c: char| c <= ' ');
    if crate::assets::is_data(t) {
        return false;
    }
    matches!(
        stored_href(t).as_str(),
        "javascript:" | "vbscript:" | "livescript:"
    )
}

/// True for a control character or one that changes the direction or the lines of the text
/// around it.
fn odd(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}' | '\u{2029}'
        )
        || ('\u{202a}'..='\u{202e}').contains(&c)
        || ('\u{2066}'..='\u{2069}').contains(&c)
}

/// Why a listed script's text has no size: the cap that cut it, or the stop.
fn cut_text(cap: Option<&str>) -> String {
    match cap {
        Some("stopped") => "the read stopped inside its text".into(),
        Some(cap) => format!("the {cap} cap cut its text"),
        None => "its text was cut".into(),
    }
}

/// A value of a listed entry: control and direction characters (which could turn the line
/// around) as `_`, cut at [`LISTED_VALUE_BYTES`] with `...`.
fn listed_value(v: &str) -> String {
    crate::work::add(1 + v.len() as u64 / 64);
    let mut out = String::new();
    for c in v.chars() {
        if out.len() + c.len_utf8() > LISTED_VALUE_BYTES {
            out.push_str("...");
            return out;
        }
        out.push(if odd(c) { '_' } else { c });
    }
    out
}

/// A list of addresses held once and shared.
type Shared = std::rc::Rc<[String]>;

/// The state of one mapping.
pub(crate) struct Mapper<'a> {
    budget: &'a Budget,
    /// The page's own address, read once, for `cite` and link targets.
    base: Option<&'a Base>,
    /// The element budget ran out: nothing more is built.
    pub(crate) stopped: bool,
    /// Text runs left out because each is over the text size limit.
    pub(crate) text_cut: u32,
    /// The largest such run, in bytes.
    pub(crate) text_cut_max: u64,
    /// Containers written flat because they are nested deeper than [`MAX_NEST`].
    pub(crate) flattened: u32,
    /// Link targets left out because each is over the text size limit.
    pub(crate) targets_cut: u32,
    /// The ids links point at, and their anchors.
    targets: &'a mut IdTargets,
    /// Links that run a script (`javascript:`, `vbscript:`, `livescript:`), kept as text.
    pub(crate) script_links: u32,
    /// The stored form of each `data:` link, kept as text, in page order.
    pub(crate) data_links: Vec<String>,
    /// The link list and the counts of every link met.
    pub(crate) book: LinkBook,
    /// The notes of the tables that have facts to note, in page order.
    pub(crate) tables: Vec<TableNote>,
    /// Quote cites not stored (login text in a path, or an invalid host).
    pub(crate) cites_dropped: u32,
    /// Inside a caption or summary, whose links become plain text.
    in_title: bool,
    /// In-page links met in captions and summaries (counted, not checked).
    pub(crate) title_links: u32,
    /// Data tables met so far (the ordinal in a note's anchor `table:<n>`).
    table_no: u32,
    /// The ordinal of the table the last note belongs to.
    noted_no: u32,
    /// The anchor prefix of the page, as for ids.
    pub(crate) anchor_prefix: String,
    /// For each form control (by its `ControlRef`): its field and the field's anchor.
    pub(crate) field_marks: Vec<(usize, Anchor)>,
    /// The fields marked so far: a radio group is marked at its first button shown, so each
    /// anchor stands once in the text.
    marked_fields: std::collections::BTreeSet<usize>,
    /// Links met so far, for [`LINK_TIME_EVERY`].
    links_met: u64,
    /// The limit (`time` or `cancelled`) that stopped the link pass.
    pub(crate) link_stop: Option<&'static str>,
    /// Links met after the stop: their text is kept, their target was not read.
    pub(crate) links_unread: u64,
    /// Quote cites met after the stop: the quote is kept, its address was not read.
    pub(crate) cites_unread: u64,
    /// The scheme of a base that was not used for its length (see
    /// [`crate::page::Scan::unknown_base`]): an address that needs the base has no target.
    pub(crate) unknown_base: Option<String>,
    /// Links that need a base that is not known: their text is kept, they have no target.
    pub(crate) unknown_links: u32,
    /// Quote cites that need a base that is not known: not stored.
    pub(crate) unknown_cites: u32,
    /// `Caps::max_address_bytes`: the most bytes of link targets and cites the body stores.
    pub(crate) max_addresses: usize,
    /// Bytes of link targets and cites stored so far.
    addresses: std::cell::Cell<usize>,
    /// The total was reached: no later address is stored.
    addresses_full: std::cell::Cell<bool>,
    /// Link targets not stored because the total was reached; the link text is kept.
    pub(crate) targets_over_total: u32,
    /// Quote cites not stored because the total was reached.
    pub(crate) cites_over_total: u32,
    /// The regions mapped so far, in page order: the `n` of each `region:<n>` section.
    pub(crate) regions: Vec<Found>,
    /// Levels of sections the chrome step puts around a region other than the main one (2
    /// when it moves the chrome, 1 when it wraps it in place): the region's blocks are mapped
    /// that much deeper, so the nesting stays within [`MAX_NEST`].
    pub(crate) region_nest: usize,
    /// The chrome step adds a `place` paragraph to each region it moves: charged here.
    pub(crate) region_place: bool,
    /// Levels of sections the chrome step may put around top-level content that is in no
    /// region (2 when it moves the chrome: the trailing section, then the run's own).
    pub(crate) loose_nest: usize,
    /// The pictures whose bytes the page carries; `None` reads no picture.
    pub(crate) pics: Option<Pictures<'a>>,
    /// What holds the page's parts (`archive`, `mail`), for the words of listed entries.
    pub(crate) container: &'a str,
    /// The notes of the pictures, in page order.
    pub(crate) notes: Vec<PictureNote>,
    /// Picture addresses not stored because the page's total was reached.
    pub(crate) pictures_over_total: u32,
    /// The pictures of the block being mapped, by asset id with the words of their place
    /// when those differ from the asset's alt text, whether a mark in the text points at it,
    /// and whether its element was charged with the mark (so the media block is written
    /// whatever the element limit: no mark without its target): written after the block (or
    /// into its cell).
    media_after: Vec<After>,
    /// The alt text of the last picture that left the line (an asset, a spacer, a tracking
    /// pixel), while a link's text is mapped: a link left with nothing to show gets it.
    removed_alt: Option<Option<String>>,
    /// A remote (first) or local (second) address was not listed, or not kept, for the
    /// address total: each kind's loss says so on its own.
    pub(crate) listing_cut: (bool, bool),
    /// Asset ids given to a media block as its anchor: the first media block of an asset
    /// marked in text gets it, so each anchor names one block.
    anchored: std::collections::HashSet<String>,
    /// Mapping the text of a table cell: a picture goes into the cell's media, with no mark.
    in_cell: bool,
    /// The white space before the place of a picture or a control (see [`Gap`]).
    gap: Gap,
    /// Remote and local addresses listed so far (`remote picture <n>`, `local picture <n>`).
    pub(crate) remote_listed: u32,
    pub(crate) local_listed: u32,
    /// Remote and local style sheet addresses listed so far (`remote style sheet <n>`, `local
    /// style sheet <n>`), and those the page's address total left out.
    pub(crate) sheets_listed: (u32, u32),
    pub(crate) sheets_over_total: u32,
    /// The `part-missing` entries of the pictures, one per address.
    pub(crate) picture_embedded: Vec<Embedded>,
    /// For each `picture` element's source list met (keyed by its pointer; the entry keeps
    /// the list, so the pointer is not reused): its index in `picture_lists`, `None` when
    /// none of it was stored.
    sources_cache: std::collections::HashMap<usize, (Shared, Option<u32>)>,
    /// The stored source lists of the `picture` elements (`Page::picture_sources`): each
    /// once, the notes of its imgs refer to it.
    pub(crate) picture_lists: Vec<Vec<String>>,
    /// Formulas the page gives no TeX for: their characters are written as code.
    pub(crate) formulas_without_tex: u32,
    /// Formulas with TeX whose fallback picture (an `img` with the TeX as alt text, or an
    /// `altimg`) was left out.
    pub(crate) formula_fallbacks: u32,
    /// Inline SVG pictures not serialised: the page's SVG total was reached.
    pub(crate) svg_over_total: u32,
    /// Inline SVG pictures that draw nothing the page holds: no asset.
    pub(crate) svg_empty: u32,
    /// Audio and video elements of the bodies before this one (`BodyState`), so the names
    /// count on across them.
    pub(crate) media_before: (u32, u32),
    /// Audio and video elements listed, by kind.
    pub(crate) videos: u32,
    pub(crate) audios: u32,
    /// Media addresses that cannot be used, not listed for the address total, and media the
    /// page carries that gave no asset.
    pub(crate) media_unusable: u32,
    pub(crate) media_over_total: u32,
    pub(crate) media_unread: u32,
    /// Scripts, data blocks and frames of the bodies before this one, by entry kind
    /// (`BodyState::listed`), so the names count on across them.
    pub(crate) listed_before: std::collections::BTreeMap<&'static str, u32>,
    /// Scripts, data blocks and frames met and listed on this page, by entry kind.
    pub(crate) tallies: std::collections::BTreeMap<&'static str, Tally>,
    /// Frames and objects whose address is a script address (never run).
    pub(crate) script_addresses: u32,
    /// `iframe` elements with a `srcdoc` document (not read).
    pub(crate) srcdocs: u32,
    /// The largest listed data block whose size is known, as (its entry's name, bytes); the
    /// first of equal sizes.
    pub(crate) largest_data_block: Option<(String, u64)>,
    /// Addresses of listed entries resolved so far, for the clock ([`LINK_TIME_EVERY`]).
    listing_resolves: u64,
    /// The limit (`time` or `cancelled`) that stopped the listing.
    pub(crate) listing_stop: Option<&'static str>,
    /// The notes that become footnotes, and the references to them (see [`crate::notes`]).
    pub(crate) note_plan: notes::Plan,
    /// Note references that name no note that became a footnote: they stay links.
    pub(crate) note_refs_kept: u32,
    /// Footnotes being mapped: a back link to a reference inside one is left out.
    in_note: u32,
    /// The marker text of each footnote reference written in its place (the first one), by
    /// the reference's id.
    pub(crate) note_markers: std::collections::BTreeMap<String, String>,
}

impl<'a> Mapper<'a> {
    pub(crate) fn new(
        budget: &'a Budget,
        base: Option<&'a Base>,
        targets: &'a mut IdTargets,
        book: LinkBook,
    ) -> Self {
        Mapper {
            budget,
            base,
            stopped: false,
            text_cut: 0,
            text_cut_max: 0,
            flattened: 0,
            targets_cut: 0,
            targets,
            script_links: 0,
            data_links: Vec::new(),
            book,
            tables: Vec::new(),
            cites_dropped: 0,
            in_title: false,
            title_links: 0,
            table_no: 0,
            noted_no: 0,
            anchor_prefix: String::new(),
            field_marks: Vec::new(),
            marked_fields: std::collections::BTreeSet::new(),
            links_met: 0,
            link_stop: None,
            links_unread: 0,
            cites_unread: 0,
            unknown_base: None,
            unknown_links: 0,
            unknown_cites: 0,
            max_addresses: htmlparts::Caps::default().max_address_bytes,
            addresses: std::cell::Cell::new(0),
            addresses_full: std::cell::Cell::new(false),
            targets_over_total: 0,
            cites_over_total: 0,
            regions: Vec::new(),
            region_nest: 0,
            region_place: false,
            loose_nest: 0,
            pics: None,
            container: "",
            notes: Vec::new(),
            pictures_over_total: 0,
            media_after: Vec::new(),
            anchored: std::collections::HashSet::new(),
            removed_alt: None,
            listing_cut: (false, false),
            in_cell: false,
            gap: Gap::None,
            remote_listed: 0,
            local_listed: 0,
            sheets_listed: (0, 0),
            sheets_over_total: 0,
            picture_embedded: Vec::new(),
            sources_cache: std::collections::HashMap::new(),
            picture_lists: Vec::new(),
            formulas_without_tex: 0,
            formula_fallbacks: 0,
            svg_over_total: 0,
            svg_empty: 0,
            media_before: (0, 0),
            videos: 0,
            audios: 0,
            media_unusable: 0,
            media_over_total: 0,
            media_unread: 0,
            listed_before: std::collections::BTreeMap::new(),
            tallies: std::collections::BTreeMap::new(),
            script_addresses: 0,
            srcdocs: 0,
            largest_data_block: None,
            listing_resolves: 0,
            listing_stop: None,
            note_plan: notes::Plan::default(),
            note_refs_kept: 0,
            in_note: 0,
            note_markers: std::collections::BTreeMap::new(),
        }
    }

    /// Writes a note reference as the footnote reference `label` (see [`crate::notes`]). Its
    /// text goes with it when it is only a marker; else the text stays before the footnote
    /// reference. Its ids stay.
    fn note_ref(
        &mut self,
        label: &str,
        inlines: Vec<HInline>,
        depth: usize,
        out: &mut Vec<Inline>,
    ) {
        let id = format!("{}{label}", self.anchor_prefix);
        let kept: Vec<HInline> = if notes::only_marker(&inlines) {
            // The page's marker, written instead of the reference when its footnote is not
            // in the output (see [`notes::lift`]). Short: at most a few characters.
            if !self.note_markers.contains_key(&id) {
                let marker: String = inlines
                    .iter()
                    .filter_map(|i| match i {
                        HInline::Text { text, .. } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect();
                self.note_markers
                    .insert(id.clone(), marker.trim().to_string());
            }
            inlines
                .into_iter()
                .filter(|i| matches!(i, HInline::Id(_)))
                .collect()
        } else {
            inlines
        };
        out.extend(self.inlines(kept, depth));
        if self.charge() {
            self.gap = Gap::None;
            out.push(Inline::FootnoteRef { id });
        }
    }

    /// Charges one link or quote cite as a work step and reads the clock at the first one and
    /// every [`LINK_TIME_EVERY`] after it, also when the read is already late: each can copy
    /// the base, up to `Caps::max_link_bytes`, so the pass is not bounded by the tree alone.
    /// False once the link pass is stopped.
    fn link_time(&mut self) -> bool {
        crate::work::add(1);
        if self.link_stop.is_none() {
            self.links_met = self.links_met.saturating_add(1);
            if (self.links_met - 1).is_multiple_of(LINK_TIME_EVERY)
                && let Err(hit) = self.budget.check_time()
            {
                self.link_stop = Some(hit.limit);
            }
        }
        self.link_stop.is_none()
    }

    /// Adds an address of `len` bytes, and [`STORED_ADDRESS_COST`], to the page's total of
    /// stored addresses; false (and
    /// nothing added) when it would pass `Caps::max_address_bytes`. Once that happens no later
    /// address is stored either, so what is kept is the addresses of the page up to a point.
    /// It takes `&self` (the total is in cells) so the picture reading can charge the
    /// addresses it keeps while it also reads the base.
    fn store_address(&self, len: usize) -> bool {
        if !self.addresses_full.get() {
            match self
                .addresses
                .get()
                .checked_add(len.saturating_add(STORED_ADDRESS_COST))
            {
                Some(t) if t <= self.max_addresses => {
                    self.addresses.set(t);
                    return true;
                }
                _ => self.addresses_full.set(true),
            }
        }
        false
    }

    /// True when `address` needs a base and the page's base is not known.
    fn base_unknown_for(&self, address: &str) -> bool {
        self.unknown_base
            .as_deref()
            .is_some_and(|sc| needs_base(sc, address))
    }

    /// The stored form of a quote's `cite`, read on the link clock and counted in the total
    /// of stored addresses; `None` when it is empty or not stored (each case counted).
    fn cite(&mut self, cite: Option<String>) -> Option<String> {
        let c = cite.filter(|c| !c.trim().is_empty())?;
        if !self.link_time() {
            self.cites_unread = self.cites_unread.saturating_add(1);
            return None;
        }
        if self.base_unknown_for(&c) {
            self.unknown_cites = self.unknown_cites.saturating_add(1);
            return None;
        }
        let stored = match resolve_checked_with(self.base, &c) {
            Ok(r) => stored_href(&r),
            Err(_) => {
                self.cites_dropped = self.cites_dropped.saturating_add(1);
                return None;
            }
        };
        if !self.store_address(stored.len()) {
            self.cites_over_total = self.cites_over_total.saturating_add(1);
            return None;
        }
        Some(stored)
    }

    /// Puts the anchors of ids at the block that starts at `out[at]`: on a heading as marks at
    /// the start of its text, else the first in the block's free anchor slot; the others (or
    /// all, when no block was given) as a paragraph of marks before it.
    fn place(&mut self, out: &mut Vec<Block>, at: usize, mut marks: Vec<Anchor>) {
        if marks.is_empty() {
            return;
        }
        match out.get_mut(at) {
            Some(Block::Heading { inlines, .. }) => {
                let n = marks.len();
                inlines.splice(
                    0..0,
                    marks
                        .into_iter()
                        .map(|anchor| Inline::AnchorMark { anchor }),
                );
                crate::work::add(n as u64);
                return;
            }
            Some(b) => {
                if let Some(slot) = anchor_slot(b)
                    && slot.is_none()
                {
                    *slot = Some(marks.remove(0));
                }
            }
            None => {}
        }
        if !marks.is_empty() && self.charge() {
            let inlines = marks
                .into_iter()
                .map(|anchor| Inline::AnchorMark { anchor })
                .collect();
            out.insert(at.min(out.len()), Block::paragraph(inlines));
        }
    }

    /// Notes one link in the link list and the counts. `mapped` is its text.
    fn see(
        &mut self,
        kind: Kind,
        href: &str,
        resolved: &str,
        rel: &[String],
        fragment: Option<&str>,
        mapped: &[Inline],
    ) {
        let kind = if kind == Kind::InPage && self.in_title {
            self.title_links = self.title_links.saturating_add(1);
            Kind::InPageTitle
        } else {
            kind
        };
        let text = plain_text(mapped);
        self.book.add(&Seen {
            kind,
            href,
            resolved,
            text: &text,
            rel,
            fragment,
        });
    }

    /// Charges one model element; false (and stopped) once the budget is out.
    fn charge(&mut self) -> bool {
        if self.stopped {
            return false;
        }
        if self.budget.add_elements(1).is_err() {
            self.stopped = true;
            return false;
        }
        true
    }

    /// Checks one text run against the text size limit; false when it is left out.
    fn charge_text(&mut self, len: usize) -> bool {
        if self.budget.charge_text(len).is_ok() {
            return true;
        }
        self.text_cut = self.text_cut.saturating_add(1);
        self.text_cut_max = self.text_cut_max.max(len as u64);
        false
    }

    /// Maps a list of walk blocks.
    pub(crate) fn blocks(&mut self, hs: Vec<HBlock>) -> Vec<Block> {
        let mut out = Vec::new();
        for h in hs {
            if self.stopped {
                break;
            }
            // Content outside every region may move into chrome sections: mapped that much
            // deeper ([`Mapper::loose_nest`]).
            let depth = if matches!(h, HBlock::Region { .. }) {
                0
            } else {
                self.loose_nest
            };
            self.block(h, depth, &mut out);
        }
        out
    }

    fn into(&mut self, hs: Vec<HBlock>, depth: usize, out: &mut Vec<Block>) {
        for h in hs {
            if self.stopped {
                return;
            }
            self.block(h, depth, out);
        }
    }

    /// The blocks of a container at `depth`: nested one level deeper, or flat in `out` past
    /// [`MAX_NEST`]. `None` when they were written flat.
    fn inner(&mut self, hs: Vec<HBlock>, depth: usize, out: &mut Vec<Block>) -> Option<Vec<Block>> {
        if depth + 1 >= MAX_NEST {
            self.flattened = self.flattened.saturating_add(1);
            self.into(hs, depth, out);
            return None;
        }
        let mut inner = Vec::new();
        self.into(hs, depth + 1, &mut inner);
        Some(inner)
    }

    fn block(&mut self, mut h: HBlock, depth: usize, out: &mut Vec<Block>) {
        let id = match &mut h {
            HBlock::Heading { id, .. }
            | HBlock::Paragraph { id, .. }
            | HBlock::List { id, .. }
            | HBlock::Quote { id, .. }
            | HBlock::Code { id, .. }
            | HBlock::Details { id, .. }
            | HBlock::Figure { id, .. }
            | HBlock::Aside { id, .. }
            | HBlock::Note { id, .. }
            | HBlock::Region { id, .. } => id.take(),
            HBlock::Table(t) => t.id.take(),
            HBlock::Rule | HBlock::Math { .. } => None,
        };
        // Claimed before the content, so the first element with an id in page order gets it.
        let mut marks: Vec<Anchor> = id
            .and_then(|v| self.targets.claim(&v))
            .into_iter()
            .collect();
        let start = out.len();
        let noted = self.tables.len();
        let is_table = matches!(h, HBlock::Table(_));
        self.block_content(h, depth, out, &mut marks);
        // Pictures of the block's own text stand after it; a block that showed only pictures
        // gives only them, so its ids land on the first.
        self.media_out(out);
        self.place(out, start, marks);
        // The note of a table names it: the anchor a link gave it, else `table:<n>` (n counts
        // the data tables of the body from 1), which the table block gets too.
        if is_table
            && self.tables.len() == noted + 1
            && let Some(Block::Table { anchor, .. }) = out
                .get_mut(start..)
                .and_then(|r| r.iter_mut().find(|b| matches!(b, Block::Table { .. })))
            && let Some(note) = self.tables.last_mut()
        {
            if anchor.is_none() {
                // Another body of the document may have numbered its tables from 1 too.
                let mut name = format!("table:{}{}", self.anchor_prefix, self.noted_no);
                let mut n = self.noted_no;
                while self.targets.is_used(&name) {
                    crate::work::add(1);
                    n = n.saturating_add(1);
                    name = format!("table:{}{n}", self.anchor_prefix);
                }
                self.targets.mark_used(name.clone());
                *anchor = Some(Anchor(name));
            }
            note.anchor = anchor.clone();
        }
    }

    /// The model blocks of one walk block; ids its titles held are added to `marks`.
    fn block_content(
        &mut self,
        h: HBlock,
        depth: usize,
        out: &mut Vec<Block>,
        marks: &mut Vec<Anchor>,
    ) {
        match h {
            HBlock::Heading { level, inlines, .. } => {
                let inlines = self.line(inlines);
                if !inlines
                    .iter()
                    .any(|i| !matches!(i, Inline::AnchorMark { .. }))
                {
                    // A heading that shows nothing is not built (it would take a slug and
                    // show as an empty heading); its marks are placed as a paragraph.
                    take_marks(&inlines, marks);
                    return;
                }
                if self.charge() {
                    out.push(Block::Heading {
                        level,
                        inlines,
                        anchor: None,
                    });
                }
            }
            HBlock::Paragraph { inlines, role, .. } => {
                let inlines = self.line(inlines);
                if !inlines.is_empty() && self.charge() {
                    out.push(Block::Paragraph {
                        inlines,
                        role: role.map(str::to_string),
                        anchor: None,
                    });
                }
            }
            HBlock::List {
                ordered,
                start,
                numbers,
                items,
                ..
            } => self.list(ordered, start, numbers, items, depth, out),
            HBlock::Quote {
                blocks, cite, mail, ..
            } => {
                if !self.charge() {
                    return;
                }
                let cite = self.cite(cite);
                if let Some(blocks) = self.inner(blocks, depth, out) {
                    out.push(Block::Quote {
                        blocks,
                        cite,
                        kind: mail.then_some(rezzer_model::QuoteKind::Cite),
                        anchor: None,
                    });
                }
            }
            HBlock::Code { lang, text, .. } => {
                let text = clean(&text);
                if self.charge_text(text.len()) && self.charge() {
                    out.push(Block::Code {
                        lang,
                        text,
                        anchor: None,
                    });
                }
            }
            HBlock::Rule => {
                if self.charge() {
                    out.push(Block::Rule { anchor: None });
                }
            }
            HBlock::Details {
                summary,
                open,
                blocks,
                ..
            } => {
                if !self.charge() {
                    return;
                }
                let title = self.title(summary, marks);
                // The summary's pictures follow the summary line: first in the body.
                let summary_media = std::mem::take(&mut self.media_after);
                if depth + 1 >= MAX_NEST {
                    if let Some(t) = &title {
                        // Written in place, the summary stays as a paragraph before its
                        // content.
                        out.push(Block::paragraph(vec![Inline::plain(t.clone())]));
                    }
                    self.media_after = summary_media;
                    self.media_out(out);
                    self.into(blocks, depth, out);
                    self.flattened = self.flattened.saturating_add(1);
                    return;
                }
                let mut head = Vec::new();
                self.media_after = summary_media;
                self.media_out(&mut head);
                if let Some(mut blocks) = self.inner(blocks, depth, out) {
                    blocks.splice(0..0, head);
                    out.push(Block::Callout {
                        kind: CalloutKind::Details,
                        title,
                        folded: Some(!open),
                        blocks,
                        anchor: None,
                    });
                }
            }
            HBlock::Figure {
                blocks, caption, ..
            } => {
                // The figure's pictures and their caption are matched with the pictures.
                self.into(blocks, depth, out);
                let caption = self.line(caption);
                if !caption.is_empty() && self.charge() {
                    out.push(Block::Paragraph {
                        inlines: caption,
                        role: Some("caption".into()),
                        anchor: None,
                    });
                }
            }
            HBlock::Aside { blocks, .. } => {
                if !self.charge() {
                    return;
                }
                if let Some(blocks) = self.inner(blocks, depth, out) {
                    out.push(Block::Callout {
                        kind: CalloutKind::Note,
                        title: Some("Sidebar".into()),
                        folded: None,
                        blocks,
                        anchor: None,
                    });
                }
            }
            // A note a reference names becomes a footnote definition where it stands, which the
            // last step moves to the end (see [`crate::notes`]); its own id (an aside's) goes
            // inside, so it stays with it. A note no reference names reads as the element it is.
            HBlock::Note {
                blocks,
                node,
                aside,
                ..
            } => match self.note_plan.labels.get(&node).cloned() {
                Some(label) => {
                    if !self.charge() {
                        return;
                    }
                    self.in_note += 1;
                    let mut inner = Vec::new();
                    self.into(blocks, notes::FOOTNOTE_DEPTH, &mut inner);
                    self.in_note -= 1;
                    self.place(&mut inner, 0, std::mem::take(marks));
                    out.push(Block::Section {
                        kind: SectionKind::Other,
                        title: None,
                        anchor: Some(notes::definition_anchor(&self.anchor_prefix, &label)),
                        blocks: inner,
                    });
                }
                None if aside => {
                    self.block_content(HBlock::Aside { blocks, id: None }, depth, out, marks)
                }
                None => self.into(blocks, depth, out),
            },
            // A region becomes a section the chrome step moves, wraps or unwraps; it carries the
            // number of its note. Its own id (an aside's) goes inside, so it stays with it.
            HBlock::Region {
                kind,
                label,
                blocks,
                ..
            } => {
                let main = kind == htmlparts::LandmarkKind::Main;
                if !self.charge() || (!main && self.region_place && !self.charge()) {
                    return;
                }
                let n = self.regions.len();
                self.regions.push(Found {
                    kind,
                    label,
                    shows: !htmlparts::shows_nothing(&blocks),
                });
                let nest = if main { 0 } else { self.region_nest };
                let mut inner = Vec::new();
                self.into(blocks, depth + nest, &mut inner);
                self.place(&mut inner, 0, std::mem::take(marks));
                out.push(Block::Section {
                    kind: SectionKind::Other,
                    title: None,
                    anchor: Some(chrome::marker(n)),
                    blocks: inner,
                });
            }
            HBlock::Table(t) => self.table(t, out, marks),
            HBlock::Math {
                latex,
                text,
                fallback,
                ..
            } => match latex.filter(|l| !l.is_empty()) {
                Some(latex) => {
                    if fallback.is_some() {
                        self.formula_fallbacks = self.formula_fallbacks.saturating_add(1);
                    }
                    if self.charge_text(latex.len()) && self.charge() {
                        out.push(Block::Math {
                            latex,
                            source_kind: "mathml".into(),
                            anchor: None,
                        });
                    }
                }
                // No TeX: the characters as code, counted.
                None if !text.is_empty() => {
                    self.formulas_without_tex = self.formulas_without_tex.saturating_add(1);
                    if self.charge_text(text.len()) && self.charge() && self.charge() {
                        out.push(Block::paragraph(vec![Inline::Code { text }]));
                    }
                }
                None => {}
            },
        }
    }

    fn list(
        &mut self,
        ordered: bool,
        start: Option<u32>,
        numbers: Option<Vec<i64>>,
        items: Vec<Vec<HBlock>>,
        depth: usize,
        out: &mut Vec<Block>,
    ) {
        if !self.charge() {
            return;
        }
        // The model keeps the number of the first item; numbers that count up by one from a
        // number that fits are that start. Any other numbers (reversed, a jump, below 0) are
        // values the list shows: each becomes its item's first text on a bullet list, as the
        // renderer writes a list whose numbers it cannot keep.
        let (ordered, start, numbers) = match (ordered, numbers) {
            (false, _) => (false, None, None),
            (true, None) => (true, start.filter(|&s| s != 1), None),
            (true, Some(n)) => match counts_up(&n) {
                Some(first) => (true, Some(first).filter(|&s| s != 1), None),
                None => (false, None, Some(n)),
            },
        };
        if depth + 1 >= MAX_NEST {
            // Too deep to nest: the items are written in place, one after the other.
            self.flattened = self.flattened.saturating_add(1);
            // Item numbers are values: each keeps its number as its first text.
            for (k, item) in items.into_iter().enumerate() {
                let mut blocks = Vec::new();
                self.into(item, depth, &mut blocks);
                let n = match &numbers {
                    Some(n) => n.get(k).copied(),
                    None if ordered => i64::from(start.unwrap_or(1)).checked_add(k as i64),
                    None => None,
                };
                if let Some(n) = n {
                    number_first(&mut blocks, n);
                }
                out.extend(blocks);
            }
            return;
        }
        let mut mapped: Vec<Vec<Block>> = Vec::with_capacity(items.len());
        for (k, item) in items.into_iter().enumerate() {
            if self.stopped {
                break;
            }
            let mut blocks = Vec::new();
            self.into(item, depth + 1, &mut blocks);
            if let Some(n) = numbers.as_ref().and_then(|n| n.get(k)) {
                number_first(&mut blocks, *n);
            }
            mapped.push(blocks);
        }
        out.push(Block::List {
            ordered,
            start,
            items: mapped,
            anchor: None,
        });
    }

    fn table(&mut self, t: HTable, out: &mut Vec<Block>, marks: &mut Vec<Anchor>) {
        // The description, header column and sort keys of a table are page facts.
        let HTable {
            caption,
            header_rows,
            rows,
            header_column,
            sort_keys,
            description,
            ..
        } = t;
        if !self.charge() {
            return;
        }
        let caption = caption.and_then(|c| self.title(c, marks));
        // Pictures of the caption stand after the table, not in its first cell.
        let caption_media = std::mem::take(&mut self.media_after);
        let mut model_rows: Vec<Vec<Cell>> = Vec::with_capacity(rows.len());
        for row in rows {
            let mut cells = Vec::with_capacity(row.len());
            for HCell {
                inlines,
                row_span,
                col_span,
                ..
            } in row
            {
                if !self.charge() {
                    break;
                }
                self.in_cell = true;
                let mut line = self.line(inlines);
                self.in_cell = false;
                let mut media = Vec::new();
                for a in std::mem::take(&mut self.media_after) {
                    if let Some(asset) = a.asset {
                        media.push(CellMedia {
                            asset,
                            alt: a.alt,
                            place: None,
                        });
                    }
                    // The drawn text of a picture: on its own line in the cell.
                    if !a.text.is_empty() {
                        if !line.is_empty() {
                            line.push(Inline::LineBreak);
                        }
                        line.extend(a.text);
                    }
                }
                let mut cell = Cell::new(line);
                cell.row_span = row_span.max(1);
                cell.col_span = col_span.max(1);
                cell.media = media;
                cells.push(cell);
            }
            model_rows.push(cells);
            if self.stopped {
                break;
            }
        }
        self.media_after = caption_media;
        let header_rows = header_rows.min(model_rows.len());
        let sort_keys: Vec<(String, u64)> = sort_keys
            .into_iter()
            .map(|(col, n)| (column_heading(&model_rows, header_rows, col), n))
            .collect();
        self.table_no = self.table_no.saturating_add(1);
        if header_column || !sort_keys.is_empty() || description.is_some() {
            self.noted_no = self.table_no;
            self.tables.push(TableNote {
                anchor: None,
                header_column,
                sort_keys,
                layout: None,
                description,
            });
        }
        out.push(Block::Table {
            caption,
            header_rows,
            role: None,
            rows: model_rows,
            alignments: Vec::new(),
            anchor: None,
            layout: None,
        });
    }

    /// The plain text of inlines on one line, for a title or caption; `None` when empty. The
    /// anchors of ids in it are added to `marks`.
    fn title(&mut self, hs: Vec<HInline>, marks: &mut Vec<Anchor>) -> Option<String> {
        let outer = std::mem::replace(&mut self.in_title, true);
        let line = self.line(hs);
        self.in_title = outer;
        take_marks(&line, marks);
        let text = plain_text(&line);
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        (!text.is_empty()).then_some(text)
    }

    /// The inlines of one paragraph, heading, cell or caption, with the white space at its
    /// ends removed.
    fn line(&mut self, hs: Vec<HInline>) -> Vec<Inline> {
        self.gap = Gap::None;
        let first = self.media_after.len();
        let mut out = self.inlines(hs, 0);
        tidy(&mut out);
        // A line that shows nothing but pictures: they stand alone, as media blocks in its
        // place, and their marks go.
        if self.media_after[first..].iter().any(|m| m.marked) && !shows(&out) {
            let marked: std::collections::HashSet<String> = self.media_after[first..]
                .iter_mut()
                .filter(|m| m.marked)
                .filter_map(|m| {
                    m.marked = false;
                    m.asset.clone()
                })
                .collect();
            out.retain(
                |i| !matches!(i, Inline::AnchorMark { anchor } if marked.contains(&anchor.0)),
            );
        }
        out
    }

    fn inlines(&mut self, hs: Vec<HInline>, depth: usize) -> Vec<Inline> {
        let mut out = Vec::with_capacity(hs.len());
        for h in hs {
            if self.stopped {
                break;
            }
            match h {
                HInline::Text {
                    text,
                    em,
                    strong,
                    strike,
                    code,
                } => {
                    let mut text = clean(&text);
                    // After a picture that left the line, white space on both sides is one.
                    if self.gap == Gap::Join && !code {
                        let t = text.trim_start_matches(html_space);
                        if t.len() != text.len() {
                            text = t.to_string();
                        }
                    }
                    if text.is_empty() || !self.charge_text(text.len()) || !self.charge() {
                        continue;
                    }
                    // After a control that stands right after a word: this word is apart.
                    if self.gap == Gap::Apart && !text.starts_with(html_space) {
                        if code {
                            if self.charge() {
                                out.push(Inline::plain(" "));
                            }
                        } else {
                            text.insert(0, ' ');
                        }
                    }
                    self.gap = if !code && text.ends_with(html_space) {
                        Gap::Space
                    } else {
                        Gap::Word
                    };
                    out.push(if code {
                        Inline::Code { text }
                    } else {
                        Inline::Text {
                            text,
                            emphasis: em,
                            strong,
                            strike,
                            mark: None,
                            no_label: false,
                        }
                    });
                }
                HInline::Break => {
                    self.gap = Gap::None;
                    if self.charge() {
                        out.push(Inline::LineBreak);
                    }
                }
                HInline::Link {
                    href,
                    title,
                    rel,
                    inlines,
                    note,
                } => {
                    // A note reference the plan resolved is written from its label: the plan read
                    // the clock and the address for it.
                    if let Some(NoteMark::Ref { .. }) = &note
                        && !self.in_title
                        && let Some(label) = self.note_plan.ref_labels.get(&href).cloned()
                    {
                        self.note_ref(&label, inlines, depth, &mut out);
                        continue;
                    }
                    // A back link is a link of the pass too: the clock is read before its address
                    // is.
                    if !self.link_time() {
                        // Past a stop the link keeps its text; its target is not read.
                        self.links_unread = self.links_unread.saturating_add(1);
                        out.extend(self.inlines(inlines, depth));
                        continue;
                    }
                    match &note {
                        Some(NoteMark::Ref { .. }) => {
                            self.note_refs_kept = self.note_refs_kept.saturating_add(1);
                        }
                        Some(NoteMark::Back)
                            if self.in_note > 0
                                && notes::names_a_reference(
                                    &href,
                                    self.base,
                                    self.unknown_base.as_deref(),
                                    &self.note_plan.ref_ids,
                                ) =>
                        {
                            // Its ids stay; its arrow goes with the link.
                            let ids = inlines
                                .into_iter()
                                .filter(|i| matches!(i, HInline::Id(_)))
                                .collect();
                            out.extend(self.inlines(ids, depth));
                            continue;
                        }
                        _ => {}
                    }
                    if depth + 1 >= MAX_NEST {
                        // A link this deep keeps its text, not its target.
                        self.flattened = self.flattened.saturating_add(1);
                        out.extend(self.inlines(inlines, depth));
                        continue;
                    }
                    if self.base_unknown_for(&href) {
                        // Relative to a base that was not used: where it goes is not known.
                        self.unknown_links = self.unknown_links.saturating_add(1);
                        out.extend(self.inlines(inlines, depth));
                        continue;
                    }
                    let resolved = match resolve_checked_with(self.base, &href) {
                        Ok(r) => r,
                        Err(why) => {
                            // Login text in a path, or a host that is not one: not stored,
                            // the text is kept.
                            self.book.no_target(why);
                            out.extend(self.inlines(inlines, depth));
                            continue;
                        }
                    };
                    // The scheme of the cleaned address: a tab or a leading space cannot
                    // hide it.
                    match scheme(&resolved).as_deref() {
                        Some("javascript" | "vbscript" | "livescript") => {
                            self.script_links = self.script_links.saturating_add(1);
                            let mapped = self.inlines(inlines, depth);
                            self.see(Kind::Special, &href, &resolved, &rel, None, &mapped);
                            out.extend(mapped);
                            continue;
                        }
                        Some("data") => {
                            self.data_links.push(stored_href(&resolved));
                            let mapped = self.inlines(inlines, depth);
                            self.see(Kind::Special, &href, &resolved, &rel, None, &mapped);
                            out.extend(mapped);
                            continue;
                        }
                        _ => {}
                    }
                    // In-page links keep their fragment; the final pass resolves them.
                    let (target, internal) = match page_fragment(&resolved, self.base) {
                        Some(f) => (format!("#{f}"), true),
                        None => (stored_href(&resolved), false),
                    };
                    if self.budget.charge_text(target.len()).is_err() {
                        // The target is dropped, the link text is kept.
                        self.targets_cut = self.targets_cut.saturating_add(1);
                        out.extend(self.inlines(inlines, depth));
                        continue;
                    }
                    // A link in a caption or summary becomes plain text and holds no address.
                    if !self.in_title && !self.store_address(target.len()) {
                        // Past the page's total: the target is dropped, the link text is kept.
                        self.targets_over_total = self.targets_over_total.saturating_add(1);
                        out.extend(self.inlines(inlines, depth));
                        continue;
                    }
                    if !self.charge() {
                        out.extend(self.inlines(inlines, depth));
                        continue;
                    }
                    let outer = self.removed_alt.replace(None);
                    let mut inlines = self.inlines(inlines, depth + 1);
                    let removed = std::mem::replace(&mut self.removed_alt, outer);
                    // A link whose only content was a picture that left the line shows the
                    // picture's alt text, else its own address: never an empty link.
                    if let Some(alt) = removed
                        && !shows(&inlines)
                    {
                        let text = alt
                            .filter(|a| !a.is_empty())
                            .unwrap_or_else(|| target.clone());
                        if self.charge_text(text.len()) && self.charge() {
                            inlines.push(Inline::plain(text));
                            self.gap = Gap::None;
                        }
                    }
                    let (kind, fragment) = if internal {
                        (Kind::InPage, target.strip_prefix('#'))
                    } else {
                        (Kind::Other, None)
                    };
                    self.see(kind, &href, &resolved, &rel, fragment, &inlines);
                    drop(resolved);
                    out.push(Inline::Link {
                        target,
                        title: title.map(|t| clean(&t)).filter(|t| !t.is_empty()),
                        internal,
                        wiki: false,
                        inlines,
                    });
                }
                // A form control's place: the mark of its form field (spec 10.3). The control
                // is a box in the line, which the mark does not show: white space on both
                // sides joins into one (`Show <select> entries` reads `Show entries`), and
                // words on both sides with no white space stay apart (`Show<select>entries`
                // and two radio labels read `Show entries` and `Small Medium`).
                HInline::Control(r) => {
                    if let Some((at, anchor)) = self.field_marks.get(r.0 as usize).cloned()
                        && !self.marked_fields.contains(&at)
                        && self.charge()
                    {
                        self.marked_fields.insert(at);
                        out.push(Inline::AnchorMark { anchor });
                    }
                    match self.gap {
                        Gap::Space => self.gap = Gap::Join,
                        Gap::Word => self.gap = Gap::Apart,
                        Gap::None | Gap::Join | Gap::Apart => {}
                    }
                }
                HInline::Id(v) => {
                    if let Some(anchor) = self.targets.claim(&v)
                        && self.charge()
                    {
                        out.push(Inline::AnchorMark { anchor });
                    }
                }
                HInline::Math {
                    latex,
                    text,
                    fallback,
                    ..
                } => {
                    self.gap = Gap::None;
                    match latex.filter(|l| !l.is_empty()) {
                        Some(latex) => {
                            if fallback.is_some() {
                                self.formula_fallbacks = self.formula_fallbacks.saturating_add(1);
                            }
                            if self.charge_text(latex.len()) && self.charge() {
                                out.push(Inline::Math { latex });
                            }
                        }
                        // No TeX: the characters as code, counted.
                        None if !text.is_empty() => {
                            self.formulas_without_tex = self.formulas_without_tex.saturating_add(1);
                            if self.charge_text(text.len()) && self.charge() {
                                out.push(Inline::Code { text });
                            }
                        }
                        None => {}
                    }
                }
                HInline::Picture(p) => {
                    let before = out.len();
                    self.picture(*p, &mut out);
                    // A picture that shows nothing in the line (a mark, or nothing) joins the
                    // white space around it.
                    if out[before..]
                        .iter()
                        .any(|i| !matches!(i, Inline::AnchorMark { .. }))
                    {
                        self.gap = Gap::None;
                    } else if self.gap == Gap::Space {
                        self.gap = Gap::Join;
                    }
                }
            }
        }
        out
    }

    /// Writes the pictures waiting after a block as media blocks.
    fn media_out(&mut self, out: &mut Vec<Block>) {
        for a in std::mem::take(&mut self.media_after) {
            if let Some(asset) = a.asset
                && (a.paid || self.charge())
            {
                // The mark in the text names the media block: the first of the asset.
                let anchor = (a.marked && self.anchored.insert(asset.clone()))
                    .then(|| Anchor(asset.clone()));
                out.push(Block::Media {
                    asset,
                    alt: a.alt,
                    anchor,
                    place: None,
                });
            }
            // The drawn text of a picture (charged when it was made).
            if !a.text.is_empty() {
                out.push(Block::paragraph(a.text));
            }
        }
    }

    /// One picture: its note, and its asset after the block (see [`Mapper::media_out`]) with
    /// a mark at its place in the text, or a mark with its address and alt text in the text
    /// when it gave no asset (remote and local pictures among them, listed once per
    /// address). A spacer and a tracking pixel give nothing; a picture with no address that
    /// can be read keeps its alt text.
    fn picture(&mut self, mut p: HPicture, out: &mut Vec<Inline>) {
        if let Some(svg) = p.svg.take() {
            self.svg_picture(p, svg, out);
            return;
        }
        let Some(mut pics) = self.pics.take() else {
            return;
        };
        crate::work::add(1);
        let found = pics.read(
            &mut p,
            |s| {
                if self.base_unknown_for(s) {
                    return Err(Unresolved::NoBase);
                }
                resolve_checked_with(self.base, s).map_err(|_| Unresolved::Unusable)
            },
            |n| self.store_address(n),
        );
        let asset = match &found {
            Some(f) => match f.outcome {
                Outcome::Asset(i) => pics.asset(i).map(|(id, alt)| {
                    let differs = p.alt.as_deref() != alt;
                    (id.to_string(), p.alt.clone().filter(|_| differs))
                }),
                _ => None,
            },
            None => None,
        };
        self.pics = Some(pics);
        let Some(found) = found else {
            // No address: the alt text stays.
            self.alt_text(p.alt, out);
            return;
        };
        match found.outcome {
            // Past a stop, or with no address that can be read: the alt text stays.
            Outcome::Unread | Outcome::NoBase | Outcome::Unusable | Outcome::Broken => {
                self.alt_text(p.alt, out);
                return;
            }
            // Counted, not extracted: a non-empty alt text stays.
            Outcome::Spacer | Outcome::Tracking => {
                if p.alt.as_deref().is_none_or(str::is_empty) {
                    self.removed_alt = Some(None);
                }
                self.alt_text(p.alt, out);
                return;
            }
            _ => {}
        }
        if let Some(missing) = &found.missing {
            // Listed once per address; the address is stored within the page's total.
            let target = self.store_address(missing.len()).then(|| missing.clone());
            if target.is_none() {
                self.pictures_over_total = self.pictures_over_total.saturating_add(1);
            }
            self.picture_embedded.push(Embedded {
                kind: "part-missing".into(),
                name: format!("missing part {}", self.picture_embedded.len() + 1),
                detail: None,
                target,
                text: None,
            });
        }
        if found.target.is_empty() {
            match found.outcome {
                Outcome::Remote => self.listing_cut.0 = true,
                Outcome::Local => self.listing_cut.1 = true,
                _ => {}
            }
        }
        if let Some(address) = found.list {
            self.list_address(found.outcome == Outcome::Remote, address);
        }
        // A `data:` form is no address the page stores (its payload is not kept).
        let target = if found.data || self.store_address(found.target.len()) {
            found.target
        } else {
            self.pictures_over_total = self.pictures_over_total.saturating_add(1);
            String::new()
        };
        if !self.charge() {
            return;
        }
        let (sources, source_list) = self.picture_sources(&p);
        self.notes.push(PictureNote {
            target: target.clone(),
            alt: p.alt.clone(),
            width: p.width.take(),
            height: p.height.take(),
            kind: found.kind.into(),
            sources,
            source_list,
            decorative: p.decorative_by.iter().map(|r| (*r).to_string()).collect(),
            dropped: found.dropped,
        });
        if let Some(pics) = self.pics.as_mut() {
            pics.noted(found.outcome, self.notes.len());
        }
        if let Some((id, alt)) = asset {
            // Inside text the place keeps a mark; a line of pictures only drops it again
            // (see [`Mapper::line`]). Cells and titles hold no marks.
            // The mark and its media block are charged together.
            let marked = !self.in_title && !self.in_cell && self.charge() && self.charge();
            if marked {
                out.push(Inline::AnchorMark {
                    anchor: Anchor(id.clone()),
                });
                self.removed_alt = Some(p.alt.clone());
            }
            self.media_after.push(After {
                asset: Some(id),
                alt,
                marked,
                paid: marked,
                text: Vec::new(),
            });
            return;
        }
        let alt = p.alt.unwrap_or_default();
        // The title when it says more than the alt text.
        let title = p.title.filter(|t| *t != alt && self.charge_text(t.len()));
        // The mark in the text is a second stored copy of the address.
        if !target.is_empty() && (found.data || self.store_address(target.len())) {
            if self.charge_text(alt.len()) && self.charge() {
                out.push(Inline::Image { target, alt, title });
            }
        } else {
            if !target.is_empty() {
                self.pictures_over_total = self.pictures_over_total.saturating_add(1);
            }
            if !alt.is_empty() && self.charge_text(alt.len()) && self.charge() {
                out.push(Inline::plain(alt));
            }
        }
    }

    /// An inline SVG picture: its serialised bytes an SVG asset (or, when it draws one raster
    /// image, that image's address as an `img`), the addresses its `use` elements name listed,
    /// and its drawn text as a paragraph after it.
    fn svg_picture(&mut self, mut p: HPicture, svg: SvgFacts, out: &mut Vec<Inline>) {
        // The drawn text, mapped where the picture stands (its links counted as links).
        let text = if svg.inlines.is_empty() {
            Vec::new()
        } else {
            let gap = self.gap;
            let removed = self.removed_alt.take();
            let mapped = self.inlines(svg.inlines, 0);
            self.gap = gap;
            self.removed_alt = removed;
            let lead = "Text in the picture: ";
            if shows(&mapped) && self.charge_text(lead.len()) && self.charge() && self.charge() {
                let mut t = vec![Inline::plain(lead)];
                t.extend(mapped);
                tidy(&mut t);
                t
            } else {
                Vec::new()
            }
        };
        for r in svg.refs {
            self.svg_ref(&r);
        }
        if p.src.is_some() {
            // The picture is its one raster image.
            self.picture(p, out);
        } else if let Some(markup) = svg.markup {
            self.svg_asset(&mut p, markup, out);
        } else {
            if svg.over_total {
                self.svg_over_total = self.svg_over_total.saturating_add(1);
            } else if svg.empty {
                self.svg_empty = self.svg_empty.saturating_add(1);
            }
            self.alt_text(p.alt, out);
        }
        if !text.is_empty() {
            self.media_after.push(After {
                asset: None,
                alt: None,
                marked: false,
                paid: true,
                text,
            });
        }
    }

    /// The serialised SVG as an asset, with its note and its place as for any asset.
    fn svg_asset(&mut self, p: &mut HPicture, markup: String, out: &mut Vec<Inline>) {
        let Some(mut pics) = self.pics.take() else {
            return;
        };
        crate::work::add(1);
        let outcome = pics.svg(markup, p);
        let asset = match outcome {
            Outcome::Asset(i) => pics.asset(i).map(|(id, alt)| {
                let differs = p.alt.as_deref() != alt;
                (id.to_string(), p.alt.clone().filter(|_| differs))
            }),
            _ => None,
        };
        self.pics = Some(pics);
        if !self.charge() {
            return;
        }
        self.notes.push(PictureNote {
            target: String::new(),
            alt: p.alt.clone(),
            width: p.width.take(),
            height: p.height.take(),
            kind: "svg".into(),
            sources: Vec::new(),
            source_list: None,
            decorative: p.decorative_by.iter().map(|r| (*r).to_string()).collect(),
            dropped: None,
        });
        if let Some(pics) = self.pics.as_mut() {
            pics.noted(outcome, self.notes.len());
        }
        let Some((id, alt)) = asset else {
            // No asset (the unpacked limit): the alt text stays.
            self.alt_text(p.alt.take(), out);
            return;
        };
        let marked = !self.in_title && !self.in_cell && self.charge() && self.charge();
        if marked {
            out.push(Inline::AnchorMark {
                anchor: Anchor(id.clone()),
            });
            self.removed_alt = Some(p.alt.clone());
        }
        self.media_after.push(After {
            asset: Some(id),
            alt,
            marked,
            paid: marked,
            text: Vec::new(),
        });
    }

    /// An address an inline SVG's `use` names outside the page: listed once as a remote or
    /// local picture, counted as one.
    fn svg_ref(&mut self, written: &str) {
        let Some(mut pics) = self.pics.take() else {
            return;
        };
        let base_unknown = self.base_unknown_for(written);
        let resolved = if base_unknown {
            Err(Unresolved::NoBase)
        } else {
            resolve_checked_with(self.base, written).map_err(|_| Unresolved::Unusable)
        };
        let listed = pics.reference(written, resolved);
        self.pics = Some(pics);
        if let Some((remote, address)) = listed {
            self.list_address(remote, address);
        }
    }

    /// Lists what the walk listed, in page order: scripts, data blocks and frames through
    /// [`Mapper::list_entry`]; the addresses of the page's audio and video elements (spec
    /// 12.5) each as an `Embedded` entry of the element's kind, named `<kind> <n>`, its detail
    /// the address's role (`src`, `source`, `track`) and what became of it (`remote`,
    /// `local`, `asset <id>` or why the bytes the page carries gave no asset). Each entry is
    /// stored within the page's total of addresses, charged as a listed entry
    /// ([`LISTED_ENTRY_COST`]). Every entry is counted, also past a limit.
    pub(crate) fn listing(&mut self, listed: Vec<Listed>) {
        for l in listed {
            let Listed::Media {
                kind,
                src,
                sources,
                tracks,
                ..
            } = l
            else {
                self.list_entry(l);
                continue;
            };
            let n = if kind == "video" {
                self.videos = self.videos.saturating_add(1);
                self.videos.saturating_add(self.media_before.0)
            } else {
                self.audios = self.audios.saturating_add(1);
                self.audios.saturating_add(self.media_before.1)
            };
            let roles = src
                .into_iter()
                .map(|a| ("src", a))
                .chain(sources.into_iter().map(|a| ("source", a)))
                .chain(tracks.into_iter().map(|a| ("track", a)));
            for (role, address) in roles {
                if self.stopped {
                    break;
                }
                let Some(mut pics) = self.pics.take() else {
                    break;
                };
                let base = self.base;
                let base_unknown = self.base_unknown_for(&address);
                let found = pics.media(
                    &address,
                    |s| {
                        if base_unknown {
                            return Err(Unresolved::NoBase);
                        }
                        resolve_checked_with(base, s).map_err(|_| Unresolved::Unusable)
                    },
                    kind,
                    role == "track",
                );
                self.pics = Some(pics);
                let (target, how) = match found {
                    MediaFound::Asset(id, t) => (t, format!("asset {id}")),
                    MediaFound::Remote(t) => (t, "remote".to_string()),
                    MediaFound::Local(t) => (t, "local".to_string()),
                    MediaFound::Unusable => {
                        self.media_unusable = self.media_unusable.saturating_add(1);
                        continue;
                    }
                    MediaFound::Unread(t, why) => {
                        self.media_unread = self.media_unread.saturating_add(1);
                        (t, why.to_string())
                    }
                };
                let detail = format!("{role}, {how}");
                let cost = target.len() + LISTED_ENTRY_COST + detail.len() + STORED_ADDRESS_COST;
                if !self.store_address(cost) {
                    self.media_over_total = self.media_over_total.saturating_add(1);
                    continue;
                }
                if !self.charge() {
                    break;
                }
                self.picture_embedded.push(Embedded {
                    kind: kind.into(),
                    name: format!("{kind} {n}"),
                    detail: Some(detail),
                    target: (!target.is_empty()).then_some(target),
                    text: None,
                });
            }
        }
    }

    /// Where a listed address leads, in its stored form: a `data:` address as its type and
    /// size, a script address as nothing, else remote or local as for pictures (spec 12.2),
    /// resolved against the page's base.
    fn lead(&self, written: &str) -> Lead {
        crate::work::add(1 + written.len() as u64 / 64);
        if crate::assets::is_data(written) {
            return Lead::Data(stored_href(written));
        }
        if script_address(written) {
            return Lead::Script;
        }
        if self.base_unknown_for(written) {
            return Lead::NoBase;
        }
        match resolve_checked_with(self.base, written) {
            Ok(r) => {
                crate::work::add(r.len() as u64 / 64);
                match crate::assets::elsewhere(written, &r) {
                    (Outcome::Remote, _, t) if !t.is_empty() => Lead::Remote(t),
                    (Outcome::Local, _, t) if !t.is_empty() => Lead::Local(t),
                    _ => Lead::Unusable,
                }
            }
            Err(_) => Lead::Unusable,
        }
    }

    /// Counts one entry of `kind` met and returns its number on the page, after those of
    /// the bodies before it.
    fn met(&mut self, kind: &'static str) -> u32 {
        let t = self.tallies.entry(kind).or_default();
        t.met = t.met.saturating_add(1);
        t.met
            .saturating_add(self.listed_before.get(kind).copied().unwrap_or(0))
    }

    /// Lists a script, a data block or a frame (spec 12.6 and 13.1) as an `Embedded` entry
    /// with no text: its kind (`script`, `data-block`, `iframe` for every frame, or the
    /// element's name for `object`, `embed` and `canvas`), a name (its stored remote or local
    /// address, a data block's `id`, else the element's name and its number on the page;
    /// never a script or `data:` address, nor an address holding control or direction
    /// characters), what it is in its detail and its stored address as its target. Each
    /// entry is stored within the page's total of addresses, charged as a listed entry
    /// ([`LISTED_ENTRY_COST`]) with each of its strings, and charged one element. Every entry
    /// is counted; once the total, the element limit or the time stopped the listing, the
    /// rest are counted only (no address is resolved). Resolving reads the clock at the first
    /// address and every [`LINK_TIME_EVERY`] after it.
    fn list_entry(&mut self, l: Listed) {
        let (key, label) = match &l {
            Listed::Media { .. } => return,
            Listed::Script { .. } => ("script", "script"),
            Listed::DataBlock { .. } => ("data-block", "data block"),
            Listed::Frame { kind, .. } => (*kind, *kind),
        };
        let n = self.met(key);
        let block_bytes = match &l {
            Listed::DataBlock { bytes, .. } => *bytes,
            _ => None,
        };
        // Counted whatever happens to the entry: the script addresses of frames and objects,
        // and the srcdoc documents.
        if let Listed::Frame {
            target,
            srcdoc_bytes,
            ..
        } = &l
        {
            if srcdoc_bytes.is_some() {
                self.srcdocs = self.srcdocs.saturating_add(1);
            }
            if target.as_deref().is_some_and(script_address) {
                self.script_addresses = self.script_addresses.saturating_add(1);
            }
        }
        if self.stopped || self.addresses_full.get() || self.listing_stop.is_some() {
            return;
        }
        let address = |a: Option<String>| {
            a.map(|s| s.trim_matches(html_space).to_owned())
                .filter(|s| !s.is_empty())
        };
        let (kind, mut parts, written, id) = match l {
            Listed::Media { .. } => return,
            Listed::Script {
                media_type,
                src,
                inline_bytes,
                cut_by,
            } => {
                let mut parts = Vec::new();
                if let Some(t) = media_type.filter(|t| !t.is_empty()) {
                    parts.push(format!("type {}", listed_value(&t)));
                }
                let src = address(src);
                match (inline_bytes, cut_by) {
                    // Said after the address's word.
                    (Some(n), _) if src.is_none() || n > 0 => {
                        parts.push(format!("{n} bytes inline"));
                    }
                    (Some(_), _) => {}
                    (None, cut) => parts.push(format!("inline size not known, {}", cut_text(cut))),
                }
                ("script", parts, src, None)
            }
            Listed::DataBlock {
                media_type,
                id,
                bytes,
                cut_by,
            } => {
                let mut parts = vec![
                    format!("type {}", listed_value(&media_type)),
                    match bytes {
                        Some(n) => format!("{n} bytes"),
                        None => format!("size not known, {}", cut_text(cut_by)),
                    },
                ];
                let mut id = id
                    .as_deref()
                    .map(|i| i.trim_matches(html_space))
                    .filter(|i| !i.is_empty())
                    .map(listed_value);
                // An id that reads like a script or `data:` address never names the entry (a
                // reader could take the name for an address): kept in the detail.
                if let Some(i) = id.take_if(|i| script_address(i) || crate::assets::is_data(i)) {
                    parts.push(format!("id {i}"));
                }
                ("data-block", parts, None, id)
            }
            Listed::Frame {
                kind,
                target,
                title,
                width,
                height,
                srcdoc_bytes,
            } => {
                let mut parts = Vec::new();
                if let Some(t) = title {
                    parts.push(format!("title {}", listed_value(&t)));
                }
                let size = |v: Option<String>| {
                    v.map(|v| listed_value(v.trim_matches(html_space)))
                        .filter(|v| !v.is_empty())
                };
                match (size(width), size(height)) {
                    (Some(w), Some(h)) => parts.push(format!("{w} by {h}")),
                    (Some(w), None) => parts.push(format!("width {w}")),
                    (None, Some(h)) => parts.push(format!("height {h}")),
                    (None, None) => {}
                }
                if let Some(b) = srcdoc_bytes {
                    parts.push(format!("srcdoc of {b} bytes"));
                }
                // Spec 12.6: every frame is an `iframe` entry; its name keeps the element.
                let kind = match kind {
                    "frame" | "portal" | "fencedframe" => "iframe",
                    k => k,
                };
                (kind, parts, address(target), None)
            }
        };
        let lead = match written.as_deref() {
            Some(w) => match self.timed_lead(w, key != "script" && key != "data-block") {
                Some(lead) => Some(lead),
                None => return,
            },
            None => None,
        };
        if let Some(l) = &lead {
            // A script's inline size comes after its address's word.
            let inline = |p: &String| p.ends_with("inline") || p.starts_with("inline size");
            let at = if kind == "script" && parts.last().is_some_and(inline) {
                parts.len() - 1
            } else {
                parts.len()
            };
            parts.insert(at, l.word(self.container));
        }
        let (target, names) = lead.map_or((None, false), Lead::target);
        let name = match (&target, names, id) {
            (Some(t), true, _) if !t.chars().any(odd) => t.clone(),
            (_, _, Some(id)) => id,
            _ => format!("{label} {n}"),
        };
        let detail = (!parts.is_empty()).then(|| parts.join(", "));
        let cost = LISTED_ENTRY_COST
            + name.len()
            + detail.as_ref().map_or(0, |d| d.len() + STORED_ADDRESS_COST)
            + target.as_ref().map_or(0, |t| t.len() + STORED_ADDRESS_COST);
        if !self.store_address(cost) || !self.charge() {
            return;
        }
        let t = self.tallies.entry(key).or_default();
        t.listed = t.listed.saturating_add(1);
        if let Some(b) = block_bytes
            && self.largest_data_block.as_ref().is_none_or(|(_, m)| b > *m)
        {
            self.largest_data_block = Some((name.clone(), b));
        }
        self.picture_embedded.push(Embedded {
            kind: kind.into(),
            name,
            detail,
            target,
            text: None,
        });
    }

    /// [`Mapper::lead`] on the clock: the clock is read at the first address and every
    /// [`LINK_TIME_EVERY`] after it; `None` once it says the read is out of time (nothing
    /// more is listed, [`Mapper::listing_stop`]).
    /// With `frame` (a frame, an object or an embed), a part of the archive the page came in
    /// is looked up first ([`Mapper::part_lead`]).
    fn timed_lead(&mut self, written: &str, frame: bool) -> Option<Lead> {
        self.listing_resolves = self.listing_resolves.saturating_add(1);
        if (self.listing_resolves - 1).is_multiple_of(LINK_TIME_EVERY)
            && let Err(hit) = self.budget.check_time()
        {
            self.listing_stop = Some(hit.limit);
            return None;
        }
        if frame && let Some(lead) = self.part_lead(written) {
            return Some(lead);
        }
        Some(self.lead(written))
    }

    /// The part of the archive or mail a frame names (spec 12.6): marked used and listed by
    /// its address, never read. `None` when the page came with no parts or no part has the
    /// address; a `data:` or script address is never looked up.
    fn part_lead(&mut self, written: &str) -> Option<Lead> {
        if !self.pics.as_ref().is_some_and(Pictures::has_parts)
            || crate::assets::is_data(written)
            || script_address(written)
        {
            return None;
        }
        let resolved = if self.base_unknown_for(written) {
            None
        } else {
            resolve_checked_with(self.base, written).ok()
        };
        // A part is named without the fragment, as for pictures.
        let r = resolved
            .as_deref()
            .map_or(written, |r| r.split('#').next().unwrap_or(r));
        crate::work::add(1 + r.len() as u64 / 64);
        let stored = self.pics.as_mut()?.frame_part(written, r)?;
        Some(Lead::Part(stored))
    }

    /// The alt text of a picture whose address was not read, as plain text.
    fn alt_text(&mut self, alt: Option<String>, out: &mut Vec<Inline>) {
        if let Some(alt) = alt.filter(|a| !a.is_empty() && self.charge_text(a.len()))
            && self.charge()
        {
            out.push(Inline::plain(alt));
        }
    }

    /// Lists a remote or local picture address once (`Embedded`), stored within the page's
    /// total of addresses with what the entry holds besides it ([`LISTED_ENTRY_COST`]); a
    /// local address with its percent-decoded form as the detail.
    fn list_address(&mut self, remote: bool, address: String) {
        let detail = (!remote).then(|| local_detail(&address));
        let cost = address.len()
            + LISTED_ENTRY_COST
            + detail.as_ref().map_or(0, |d| d.len() + STORED_ADDRESS_COST);
        if !self.store_address(cost) {
            self.pictures_over_total = self.pictures_over_total.saturating_add(1);
            if remote {
                self.listing_cut.0 = true;
            } else {
                self.listing_cut.1 = true;
            }
            return;
        }
        if !self.charge() {
            return;
        }
        let (kind, name) = if remote {
            self.remote_listed = self.remote_listed.saturating_add(1);
            (
                "remote-resource",
                format!("remote picture {}", self.remote_listed),
            )
        } else {
            self.local_listed = self.local_listed.saturating_add(1);
            (
                "local-resource",
                format!("local picture {}", self.local_listed),
            )
        };
        self.picture_embedded.push(Embedded {
            kind: kind.into(),
            name,
            detail,
            target: Some(address),
            text: None,
        });
    }

    /// Lists the address of a remote or local style sheet once (`Embedded`), stored within the
    /// page's total of addresses as [`Mapper::list_address`] stores a picture's.
    pub(crate) fn list_sheet(&mut self, remote: bool, address: String) {
        let detail = (!remote).then(|| local_detail(&address));
        let cost = address.len()
            + LISTED_ENTRY_COST
            + detail.as_ref().map_or(0, |d| d.len() + STORED_ADDRESS_COST);
        if !self.store_address(cost) {
            self.sheets_over_total = self.sheets_over_total.saturating_add(1);
            return;
        }
        if !self.charge() {
            return;
        }
        let (kind, name) = if remote {
            self.sheets_listed.0 = self.sheets_listed.0.saturating_add(1);
            (
                "remote-resource",
                format!("remote style sheet {}", self.sheets_listed.0),
            )
        } else {
            self.sheets_listed.1 = self.sheets_listed.1.saturating_add(1);
            (
                "local-resource",
                format!("local style sheet {}", self.sheets_listed.1),
            )
        };
        self.picture_embedded.push(Embedded {
            kind: kind.into(),
            name,
            detail,
            target: Some(address),
            text: None,
        });
    }

    /// The candidate addresses of a picture for its note, each stored within the page's total
    /// of addresses (a `data:` candidate as its type and size); past it the rest are counted.
    /// The stored forms of a `picture`'s shared sources are made once.
    fn picture_sources(&mut self, p: &HPicture) -> (Vec<String>, Option<u32>) {
        let mut out = Vec::new();
        for c in p.srcset.iter().map(|c| stored_source(c)) {
            if self.store_address(c.len()) {
                out.push(c);
            } else {
                self.pictures_over_total = self.pictures_over_total.saturating_add(1);
            }
        }
        if p.sources.is_empty() {
            return (out, None);
        }
        // Keyed by the `picture` element's list: stored once per `picture`, whatever stands
        // between its imgs, and every note refers to it.
        let key = p.sources.as_ptr() as usize;
        if let Some((_, list)) = self.sources_cache.get(&key) {
            return (out, *list);
        }
        let mut list = Vec::new();
        if self.addresses_full.get() {
            // Past the total nothing is stored: the list is counted, not made.
            self.pictures_over_total = self
                .pictures_over_total
                .saturating_add(u32::try_from(p.sources.len()).unwrap_or(u32::MAX));
        } else {
            for c in p.sources.iter() {
                crate::work::add(1 + c.len() as u64 / 64);
                let c = stored_source(c);
                if self.store_address(c.len()) {
                    list.push(c);
                } else {
                    self.pictures_over_total = self.pictures_over_total.saturating_add(1);
                }
            }
        }
        let at = (!list.is_empty())
            .then(|| u32::try_from(self.picture_lists.len()).ok())
            .flatten();
        if at.is_some() {
            self.picture_lists.push(list);
        }
        self.sources_cache
            .insert(key, (std::rc::Rc::clone(&p.sources), at));
        (out, at)
    }
}

/// What stands after the block being mapped: a picture's media block (by asset id, with the
/// words of its place when those differ from the asset's alt text, whether a mark in the text
/// points at it, and whether its element was charged with the mark, so the media block is
/// written whatever the element limit: no mark without its target), and the text drawn in an
/// inline SVG picture, already charged, as a paragraph after it.
struct After {
    asset: Option<String>,
    alt: Option<String>,
    marked: bool,
    paid: bool,
    text: Vec<Inline>,
}

/// A candidate address in its stored form: a `data:` URL reduced to its type and size.
fn stored_source(c: &str) -> String {
    if crate::assets::is_data(c) {
        stored_href(c)
    } else {
        c.to_owned()
    }
}

/// The bytes a stored address costs beyond its length: a `String` (24 bytes on a 64-bit
/// target) and the rounding of its heap block by the allocator (at least 16 bytes). Reason:
/// the total bounds what the page makes the reader hold, and a one-byte address holds about
/// 40 bytes, so counting the length alone lets a list of short addresses hold 40 times the
/// total (16.7 million one-byte strings in 16 MiB: 700 MB).
pub(crate) const STORED_ADDRESS_COST: usize = 40;

/// The bytes a listed address (an `Embedded` entry) holds beyond its address and detail and
/// their [`STORED_ADDRESS_COST`]: the entry's five string fields (120 bytes on a 64-bit
/// target) and the heap blocks of its kind and name (about 20 bytes each, with the
/// allocator's rounding). Reason: as for a stored address, a page of many short addresses
/// would otherwise hold several times the total in entries.
pub(crate) const LISTED_ENTRY_COST: usize = 160;

/// The white space before the place of a picture or a form control in the line being mapped:
/// a picture that leaves nothing in the line (an asset's mark, a spacer) must not leave two
/// spaces (`Our <img> team` reads `Our team`), and a form control keeps the words around it
/// apart (`Show<select>entries` reads `Show entries`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gap {
    /// Nothing to join.
    None,
    /// The last text shown ends with white space.
    Space,
    /// That, and a picture left the line since: the next text drops its leading white space.
    Join,
    /// The last text shown ends with a word (no white space).
    Word,
    /// That, and a form control stood since: the next text starts apart from it, with one
    /// space when it has none.
    Apart,
}

/// The detail of a local address: percent-decoded when that says the same thing, else the
/// address as written. Not decoded: a result that is not UTF-8 (a byte the page did not mean
/// as text), one with control characters (a line feed or NUL in a file name), and a decoded
/// `/` or `\` (`a%2Fb.png` names one file, `a/b.png` a folder and a file).
fn local_detail(address: &str) -> String {
    if !address.contains('%') {
        return address.to_owned();
    }
    let b = address.as_bytes();
    let hex = |c: u8| (c as char).to_digit(16);
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && let (Some(h), Some(l)) = (
                b.get(i + 1).copied().and_then(hex),
                b.get(i + 2).copied().and_then(hex),
            )
        {
            let c = (h * 16 + l) as u8;
            if matches!(c, b'/' | b'\\') {
                return address.to_owned();
            }
            out.push(c);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    match String::from_utf8(out) {
        Ok(s) if !s.chars().any(|c| c.is_control() || hidden_or_breaking(c)) => s,
        _ => address.to_owned(),
    }
}

/// True for a character of Unicode category Cf (format: direction overrides and isolates,
/// zero width characters, the byte order mark, invisible operators, tags), Zl or Zp (line and
/// paragraph separators): in a file name it hides, reorders or breaks the text, so a decoded
/// detail with one would read as another name. The Cf ranges are those of Unicode 15.1.
fn hidden_or_breaking(c: char) -> bool {
    matches!(
        u32::from(c),
        0x00ad
            | 0x0600..=0x0605
            | 0x061c
            | 0x06dd
            | 0x070f
            | 0x0890..=0x0891
            | 0x08e2
            | 0x180e
            | 0x200b..=0x200f
            | 0x2028..=0x202e
            | 0x2060..=0x2064
            | 0x2066..=0x206f
            | 0xfeff
            | 0xfff9..=0xfffb
            | 0x110bd
            | 0x110cd
            | 0x13430..=0x1343f
            | 0x1bca0..=0x1bca3
            | 0x1d173..=0x1d17a
            | 0xe0001
            | 0xe0020..=0xe007f
    )
}

/// True when a line shows something besides marks and line breaks (a link counts: its
/// content, a picture's mark among it, is what it shows).
fn shows(list: &[Inline]) -> bool {
    list.iter()
        .any(|i| !matches!(i, Inline::AnchorMark { .. } | Inline::LineBreak))
}

/// The heading of grid column `col` (0-based) of a table: the text of the cell of its last
/// header row that covers the column. `column N` (1-based) when the table has no header row,
/// when a header cell spans rows (the cells below it shift, and this does not place them), when
/// no cell covers the column or its text is empty: a name that may be wrong is worse than a
/// number.
fn column_heading(rows: &[Vec<Cell>], header_rows: usize, col: usize) -> String {
    let fallback = || format!("column {}", col + 1);
    if header_rows == 0 || rows[..header_rows].iter().flatten().any(|c| c.row_span > 1) {
        return fallback();
    }
    let mut at = 0usize;
    for cell in &rows[header_rows - 1] {
        let end = at.saturating_add(cell.col_span.max(1) as usize);
        if (at..end).contains(&col) {
            let text = plain_text(&cell.inlines);
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            return if text.is_empty() { fallback() } else { text };
        }
        at = end;
    }
    fallback()
}

/// The anchor slot of a block; `None` for a section and a heading, whose anchors are given by
/// the final pass.
fn anchor_slot(b: &mut Block) -> Option<&mut Option<Anchor>> {
    match b {
        Block::Section { .. } | Block::Heading { .. } => None,
        Block::Paragraph { anchor, .. }
        | Block::List { anchor, .. }
        | Block::Table { anchor, .. }
        | Block::Code { anchor, .. }
        | Block::Spatial { anchor, .. }
        | Block::Quote { anchor, .. }
        | Block::Math { anchor, .. }
        | Block::Media { anchor, .. }
        | Block::Callout { anchor, .. }
        | Block::Rule { anchor, .. }
        | Block::ModelRead { anchor, .. }
        | Block::Task { anchor, .. } => Some(anchor),
    }
}

/// The anchors of the marks in `list` and in its link texts, in order. Link texts nest at most
/// [`MAX_NEST`] levels (the mapping writes deeper links as text), which bounds the recursion.
fn take_marks(list: &[Inline], out: &mut Vec<Anchor>) {
    for i in list {
        match i {
            Inline::AnchorMark { anchor } => out.push(anchor.clone()),
            Inline::Link { inlines, .. } => take_marks(inlines, out),
            _ => {}
        }
    }
}

/// The first number when `n` counts up by one from a number that fits a list start.
fn counts_up(n: &[i64]) -> Option<u32> {
    let first = u32::try_from(*n.first()?).ok()?;
    let ok = n.windows(2).all(|w| w[0].checked_add(1) == Some(w[1]));
    // The last number must fit too.
    let last = u32::try_from(*n.last()?).ok();
    (ok && last.is_some()).then_some(first)
}

/// Puts an item's number in front of its text: `3. ` before the text of its first paragraph,
/// else a paragraph `3.` of its own.
fn number_first(blocks: &mut Vec<Block>, n: i64) {
    if let Some(Block::Paragraph { inlines, .. }) = blocks.first_mut() {
        match inlines.first_mut() {
            Some(Inline::Text {
                text,
                emphasis: false,
                strong: false,
                strike: false,
                mark: None,
                no_label: false,
            }) => text.insert_str(0, &format!("{n}. ")),
            _ => inlines.insert(0, Inline::plain(format!("{n}. "))),
        }
        return;
    }
    blocks.insert(0, Block::paragraph(vec![Inline::plain(format!("{n}."))]));
}

/// Text without the characters that are invisible and would split a word for search: the
/// soft hyphen (U+00AD), the zero width space (U+200B), the word joiner (U+2060) and the zero
/// width no-break space (U+FEFF). The zero width joiner and non-joiner stay: they change how
/// letters and emoji are drawn.
pub(crate) fn clean(text: &str) -> String {
    const DROP: [char; 4] = ['\u{ad}', '\u{200b}', '\u{2060}', '\u{feff}'];
    if text.contains(DROP) {
        text.chars().filter(|c| !DROP.contains(c)).collect()
    } else {
        text.to_string()
    }
}

/// HTML's white space: space, tab, line feed, form feed and carriage return. A no-break
/// space is not white space here: it is shown.
fn html_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\u{c}' | '\r')
}

/// Removes the white space and line breaks at both ends of a line of inlines, and runs of
/// text that are left empty. Anchor marks are passed over: they show nothing.
fn tidy(inlines: &mut Vec<Inline>) {
    let shown = |i: &Inline| !matches!(i, Inline::AnchorMark { .. });
    // Each step removes an inline or ends the loop. The walk already folds the white space at
    // the ends of a line, so the loops run a few steps.
    while let Some(k) = inlines.iter().position(shown) {
        match &mut inlines[k] {
            Inline::LineBreak => {
                inlines.remove(k);
            }
            Inline::Text { text, .. } => {
                let t = text.trim_start_matches(html_space);
                if t.is_empty() {
                    inlines.remove(k);
                } else {
                    if t.len() != text.len() {
                        *text = t.to_string();
                    }
                    break;
                }
            }
            _ => break,
        }
    }
    while let Some(k) = inlines.iter().rposition(shown) {
        match &mut inlines[k] {
            Inline::LineBreak => {
                inlines.remove(k);
            }
            Inline::Text { text, .. } => {
                let t = text.trim_end_matches(html_space);
                if t.is_empty() {
                    inlines.remove(k);
                } else {
                    text.truncate(t.len());
                    break;
                }
            }
            _ => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_up_needs_steps_of_one_that_fit() {
        assert_eq!(counts_up(&[3, 4, 5]), Some(3));
        assert_eq!(counts_up(&[0, 1]), Some(0));
        assert_eq!(counts_up(&[3, 2, 1]), None);
        assert_eq!(counts_up(&[1, 7, 8]), None);
        assert_eq!(counts_up(&[-1, 0]), None);
        assert_eq!(
            counts_up(&[i64::from(u32::MAX), i64::from(u32::MAX) + 1]),
            None
        );
        assert_eq!(counts_up(&[]), None);
    }

    #[test]
    fn tidy_trims_both_ends() {
        let mut v = vec![
            Inline::LineBreak,
            Inline::plain("  "),
            Inline::plain(" (X)"),
            Inline::LineBreak,
        ];
        tidy(&mut v);
        assert_eq!(v, vec![Inline::plain("(X)")]);
        let mut v = vec![Inline::plain("\u{a0}a\u{a0}")];
        tidy(&mut v);
        assert_eq!(v, vec![Inline::plain("\u{a0}a\u{a0}")]);
        // Marks are passed over and kept.
        let mark = || Inline::AnchorMark {
            anchor: Anchor("id:x".into()),
        };
        let mut v = vec![mark(), Inline::LineBreak, Inline::plain(" a "), mark()];
        tidy(&mut v);
        assert_eq!(v, vec![mark(), Inline::plain("a"), mark()]);
    }

    fn quote(inner: HBlock) -> HBlock {
        HBlock::Quote {
            blocks: vec![inner],
            cite: None,
            mail: false,
            id: None,
        }
    }

    fn depth(blocks: &[Block]) -> usize {
        blocks
            .iter()
            .map(|b| match b {
                Block::Quote { blocks, .. } => 1 + depth(blocks),
                _ => 0,
            })
            .max()
            .unwrap_or(0)
    }

    fn nested(n: usize) -> Vec<HBlock> {
        let mut h = HBlock::Paragraph {
            inlines: vec![HInline::Text {
                text: "deep".into(),
                em: false,
                strong: false,
                strike: false,
                code: false,
            }],
            role: None,
            id: None,
        };
        for _ in 0..n {
            h = quote(h);
        }
        vec![h]
    }

    /// `n` paragraphs of one relative link each.
    fn links(n: usize) -> Vec<HBlock> {
        (0..n)
            .map(|_| HBlock::Paragraph {
                inlines: vec![HInline::Link {
                    href: "x".into(),
                    title: None,
                    rel: Vec::new(),
                    inlines: vec![HInline::Text {
                        text: "t".into(),
                        em: false,
                        strong: false,
                        strike: false,
                        code: false,
                    }],
                    note: None,
                }],
                role: None,
                id: None,
            })
            .collect()
    }

    #[test]
    fn the_link_pass_reads_the_clock_at_the_first_link_and_every_64th_after() {
        use rezzer_limits::{CancelToken, Clock, Limits};
        // Only the link pass reads the clock here. Numbers, not the constant: 63 or 65 as
        // the constant fail this.
        for (n, reads) in [(1, 1), (63, 1), (64, 1), (65, 2), (128, 2), (129, 3)] {
            let clock = Clock::steps(std::time::Duration::from_millis(1));
            let budget =
                Budget::with_clock(Limits::default(), CancelToken::default(), clock.clone());
            let base = Base::new("https://e.org/d/p");
            let mut targets = IdTargets::default();
            let mut m = Mapper::new(
                &budget,
                base.as_ref(),
                &mut targets,
                LinkBook::new(&htmlparts::Caps::default(), base.as_ref()),
            );
            let out = m.blocks(links(n));
            assert_eq!(out.len(), n);
            assert_eq!(clock.reads(), reads, "{n} links");
            assert_eq!(m.book.list.len(), n);
        }
    }

    fn scripts(n: usize) -> Vec<Listed> {
        (0..n)
            .map(|i| Listed::Script {
                media_type: None,
                src: Some(format!("s{i}.js")),
                inline_bytes: Some(0),
                cut_by: None,
            })
            .collect()
    }

    #[test]
    fn the_listing_reads_the_clock_at_the_first_address_and_every_64th_after() {
        use rezzer_limits::{CancelToken, Clock, Limits};
        // Numbers, not the constant: 63 or 65 as the constant fail this.
        for (n, reads) in [(1, 1), (63, 1), (64, 1), (65, 2), (128, 2), (129, 3)] {
            let clock = Clock::steps(std::time::Duration::from_millis(1));
            let budget =
                Budget::with_clock(Limits::default(), CancelToken::default(), clock.clone());
            let base = Base::new("https://e.org/d/p");
            let mut targets = IdTargets::default();
            let mut m = Mapper::new(
                &budget,
                base.as_ref(),
                &mut targets,
                LinkBook::new(&htmlparts::Caps::default(), base.as_ref()),
            );
            m.listing(scripts(n));
            assert_eq!(clock.reads(), reads, "{n} scripts");
            assert_eq!(m.picture_embedded.len(), n);
        }
    }

    #[test]
    fn past_the_address_total_no_address_is_resolved() {
        // Once the total is reached, the work of each further entry does not grow with the
        // base: no address is resolved (the base is copied into every resolved address). The
        // first entry still resolves its address before the total turns it away.
        let steps = |base_len: usize, total: usize, n: usize| {
            let budget = Budget::new(rezzer_limits::Limits::default());
            let base = Base::new(&format!("https://e.org/{}/p", "d".repeat(base_len)));
            let mut targets = IdTargets::default();
            let mut m = Mapper::new(
                &budget,
                base.as_ref(),
                &mut targets,
                LinkBook::new(&htmlparts::Caps::default(), base.as_ref()),
            );
            m.max_addresses = total;
            let before = crate::work_steps();
            m.listing(scripts(n));
            let met = m.tallies.get("script").copied().unwrap_or_default();
            assert_eq!(met.met as usize, n);
            (
                crate::work_steps().zip(before).map(|(a, b)| a - b),
                met.listed,
            )
        };
        let more = |base_len: usize, total: usize| {
            let (a, la) = steps(base_len, total, 200);
            let (b, lb) = steps(base_len, total, 400);
            (b.zip(a).map(|(b, a)| b - a), la, lb)
        };
        // Room for none: 200 more entries cost the same with a short and a long base.
        let (short, l1, l2) = more(10, 0);
        let (long, _, _) = more(100_000, 0);
        assert_eq!((l1, l2), (0, 0));
        assert_eq!(short, long);
        // With room, every address is resolved and the long base costs more.
        let (short, l1, l2) = more(10, usize::MAX);
        let (long, _, _) = more(100_000, usize::MAX);
        assert_eq!((l1, l2), (200, 400));
        if let (Some(s), Some(l)) = (short, long) {
            assert!(l > s, "{s} {l}");
        }
    }

    #[test]
    fn nesting_is_kept_up_to_the_cap_and_flat_past_it() {
        let budget = Budget::new(rezzer_limits::Limits::default());
        let mut targets = IdTargets::default();
        let mut m = Mapper::new(
            &budget,
            None,
            &mut targets,
            LinkBook::new(&htmlparts::Caps::default(), None),
        );
        let out = m.blocks(nested(MAX_NEST - 1));
        assert_eq!(depth(&out), MAX_NEST - 1);
        assert_eq!(m.flattened, 0);
        let mut targets = IdTargets::default();
        let mut m = Mapper::new(
            &budget,
            None,
            &mut targets,
            LinkBook::new(&htmlparts::Caps::default(), None),
        );
        let out = m.blocks(nested(MAX_NEST + 5));
        assert_eq!(depth(&out), MAX_NEST - 1);
        assert!(m.flattened > 0);
        assert!(format!("{out:?}").contains("deep"));
    }
}
