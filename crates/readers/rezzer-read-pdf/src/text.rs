// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The text of the pages with positions, read by hayro-interpret from pdfparts' canonical bytes,
//! never from the file itself. This is the only file that reads text with hayro.
//!
//! Each page is read in two passes. A walk of its content operators (forms included, the way
//! the interpreter runs them) counts the work the page takes, collects the marked content and
//! the fonts the page uses, and finds where the page has to be cut. Then hayro-interpret runs
//! the page, cut there, into a text [`Device`] that keeps every glyph with its position. The
//! glyphs become runs and lines in reading order with Rezzer's own rules, in `order.rs`.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::panic::{self, AssertUnwindSafe};
use std::rc::Rc;

use hayro_interpret::font::{Glyph, GlyphRun};
use hayro_interpret::hayro_cmap::{self, BfString, CMap, CidFamily};
use hayro_interpret::{
    BlendMode, CacheKey, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
    InterpreterCache, InterpreterSettings, SoftMask, interpret,
};
use hayro_syntax::content::ops::TypedInstruction;
use hayro_syntax::content::{TypedIter, UntypedIter};
use hayro_syntax::object::{Array, Dict, Name, Object, ObjectIdentifier, Stream, dict_or_stream};
use hayro_syntax::page::{Page, Resources};
use kurbo::{Affine, BezPath, Point};
use pdfparts::{Link as PdfLink, LinkTarget, Pdf};
use read_fonts::TableProvider;
use read_fonts::ps::agl;
use read_fonts::ps::cff::CffFontRef;
use skrifa::{FontRef, MetadataProvider};

use crate::fallback::Raw;
use crate::layout::{Run, UriTarget};
use crate::listed::Listed;
use crate::order::{Told, Turn, runs_in, runs_of};
use crate::quote::{Marked, Quote, Quoting};
use crate::regions;
use crate::tables::{Rule, RuleKind};

/// Glyphs and device calls between two questions to the stop callback.
const POLL: u64 = 4096;

/// Bytes a stream unpacks to per unit of work.
const BYTES_PER_UNIT: u64 = 64;

/// Nesting of forms the interpreter follows (hayro-interpret's own bound).
const FORM_DEPTH: usize = 50;

/// Glyph and link pairs one page may test for a URI link over a glyph.
const LINK_WORK: usize = 16_000_000;

/// What the text parser found on one page. Any text layer that fills it must keep this
/// contract, because the layout has no reading order logic of its own:
///
/// - `runs` come in reading order, one column after the other: a column is read to its end
///   before the next one starts. Text that does not read along the x axis (margin notes,
///   stamps, vertical writing) comes after the rest of the page.
/// - The runs of one visual line are next to each other and share [`Run::line`]; line numbers
///   grow in reading order on the page. `invisible` runs number their lines the same way, in
///   their own order.
/// - Inside a line, a run that starts a new word begins with a space; a run that goes on a
///   word (a kerning split, a style change inside a word) does not. The first run of a line
///   needs no space.
/// - Coordinates are points in the visible page box, origin at its lower left corner, `y`
///   upward, `/Rotate` not applied: `y` lies between 0 and the page height, which running
///   header and footer detection relies on. When the frame was turned to make the text read
///   left to right, `turned` is set and the coordinates are in that frame, moved so the page
///   lies between 0 and its turned width and height (`Turn::place_box`).
/// - Text that puts no glyphs on the page (render mode 3 or 7) is never in `runs`.
#[derive(Debug, Default)]
pub(crate) struct PageItems {
    pub page: u32,
    /// Visible text in reading order; the runs of one line are next to each other.
    pub runs: Vec<Run>,
    /// Boxes of the pictures the page draws: x0, y0, x1, y1.
    pub images: Vec<[f32; 4]>,
    /// For each of `images`, whether its pixels could be a barcode or QR code: 1-bit and at
    /// least 21 on a side.
    pub images_code: Vec<bool>,
    /// For each of `images`, its size in pixels as its dictionary states it.
    pub images_px: Vec<(u32, u32)>,
    /// Regions that may be barcodes or QR codes drawn as vector paths, in the frame of
    /// `images`.
    pub codes: Vec<crate::codes::VectorCode>,
    /// For each of `images`, what the picture is: a hash of its dictionary, size and data,
    /// so the same picture on many pages is known as one.
    pub images_id: Vec<u64>,
    /// For each of `images`, the marked content id it was drawn in, if any: what ties it to a
    /// Figure of the tag tree.
    pub images_mcid: Vec<Option<u32>>,
    /// The marked content of forms that name their elements themselves, by the ids from
    /// [`IN_FORM`] on (see [`role_of`]).
    pub in_forms: Vec<InForm>,
    /// Straight lines and rectangles the page draws, in the frame of the runs, for finding
    /// ruled tables.
    pub rules: Vec<Rule>,
    /// Filled bars the page draws in the shape of a mark (see [`crate::marks::mark_shaped`]),
    /// in the frame of the runs, without the dashes of dashed rules: the separators of boxed
    /// number fields are among them. At most [`crate::marks::MAX_MARKS`].
    pub marks: Vec<[f32; 4]>,
    /// The boxes of what the page draws besides rules, rectangles and pictures (paths of
    /// curves or slanted lines: an icon, a logo, a chart), in the frame of the runs. At most
    /// [`MAX_SHAPES`]: a cell of a table that holds one and no text is said (see
    /// `tables::ruled`).
    pub shapes: Vec<[f32; 4]>,
    /// The page draws more such paths than `shapes` holds: a table that looks for icons in
    /// its cells says that it looked at the drawings only in part.
    pub shapes_cut: bool,
    /// The boxes of the inked paths that have pieces along the axes and curves or slanted
    /// pieces both, in the frame of the runs: a stamp with its frame and letters in one path, a
    /// signature with a flat flourish. `shapes` leaves them out, as their pieces along the axes
    /// are rules. At most
    /// [`MAX_SHAPES`].
    pub drawings: Vec<[f32; 4]>,
    /// The page draws more such paths than `drawings` holds.
    pub drawings_cut: bool,
    /// The page draws more lines than `rules` holds: what is past the cap is not kept.
    pub rules_cut: bool,
    /// The lower left corner of the visible page box in user space: what moves boxes of the
    /// object layer (links, form fields) into the frame of the runs.
    pub origin: (f32, f32),
    /// Text that puts no glyphs on the page (render mode 3 or 7), in reading order, on a page
    /// that also shows visible text.
    pub invisible: Vec<Run>,
    /// The lines of the invisible text of a page without visible text, as an OCR program
    /// writes it behind a scan. When it is filled, `runs` and `invisible` are empty.
    pub hidden_layer: Vec<String>,
    /// The page has more URI links than were matched to its runs.
    pub links_cut: bool,
    /// The frame was turned a quarter or half so the text reads left to right; the runs and
    /// the rules are then in that frame, moved so the page lies in `[0, w']` by `[0, h']`
    /// (`turn` says how; `w'` and `h'` are the page's size turned).
    pub turned: bool,
    pub turn: Turn,
    /// Text in optional content the file switches off, by layer name, in reading order.
    pub hidden_layers: Vec<(String, Vec<Run>)>,
    /// Visible glyphs with a Unicode mapping.
    pub mapped: u64,
    /// Glyphs without a Unicode mapping; each stands as U+FFFD in the text.
    pub unmapped: u64,
    /// Visible glyphs without a Unicode mapping.
    pub unmapped_visible: u64,
    /// Glyphs of the font `Symbol` whose ASCII text was read through the Adobe Symbol
    /// encoding (see `FontInfo::symbol`).
    pub symbol: u64,
    /// What on this page was not read, and why.
    pub notes: Vec<Note>,
    /// A limit cut the page's text: what is missing was not read, it is not missing in the
    /// file.
    pub in_part: bool,
    /// What the page was charged against the bytes the pages may keep until laid out.
    pub kept: u64,
    /// The text under each annotation of the page that marks text, quoted from its glyphs.
    /// The quotes are charged to the bytes the file may keep for good: they go into the
    /// model as they are.
    pub quotes: Vec<Quote>,
    /// The text was read from the file itself by the fallback parser.
    pub fallback: bool,
    /// Why the page's drawn boxes were not used as reading regions, while it is laid out.
    pub boxes_unused: Option<String>,
    /// The places where the words of two columns fit two orders (see `Cut::ties`).
    pub ties: usize,
    /// The drawn boxes the runs are read in as reading regions, in the frame of the runs:
    /// where the layout looks for labels and values. Empty when none is used.
    pub boxes: Vec<[f32; 4]>,
    /// The page's lines were too many to search for grids; a loss says so already, and the
    /// ruled detector does not search them again.
    pub lines_unsearched: bool,
    /// The boxes of the page's form field values, in the frame of the runs: the box of each
    /// value a flattened field draws (text in `/Tx` marked content) and of each widget whose
    /// value stands in the page text. The text in such a box is a field's value.
    pub fields: Vec<FieldBox>,
    /// The label printed beside each of the page's form check boxes and option buttons, by
    /// the field's index in the form, with the text it claims (see `ticks::read_page`).
    pub field_labels: Vec<crate::ticks::BoxLabel>,
}

/// The box of a form field's value on a page (see [`PageItems::fields`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct FieldBox {
    pub b: [f32; 4],
    /// The field of a widget, by its index in the form's fields; `None` for a flattened one.
    pub field: Option<u32>,
    /// A widget without a value: its label is its, but what the page prints in its box is
    /// not paired with it.
    pub empty: bool,
    /// A check box or an option button: a text field takes none of its texts.
    pub mark: bool,
}

/// What a form field's widget shows on a page, as the text reader writes it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Shows {
    /// A text or a choice: the field's value, a line of text for each of its lines.
    Text(Vec<String>),
    /// A check box or an option button, on or off; `None` when its value and its look
    /// disagree.
    Mark(Option<bool>),
}

/// One widget of a form field on a page.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PageWidget {
    /// Its box in user space.
    pub rect: [f32; 4],
    /// The field, by its index in the form's fields.
    pub field: u32,
    /// The field's full name.
    pub name: String,
    pub shows: Shows,
    /// The size `/DA` sets its text in; `None` for none or automatic (0).
    pub size: Option<f32>,
    /// A password field: its value is never written.
    pub secret: bool,
    /// One of several widgets of its field (option buttons, check boxes of one field).
    pub group: bool,
}

/// The boxes of the form field widgets of each page, in user space, and the widgets of the
/// form's fields with what they show.
#[derive(Debug, Default)]
pub(crate) struct Widgets {
    pub boxes: HashMap<u32, Vec<[f32; 4]>>,
    pub fields: HashMap<u32, Vec<PageWidget>>,
}

impl Widgets {
    pub(crate) fn new() -> Widgets {
        Widgets::default()
    }
}

/// The first id of marked content inside a form with elements of its own: the number of such
/// content can be one of the page too, so it stands under an id no number of a file reaches
/// (these are signed), this one plus its place in [`PageItems::in_forms`].
pub(crate) const IN_FORM: u32 = 1 << 31;

/// Marked content inside a form that names its elements by a `/StructParents` key of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct InForm {
    /// Its number in the form.
    pub number: u32,
    /// Its element, an index into [`pdfparts::StructTree::elems`].
    pub elem: usize,
}

/// The element of marked content `id` of page `page`: of a form in `in_forms`, or of the page.
pub(crate) fn role_of(pdf: &Pdf, page: u32, in_forms: &[InForm], id: u32) -> Option<usize> {
    match id.checked_sub(IN_FORM) {
        Some(at) => in_forms.get(at as usize).map(|f| f.elem),
        None => pdf.role_of(page, id),
    }
}

impl PageItems {
    /// Whether the page gave any text, visible or not.
    pub(crate) fn has_text(&self) -> bool {
        !self.runs.is_empty()
            || !self.invisible.is_empty()
            || !self.hidden_layer.is_empty()
            || !self.hidden_layers.is_empty()
            || self.mapped > 0
            || self.unmapped > 0
    }

    /// Copies the runs into fresh allocations.
    fn compact(&mut self) {
        let copy = |list: &mut Vec<Run>| *list = list.to_vec();
        copy(&mut self.runs);
        copy(&mut self.invisible);
        self.rules = self.rules.to_vec();
        self.marks = self.marks.to_vec();
        self.shapes = self.shapes.to_vec();
        self.boxes = self.boxes.to_vec();
        for (_, list) in &mut self.hidden_layers {
            copy(list);
        }
    }

    /// About the memory the items take once their lists are shrunk to fit.
    fn kept_bytes(&mut self) -> u64 {
        // A link's target is shared by its runs: it counts once.
        let mut links: HashSet<*const UriTarget> = HashSet::new();
        let mut runs = |list: &mut Vec<Run>| -> u64 {
            list.shrink_to_fit();
            list.iter()
                .map(|r| {
                    let link = match &r.uri {
                        Some(u) if links.insert(Rc::as_ptr(u)) => u.uri.len() as u64 + 64,
                        _ => 0,
                    };
                    (std::mem::size_of::<Run>() + 32 + r.text.len() + r.gaps.bytes()) as u64 + link
                })
                .sum()
        };
        let mut total = runs(&mut self.runs) + runs(&mut self.invisible);
        for (name, list) in &mut self.hidden_layers {
            total += name.len() as u64 + runs(list);
        }
        total += self
            .hidden_layer
            .iter()
            .map(|l| l.len() as u64 + 32)
            .sum::<u64>();
        self.rules.shrink_to_fit();
        self.marks.shrink_to_fit();
        self.shapes.shrink_to_fit();
        self.boxes.shrink_to_fit();
        self.in_forms.shrink_to_fit();
        self.fields.shrink_to_fit();
        self.field_labels.shrink_to_fit();
        total
            + self
                .field_labels
                .iter()
                .map(|l| (l.words.len() + std::mem::size_of::<crate::ticks::BoxLabel>()) as u64)
                .sum::<u64>()
            + (std::mem::size_of::<[f32; 4]>() * self.boxes.len()) as u64
            + (std::mem::size_of::<FieldBox>() * self.fields.len()) as u64
            + (std::mem::size_of::<InForm>() * self.in_forms.len()) as u64
            + 25 * self.images.len() as u64
            + (std::mem::size_of::<Rule>() * self.rules.len()) as u64
            + CELL_BYTES * (self.marks.len() + self.shapes.len()) as u64
            + 256
    }
}

/// A part of a page that was not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Note {
    /// A limit cut the page.
    Limit(String),
    /// A part of the page is broken.
    Damaged(String),
    /// A part is not read on purpose.
    Unsupported(String),
    /// A part is read, but the read may be off (a check box without a label).
    Uncertain(String),
}

/// Why a page was not read at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fail {
    Damaged,
    Limit,
    /// The text parser stopped with an internal error.
    Internal,
}

/// A page whose text was not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Failure {
    pub page: u32,
    pub why: String,
    pub kind: Fail,
}

/// The pages read, the pages that failed and where a stop cut the reading.
#[derive(Debug, Default)]
pub(crate) struct Extracted {
    pub pages: Vec<PageItems>,
    pub failed: Vec<Failure>,
    /// The first page not read because the stop callback said so.
    pub stopped_at: Option<u32>,
    /// What is left of the bytes the pages may keep ([`Caps::max_kept`]): the room the model's
    /// copies of link targets may take.
    pub kept_left: u64,
    /// The quotes left out, if any.
    pub quotes_cut: Option<crate::quote::Cut>,
    /// The bound on glyph visits for quotes.
    pub quote_visits: usize,
}

/// Bounds for reading one page.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Caps {
    /// Work one page may take: one unit per content operator, per byte of shown text and
    /// ActualText, and per 64 bytes a stream unpacks to, forms counted each time they run.
    pub max_items: usize,
    /// Glyphs one page may build: the interpreter builds every glyph of a show before the
    /// device sees it, so the walk counts shown bytes against this bound first.
    pub max_glyphs: usize,
    /// Bytes the pages read so far may keep together until they are laid out: runs, their
    /// text and the other items. Past it, the later pages are not read.
    pub max_kept: u64,
}

impl Caps {
    /// The caps for a read with `max_items` and `max_memory` bytes, of which the object layer
    /// took `objects` at open: a page's glyphs cost about 600 bytes each until laid out and
    /// may take a quarter of the memory, less half of what the objects take, but never less
    /// than a sixteenth; what the pages keep for layout may take a sixteenth, as building
    /// each page leaves memory behind.
    pub(crate) fn new(max_items: usize, max_memory: u64, objects: u64) -> Caps {
        let for_glyphs = (max_memory / 4)
            .saturating_sub(objects / 2)
            .max(max_memory / 16);
        let glyphs = usize::try_from(for_glyphs / 600).unwrap_or(usize::MAX);
        Caps {
            max_items,
            max_glyphs: glyphs.max(1_000),
            max_kept: (max_memory / 16).max(1 << 20),
        }
    }
}

/// What the text parser reads: pdfparts' canonical bytes, whose streams the guard measured,
/// or, for the fallback parser, the file itself, whose streams [`Raw`] measured.
#[derive(Clone, Copy)]
pub(crate) enum Origin<'p> {
    Canonical(&'p Pdf),
    Fallback(&'p Raw<'p>),
}

impl Origin<'_> {
    /// Takes `bytes` from the pool for what the readers copy out of the document; false when
    /// they do not fit.
    fn charge_copy(self, bytes: u64) -> bool {
        match self {
            Origin::Canonical(pdf) => pdf.charge_copy(bytes),
            Origin::Fallback(raw) => raw.charge_copy(bytes),
        }
    }

    /// Reserves `bytes` for memory held for a while; see [`Pdf::reserve_copy`].
    fn reserve_copy(self, bytes: u64) -> bool {
        match self {
            Origin::Canonical(pdf) => pdf.reserve_copy(bytes),
            Origin::Fallback(raw) => raw.reserve_copy(bytes),
        }
    }

    fn release_copy(self, bytes: u64) {
        match self {
            Origin::Canonical(pdf) => pdf.release_copy(bytes),
            Origin::Fallback(raw) => raw.release_copy(bytes),
        }
    }

    /// The number of pages the parser's page walk must find, if it is known.
    fn page_count(self) -> Option<u32> {
        match self {
            Origin::Canonical(pdf) => Some(pdf.page_count()),
            Origin::Fallback(raw) => raw.page_count(),
        }
    }

    fn open(self) -> Result<hayro_syntax::Pdf, hayro_syntax::LoadPdfError> {
        match self {
            Origin::Canonical(pdf) => hayro_syntax::Pdf::new(pdf.canonical_shared()),
            Origin::Fallback(raw) => raw.open(),
        }
    }
}

/// Reads the text of `wanted` pages (1-based, ascending, none refused by the guard) from the
/// canonical bytes, and quotes the text under the annotations of `marked`. `stop` is asked
/// before each page and while a page is read; a page the stop cuts is not kept.
pub(crate) fn pages(
    pdf: &Pdf,
    wanted: &[u32],
    links: &[PdfLink],
    marked: &Marked<'_>,
    widgets: &Widgets,
    caps: Caps,
    stop: &dyn Fn() -> bool,
) -> Extracted {
    pages_of(
        Origin::Canonical(pdf),
        wanted,
        links,
        marked,
        widgets,
        caps,
        stop,
    )
}

/// [`pages`] from either origin.
pub(crate) fn pages_of(
    origin: Origin<'_>,
    wanted: &[u32],
    links: &[PdfLink],
    marked: &Marked<'_>,
    widgets: &Widgets,
    caps: Caps,
    stop: &dyn Fn() -> bool,
) -> Extracted {
    // Pages that are not read keep nothing: what they may keep stays for the rest.
    let mut out = Extracted {
        kept_left: caps.max_kept,
        quote_visits: caps.max_items,
        ..Extracted::default()
    };
    if wanted.is_empty() {
        return out;
    }
    let all_fail = |out: &mut Extracted, why: String, kind: Fail| {
        out.failed.extend(wanted.iter().map(|&page| Failure {
            page,
            why: why.clone(),
            kind,
        }));
    };
    // The text parser builds its own list of every page when it opens the file. That list
    // is held while the pages are read and comes from the object pool.
    let count = origin.page_count().unwrap_or(0).max(wanted.len() as u32);
    let Some(_list) = PageList::reserve(origin, count) else {
        all_fail(
            &mut out,
            format!(
                "the text parser's list of the {count} pages would take about {} bytes, more \
                 than the object limit leaves after the objects of the file",
                page_list_bytes(count)
            ),
            Fail::Limit,
        );
        return out;
    };
    let opened = panic::catch_unwind(AssertUnwindSafe(|| origin.open()));
    let doc = match opened {
        Ok(Ok(doc)) => doc,
        Ok(Err(e)) => {
            all_fail(
                &mut out,
                format!("it cannot open the file ({e:?})"),
                Fail::Damaged,
            );
            return out;
        }
        Err(_) => {
            all_fail(&mut out, "opening the file".into(), Fail::Internal);
            return out;
        }
    };
    let found = match panic::catch_unwind(AssertUnwindSafe(|| doc.pages())) {
        Ok(found) => found,
        Err(_) => {
            all_fail(&mut out, "walking the pages".into(), Fail::Internal);
            return out;
        }
    };
    if let Some(count) = origin.page_count()
        && found.len() != count as usize
    {
        all_fail(
            &mut out,
            format!(
                "it finds {} pages where the object layer finds {count}, so it could number \
                 them differently",
                found.len(),
            ),
            Fail::Damaged,
        );
        return out;
    }
    let links = uri_links(links);
    let off = switched_off(&doc);
    let mut reader = PageReader::new(origin, caps, stop, off);
    for &n in wanted {
        if stop() {
            out.stopped_at = Some(n);
            break;
        }
        let Some(page) = usize::try_from(n)
            .ok()
            .and_then(|n| n.checked_sub(1))
            .and_then(|i| found.get(i))
        else {
            continue;
        };
        let on_page = links.get(&n).map_or(&[][..], Vec::as_slice);
        let marks = marked.get(&n).map_or(&[][..], Vec::as_slice);
        let fields = widgets.boxes.get(&n).map_or(&[][..], Vec::as_slice);
        let shown = widgets.fields.get(&n).map_or(&[][..], Vec::as_slice);
        match reader.page(n, page, on_page, marks, (fields, shown)) {
            Read::Page(items) => out.pages.push(*items),
            Read::Failed(f) => out.failed.push(f),
            Read::Stopped => {
                out.stopped_at = Some(n);
                break;
            }
        }
    }
    out.kept_left = reader.kept_left;
    out.quote_visits = reader.quoting.max();
    out.quotes_cut = reader.quoting.cut;
    out
}

/// What hayro-syntax 0.8.0 holds for one page of an open file (its page list with the
/// resources and boxes of each page), measured at about 1,950 bytes a page on files of 50,000
/// and 100,000 pages, whatever their objects.
pub(crate) const PAGE_LIST_BYTES: u64 = 2048;

/// The memory the page list of a file of `pages` pages takes once hayro-syntax opened it.
pub(crate) fn page_list_bytes(pages: u32) -> u64 {
    u64::from(pages).saturating_mul(PAGE_LIST_BYTES)
}

/// The object pool's share for one open hayro-syntax file, given back when it is dropped.
/// Keep it alive for as long as the open file.
pub(crate) struct PageList<'p> {
    origin: Origin<'p>,
    bytes: u64,
}

impl<'p> PageList<'p> {
    /// Reserves the page list of a file of `pages` pages; `None` when it does not fit.
    pub(crate) fn reserve(origin: Origin<'p>, pages: u32) -> Option<PageList<'p>> {
        let bytes = page_list_bytes(pages);
        origin
            .reserve_copy(bytes)
            .then_some(PageList { origin, bytes })
    }

    /// Reserves the page list of the canonical copy of `pdf`.
    pub(crate) fn of(pdf: &'p Pdf) -> Option<PageList<'p>> {
        PageList::reserve(Origin::Canonical(pdf), pdf.page_count())
    }
}

impl Drop for PageList<'_> {
    fn drop(&mut self) {
        self.origin.release_copy(self.bytes);
    }
}

/// The optional content groups the default configuration switches off, read the way the
/// interpreter reads them.
fn switched_off(doc: &hayro_syntax::Pdf) -> HashSet<ObjectIdentifier> {
    let mut off = HashSet::new();
    let xref = doc.xref();
    let Some(props) = xref
        .get::<Dict<'_>>(xref.root_id())
        .and_then(|c| c.get::<Dict<'_>>(b"OCProperties"))
    else {
        return off;
    };
    let Some(config) = props.get::<Dict<'_>>(b"D") else {
        return off;
    };
    let refs = |a: Array<'_>| -> Vec<ObjectIdentifier> {
        a.raw_iter()
            .filter_map(|i| i.as_obj_ref())
            .map(Into::into)
            .collect()
    };
    if config.get::<Name<'_>>(b"BaseState").as_deref() == Some(b"OFF")
        && let Some(all) = props.get::<Array<'_>>(b"OCGs")
    {
        off.extend(refs(all));
    }
    if let Some(on) = config.get::<Array<'_>>(b"ON") {
        for id in refs(on) {
            off.remove(&id);
        }
    }
    if let Some(list) = config.get::<Array<'_>>(b"OFF") {
        off.extend(refs(list));
    }
    off
}

/// A URI link box (x0, y0, x1, y1 in user space) and its target.
pub(crate) type Link = ([f32; 4], Rc<UriTarget>);

/// The URI links of every page, from the object layer. They are never followed. Links that
/// share one address share one target.
fn uri_links(links: &[PdfLink]) -> HashMap<u32, Vec<Link>> {
    let mut out: HashMap<u32, Vec<Link>> = HashMap::new();
    let mut targets: HashMap<*const u8, Rc<UriTarget>> = HashMap::new();
    for link in links {
        if let LinkTarget::Uri(uri) = &link.target {
            let target = targets
                .entry(uri.as_ptr())
                .or_insert_with(|| UriTarget::new(uri));
            let [a, b, c, d] = link.rect;
            out.entry(link.page)
                .or_default()
                .push(([a.min(c), b.min(d), a.max(c), b.max(d)], Rc::clone(target)));
        }
    }
    out
}

/// What reading one page gave.
enum Read {
    Page(Box<PageItems>),
    Failed(Failure),
    Stopped,
}

/// Why the device ended a page early.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Abort {
    Stop,
    Cap,
}

/// What the walk learned about a font, keyed by hayro's cache key of the font dictionary.
#[derive(Debug, Clone, Default)]
struct FontInfo {
    bold: bool,
    italic: bool,
    /// The font's family (see [`family_of`]).
    family: u32,
    /// A Type0 font that writes top to bottom.
    vertical: bool,
    /// The font program is in the file, so its own tables describe its glyphs.
    embedded: bool,
    /// The embedded program and its unpacked size: a program of another size in use is a
    /// stand-in for one that did not load.
    program: Option<(ObjectIdentifier, u64)>,
    /// The CID collection of a CID font whose glyph ids are its CIDs (a TrueType CID font with
    /// the identity CIDToGIDMap), or whose CFF program is CID-keyed.
    collection: Option<CidFamily>,
    /// The font's base name, without a subset prefix, is `Symbol` (see [`is_symbol`]): a glyph whose text is one
    /// ASCII character is read through the Adobe Symbol encoding (`a` is the alpha), as
    /// pdf.js and pdfminer read it. Such a font's ToUnicode map often gives the Latin letter
    /// of the code.
    symbol: bool,
    /// The font's base name names a barcode font (see [`crate::barfont::barcode_name`]): its
    /// glyphs are bars, never text.
    barcode: bool,
    /// The font is ZapfDingbats (see [`crate::ticks::is_dingbats`]): a glyph without text is
    /// read as a check or ballot mark by its advance (see [`crate::ticks::dingbat_tick`]).
    dingbats: bool,
    /// The height of the font's capitals as a share of its size, from its descriptor (see
    /// [`crate::ticks::cap_share`]): how high a tick glyph of the font stands.
    cap: Option<f32>,
}

/// A marked content sequence the walk met, in the order the interpreter meets it.
#[derive(Debug, Clone)]
struct Mark {
    /// The tag and MCID the interpreter reports for it, to match the two.
    tag: u64,
    mcid: Option<i32>,
    /// The MCID of the sequence in the file, kept when the walk rewrote it.
    own_mcid: Option<i32>,
    /// The content stream it stands in: a form XObject, or `None` for the page.
    place: Option<ObjectIdentifier>,
    /// The `/StructParents` key of the form that names its element, `None` for the page's.
    key: Option<i64>,
    /// The key is the one of its own content stream.
    own_key: bool,
    /// Text or a picture is shown in it.
    shows: bool,
    /// What its MCID stands for (see [`name_content`]).
    content: Content,
    actual: Option<Rc<str>>,
    /// The switched-off layer this sequence opens, when the walk rewrote it to be drawn.
    layer: Option<usize>,
}

/// What the MCID of a marked content sequence stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Content {
    /// Content of the page by that number.
    Page,
    /// Content of a form with elements of its own, by its id (see [`IN_FORM`]).
    Form(u32),
    /// No content that the tags name.
    Unnamed,
}

/// The glyph tables of embedded font programs, shared by every font dictionary that uses a
/// program, and charged to the copy budget.
#[derive(Default)]
struct Programs {
    /// Font dictionary to the program in use, `None` for a stand-in.
    of_font: HashMap<u128, Option<ObjectIdentifier>>,
    tables: HashMap<ObjectIdentifier, Rc<GlyphNames>>,
    collections: HashMap<Vec<u8>, Option<Rc<CMap>>>,
    /// The copy budget ran out; no more tables are read.
    spent: bool,
}

/// Reads pages one after the other, sharing hayro's caches and what is known of the fonts.
struct PageReader<'p, 'a> {
    origin: Origin<'p>,
    caps: Caps,
    stop: &'p dyn Fn() -> bool,
    settings: InterpreterSettings,
    cache: InterpreterCache<'a>,
    /// Font program bytes the cache holds; past the work bound it starts again empty.
    cache_bytes: u64,
    known: Known,
    programs: Programs,
    /// Raster image objects by their identity, computed once (see [`picture_id`]).
    pictures: Pictures,
    /// The device's glyph and text buffers, reused from page to page.
    glyph_buf: Vec<Gl>,
    text_buf: String,
    /// Bytes the kept pages may still take.
    kept_left: u64,
    /// Why the later pages are not read, once the kept pages took all they may.
    kept_spent: Option<String>,
    /// What quoting the text under annotations may still visit.
    quoting: Quoting,
}

impl<'p, 'a> PageReader<'p, 'a> {
    fn new(
        origin: Origin<'p>,
        caps: Caps,
        stop: &'p dyn Fn() -> bool,
        off: HashSet<ObjectIdentifier>,
    ) -> Self {
        PageReader {
            origin,
            caps,
            stop,
            settings: InterpreterSettings {
                // Annotation appearances are not page text: form values and notes come from
                // the object layer.
                render_annotations: false,
                ..InterpreterSettings::default()
            },
            cache: InterpreterCache::new(),
            cache_bytes: 0,
            known: Known {
                off,
                ..Known::default()
            },
            programs: Programs::default(),
            pictures: Pictures::default(),
            glyph_buf: Vec::new(),
            text_buf: String::new(),
            kept_left: caps.max_kept,
            kept_spent: None,
            quoting: Quoting::new(caps.max_items),
        }
    }

    fn page(
        &mut self,
        n: u32,
        page: &Page<'a>,
        links: &[Link],
        marked: &[(usize, &[[f32; 8]])],
        (widgets, shown): (&[[f32; 4]], &[PageWidget]),
    ) -> Read {
        let fail = |why: String, kind: Fail| Read::Failed(Failure { page: n, why, kind });
        if let Some(why) = &self.kept_spent {
            return fail(why.clone(), Fail::Limit);
        }
        if let Origin::Fallback(raw) = self.origin
            && let Some(why) = raw.unsafe_page(page)
        {
            return fail(why, Fail::Damaged);
        }
        let max_bytes = (self.caps.max_items as u64).saturating_mul(BYTES_PER_UNIT);
        let streams = content_streams(page.raw());
        let size: u64 = streams.iter().map(|s| stream_size(self.origin, s)).sum();
        if size > max_bytes {
            return fail(
                format!(
                    "its content unpacks to {size} bytes, more than the {max_bytes} bytes one \
                     page may take"
                ),
                Fail::Limit,
            );
        }
        let mut notes = Vec::new();
        let mut data: Vec<u8> = Vec::new();
        for s in &streams {
            match s.decoded() {
                Ok(d) => {
                    if streams.len() == 1 {
                        data = d.into_owned();
                    } else {
                        data.extend_from_slice(&d);
                    }
                    // The streams of a page are one stream cut in pieces.
                    data.push(b' ');
                }
                Err(_) => notes.push(Note::Damaged(format!(
                    "a content stream of page {n} does not unpack; the text after it may \
                     be missing"
                ))),
            }
        }
        if self.cache_bytes > max_bytes {
            self.cache = InterpreterCache::new();
            self.cache_bytes = 0;
        }
        let (origin, caps) = (self.origin, self.caps);
        let known = &mut self.known;
        let walked = panic::catch_unwind(AssertUnwindSafe(|| {
            let mut walk = Walk::new(origin, caps, n, known);
            walk.charge(size / BYTES_PER_UNIT);
            let cut = walk.top(&data, page.resources());
            walk.finish(cut)
        }));
        let Ok(walked) = walked else {
            return fail("walking the content".into(), Fail::Internal);
        };
        let Walked {
            cut,
            marks,
            in_forms,
            rewrites,
            layers,
            notes: walk_notes,
            unread_hidden,
            clip_in_forms,
            font_bytes,
            stencils,
        } = walked;
        self.cache_bytes = self.cache_bytes.saturating_add(font_bytes);
        let (placed, failed) = edit(&mut data, cut.as_ref().map(|(at, _)| *at), &rewrites);
        let mut in_part = cut.is_some();
        if let Some((_, why)) = &cut {
            if placed {
                notes.push(Note::Limit(format!(
                    "text of page {n} read only in part: {why}; the rest of the page is not \
                     read"
                )));
            } else {
                data.clear();
                notes.push(Note::Limit(format!("text of page {n} not read: {why}")));
            }
        }
        for i in failed {
            match rewrites.get(&i) {
                Some(Rewrite::Layer(k)) => notes.push(Note::Unsupported(format!(
                    "text in hidden layer {} on page {n} not read: its marked content could \
                     not be opened",
                    layers[*k]
                ))),
                _ => notes.push(Note::Unsupported(format!(
                    "a render mode of page {n} could not be changed; text set to clip may be \
                     missing"
                ))),
            }
        }
        notes.extend(walk_notes);
        for (name, count) in unread_hidden {
            let s = if count == 1 { "" } else { "s" };
            notes.push(Note::Unsupported(format!(
                "{count} text operator{s} in hidden layer {name} on page {n} not read: the \
                 interpreter does not run them"
            )));
        }
        if clip_in_forms > 0 {
            let s = if clip_in_forms == 1 { "" } else { "s" };
            notes.push(Note::Unsupported(format!(
                "{clip_in_forms} text operator{s} in render mode 7 (clip only) inside forms on \
                 page {n} not read"
            )));
        }
        let use_marks = marks
            .iter()
            .any(|m| m.actual.is_some() || m.content != Content::Page)
            || !layers.is_empty();
        let crop = page.intersected_crop_box();
        let origin = Affine::translate((-crop.x0, -crop.y0));
        let bbox = kurbo::Rect::new(0.0, 0.0, crop.x1 - crop.x0, crop.y1 - crop.y0);
        let mut ctx = Context::new(
            origin,
            bbox,
            &self.cache,
            page.xref(),
            self.settings.clone(),
        );
        let mut dev = TextDevice {
            glyphs: std::mem::take(&mut self.glyph_buf),
            text: std::mem::take(&mut self.text_buf),
            actuals: Vec::new(),
            images: Vec::new(),
            images_code: Vec::new(),
            images_px: Vec::new(),
            images_id: Vec::new(),
            images_mcid: Vec::new(),
            cells: Vec::new(),
            cells_cut: false,
            cells_held: 0,
            drawn_marks: Vec::new(),
            drawn_marks_cut: false,
            drawn_marks_held: 0,
            shapes: Vec::new(),
            shapes_cut: false,
            drawings: Vec::new(),
            drawings_cut: false,
            fills: Vec::new(),
            shape_strokes: Vec::new(),
            strokes: Vec::new(),
            strokes_cut: false,
            tick_caps: HashMap::new(),
            stencils,
            pictures: &mut self.pictures,
            page: n,
            rules: Vec::new(),
            mark_rules: Vec::new(),
            rules_cut: false,
            open: Vec::new(),
            marks: if use_marks { &marks } else { &[] },
            next_mark: 0,
            out_of_step: 0,
            layers_out_of_step: 0,
            layer_tags: marks
                .iter()
                .filter(|m| m.layer.is_some())
                .map(|m| m.tag)
                .collect(),
            fonts: &self.known.fonts,
            origin: self.origin,
            programs: &mut self.programs,
            stand_ins: HashSet::new(),
            tables_cut: false,
            stop: self.stop,
            calls: 0,
            cap: self.caps.max_glyphs.max(1),
            last: None,
            last_from: 0,
            unmapped: 0,
            unmapped_visible: 0,
            mapped: 0,
            symbol: 0,
            bar_fonts: HashMap::new(),
            bar_outlines: HashMap::new(),
            bar_runs: Vec::new(),
            bar_glyphs: 0,
            bars: Vec::new(),
            bars_cut: false,
            bars_held: 0,
            outlines_held: 0,
            outlines_cut: false,
            bars_unread: Vec::new(),
            bar_texts: Vec::new(),
            clips: Vec::new(),
            tx: Vec::new(),
        };
        let run = panic::catch_unwind(AssertUnwindSafe(|| {
            interpret(TypedIter::new(&data), page.resources(), &mut ctx, &mut dev);
        }));
        drop(ctx);
        // The runs of bars that print codes leave the text.
        dev.take_bars();
        if let Err(payload) = run {
            // A page not kept gives back what its cells and marks hold of the object pool.
            let held = dev.cells_held + dev.drawn_marks_held + dev.bars_held + dev.outlines_held;
            match payload.downcast_ref::<Abort>() {
                Some(Abort::Stop) => {
                    self.origin.release_copy(held);
                    return Read::Stopped;
                }
                Some(Abort::Cap) => {
                    in_part = true;
                    notes.push(Note::Limit(format!(
                        "text of page {n} read only in part: it draws more than {} glyphs; the \
                         rest of the page is not read",
                        dev.cap
                    )))
                }
                None => {
                    // Whatever the interpreter cached may be half built.
                    self.cache = InterpreterCache::new();
                    self.cache_bytes = 0;
                    self.origin.release_copy(held);
                    return fail("interpreting the content".into(), Fail::Internal);
                }
            }
        }
        if !dev.stand_ins.is_empty() {
            let k = dev.stand_ins.len();
            let (s, them) = if k == 1 { ("", "its") } else { ("s", "their") };
            notes.push(Note::Damaged(format!(
                "{k} embedded font program{s} of page {n} could not be read; {them} glyphs \
                 without a ToUnicode mapping count as unmapped"
            )));
        }
        if dev.layers_out_of_step > 0 {
            let k = dev.layers_out_of_step;
            let (s, did, them) = if k == 1 {
                ("", "does", "its")
            } else {
                ("s", "do", "their")
            };
            notes.push(Note::Unsupported(format!(
                "{k} sequence{s} of hidden layers on page {n} {did} not match the content \
                 walk; {them} text may be in the body"
            )));
        }
        if dev.out_of_step > 0 {
            let k = dev.out_of_step;
            let (s, it) = if k == 1 {
                ("", "the sequence does")
            } else {
                ("s", "the sequences do")
            };
            notes.push(Note::Unsupported(format!(
                "the ActualText of {k} marked content sequence{s} on page {n} is not used: \
                 {it} not match the content walk"
            )));
        }
        if dev.tables_cut {
            notes.push(Note::Limit(format!(
                "glyph tables of embedded fonts on page {n} not read: they take more than the \
                 object limit allows; their glyphs count as unmapped"
            )));
        }
        // The values of form fields: the boxes flattened fields drew their values in, and the
        // values of the widgets the page content does not show, written at their boxes.
        let mut field_boxes = crate::values::flat_boxes(&dev.glyphs, &dev.tx);
        dev.tx = Vec::new();
        let widget_marks = crate::values::widget_values(
            crate::values::WidgetPage {
                n,
                origin: (crop.x0 as f32, crop.y0 as f32),
            },
            shown,
            &mut dev.glyphs,
            &mut dev.text,
            &dev.actuals,
            &mut field_boxes,
            &mut notes,
        );
        // Which boxes of a mark's shape are marks depends on the size of the text: a mark
        // that stands by no digit (a dash, the mark of an empty field) is measured by the page's
        // text, one between two digits by theirs.
        let kept_marks = dev.drawn_marks.len();
        let size = crate::marks::page_size(&dev.glyphs, &dev.text);
        let small = |m: &[f32; 4]| size.is_some_and(|s| crate::marks::is_mark(*m, s));
        let (mut marks, larger): (Vec<_>, Vec<_>) = dev.drawn_marks.drain(..).partition(small);
        // Dashed rules drawn as rows of marks are rules all the same, and their
        // marks are no separators.
        let dashed = crate::marks::dashed_rules(&mut marks);
        marks.extend(larger);
        // A separator drawn as a mark between two digits puts a placeholder between them, read
        // once the whole file is (`marks::resolve`). The quotes below are taken with it.
        let turn = page_turn(
            dev.glyphs
                .iter()
                .filter(|g| g.layer.is_none() && !g.invisible),
        );
        let mut used: Vec<[f32; 4]> = Vec::new();
        if !crate::marks::insert(&mut dev.glyphs, &mut dev.text, &mut marks, turn, &mut used) {
            notes.push(Note::Limit(format!(
                "separators drawn as marks on page {n} are looked for only in part: the page has \
                 too many marks near its digits"
            )));
        }
        // The boxes that are no marks are rules as drawn, in their place; the dashed rules
        // follow them.
        used.sort_by(|a, b| a[0].total_cmp(&b[0]));
        restore_mark_rules(&mut dev.rules, std::mem::take(&mut dev.mark_rules), |b| {
            small(b) || is_used(&used, b)
        });
        dev.rules.extend(dashed);
        if dev.rules.len() > dev.cap {
            dev.rules.truncate(dev.cap);
            dev.rules_cut = true;
        }
        dev.drawn_marks = marks;
        // A value that touches the next field's value, its separator drawn, is parted at the
        // field's divider when the digits before it read as a number.
        crate::marks::cut_at_dividers(&mut dev.glyphs, &mut dev.text, &dev.rules, turn);
        if dev.drawn_marks_cut {
            notes.push(Note::Limit(format!(
                "only the first {kept_marks} drawn marks on page {n} are looked at as separators: \
                 the page draws more than it may keep"
            )));
        }
        let texts = Texts {
            text: &dev.text,
            actuals: &dev.actuals,
        };
        // The quotes are taken from the glyphs while they are at hand; no glyph box is kept.
        let kept_before = self.kept_left;
        let quotes = if marked.is_empty() {
            Vec::new()
        } else {
            crate::quote::quote_page(
                n,
                &dev.glyphs,
                &texts,
                marked,
                (crop.x0 as f32, crop.y0 as f32),
                &mut self.quoting,
                &mut self.kept_left,
                self.stop,
            )
        };
        // Drawn boxes are reading regions for the text; a box that holds a form field is part
        // of the form. Both are moved into the visible page box.
        let (ox, oy) = (crop.x0 as f32, crop.y0 as f32);
        let fields: Vec<[f32; 4]> = widgets
            .iter()
            .map(|b| [b[0] - ox, b[1] - oy, b[2] - ox, b[3] - oy])
            .collect();
        let width = (crop.x1 - crop.x0) as f32;
        let height = (crop.y1 - crop.y0) as f32;
        // The grids and boxes of the page are found once here: the grid search decides for
        // the page whether the ruled tables and the boxes are looked for (when it gives up,
        // one loss says so for both). The grids are not kept until the page is laid out, as
        // the pages of a file wait for it together within one bound of memory: the layout
        // finds them once more, in the frame of the runs, for all its passes (titles, rows of
        // boxes, ruled tables).
        let inked = regions::Inked::new(
            width,
            height,
            dev.glyphs.iter().filter(|g| !g.invisible).map(|g| {
                let size = g.size.max(0.1);
                (
                    g.x + g.dx * 0.25 * size,
                    g.y + g.dy * 0.25 * size + 0.25 * size,
                )
            }),
        );
        // The backgrounds of code in lines of text are no boxes or rules of the page: they
        // part no text and make no cell.
        let (backgrounds, short) = code_backgrounds(&dev.glyphs, &texts, &dev.rules, self.stop);
        if short {
            notes.push(Note::Limit(format!(
                "the drawn backgrounds of code on page {n} are looked for only in part: the page \
                 draws too many boxes for its text; the boxes past that are read as boxes of the \
                 page"
            )));
        }
        if backgrounds.iter().any(|b| *b) {
            let mut k = 0;
            dev.rules.retain(|_| {
                k += 1;
                !backgrounds[k - 1]
            });
        }
        // A box for one mark (a check box) is a shape beside the text: it parts no cell of a
        // ruled table (see `RuleKind::MarkSide`). A cross or a check mark that stands alone is
        // no text in a box: it may tick it.
        let tick_glyphs = crate::ticks::tick_glyphs(&dev.glyphs, &texts);
        let ink_of = |hide: bool| -> (Vec<(f32, f32)>, Vec<f32>) {
            dev.glyphs
                .iter()
                .enumerate()
                .filter(|(_, g)| !g.invisible)
                .map(|(k, g)| {
                    if hide && tick_glyphs.binary_search(&k).is_ok() {
                        // Out of every box: a size below the page.
                        return ((g.x, -1.0e6), g.size);
                    }
                    let size = g.size.max(0.1);
                    (
                        (
                            g.x + g.dx * 0.25 * size,
                            g.y + g.dy * 0.25 * size + 0.25 * size,
                        ),
                        g.size,
                    )
                })
                .unzip()
        };
        let rules: Vec<layoutregions::RuleIn> =
            dev.rules.iter().map(crate::engine::rule_in).collect();
        // The rules of boxes for one mark are found with every glyph as text: a ruled cell
        // that holds an `x` stays a cell of its table. The check boxes are found with the
        // glyphs that may tick a box taken out, so a box holding one is found as a box.
        let (ink, sizes) = ink_of(false);
        let mut glyph_boxes =
            layoutregions::segment::drawn::glyph_boxes_found(&rules, &ink, &sizes, self.stop);
        if !tick_glyphs.is_empty() {
            let (ink, sizes) = ink_of(true);
            glyph_boxes.boxes =
                layoutregions::segment::drawn::glyph_boxes_found(&rules, &ink, &sizes, self.stop)
                    .boxes;
        }
        drop((ink, sizes, rules));
        let (mark, short) = (glyph_boxes.rules, glyph_boxes.short);
        if short {
            notes.push(Note::Limit(format!(
                "the check boxes drawn as lines on page {n} are not looked for: the page draws \
                 too many short lines for its text; all its lines are read as lines of the page"
            )));
        }
        for (r, mark) in dev.rules.iter_mut().zip(mark) {
            use crate::tables::RuleKind;
            r.kind = match r.kind {
                RuleKind::Line if mark => RuleKind::MarkSide,
                RuleKind::Rect if mark => RuleKind::MarkBox,
                kind => kind,
            };
        }
        // The check boxes: each gets a placeholder glyph with its state at its place.
        let upright = page_turn(dev.glyphs.iter().filter(|g| !g.invisible)) == Turn::None;
        let box_labels = crate::ticks::read_page(
            &crate::ticks::TickInput {
                n,
                boxes: &glyph_boxes.boxes,
                body: glyph_boxes.body,
                shapes: &dev.shapes,
                shape_strokes: &dev.shape_strokes,
                strokes: &dev.strokes,
                strokes_cut: dev.strokes_cut,
                tick_caps: &dev.tick_caps,
                fills: &dev.fills,
                tick_glyphs: &tick_glyphs,
                upright,
                widgets: &fields,
                known: &widget_marks,
                fields: &field_boxes,
                rules: &dev.rules,
            },
            &mut dev.glyphs,
            &mut dev.text,
            &dev.actuals,
            &mut notes,
        );
        dev.fills = Vec::new();
        dev.shape_strokes = Vec::new();
        dev.strokes = Vec::new();
        dev.tick_caps = HashMap::new();
        let texts = Texts {
            text: &dev.text,
            actuals: &dev.actuals,
        };
        let found = regions::structure(n, &dev.rules, (width, height), &fields, &inked);
        drop(inked);
        drop(fields);
        let boxes: Vec<[f32; 4]> = found
            .boxes
            .iter()
            .map(|b| [b.x0, b.y0, b.x1, b.y1])
            .collect();
        let unsearched = found.grids.as_ref().err().map(|e| e.why());
        let unused = found.boxes_note;
        drop(found.grids);
        drop(found.boxes);
        let listed = RefCell::new(&mut self.known.listed);
        let mut items = lay_out(
            n,
            &dev.glyphs,
            &texts,
            links,
            (crop.x0, crop.y0, width, height),
            &layers,
            &boxes,
            &dev.rules,
            &|| {
                let ids = dev.glyphs.iter().filter_map(|g| g.mcid).collect();
                told_order(self.origin, n, &in_forms, ids, &mut listed.borrow_mut())
            },
        );
        drop(boxes);
        if let Some(why) = &unsearched {
            notes.push(Note::Limit(format!(
                "ruled tables on page {n} are not looked for and its drawn boxes are not used \
                 as reading regions: {why}; the text there is read in the page's order"
            )));
            items.lines_unsearched = true;
        } else if let Some(why) = unused.or(items.boxes_unused.take()) {
            notes.push(Note::Limit(format!(
                "drawn boxes on page {n} are not used as reading regions: {why}; the text there \
                 is read in the page's order"
            )));
        }
        items.quotes = quotes;
        items.images = std::mem::take(&mut dev.images);
        items.images_code = std::mem::take(&mut dev.images_code);
        items.images_px = std::mem::take(&mut dev.images_px);
        // The search holds its grid in the object pool while it runs.
        let search = crate::codes::search_bytes(&dev.cells);
        let found = if self.origin.reserve_copy(search) {
            let found = crate::codes::vector_search(&dev.cells);
            self.origin.release_copy(search);
            found
        } else {
            Err(format!(
                "the search would take about {search} bytes, more than the object limit leaves"
            ))
        };
        match found {
            Ok(searched) => {
                items.codes = searched.codes;
                if let Some(why) = searched.partly {
                    notes.push(Note::Unsupported(format!(
                        "codes drawn as paths on page {n} are looked for only in part: {why}"
                    )));
                }
            }
            Err(why) => notes.push(Note::Unsupported(format!(
                "codes drawn as paths on page {n} are not looked for: {why}"
            ))),
        }
        // Codes printed with a barcode font are read like codes drawn as paths.
        items
            .codes
            .extend(crate::barfont::codes(&dev.bars, &dev.bar_texts));
        dev.bar_texts = Vec::new();
        if dev.bars_cut {
            notes.push(Note::Unsupported(format!(
                "codes printed in a barcode font on page {n} are looked for only among the \
                 first {} glyphs drawn as bars: there are more, or the object limit holds \
                 no more; the glyphs past them stay text",
                dev.bar_glyphs
            )));
        }
        dev.bars = Vec::new();
        self.origin.release_copy(dev.bars_held + dev.outlines_held);
        if dev.outlines_cut {
            notes.push(Note::Unsupported(format!(
                "runs of bars on page {n} are read for codes only while the page draws at most \
                 {MAX_OUTLINES} different glyphs drawn as bars and the object limit holds \
                 them: the runs past that are not read as codes and are left out of the text"
            )));
        }
        if dev.cells_cut {
            notes.push(Note::Unsupported(format!(
                "codes drawn as paths on page {n} are looked for only among the first {} small \
                 filled rectangles: there are more, or the object limit holds no more",
                dev.cells.len()
            )));
        }
        dev.cells = Vec::new();
        self.origin.release_copy(dev.cells_held);
        items.images_id = std::mem::take(&mut dev.images_id);
        items.images_mcid = std::mem::take(&mut dev.images_mcid);
        items.in_forms = in_forms;
        items.rules = std::mem::take(&mut dev.rules);
        items.marks = std::mem::take(&mut dev.drawn_marks);
        items.shapes = std::mem::take(&mut dev.shapes);
        items.shapes_cut = dev.shapes_cut;
        items.drawings = std::mem::take(&mut dev.drawings);
        items.drawings_cut = dev.drawings_cut;
        // What the page keeps of the marks counts against the kept bytes from here on.
        self.origin.release_copy(dev.drawn_marks_held);
        if items.turned {
            // The rules and marks go into the frame of the runs, in place.
            for r in &mut items.rules {
                let b = items
                    .turn
                    .place_box([r.x0, r.y0, r.x1, r.y1], width, height);
                (r.x0, r.y0, r.x1, r.y1) = (b[0], b[1], b[2], b[3]);
            }
            for m in items
                .marks
                .iter_mut()
                .chain(&mut items.shapes)
                .chain(&mut items.drawings)
            {
                *m = items.turn.place_box(*m, width, height);
            }
            for f in &mut field_boxes {
                f.b = items.turn.place_box(f.b, width, height);
            }
        }
        items.fields = field_boxes;
        items.field_labels = box_labels;
        items.origin = (crop.x0 as f32, crop.y0 as f32);
        items.rules_cut = dev.rules_cut;
        if dev.rules_cut {
            notes.push(Note::Limit(format!(
                "drawn lines of page {n} past the first {} are not used to find tables: the \
                 page draws more lines than it may keep",
                dev.cap
            )));
        }
        items.mapped = dev.mapped;
        items.unmapped = dev.unmapped;
        items.unmapped_visible = dev.unmapped_visible;
        items.symbol = dev.symbol;
        // The glyph buffers are kept for the next page: built again for each page, their
        // memory would not be used again.
        let (mut glyphs, mut text) = (
            std::mem::take(&mut dev.glyphs),
            std::mem::take(&mut dev.text),
        );
        drop(dev);
        glyphs.clear();
        text.clear();
        self.glyph_buf = glyphs;
        self.text_buf = text;
        items.in_part = in_part;
        notes.append(&mut items.notes);
        items.notes = notes;
        // What every page keeps until layout counts against one bound for the file. It is
        // measured before anything is copied.
        let cost = items.kept_bytes();
        if cost > self.kept_left {
            // The page is not kept, so neither are its quotes.
            self.kept_left = kept_before;
            let why = format!(
                "the text of the file takes more than the {} bytes it may keep until it is laid \
                 out",
                self.caps.max_kept
            );
            self.kept_spent = Some(why.clone());
            return fail(why, Fail::Limit);
        }
        self.kept_left -= cost;
        items.kept = cost;
        // The page's runs were built among many short-lived allocations; copied now (within
        // the bound just charged), the kept text sits together and the memory of the build
        // can be used again.
        items.compact();
        Read::Page(Box::new(items))
    }
}

/// The content streams of a page, in order.
fn content_streams<'a>(page: &Dict<'a>) -> Vec<Stream<'a>> {
    if let Some(s) = page.get::<Stream<'a>>(b"Contents") {
        return vec![s];
    }
    page.get::<Array<'a>>(b"Contents")
        .map(|a| a.iter::<Stream<'a>>().collect())
        .unwrap_or_default()
}

/// A change [`edit`] makes to one page-level operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rewrite {
    /// The operand of a `Tr` becomes this render mode: the clipping modes 4 to 7 are read as
    /// 0 to 3, so the interpreter builds no glyph outlines for a clip and draws mode 7 text.
    Mode(u8),
    /// A `BDC` that switches optional content off becomes `/Rz<k> BMC`: the interpreter draws
    /// the text in it, and the device knows it belongs to hidden layer `k`.
    Layer(usize),
}

/// The tag a switched-off `BDC` of the page gets.
fn layer_tag(k: usize) -> String {
    format!("Rz{k}")
}

/// Edits the page content in place: cuts it before operator `cut` and applies `rewrites`
/// (keyed by operator index). Returns whether the cut could be placed, and the rewrites that
/// did not fit.
fn edit(
    data: &mut Vec<u8>,
    cut: Option<usize>,
    rewrites: &HashMap<usize, Rewrite>,
) -> (bool, Vec<usize>) {
    let base = data.as_ptr() as usize;
    let len = data.len();
    let mut cut_at = None;
    let mut fixes: Vec<(usize, Vec<u8>)> = Vec::new();
    let mut failed = Vec::new();
    {
        let mut ops = UntypedIter::new(data);
        let mut prev_end = 0usize;
        let mut i = 0usize;
        while let Some(op) = ops.next() {
            if cut == Some(i) {
                cut_at = Some(prev_end);
                break;
            }
            let start = (op.operator.as_ptr() as usize).wrapping_sub(base);
            if start > len {
                // The operator was copied out of the data; no offset for it.
                if rewrites.contains_key(&i) {
                    failed.push(i);
                }
                i += 1;
                continue;
            }
            let end = start + op.operator.len();
            match rewrites.get(&i) {
                Some(Rewrite::Mode(m)) => {
                    let region = &data[prev_end..start];
                    match region.iter().position(|b| b.is_ascii_digit() || *b == b'+') {
                        Some(at) => {
                            let mut new = vec![b' '; region.len()];
                            new[at] = b'0' + m;
                            fixes.push((prev_end, new));
                        }
                        None => failed.push(i),
                    }
                }
                Some(Rewrite::Layer(k)) => {
                    let new = format!("/{} BMC", layer_tag(*k));
                    if new.len() < end - prev_end {
                        let mut bytes = vec![b' '; end - prev_end];
                        bytes[1..=new.len()].copy_from_slice(new.as_bytes());
                        fixes.push((prev_end, bytes));
                    } else {
                        failed.push(i);
                    }
                }
                None => {}
            }
            prev_end = end;
            i += 1;
        }
    }
    for (at, bytes) in fixes {
        data[at..at + bytes.len()].copy_from_slice(&bytes);
    }
    let placed = match (cut, cut_at) {
        (Some(_), Some(at)) => {
            data.truncate(at);
            true
        }
        (Some(_), None) => false,
        _ => true,
    };
    (placed, failed)
}

/// What the walk of a page gives.
struct Walked {
    cut: Option<(usize, String)>,
    marks: Vec<Mark>,
    in_forms: Vec<InForm>,
    rewrites: HashMap<usize, Rewrite>,
    layers: Vec<String>,
    notes: Vec<Note>,
    unread_hidden: Vec<(String, u64)>,
    clip_in_forms: u64,
    font_bytes: u64,
    stencils: HashMap<u128, Option<ObjectIdentifier>>,
}

/// What the walk keeps for the whole file: fonts, the ActualText of named properties and
/// the optional content groups that are off.
#[derive(Default)]
struct Known {
    fonts: HashMap<u128, FontInfo>,
    properties: HashMap<ObjectIdentifier, Option<Rc<str>>>,
    off: HashSet<ObjectIdentifier>,
    /// What the elements of the tag tree list, for the content of forms.
    listed: Listed,
}

/// The parts of the graphics state the walk follows.
#[derive(Debug, Clone, Copy, Default)]
struct Gs {
    mode: i64,
    type3: bool,
}

/// Glyphs of Type3 fonts and glyphs in a clipping render mode inside forms cost the
/// interpreter about this many plain glyphs each.
const HEAVY_GLYPH: u64 = 8;

/// The walk of a page's content operators. It follows forms the way the interpreter runs
/// them, with the same optional content visibility, and stops once the page's work or glyphs
/// pass their bounds.
struct Walk<'w> {
    origin: Origin<'w>,
    caps: Caps,
    page: u32,
    known: &'w mut Known,
    work: usize,
    glyphs: u64,
    /// Marked content sequences in the order the interpreter meets them.
    marks: Vec<Mark>,
    /// The open sequences and forms, a sequence by its place in `marks`.
    open: Vec<Option<usize>>,
    rewrites: HashMap<usize, Rewrite>,
    /// Names of the switched-off layers met, by index.
    layers: Vec<String>,
    notes: Vec<Note>,
    /// Text operators the interpreter does not draw because their layer is off, by layer.
    unread_hidden: Vec<(String, u64)>,
    /// Text operators in render mode 7 inside forms, which the interpreter does not draw.
    clip_in_forms: u64,
    /// Fonts already charged on this page.
    charged: HashSet<u128>,
    font_bytes: u64,
    /// Forms being walked: the unpacked bytes they hold.
    held: u64,
    depth: usize,
    /// The forms being walked, each with its `/StructParents` key.
    forms: Vec<(ObjectIdentifier, Option<i64>)>,
    gs: Vec<Gs>,
    /// Whether the interpreter draws what is shown here.
    visible: Vec<bool>,
    /// The switched-off layer the content stands in.
    layer: Vec<Option<usize>>,
    /// Forms the interpreter does not run are walked to count their text only; their marked
    /// content is not met.
    skipping: usize,
    /// Why the walk stopped.
    over: Option<String>,
    /// Stencil mask objects by their dictionary's key (see [`picture_id`]).
    stencils: HashMap<u128, Option<ObjectIdentifier>>,
}

impl<'w> Walk<'w> {
    fn new(origin: Origin<'w>, caps: Caps, page: u32, known: &'w mut Known) -> Self {
        Walk {
            origin,
            caps,
            page,
            known,
            work: 0,
            glyphs: 0,
            marks: Vec::new(),
            open: Vec::new(),
            rewrites: HashMap::new(),
            layers: Vec::new(),
            notes: Vec::new(),
            unread_hidden: Vec::new(),
            clip_in_forms: 0,
            charged: HashSet::new(),
            font_bytes: 0,
            held: 0,
            depth: 0,
            forms: Vec::new(),
            gs: vec![Gs::default()],
            visible: Vec::new(),
            layer: Vec::new(),
            skipping: 0,
            over: None,
            stencils: HashMap::new(),
        }
    }

    fn finish(mut self, cut: Option<(usize, String)>) -> Walked {
        let listed = &mut self.known.listed;
        let in_forms = name_content(self.origin, self.page, &mut self.marks, listed);
        Walked {
            cut,
            marks: self.marks,
            in_forms,
            rewrites: self.rewrites,
            layers: self.layers,
            notes: self.notes,
            unread_hidden: self.unread_hidden,
            clip_in_forms: self.clip_in_forms,
            font_bytes: self.font_bytes,
            stencils: self.stencils,
        }
    }

    /// Adds work; false once the page is over its bound.
    fn charge(&mut self, units: u64) -> bool {
        self.work = self
            .work
            .saturating_add(usize::try_from(units).unwrap_or(usize::MAX));
        if self.work > self.caps.max_items && self.over.is_none() {
            self.over = Some(format!(
                "it takes more than {} units of work (content operators, shown text and \
                 unpacked bytes)",
                self.caps.max_items
            ));
        }
        self.over.is_none()
    }

    /// Text or a picture is shown: the open sequences hold it.
    fn shown(&mut self) {
        for at in self.open.iter().rev().flatten() {
            match self.marks.get_mut(*at) {
                // What is open around it was told then.
                Some(m) if m.shows => break,
                Some(m) => m.shows = true,
                None => {}
            }
        }
    }

    /// Charges a text show of `bytes` bytes: its glyphs when the interpreter draws them, a
    /// count of unread text when its layer is off.
    fn show(&mut self, bytes: usize, top: bool) -> bool {
        let bytes = bytes as u64;
        if !self.charge(bytes) {
            return false;
        }
        if !self.is_visible() {
            let name = self
                .layer
                .iter()
                .rev()
                .find_map(|l| *l)
                .and_then(|k| self.layers.get(k).cloned())
                .unwrap_or_else(|| "without a name".to_string());
            match self.unread_hidden.iter_mut().find(|(n, _)| *n == name) {
                Some((_, count)) => *count += 1,
                None => self.unread_hidden.push((name, 1)),
            }
            return true;
        }
        if bytes > 0 {
            self.shown();
        }
        let gs = self.gs.last().copied().unwrap_or_default();
        if !top && gs.mode == 7 {
            self.clip_in_forms += 1;
        }
        let heavy = gs.type3 || (!top && (4..=7).contains(&gs.mode));
        let cost = if heavy { bytes * HEAVY_GLYPH } else { bytes };
        self.glyphs = self.glyphs.saturating_add(cost);
        if self.glyphs > self.caps.max_glyphs as u64 && self.over.is_none() {
            self.over = Some(format!(
                "it shows more than {} glyphs (glyphs of Type3 fonts and glyphs that clip \
                 count {HEAVY_GLYPH} times)",
                self.caps.max_glyphs
            ));
        }
        self.over.is_none()
    }

    fn note(&mut self, note: Note) {
        if !self.notes.contains(&note) {
            self.notes.push(note);
        }
    }

    fn size(&self, s: &Stream<'_>) -> u64 {
        stream_size(self.origin, s)
    }

    fn is_visible(&self) -> bool {
        self.visible.last().copied().unwrap_or(true)
    }

    /// Whether optional content `d` (a group, or a membership dictionary) is on, the way the
    /// interpreter decides it from the default configuration.
    fn oc_on(&self, d: &Dict<'_>, id: Option<ObjectIdentifier>) -> bool {
        if d.get::<Name<'_>>(b"Type").as_deref() != Some(b"OCMD") {
            return id.is_none_or(|id| !self.known.off.contains(&id));
        }
        let mut groups: Vec<ObjectIdentifier> = Vec::new();
        if let Some(a) = d.get::<Array<'_>>(b"OCGs") {
            groups.extend(
                a.raw_iter()
                    .filter_map(|i| i.as_obj_ref())
                    .map(ObjectIdentifier::from),
            );
        } else if let Some(r) = d.get_ref(b"OCGs") {
            groups.push(r.into());
        }
        if groups.is_empty() {
            return true;
        }
        let off = |g: &ObjectIdentifier| self.known.off.contains(g);
        match d.get::<Name<'_>>(b"P").as_deref() {
            Some(b"AllOn") => groups.iter().all(|g| !off(g)),
            Some(b"AnyOff") => groups.iter().any(off),
            Some(b"AllOff") => groups.iter().all(off),
            _ => groups.iter().any(|g| !off(g)),
        }
    }

    /// The name of a layer: the group's `/Name`, or the names of a membership dictionary's
    /// groups.
    fn oc_name(&self, d: &Dict<'_>) -> String {
        let name = |g: &Dict<'_>| {
            g.get::<hayro_syntax::object::String<'_>>(b"Name")
                .map(|s| pdfparts::objects::text_string(s.as_bytes()))
        };
        if d.get::<Name<'_>>(b"Type").as_deref() == Some(b"OCMD") {
            let names: Vec<String> = match d.get::<Array<'_>>(b"OCGs") {
                Some(a) => a.iter::<Dict<'_>>().filter_map(|g| name(&g)).collect(),
                None => d
                    .get::<Dict<'_>>(b"OCGs")
                    .and_then(|g| name(&g))
                    .into_iter()
                    .collect(),
            };
            if !names.is_empty() {
                return names.join(", ");
            }
        }
        name(d).unwrap_or_else(|| "without a name".to_string())
    }

    /// The layer index for a switched-off group.
    fn layer_index(&mut self, name: String) -> usize {
        match self.layers.iter().position(|n| *n == name) {
            Some(k) => k,
            None => {
                self.layers.push(name);
                self.layers.len() - 1
            }
        }
    }

    /// Walks the page's own content. Returns the index of the first operator that does not
    /// fit, with the reason.
    fn top(&mut self, data: &[u8], resources: &Resources<'_>) -> Option<(usize, String)> {
        let mut ops = TypedIter::new(data);
        let mut i = 0usize;
        while let Some(op) = ops.next() {
            let marks = self.marks.len();
            if !self.op(&op, resources, Some(i)) {
                // The operator that broke the bound is not run, and neither is what it marks.
                self.marks.truncate(marks);
                return Some((i, self.over.clone().unwrap_or_default()));
            }
            i += 1;
        }
        if stops_early(data, i) {
            let page = self.page;
            self.note(Note::Damaged(format!(
                "the content of page {page} stops at a broken operator; the rest of the page \
                 is not read"
            )));
        }
        None
    }

    /// Walks the content of a form.
    fn form(&mut self, data: &[u8], resources: &Resources<'_>) -> bool {
        let mut ops = TypedIter::new(data);
        let mut i = 0usize;
        while let Some(op) = ops.next() {
            if !self.op(&op, resources, None) {
                return false;
            }
            i += 1;
        }
        if self.skipping == 0 && stops_early(data, i) {
            let page = self.page;
            self.note(Note::Damaged(format!(
                "a form on page {page} stops at a broken operator; the rest of the form is \
                 not read"
            )));
        }
        true
    }

    /// One operator; `top` is its index on the page, `None` inside a form.
    fn op(
        &mut self,
        op: &TypedInstruction<'_, '_>,
        res: &Resources<'_>,
        top: Option<usize>,
    ) -> bool {
        if !self.charge(1) {
            return false;
        }
        let page_level = top.is_some();
        match op {
            TypedInstruction::ShowText(s) => self.show(s.0.as_bytes().len(), page_level),
            TypedInstruction::NextLineAndShowText(s) => self.show(s.0.as_bytes().len(), page_level),
            TypedInstruction::ShowTextWithParameters(s) => {
                self.show(s.2.as_bytes().len(), page_level)
            }
            TypedInstruction::ShowTexts(a) => {
                let bytes: usize =
                    a.0.iter::<Object<'_>>()
                        .map(|o| match o {
                            Object::String(s) => s.as_bytes().len(),
                            _ => 1,
                        })
                        .sum();
                self.show(bytes, page_level)
            }
            TypedInstruction::SaveState(_) => {
                let gs = self.gs.last().copied().unwrap_or_default();
                self.gs.push(gs);
                true
            }
            TypedInstruction::RestoreState(_) => {
                if self.gs.len() > 1 {
                    self.gs.pop();
                }
                true
            }
            TypedInstruction::TextRenderingMode(m) => {
                let mut mode = m.0.as_i64();
                if let (Some(i), 4..=7) = (top, mode) {
                    mode -= 4;
                    self.rewrites.insert(i, Rewrite::Mode(mode as u8));
                }
                if let Some(gs) = self.gs.last_mut() {
                    gs.mode = mode;
                }
                true
            }
            TypedInstruction::TextFont(f) => match res.get_font(f.0) {
                Some(font) => self.set_font(&font),
                None => true,
            },
            TypedInstruction::SetGraphicsState(g) => {
                // An ExtGState may set the font too: `/Font [font size]`.
                let font = res
                    .get_ext_g_state(g.0)
                    .and_then(|d| d.get::<Array<'_>>(b"Font"))
                    .and_then(|a| a.iter::<Dict<'_>>().next());
                match font {
                    Some(font) => self.set_font(&font),
                    None => true,
                }
            }
            TypedInstruction::BeginMarkedContentWithProperties(bdc) => {
                self.bdc(bdc.0, bdc.1, res, top)
            }
            TypedInstruction::BeginMarkedContent(bmc) => {
                let outer = self.is_visible();
                self.visible.push(outer);
                let layer = self.layer.last().copied().flatten();
                self.layer.push(layer);
                self.open
                    .push((self.skipping == 0).then_some(self.marks.len()));
                if self.skipping == 0 {
                    self.marks.push(Mark {
                        tag: tag_hash(bmc.0),
                        mcid: None,
                        own_mcid: None,
                        place: None,
                        key: None,
                        own_key: false,
                        shows: false,
                        content: Content::Page,
                        actual: None,
                        layer: None,
                    });
                }
                true
            }
            TypedInstruction::EndMarkedContent(_) => {
                self.visible.pop();
                self.layer.pop();
                self.open.pop();
                true
            }
            TypedInstruction::XObject(x) => {
                let Some(s) = res.get_x_object(x.0) else {
                    return true;
                };
                let dict = s.dict().clone();
                match dict.get::<Name<'_>>(b"Subtype").as_deref() {
                    Some(b"Form") => self.run_form(&s, &dict, res),
                    Some(b"Image") => {
                        if self.is_visible() {
                            self.shown();
                        }
                        let mask = dict
                            .get::<bool>(b"ImageMask")
                            .or_else(|| dict.get::<bool>(b"IM"))
                            .unwrap_or(false);
                        if mask {
                            let id = s.obj_id();
                            self.stencils
                                .entry(s.cache_key())
                                .and_modify(|known| {
                                    if *known != Some(id) {
                                        *known = None;
                                    }
                                })
                                .or_insert(Some(id));
                        }
                        let cs = dict.get::<Object<'_>>(b"ColorSpace");
                        let bytes = cs.map_or(0, |o| self.streams_under(&o, 3));
                        self.charge(bytes / BYTES_PER_UNIT)
                    }
                    _ => true,
                }
            }
            TypedInstruction::InlineImage(i) => {
                if self.is_visible() {
                    self.shown();
                }
                self.charge(i.0.raw_data().len() as u64 / BYTES_PER_UNIT)
            }
            TypedInstruction::Shading(s) => {
                let bytes = res
                    .get_shading(s.0)
                    .map_or(0, |o| self.streams_under(&o, 3));
                self.charge(bytes / BYTES_PER_UNIT)
            }
            TypedInstruction::NonStrokeColorNamed(c) => {
                let bytes =
                    c.1.and_then(|n| res.get_pattern(n))
                        .map_or(0, |o| self.streams_under(&o, 3));
                self.charge(bytes / BYTES_PER_UNIT)
            }
            TypedInstruction::StrokeColorNamed(c) => {
                let bytes =
                    c.1.and_then(|n| res.get_pattern(n))
                        .map_or(0, |o| self.streams_under(&o, 3));
                self.charge(bytes / BYTES_PER_UNIT)
            }
            TypedInstruction::ColorSpaceStroke(c) => self.charge_color_space(c.0, res),
            TypedInstruction::ColorSpaceNonStroke(c) => self.charge_color_space(c.0, res),
            _ => true,
        }
    }

    /// A marked content sequence with properties: its optional content as the interpreter
    /// reads it, its MCID and its ActualText.
    fn bdc(
        &mut self,
        tag: &Name<'_>,
        props: &Object<'_>,
        res: &Resources<'_>,
        top: Option<usize>,
    ) -> bool {
        let outer = self.is_visible();
        let oc = props
            .clone()
            .into_name()
            .and_then(|n| {
                let r = res.properties.get_ref(n.as_ref())?;
                let d = res.properties.get::<Dict<'_>>(n).unwrap_or_default();
                Some((d, ObjectIdentifier::from(r)))
            })
            .or_else(|| {
                let (d, _) = dict_or_stream(props)?;
                let r = d.get_ref(b"OC")?;
                let oc = d.get::<Dict<'_>>(b"OC").unwrap_or_default();
                Some((oc, ObjectIdentifier::from(r)))
            });
        let mut layer = self.layer.last().copied().flatten();
        let mut visible = outer;
        let mut tag_bytes: Vec<u8> = tag.as_ref().to_vec();
        if let Some((d, id)) = oc
            && !self.oc_on(&d, Some(id))
        {
            let k = self.layer_index(self.oc_name(&d));
            layer = Some(k);
            match top {
                // The page's own content is changed so the text is drawn and read as hidden.
                Some(i) if outer && self.skipping == 0 => {
                    self.rewrites.insert(i, Rewrite::Layer(k));
                    tag_bytes = layer_tag(k).into_bytes();
                }
                _ => visible = false,
            }
        }
        self.visible.push(visible);
        self.layer.push(layer);
        self.open
            .push((self.skipping == 0).then_some(self.marks.len()));
        if self.skipping > 0 {
            return true;
        }
        let rewritten = top.is_some_and(|i| self.rewrites.contains_key(&i));
        // A rewritten sequence reaches the interpreter as `BMC`, without its MCID; the walk
        // keeps the MCID and the ActualText for it.
        let own_mcid = dict_or_stream(props).and_then(|(d, _)| d.get::<i32>(b"MCID"));
        let actual = self.actual_text(props, res);
        if let Some(a) = &actual {
            // The device copies the text once for the sequence.
            if !self.charge(a.len() as u64) {
                return false;
            }
            if !self.origin.charge_copy(a.len() as u64) {
                self.over = Some(
                    "its ActualText copies take more than the object limit allows".to_string(),
                );
                return false;
            }
        }
        let Some((key, own_key)) = self.naming_key(own_mcid) else {
            return false;
        };
        self.marks.push(Mark {
            tag: tag_hash(&tag_bytes),
            mcid: if rewritten { None } else { own_mcid },
            own_mcid,
            place: self.forms.last().map(|f| f.0),
            key,
            own_key,
            shows: false,
            content: Content::Page,
            actual,
            layer: if rewritten { layer } else { None },
        });
        true
    }

    /// The `/StructParents` key that names the element of marked content `number` drawn here
    /// (`None` for the page's), and whether it is the key of the content stream itself. The
    /// innermost open form whose key names an element of this page for the number counts, else
    /// the page. A key without one is stale (a form copied from another page or file, or drawn
    /// again on a later page), and so is one whose element does not say its page. The page is
    /// the one of the content: an element can begin on an earlier page. `None` when the page
    /// is over its bound.
    fn naming_key(&mut self, number: Option<i32>) -> Option<(Option<i64>, bool)> {
        let Some(own) = self.forms.last() else {
            return Some((None, true));
        };
        let number = number.and_then(|m| u32::try_from(m).ok());
        let (Origin::Canonical(pdf), Some(number)) = (self.origin, number) else {
            return Some((None, false));
        };
        let of_page = pdf.struct_parents(self.page);
        if own.1.is_some() && own.1 == of_page {
            return Some((None, true));
        }
        let mut looked = 0;
        let mut found = None;
        for (k, form) in self.forms.iter().rev().enumerate() {
            let Some(key) = form.1 else { continue };
            if Some(key) == of_page {
                break;
            }
            looked += 1;
            let here = |e: usize| {
                let listed = &mut self.known.listed;
                Some(listed.on_page(pdf.struct_tree()?, e, number, self.page))
            };
            if pdf.role_at(key, number).and_then(here) == Some(true) {
                found = Some((key, k == 0));
                break;
            }
        }
        crate::work::add(looked);
        self.charge(looked)
            .then(|| found.map_or((None, false), |(key, own)| (Some(key), own)))
    }

    /// The ActualText of a sequence's properties: inline, or a named entry of `/Properties`,
    /// read once for the file.
    fn actual_text(&mut self, props: &Object<'_>, res: &Resources<'_>) -> Option<Rc<str>> {
        // Rezzer's placeholders are dropped from the file's text (see `TextDevice::push_glyph`).
        let read = |d: &Dict<'_>| {
            d.get::<hayro_syntax::object::String<'_>>(b"ActualText")
                .map(|s| {
                    let mut text = pdfparts::objects::text_string(s.as_bytes());
                    text.retain(|c| !crate::marks::is_placeholder(c));
                    Rc::from(text)
                })
        };
        if let Some((d, _)) = dict_or_stream(props) {
            return read(d);
        }
        let name = props.clone().into_name()?;
        let id: ObjectIdentifier = res.properties.get_ref(name.as_ref())?.into();
        if let Some(found) = self.known.properties.get(&id) {
            return found.clone();
        }
        let found = res.properties.get::<Dict<'_>>(name).and_then(|d| read(&d));
        self.known.properties.insert(id, found.clone());
        found
    }

    /// A font becomes current (through `Tf` or an ExtGState): its kind decides what its
    /// glyphs cost, and its streams are charged once per page.
    fn set_font(&mut self, font: &Dict<'_>) -> bool {
        let key = font.cache_key();
        if !self.known.fonts.contains_key(&key) {
            let mut info = font_info(font);
            info.program = font_program(font).map(|s| (s.obj_id(), self.size(&s)));
            self.known.fonts.insert(key, info);
        }
        let type3 = font.get::<Name<'_>>(b"Subtype").as_deref() == Some(b"Type3");
        if let Some(gs) = self.gs.last_mut() {
            gs.type3 = type3;
        }
        if self.charged.insert(key) {
            let bytes = self.font_streams(font);
            self.font_bytes = self.font_bytes.saturating_add(bytes);
            return self.charge(bytes / BYTES_PER_UNIT);
        }
        true
    }

    /// A color space the interpreter builds may unpack an ICC profile or a lookup table.
    fn charge_color_space(&mut self, name: &Name<'_>, res: &Resources<'_>) -> bool {
        let bytes = res
            .get_color_space(name)
            .map_or(0, |o| self.streams_under(&o, 3));
        self.charge(bytes / BYTES_PER_UNIT)
    }

    /// Walks a form the way the interpreter runs it: its own resources, else the caller's,
    /// and not at all when its optional content is off, its bounding box is missing or it is
    /// nested too deep. Each of these is said.
    fn run_form(&mut self, s: &Stream<'_>, dict: &Dict<'_>, res: &Resources<'_>) -> bool {
        let page = self.page;
        if self.skipping == 0 && dict.get::<[f32; 4]>(b"BBox").is_none() {
            self.note(Note::Damaged(format!(
                "a form on page {page} has no bounding box and is not drawn; its text is not \
                 read"
            )));
            return true;
        }
        if self.depth >= FORM_DEPTH {
            if self.skipping == 0 {
                self.note(Note::Limit(format!(
                    "forms nested deeper than {FORM_DEPTH} on page {page} are not drawn; \
                     their text is not read"
                )));
            }
            return true;
        }
        let size = self.size(s);
        if !self.charge(size / BYTES_PER_UNIT) {
            return false;
        }
        let max_bytes = (self.caps.max_items as u64).saturating_mul(BYTES_PER_UNIT);
        if self.held.saturating_add(size) > max_bytes {
            self.over = Some(format!(
                "its nested forms hold more than {max_bytes} unpacked bytes at once"
            ));
            return false;
        }
        let Ok(data) = s.decoded() else {
            if self.skipping == 0 {
                self.note(Note::Damaged(format!(
                    "a form on page {page} does not unpack and is not drawn; its text is not \
                     read"
                )));
            }
            return true;
        };
        // The interpreter does not run a form in hidden content or with its own optional
        // content off; it is walked only to count the text in it.
        let mut hidden = !self.is_visible();
        let mut layer = self.layer.last().copied().flatten();
        if let Some(oc) = dict.get::<Dict<'_>>(b"OC") {
            let id = dict.get_ref(b"OC").map(ObjectIdentifier::from);
            let on = match id {
                Some(id) => self.oc_on(&oc, Some(id)),
                None => self.oc_on(&oc, None),
            };
            if !on {
                hidden = true;
                layer = Some(self.layer_index(self.oc_name(&oc)));
            }
        }
        let own = dict.get::<Dict<'_>>(b"Resources").map(Resources::new);
        self.held += size;
        self.depth += 1;
        let gs = self.gs.last().copied().unwrap_or_default();
        self.gs.push(gs);
        self.visible.push(!hidden);
        self.layer.push(layer);
        self.open.push(None);
        if hidden {
            self.skipping += 1;
        }
        let (visible_depth, layer_depth) = (self.visible.len(), self.layer.len());
        self.forms
            .push((s.obj_id(), dict.get::<i64>(b"StructParents")));
        let ok = self.form(&data, own.as_ref().unwrap_or(res));
        self.forms.pop();
        // A form's unbalanced marked content ends with the form.
        self.visible.truncate(visible_depth - 1);
        self.layer.truncate(layer_depth - 1);
        self.open.truncate(visible_depth - 1);
        if hidden {
            self.skipping -= 1;
        }
        self.gs.pop();
        self.depth -= 1;
        self.held -= size;
        ok
    }

    /// Unpacked bytes of the streams a font reads when it is loaded: the program, ToUnicode
    /// and an encoding CMap.
    fn font_streams(&self, font: &Dict<'_>) -> u64 {
        let mut total = 0u64;
        let mut add = |d: &Dict<'_>, key: &[u8]| {
            if let Some(s) = d.get::<Stream<'_>>(key) {
                total = total.saturating_add(self.size(&s));
            }
        };
        add(font, b"ToUnicode");
        add(font, b"Encoding");
        let mut descriptors = vec![font.get::<Dict<'_>>(b"FontDescriptor")];
        if let Some(d) = font
            .get::<Array<'_>>(b"DescendantFonts")
            .and_then(|a| a.iter::<Dict<'_>>().next())
        {
            descriptors.push(d.get::<Dict<'_>>(b"FontDescriptor"));
        }
        for desc in descriptors.into_iter().flatten() {
            for key in [&b"FontFile"[..], b"FontFile2", b"FontFile3"] {
                add(&desc, key);
            }
        }
        total
    }

    /// Unpacked bytes of the streams within `depth` levels of `obj` (a shading's functions, a
    /// pattern's shading, an ICC profile). At most 64 objects are looked at.
    fn streams_under(&self, obj: &Object<'_>, depth: usize) -> u64 {
        let mut total = 0u64;
        let mut todo = vec![(obj.clone(), depth)];
        let mut seen = 0;
        while let Some((o, d)) = todo.pop() {
            seen += 1;
            if seen > 64 {
                break;
            }
            let children: Vec<Object<'_>> = match &o {
                Object::Stream(s) => {
                    total = total.saturating_add(self.size(s));
                    let dict = s.dict();
                    dict.keys()
                        .filter(|k| k.as_ref() != b"Parent")
                        .filter_map(|k| dict.get::<Object<'_>>(k))
                        .collect()
                }
                Object::Dict(dict) => dict
                    .keys()
                    .filter(|k| k.as_ref() != b"Parent")
                    .filter_map(|k| dict.get::<Object<'_>>(k))
                    .collect(),
                Object::Array(a) => a.iter::<Object<'_>>().take(64).collect(),
                _ => Vec::new(),
            };
            if d > 0 {
                todo.extend(children.into_iter().map(|c| (c, d - 1)));
            }
        }
        total
    }
}

/// Whether the content stops before its end: the typed operators end after `typed`, but
/// more operators follow (a path operator with operands the interpreter cannot read ends the
/// stream for it).
fn stops_early(data: &[u8], typed: usize) -> bool {
    let mut ops = UntypedIter::new(data);
    for _ in 0..typed {
        if ops.next().is_none() {
            return false;
        }
    }
    ops.next().is_some()
}

/// The unpacked size of a stream, as the guard measured it: pdfparts' guard for the
/// canonical bytes, the fallback's for the file itself.
fn stream_size(origin: Origin<'_>, s: &Stream<'_>) -> u64 {
    let pdf = match origin {
        Origin::Canonical(pdf) => pdf,
        Origin::Fallback(raw) => return raw.stream_size(s),
    };
    let id = s.obj_id();
    match (u32::try_from(id.obj_number), u16::try_from(id.gen_number)) {
        (Ok(n), Ok(g)) => pdf.unpacked_size(n, g),
        _ => None,
    }
    .unwrap_or_else(|| s.raw_data().len() as u64)
}

/// The embedded program of a font: its own descriptor's, or its descendant's for a Type0
/// font.
fn font_program<'a>(font: &Dict<'a>) -> Option<Stream<'a>> {
    let desc = font.get::<Dict<'a>>(b"FontDescriptor").or_else(|| {
        font.get::<Array<'a>>(b"DescendantFonts")
            .and_then(|a| a.iter::<Dict<'a>>().next())
            .and_then(|d| d.get::<Dict<'a>>(b"FontDescriptor"))
    })?;
    [&b"FontFile2"[..], b"FontFile3", b"FontFile"]
        .iter()
        .find_map(|k| desc.get::<Stream<'a>>(*k))
}

fn tag_hash(tag: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    tag.hash(&mut h);
    h.finish()
}

/// How much taller than the size of the code it holds a drawn box may be to be the background
/// of one line of code: twice. A browser draws the background of a code span a little taller
/// than its line of text; a box of two lines or more is no background of a span.
const SPAN_BOX_LINES: f32 = 2.0;

/// How far from a drawn box a rule may stand to be a side of it, as a share of the size of the
/// code in the box: a tenth. A browser draws the border of a code span a hairline to a point
/// wide, at a code size of 8 to 12 points; a rule further off is a rule of its own (an
/// underline, the box of the next span). A share of the size keeps the reach when the page is
/// scaled.
const BOX_SIDE: f32 = 0.1;

/// How far past the edge of a drawn box a glyph may stand and still be in it, as a share of
/// its size: a twentieth, half a point at a size of 10. The writer rounds the places of glyphs
/// and boxes; a glyph of the text beside the box starts a word space off.
const IN_BOX_TIE: f32 = 0.05;

/// How far apart the baselines of two glyphs may be to be one baseline, as a share of the
/// size: a tenth. Glyphs of one line are set on one baseline, with rounding; the next line is
/// a size or more away.
const ONE_BASELINE: f32 = 0.1;

/// The most steps the look for the backgrounds of code may take on a page, for each glyph and
/// each rule of the page: sixteen. The glyphs are looked up by place, so a box costs the
/// glyphs in it and beside it on its baseline; on a page each glyph is in one box at most and
/// beside a few. A page that takes more is built against the look: the boxes it did not look
/// at stay boxes of the page, as on a page without code, and a note says so.
const BACKGROUND_WORK: u64 = 16;

/// The inked glyphs of a page by their baseline, and on one baseline by their left edge:
/// the glyphs a box holds or has beside it are found by a search, not by a walk of every
/// glyph. Each look counts its steps.
struct ByPlace<'a> {
    glyphs: Vec<&'a Gl>,
    steps: u64,
}

impl<'a> ByPlace<'a> {
    fn new(glyphs: Vec<&'a Gl>) -> ByPlace<'a> {
        let mut glyphs = glyphs;
        glyphs.retain(|g| g.x.is_finite() && g.y.is_finite());
        glyphs.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
        crate::work::add(glyphs.len() as u64);
        ByPlace { glyphs, steps: 0 }
    }

    /// The glyphs on each baseline from `y0` to `y1`, each baseline as the range of its glyphs.
    fn baselines(&mut self, y0: f32, y1: f32) -> Vec<std::ops::Range<usize>> {
        let g = &self.glyphs;
        let mut at = g.partition_point(|x| x.y < y0);
        let mut out = Vec::new();
        while at < g.len() && g[at].y <= y1 {
            let y = g[at].y;
            let end = at + g[at..].partition_point(|x| x.y <= y);
            out.push(at..end);
            at = end;
            self.steps += 1;
        }
        out
    }

    /// The glyphs from `y0` to `y1` whose left edge is from `x0` to `x1`.
    fn within(&mut self, (x0, y0): (f32, f32), (x1, y1): (f32, f32)) -> Vec<&'a Gl> {
        let mut out = Vec::new();
        for line in self.baselines(y0, y1) {
            let row = &self.glyphs[line];
            let from = row.partition_point(|g| g.x < x0);
            for g in &row[from..] {
                self.steps += 1;
                if g.x > x1 {
                    break;
                }
                out.push(*g);
            }
        }
        out
    }

    /// The glyph in another face than the monospaced one nearest left of `x` on the baselines
    /// from `y0` to `y1`.
    fn text_before(&mut self, x: f32, y0: f32, y1: f32) -> Option<&'a Gl> {
        let mut best: Option<&'a Gl> = None;
        for line in self.baselines(y0, y1) {
            let row = &self.glyphs[line];
            let to = row.partition_point(|g| g.x < x);
            for g in row[..to].iter().rev() {
                self.steps += 1;
                if best.is_some_and(|b| b.x >= g.x) {
                    break;
                }
                if !is_monospaced(g.family) {
                    best = Some(*g);
                    break;
                }
            }
        }
        best
    }
}

/// Which of `rules` are the backgrounds of code in a line of text, or a side of one: a drawn
/// rectangle at most [`SPAN_BOX_LINES`] times as tall as the code it holds, whose glyphs with
/// ink are all in a monospaced face, on one baseline ([`ONE_BASELINE`]), with a glyph of text
/// in another face on their baseline beside the box, within
/// [`layoutregions::segment::mono::SPAN_GAP`] of its size and no smaller than the code
/// ([`layoutregions::segment::mono::CODE_SIZE_TIE`]), the text before the box ending in no
/// colon. A form's value in a box is set larger than its label, or a cell gap from it, or after
/// a label that ends in a colon: that box stays a cell. A rule within [`BOX_SIDE`] of such a
/// box is a side of it.
///
/// And whether the look stopped short: past [`BACKGROUND_WORK`] steps for each glyph and rule,
/// or when `stop` says so, the rules not looked at stay rules of the page.
fn code_backgrounds(
    glyphs: &[Gl],
    text: &Texts<'_>,
    rules: &[crate::tables::Rule],
    stop: &dyn Fn() -> bool,
) -> (Vec<bool>, bool) {
    use layoutregions::segment::mono::{CODE_SIZE_TIE, SPAN_GAP};
    let mut out = vec![false; rules.len()];
    if !glyphs.iter().any(|g| is_monospaced(g.family)) {
        return (out, false);
    }
    let inked: Vec<&Gl> = glyphs
        .iter()
        .filter(|g| !g.invisible && !text.of(g).trim().is_empty())
        .collect();
    // The largest size of a glyph of the face and of any glyph: a box taller than
    // SPAN_BOX_LINES of the first holds no line of code alone, and no text beside a box stands
    // further than SPAN_GAP of the second from it.
    let code_size = inked
        .iter()
        .filter(|g| is_monospaced(g.family))
        .map(|g| g.size)
        .fold(0.0f32, f32::max);
    let any_size = inked.iter().map(|g| g.size).fold(0.0f32, f32::max);
    let advance = |g: &Gl| g.adv.unwrap_or(0.5 * g.size);
    let widest = inked.iter().map(|g| advance(g)).fold(0.0f32, f32::max);
    let budget = BACKGROUND_WORK.saturating_mul(inked.len() as u64 + rules.len() as u64);
    let mut by = ByPlace::new(inked);
    let mut short = false;
    // Each box found, with the size of its code.
    let mut found: Vec<([f32; 4], f32)> = Vec::new();
    for (k, r) in rules.iter().enumerate() {
        if !r.kind.rect() {
            continue;
        }
        by.steps += 1;
        if by.steps > budget || (k % 256 == 0 && stop()) {
            short = true;
            break;
        }
        let (x0, y0, x1, y1) = (
            r.x0.min(r.x1),
            r.y0.min(r.y1),
            r.x0.max(r.x1),
            r.y0.max(r.y1),
        );
        if y1 - y0 > SPAN_BOX_LINES * code_size {
            continue;
        }
        // A glyph is in the box when its whole advance is: a comma set right after the box
        // starts in its padding.
        let tie = IN_BOX_TIE * code_size.max(any_size);
        let inside: Vec<&Gl> = by
            .within((x0 - tie, y0), (x1 + tie, y1))
            .into_iter()
            .filter(|g| {
                let tie = IN_BOX_TIE * g.size;
                g.x >= x0 - tie && g.x + advance(g) <= x1 + tie
            })
            .collect();
        let Some(first) = inside.first() else {
            continue;
        };
        let size = first.size.max(0.1);
        if !inside
            .iter()
            .all(|g| is_monospaced(g.family) && (g.y - first.y).abs() <= ONE_BASELINE * size)
            || y1 - y0 > SPAN_BOX_LINES * size
        {
            continue;
        }
        let reach = SPAN_GAP * any_size + widest;
        let tie = CODE_SIZE_TIE * any_size;
        let beside = by
            .within((x0 - reach, first.y - tie), (x1 + reach, first.y + tie))
            .into_iter()
            .any(|g| {
                if is_monospaced(g.family)
                    || (g.y - first.y).abs() > CODE_SIZE_TIE * g.size.max(0.1)
                {
                    return false;
                }
                let gap = (g.x - x1).max(x0 - (g.x + advance(g)));
                gap >= -IN_BOX_TIE * g.size
                    && gap <= SPAN_GAP * g.size
                    && size <= g.size * (1.0 + CODE_SIZE_TIE)
            });
        // The text right before the box: a label that ends in a colon names a form field.
        let near = ONE_BASELINE * size;
        let label = by
            .text_before(x0, first.y - near, first.y + near)
            .is_some_and(|g| text.of(g).trim_end().ends_with(':'));
        if beside && !label {
            out[k] = true;
            found.push(([x0, y0, x1, y1], size));
        }
    }
    // The sides of a background drawn as rules of their own: the boxes by their lower edge,
    // each rule looks at those that can reach it.
    if !found.is_empty() && !short {
        found.sort_by(|a, b| a.0[1].total_cmp(&b.0[1]));
        let reach = found.iter().map(|b| BOX_SIDE * b.1).fold(0.0f32, f32::max);
        let tallest = found.iter().map(|b| b.0[3] - b.0[1]).fold(0.0f32, f32::max);
        for (k, r) in rules.iter().enumerate() {
            if by.steps > budget || (k % 256 == 0 && stop()) {
                short = true;
                break;
            }
            let (x0, y0, x1, y1) = (
                r.x0.min(r.x1),
                r.y0.min(r.y1),
                r.x0.max(r.x1),
                r.y0.max(r.y1),
            );
            let lo = found.partition_point(|b| b.0[1] < y1 - reach - tallest);
            let hi = found.partition_point(|b| b.0[1] <= y0 + reach);
            by.steps += 1;
            for (b, size) in found.get(lo..hi).unwrap_or(&[]) {
                by.steps += 1;
                let side = BOX_SIDE * size;
                if x0 >= b[0] - side && x1 <= b[2] + side && y0 >= b[1] - side && y1 <= b[3] + side
                {
                    out[k] = true;
                    break;
                }
            }
        }
    }
    crate::work::add(by.steps);
    (out, short)
}

/// The family of a font by its name (in small letters, without a subset prefix): the name up
/// to its first `-` or `,` (a style follows there), without the style words and the `mt` or
/// `ps` marks it may end with, as a hash. A bold and a regular font of one family have the same
/// one; 0 for a font without a name.
pub(crate) fn family_of(name: &str) -> u32 {
    let mut base = name.split(['-', ',']).next().unwrap_or_default();
    while let Some(rest) = [
        "mt", "ps", "bold", "italic", "oblique", "regular", "semibold", "demi", "black", "heavy",
    ]
    .iter()
    .find_map(|w| base.strip_suffix(w).filter(|r| !r.is_empty()))
    {
        base = rest;
    }
    if base.is_empty() {
        return 0;
    }
    // FNV-1a: no family hashes to 0, and none has the bit of a monospaced face.
    let h = base.bytes().fold(0x811c_9dc5u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    });
    (h & !MONOSPACED).max(1)
}

/// The bit of a family key that says the face is monospaced (see [`fixed_pitch`]). It is in
/// the key so that a run keeps it without growing: a run stays 80 bytes. A monospaced face
/// and a proportional face of one name are two families, as they are two faces.
pub(crate) const MONOSPACED: u32 = 1 << 31;

/// Whether the family key `family` is that of a monospaced face.
pub(crate) fn is_monospaced(family: u32) -> bool {
    family & MONOSPACED != 0
}

/// The fewest glyphs of one width a simple font's `/Widths` must give, and of them the fewest
/// letters, for the font to be monospaced by its widths. Most proportional faces set the ten
/// digits in one width (so tables align), so a subset of digits and a few signs says nothing:
/// letters must share that width too. Three letters of one width are rare in a proportional
/// face (`i`, `m` and `o` differ in every one) unless the face is monospaced.
const SAME_WIDTHS: usize = 8;
const SAME_LETTERS: usize = 3;

/// The fewest glyphs of one width a CID font's `/W` must give for the font to be monospaced
/// by its widths. Its glyphs are not known as characters, so a subset of digits and the
/// signs of numbers (ten digits and at most five signs) must not reach it.
const SAME_CID_WIDTHS: usize = 16;

/// The most items of a `/W` array, and of a list in it, that are looked at: more than a font
/// has glyphs.
const MAX_W_ITEMS: usize = 65_536;

/// An item of a CID font's `/W` array.
#[derive(Debug, Clone, PartialEq)]
enum WItem {
    Number(f32),
    List(Vec<f32>),
    Other,
}

/// Whether the widths of a CID font's `/W` array (`first [w1 w2 ...]` and `first last w`) are
/// all one width, for at least [`SAME_CID_WIDTHS`] glyphs. An array that is not well formed
/// gives the widths before the fault.
fn same_cid_widths(items: &[WItem]) -> bool {
    let (mut width, mut same) = (None, 0usize);
    let mut add = |w: f32, n: usize| {
        if w <= 0.0 || n == 0 {
            return true;
        }
        if width.is_some_and(|v| v != w) {
            return false;
        }
        width = Some(w);
        same = same.saturating_add(n);
        true
    };
    let mut k = 0;
    while k < items.len() {
        match (&items[k], items.get(k + 1), items.get(k + 2)) {
            (WItem::Number(_), Some(WItem::List(list)), _) => {
                if !list.iter().all(|w| add(*w, 1)) {
                    return false;
                }
                k += 2;
            }
            (WItem::Number(first), Some(WItem::Number(last)), Some(WItem::Number(w))) => {
                let n = (last - first + 1.0).clamp(0.0, MAX_W_ITEMS as f32) as usize;
                if !add(*w, n) {
                    return false;
                }
                k += 3;
            }
            _ => break,
        }
    }
    same >= SAME_CID_WIDTHS
}

/// Whether a font is monospaced: the descriptor's FixedPitch flag says so, or every glyph its
/// widths give has the same width with enough glyphs to tell (see [`SAME_WIDTHS`] and
/// [`SAME_CID_WIDTHS`]). A font of the standard 14 without widths of its own is Courier by
/// its widths, which the standard fixes for those 14 faces: it is monospaced when its name is
/// one of the four Courier faces. The name of any other font says nothing.
fn fixed_pitch(font: &Dict<'_>, flags: i64, descendant: Option<&Dict<'_>>, name: &str) -> bool {
    if flags & 1 != 0 {
        return true;
    }
    if let Some(d) = descendant {
        let items: Vec<WItem> = d
            .get::<Array<'_>>(b"W")
            .map(|w| {
                w.iter::<Object<'_>>()
                    .take(MAX_W_ITEMS)
                    .map(|o| match o {
                        Object::Number(n) => WItem::Number(n.as_f32()),
                        Object::Array(list) => {
                            WItem::List(list.iter::<f32>().take(MAX_W_ITEMS).collect())
                        }
                        _ => WItem::Other,
                    })
                    .collect()
            })
            .unwrap_or_default();
        return same_cid_widths(&items);
    }
    if let Some(w) = font.get::<Array<'_>>(b"Widths") {
        let first = font.get::<i64>(b"FirstChar").unwrap_or(0);
        let mut width = None;
        let (mut same, mut letters) = (0usize, 0usize);
        for (k, w) in w.iter::<f32>().take(256).enumerate() {
            if w <= 0.0 {
                continue;
            }
            if width.is_some_and(|v| v != w) {
                return false;
            }
            width = Some(w);
            same += 1;
            let code = first + k as i64;
            if (65..=90).contains(&code) || (97..=122).contains(&code) {
                letters += 1;
            }
        }
        return same >= SAME_WIDTHS && letters >= SAME_LETTERS;
    }
    matches!(
        name,
        "courier" | "courier-bold" | "courier-oblique" | "courier-boldoblique"
    )
}

/// Whether a font name (in small letters, without a subset prefix) is a bold font of the TeX
/// families, whose names give the series as letters (`cmbx12` is Computer Modern bold
/// extended at 12 pt) and whose descriptors carry no weight.
fn tex_bold(name: &str) -> bool {
    [
        "cmbx", "cmssbx", "cmmib", "cmbsy", "ecbx", "ecsx", "ecrb", "ecbi", "ecbl",
    ]
    .iter()
    .any(|p| name.starts_with(p))
        || name
            .strip_prefix("cmb")
            .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
}

/// Style and kind of a font from its dictionary: the descriptor's flags, weight and angle and
/// the font's name.
fn font_info(font: &Dict<'_>) -> FontInfo {
    let subtype = font.get::<Name<'_>>(b"Subtype");
    let type0 = subtype.as_deref() == Some(b"Type0");
    let descendant = font
        .get::<Array<'_>>(b"DescendantFonts")
        .and_then(|a| a.iter::<Dict<'_>>().next());
    let desc = if type0 {
        descendant
            .as_ref()
            .and_then(|d| d.get::<Dict<'_>>(b"FontDescriptor"))
    } else {
        font.get::<Dict<'_>>(b"FontDescriptor")
    };
    let name = font
        .get::<Name<'_>>(b"BaseFont")
        .map(|n| String::from_utf8_lossy(&n).to_lowercase())
        .unwrap_or_default();
    // A subset prefix (six capitals and a plus) says nothing about the style.
    let name = match name.split_once('+') {
        Some((prefix, rest)) if prefix.len() == 6 => rest.to_string(),
        _ => name,
    };
    let flags = desc
        .as_ref()
        .and_then(|d| d.get::<i64>(b"Flags"))
        .unwrap_or(0);
    let weight = desc
        .as_ref()
        .and_then(|d| d.get::<f32>(b"FontWeight"))
        .unwrap_or(0.0);
    let angle = desc
        .as_ref()
        .and_then(|d| d.get::<f32>(b"ItalicAngle"))
        .unwrap_or(0.0);
    let embedded = desc.as_ref().is_some_and(|d| {
        d.contains_key(b"FontFile") || d.contains_key(b"FontFile2") || d.contains_key(b"FontFile3")
    });
    let bold = flags & (1 << 18) != 0
        || weight >= 600.0
        || ["bold", "black", "heavy", "semibold", "demi"]
            .iter()
            .any(|w| name.contains(w))
        || tex_bold(&name);
    let italic = flags & (1 << 6) != 0
        || angle != 0.0
        || ["italic", "oblique"].iter().any(|w| name.contains(w));
    let vertical = type0
        && match font.get::<Object<'_>>(b"Encoding") {
            Some(Object::Name(n)) => n.ends_with(b"-V"),
            Some(Object::Stream(s)) => s.dict().get::<i64>(b"WMode") == Some(1),
            _ => false,
        };
    let collection = descendant.as_ref().and_then(|d| {
        let info = d.get::<Dict<'_>>(b"CIDSystemInfo")?;
        let registry = info.get::<hayro_syntax::object::String<'_>>(b"Registry")?;
        let ordering = info.get::<hayro_syntax::object::String<'_>>(b"Ordering")?;
        let family = CidFamily::from_registry_ordering(registry.as_bytes(), ordering.as_bytes());
        family.ucs2_cmap()?;
        let kind = d.get::<Name<'_>>(b"Subtype");
        let identity = match d.get::<Object<'_>>(b"CIDToGIDMap") {
            None => true,
            Some(Object::Name(n)) => n.as_ref() == b"Identity",
            _ => false,
        };
        match kind.as_deref() {
            // The glyph id of a TrueType CID font is its CID through the identity map; a
            // CID-keyed CFF program says the CID of each glyph itself.
            Some(b"CIDFontType2") if identity => Some(family),
            Some(b"CIDFontType0") => Some(family),
            _ => None,
        }
    });
    let mono = fixed_pitch(font, flags, descendant.as_ref(), &name);
    FontInfo {
        bold,
        italic,
        family: family_of(&name) | if mono { MONOSPACED } else { 0 },
        vertical,
        embedded,
        program: None,
        collection,
        symbol: is_symbol(&name),
        barcode: crate::barfont::barcode_name(&name),
        dingbats: crate::ticks::is_dingbats(&name),
        cap: crate::ticks::cap_share(desc.as_ref().and_then(|d| d.get::<f32>(b"CapHeight"))),
    }
}

/// The characters of the glyphs of one embedded font program, from its own tables.
#[derive(Debug, Default)]
struct GlyphNames {
    by_gid: HashMap<u32, String>,
}

impl GlyphNames {
    /// About the memory the table takes.
    fn bytes(&self) -> u64 {
        self.by_gid.values().map(|t| 56 + t.len() as u64).sum()
    }
}

impl GlyphNames {
    /// Reads the reverse of the font's cmap, its glyph names and, for a CID font of a known
    /// collection, the collection's CID to Unicode table.
    fn read(data: &[u8], collection: Option<&CMap>) -> GlyphNames {
        let mut by_gid: HashMap<u32, String> = HashMap::new();
        if let Ok(font) = FontRef::new(data) {
            let mut best: HashMap<u32, u32> = HashMap::new();
            for (cp, gid) in font.charmap().mappings() {
                if is_private(cp) {
                    continue;
                }
                let e = best.entry(gid.to_u32()).or_insert(cp);
                *e = (*e).min(cp);
            }
            for (gid, cp) in best {
                if let Some(c) = char::from_u32(cp) {
                    by_gid.insert(gid, c.to_string());
                }
            }
            if let Some(cmap) = collection {
                // A TrueType CID font of the collection: glyph id and CID are the same.
                let count = font.maxp().map(|m| u32::from(m.num_glyphs())).unwrap_or(0);
                for gid in 0..count {
                    if !by_gid.contains_key(&gid)
                        && let Some(t) = cmap.lookup_bf_string(gid).and_then(clean_bf)
                    {
                        by_gid.insert(gid, t);
                    }
                }
            }
            for (gid, name) in font.glyph_names().iter() {
                if name.is_synthesized() || by_gid.contains_key(&gid.to_u32()) {
                    continue;
                }
                if let Some(t) = name_text(name.as_str()) {
                    by_gid.insert(gid.to_u32(), t);
                }
            }
        } else if let Ok(cff) = CffFontRef::new_cff(data, 0, None) {
            let cid = cff.is_cid();
            if let Some(charset) = cff.charset() {
                for (gid, sid) in charset.iter() {
                    let text = if cid {
                        collection.and_then(|c| {
                            c.lookup_bf_string(u32::from(sid.to_u16()))
                                .and_then(clean_bf)
                        })
                    } else {
                        cff.string(sid)
                            .and_then(|n| std::str::from_utf8(n).ok())
                            .and_then(name_text)
                    };
                    if let Some(t) = text {
                        by_gid.insert(gid.to_u32(), t);
                    }
                }
            }
        }
        GlyphNames { by_gid }
    }
}

/// A Unicode private use code point: no meaning outside the font that uses it.
fn is_private(cp: u32) -> bool {
    (0xE000..=0xF8FF).contains(&cp) || cp >= 0xF0000
}

/// The text of a glyph name: an AGL name, `uniXXXX` sequences or `uXXXX[XX]`, ligature parts
/// joined with `_`, variants after a dot left out.
fn name_text(name: &str) -> Option<String> {
    let base = agl::split_variant(name).0;
    let mut out = String::new();
    for part in base.split('_') {
        let mut found = false;
        for c in agl::name_to_chars(part) {
            if is_private(c as u32) {
                return None;
            }
            out.push(c);
            found = true;
        }
        if !found {
            return None;
        }
    }
    (!out.is_empty()).then_some(out)
}

/// The text a Unicode mapping gives, cleaned: ligatures written out, white space control
/// characters as spaces. `None` when nothing usable is left (U+FFFD, noncharacters, other
/// control characters). The noncharacters U+FDD0 to U+FDEF are dropped too: they are
/// Rezzer's placeholders for separators drawn as marks.
fn clean_bf(bf: BfString) -> Option<String> {
    let mut out = String::new();
    let mut push = |c: char| match c {
        '\u{FB00}' => out.push_str("ff"),
        '\u{FB01}' => out.push_str("fi"),
        '\u{FB02}' => out.push_str("fl"),
        '\u{FB03}' => out.push_str("ffi"),
        '\u{FB04}' => out.push_str("ffl"),
        '\u{FB05}' | '\u{FB06}' => out.push_str("st"),
        '\t' | '\n' | '\r' => out.push(' '),
        '\u{FFFD}' | '\u{FFFE}' | '\u{FFFF}' => {}
        c if c.is_control() || crate::marks::is_placeholder(c) => {}
        c => out.push(c),
    };
    match bf {
        BfString::Char(c) => push(c),
        BfString::String(s) => s.chars().for_each(&mut push),
    }
    (!out.is_empty()).then_some(out)
}

/// The text of a page's glyphs: the device's text buffer, and the ActualText strings the
/// glyphs refer to, kept once each.
pub(crate) struct Texts<'t> {
    pub text: &'t str,
    pub actuals: &'t [Rc<str>],
}

impl Texts<'_> {
    pub(crate) fn of(&self, g: &Gl) -> &str {
        match g.actual {
            Some(i) => self.actuals.get(i as usize).map_or("", |a| a),
            None => &self.text[g.start as usize..(g.start + g.len) as usize],
        }
    }
}

/// One glyph as the device keeps it. Its text is `text[start..start + len]` of the page, or
/// the ActualText it refers to.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Gl {
    pub start: u32,
    pub len: u32,
    /// Origin on the baseline, in the visible page box.
    pub x: f32,
    pub y: f32,
    /// Unit vector along the baseline.
    pub dx: f32,
    pub dy: f32,
    /// Rendered font size.
    pub size: f32,
    /// Advance along the baseline, when the font gives it.
    pub adv: Option<f32>,
    pub bold: bool,
    pub italic: bool,
    /// The family of its font (see [`family_of`]), 0 when not known.
    pub family: u32,
    pub mcid: Option<u32>,
    pub invisible: bool,
    /// The switched-off layer the glyph stands in.
    pub layer: Option<usize>,
    pub vertical: bool,
    /// The glyph goes on the text before it without a space (inside one ActualText span).
    pub joined: bool,
    /// The first glyph of a text show: the file may have set the pen anew before it. The
    /// glyphs after it in the show follow each other as the pen moves.
    pub head: bool,
    /// The ActualText the glyph stands for, an index into the page's list.
    pub actual: Option<u32>,
    /// The URI link whose box holds the glyph's middle, an index into the page's links.
    pub link: Option<u32>,
}

/// Says what each MCID of the `marks` stands for, and gives the content of the forms that name
/// their elements themselves, by id (see [`IN_FORM`]). An MCID is a number inside its content
/// stream: the page and a form may use the same one for different content, and the key of the
/// stream tells whose elements it means (see [`Walk::naming_key`]). A form without a key of
/// its own may hold numbers of what it is drawn in (some writers put the content of the page
/// into one form), or numbers of another file. They count only where nothing else shows text
/// or a picture under the same number: the stream with the key is always meant, and two forms
/// leave a doubt. One form drawn twice is one content. Two forms with one key of their own that
/// both show a number leave that doubt too. Without it the element whose reference names the
/// form is the one, before the element of the parent tree, which can be wrong.
fn name_content(
    origin: Origin<'_>,
    page: u32,
    marks: &mut [Mark],
    listed: &mut Listed,
) -> Vec<InForm> {
    let mut in_forms = Vec::new();
    // The bytes the fallback parser reads have no tag tree.
    let Origin::Canonical(pdf) = origin else {
        return in_forms;
    };
    if marks.iter().all(|m| m.place.is_none()) {
        return in_forms;
    }
    crate::work::add(4 * marks.len() as u64);
    // For each number under a key, the one content stream that shows it (`Some(None)` for the
    // page), `None` when several do.
    type Shown = Option<Option<ObjectIdentifier>>;
    fn show(all: &mut HashMap<(Option<i64>, i32), Shown>, m: &Mark) {
        let Some(number) = m.own_mcid.filter(|_| m.shows) else {
            return;
        };
        let one = all.entry((m.key, number)).or_insert(Some(m.place));
        *one = one.filter(|place| *place == m.place);
    }
    // First of the forms with a key of their own.
    let mut by_owners = HashMap::new();
    let owner = |m: &Mark| m.own_key && m.key.is_some();
    marks
        .iter()
        .filter(|m| owner(m))
        .for_each(|m| show(&mut by_owners, m));
    for m in marks.iter_mut().filter(|m| owner(m)) {
        let one = m.own_mcid.and_then(|n| by_owners.get(&(m.key, n)));
        if one == Some(&None) {
            m.content = Content::Unnamed;
        }
    }
    let open = |m: &Mark| m.content == Content::Page;
    // Then what the references name.
    let mut of_streams: HashMap<(ObjectIdentifier, u32), Option<Content>> = HashMap::new();
    for m in marks
        .iter_mut()
        .filter(|m| open(m) && (owner(m) || !m.own_key))
    {
        let number = m.own_mcid.and_then(|n| u32::try_from(n).ok());
        let Some((place, number)) = m.place.zip(number) else {
            continue;
        };
        let content = *of_streams.entry((place, number)).or_insert_with(|| {
            let elem = listed.in_stream(pdf.struct_tree()?, object_id(place)?, number, page)?;
            in_forms.push(InForm { number, elem });
            Some(Content::Form(IN_FORM + (in_forms.len() - 1) as u32))
        });
        m.content = content.unwrap_or(m.content);
    }
    // Of the forms without a key, those with a reference are told apart already.
    let mut shown = HashMap::new();
    marks
        .iter()
        .filter(|m| m.own_key || open(m))
        .for_each(|m| show(&mut shown, m));
    let mut ids: HashMap<(i64, i32), Content> = HashMap::new();
    for m in marks.iter_mut().filter(|m| open(m)) {
        let Some(number) = m.own_mcid else { continue };
        let one = shown.get(&(m.key, number));
        let doubt = !m.own_key && one.is_some_and(|one| *one != Some(m.place));
        if doubt {
            m.content = Content::Unnamed;
        } else if let Some(key) = m.key {
            m.content = *ids.entry((key, number)).or_insert_with(|| {
                let number = u32::try_from(number).ok();
                match number.and_then(|n| Some((n, pdf.role_at(key, n)?))) {
                    Some((number, elem)) => {
                        in_forms.push(InForm { number, elem });
                        Content::Form(IN_FORM + (in_forms.len() - 1) as u32)
                    }
                    None => Content::Unnamed,
                }
            });
        }
    }
    in_forms
}

/// The object number and generation of `id`, as the tag tree names a stream.
fn object_id(id: ObjectIdentifier) -> Option<(u32, u16)> {
    Some((
        id.obj_number.try_into().ok()?,
        id.gen_number.try_into().ok()?,
    ))
}

/// How a sequence the interpreter opens matches the marks of the walk.
#[derive(Debug, PartialEq, Eq)]
enum MarkMatch {
    /// The mark at `at` is the sequence's own; `skipped_actual` marks with ActualText were
    /// passed over to reach it.
    Found { at: usize, skipped_actual: u64 },
    /// A mark further on looks the same but is not trusted; `actual` says it has ActualText.
    Refused { actual: bool },
    /// No mark from `from` on looks the same.
    None,
}

/// The mark from `from` on that a sequence with tag hash `want` and `mcid` is. The walk met
/// the sequences in the order the interpreter meets them, so the next mark is trusted; a
/// match further on is trusted only with an MCID or for a sequence the walk rewrote for a
/// switched-off layer, which carries the walk's own tag.
fn match_mark(marks: &[Mark], from: usize, want: u64, mcid: Option<i32>) -> MarkMatch {
    let from = from.min(marks.len());
    let Some(k) = marks[from..]
        .iter()
        .position(|m| m.tag == want && m.mcid == mcid)
    else {
        return MarkMatch::None;
    };
    let at = from + k;
    let m = &marks[at];
    if k == 0 || mcid.is_some() || m.layer.is_some() {
        let skipped_actual = marks[from..at]
            .iter()
            .filter(|m| m.actual.is_some())
            .count() as u64;
        MarkMatch::Found { at, skipped_actual }
    } else {
        MarkMatch::Refused {
            actual: m.actual.is_some(),
        }
    }
}

/// An open marked content sequence on the device.
struct Open {
    /// A form field's value (`/Tx`): the clip it opened in, and the first glyph drawn in it.
    field: Option<(Option<[f32; 4]>, usize)>,
    mcid: Option<u32>,
    layer: Option<usize>,
    actual: Option<Rc<str>>,
    /// The ActualText was written out with the first glyph of the sequence.
    used: bool,
}

/// Values an identity hash follows in a picture's dictionary, and how deep.
const ID_VALUES: usize = 256;
const ID_DEPTH: usize = 4;
/// Streams an identity hash reads besides the picture's own data (a soft mask, an ICC
/// profile, a palette).
const ID_STREAMS: usize = 8;

/// Identities [`Pictures`] keeps in each of its maps. Past them a picture object is known by
/// its object: its data is not read again at each use.
const ID_KEPT: usize = 1 << 16;

/// Identities computed once per object for the whole document (see [`picture_id`]): of
/// raster image objects, and of the streams they refer to (a soft mask, an ICC profile, a
/// palette), so a stream many pictures share is read once. Each map holds at most
/// [`ID_KEPT`] entries.
#[derive(Default)]
struct Pictures {
    images: HashMap<ObjectIdentifier, u64>,
    /// By object and whether the stream was read as a mask.
    streams: HashMap<(ObjectIdentifier, bool), u64>,
}

/// The dictionary keys that describe a picture's pixels, with their short forms in inline
/// images.
const PIXEL_KEYS: [(&[u8], &[u8]); 9] = [
    (b"Width", b"W"),
    (b"Height", b"H"),
    (b"BitsPerComponent", b"BPC"),
    (b"ColorSpace", b"CS"),
    (b"Filter", b"F"),
    (b"DecodeParms", b"DP"),
    (b"Decode", b"D"),
    (b"ImageMask", b"IM"),
    (b"SMaskInData", b"SMaskInData"),
];

/// What a picture is, for finding the same picture on many pages and for sharing one asset.
/// Two different pictures never get one identity. A raster picture is known by the values
/// that describe its pixels and by all of its data (see [`pixels_id`]), computed once per
/// image object (`ids`); one whose values are past the bounds, or that comes after
/// [`ID_KEPT`] picture objects, is known by its image object (two copies then stay two), an
/// inline one being a picture of its own, `own` making it unique. A stencil
/// mask shows no data: it is known by its image object, which the walk found by its
/// dictionary (`stencils`); one whose object is not known for sure (an inline one, or several
/// objects with one dictionary) is a picture of its own.
fn picture_id(
    image: &Image<'_, '_>,
    stencils: &HashMap<u128, Option<ObjectIdentifier>>,
    ids: &mut Pictures,
    own: (u32, usize),
) -> u64 {
    // A step per use of a picture: its data is read once per object (see `data_id`).
    crate::work::add(1);
    let mut h = DefaultHasher::new();
    (image.width(), image.height()).hash(&mut h);
    match image {
        Image::Raster(r) => {
            let s = r.stream();
            let object = s.dict().obj_id();
            if let Some(id) = object.and_then(|o| ids.images.get(&o)) {
                return *id;
            }
            // Past the objects kept, the data is not read at every use.
            let full = object.is_some() && ids.images.len() >= ID_KEPT;
            let mut left = (ID_VALUES, ID_STREAMS);
            if !full && pixels_id(s, true, &mut left, ids, &mut h) {
                "pixels".hash(&mut h);
            } else {
                h = DefaultHasher::new();
                match object {
                    Some(o) => ("object", o.obj_number, o.gen_number).hash(&mut h),
                    None => ("own", own).hash(&mut h),
                }
            }
            let id = h.finish();
            if let Some(o) = object
                && ids.images.len() < ID_KEPT
            {
                ids.images.insert(o, id);
            }
            return id;
        }
        Image::Stencil(st) => match stencils.get(&st.cache_key()) {
            Some(Some(id)) => (id.obj_number, id.gen_number).hash(&mut h),
            _ => ("own", own).hash(&mut h),
        },
    }
    h.finish()
}

/// Adds to `h` what a picture stream's pixels are: the values of [`PIXEL_KEYS`], resolved so
/// that no object number counts, all of its data with its length, and with `masks` its soft
/// mask and mask the same way. False when the
/// values are past the bounds (`left`: values and streams) or a color space is named by a
/// resource, which says nothing of the colors here.
fn pixels_id(
    s: &Stream<'_>,
    masks: bool,
    left: &mut (usize, usize),
    ids: &mut Pictures,
    h: &mut DefaultHasher,
) -> bool {
    let dict = s.dict();
    for (long, short) in PIXEL_KEYS {
        long.hash(h);
        match dict
            .get::<Object<'_>>(long)
            .or_else(|| dict.get::<Object<'_>>(short))
        {
            Some(Object::Name(n)) if long == b"ColorSpace" && !device_space(n.as_ref()) => {
                return false;
            }
            Some(v) => {
                if !value_id(&v, 0, left, ids, h) {
                    return false;
                }
            }
            None => 0u8.hash(h),
        }
    }
    data_id(&s.raw_data(), h);
    if masks {
        for key in [b"SMask".as_slice(), b"Mask"] {
            key.hash(h);
            match dict.get::<Object<'_>>(key) {
                Some(Object::Stream(m)) => match stream_id(&m, true, 0, left, ids) {
                    Some(id) => id.hash(h),
                    None => return false,
                },
                Some(v) => {
                    if !value_id(&v, 0, left, ids, h) {
                        return false;
                    }
                }
                None => 0u8.hash(h),
            }
        }
    }
    true
}

/// The identity of a stream a picture refers to: with `mask` as a picture without masks (see
/// [`pixels_id`]), otherwise by its dictionary and its data. Kept in `ids` by its object, so
/// each stream is read once; `None` past the bounds.
fn stream_id(
    s: &Stream<'_>,
    mask: bool,
    depth: usize,
    left: &mut (usize, usize),
    ids: &mut Pictures,
) -> Option<u64> {
    let key = s.dict().obj_id().map(|o| (o, mask));
    if let Some(id) = key.and_then(|k| ids.streams.get(&k)) {
        return Some(*id);
    }
    // Past the streams kept, a stream's data is not read at every use.
    if left.1 == 0 || (key.is_some() && ids.streams.len() >= ID_KEPT) {
        return None;
    }
    left.1 -= 1;
    let mut h = DefaultHasher::new();
    let read = if mask {
        pixels_id(s, false, left, ids, &mut h)
    } else {
        dict_id(s.dict(), depth, left, ids, &mut h) && {
            data_id(&s.raw_data(), &mut h);
            true
        }
    };
    if !read {
        return None;
    }
    let id = h.finish();
    if let Some(k) = key
        && ids.streams.len() < ID_KEPT
    {
        ids.streams.insert(k, id);
    }
    Some(id)
}

/// Whether a color space name is a device space, which needs no resources.
fn device_space(name: &[u8]) -> bool {
    matches!(
        name,
        b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK" | b"G" | b"RGB" | b"CMYK" | b"Pattern"
    )
}

/// Adds all of `data` with its length to `h`. A stream is read once (the identities are kept
/// per object), and its size was measured by the guard; a part of it would let two pictures
/// that differ in the part not read look the same.
fn data_id(data: &[u8], h: &mut DefaultHasher) {
    // A step per KiB read: reading a big picture again at each use shows here.
    crate::work::add(data.len() as u64 / 1024 + 1);
    data.len().hash(h);
    data.hash(h);
}

/// Adds a value to `h`, following references to what they hold, so that only content
/// counts: a stream by its dictionary and its data (see [`data_id`]). False past the bounds
/// (`left`: values and streams, [`ID_DEPTH`]) or when a value does not resolve.
fn value_id(
    v: &Object<'_>,
    depth: usize,
    left: &mut (usize, usize),
    ids: &mut Pictures,
    h: &mut DefaultHasher,
) -> bool {
    if left.0 == 0 || depth > ID_DEPTH {
        return false;
    }
    left.0 -= 1;
    match v {
        Object::Null(_) => 0u8.hash(h),
        Object::Boolean(b) => (1u8, b).hash(h),
        Object::Number(n) => (2u8, n.as_f64().to_bits()).hash(h),
        Object::String(s) => (3u8, s.as_bytes()).hash(h),
        Object::Name(n) => (4u8, n.as_ref()).hash(h),
        Object::Array(a) => {
            5u8.hash(h);
            let mut count = 0usize;
            for x in a.iter::<Object<'_>>() {
                if !value_id(&x, depth + 1, left, ids, h) {
                    return false;
                }
                count += 1;
            }
            // An element that does not resolve ends the resolved iteration early.
            if count != a.raw_iter().count() {
                return false;
            }
            count.hash(h);
        }
        Object::Dict(d) => {
            6u8.hash(h);
            if !dict_id(d, depth, left, ids, h) {
                return false;
            }
        }
        Object::Stream(s) => match stream_id(s, false, depth, left, ids) {
            Some(id) => (7u8, id).hash(h),
            None => return false,
        },
    }
    true
}

/// Adds a dictionary's entries in key order to `h` (see [`value_id`]).
fn dict_id(
    d: &Dict<'_>,
    depth: usize,
    left: &mut (usize, usize),
    ids: &mut Pictures,
    h: &mut DefaultHasher,
) -> bool {
    let mut keys: Vec<Name<'_>> = d.keys().collect();
    keys.sort_by(|a, b| a.as_ref().cmp(b.as_ref()));
    keys.len().hash(h);
    for k in keys {
        k.as_ref().hash(h);
        match d.get::<Object<'_>>(k.as_ref()) {
            Some(v) => {
                if !value_id(&v, depth + 1, left, ids, h) {
                    return false;
                }
            }
            None => return false,
        }
    }
    true
}

/// The fewest pixels a side of a QR code has.
const CODE_PIXELS: u32 = 21;

/// Whether a picture's pixels could be a barcode or QR code, from its dictionary alone:
/// 1-bit pixels (a stencil mask, one bit per component, or a JBIG2 or CCITT fax filter) and
/// at least [`CODE_PIXELS`] on each side.
fn code_pixels(image: &Image<'_, '_>) -> bool {
    if image.width() < CODE_PIXELS || image.height() < CODE_PIXELS {
        return false;
    }
    let Image::Raster(r) = image else {
        return true;
    };
    let dict = r.stream().dict();
    let bits = dict
        .get::<u32>(b"BitsPerComponent")
        .or_else(|| dict.get::<u32>(b"BPC"));
    let one_bit = |n: &[u8]| matches!(n, b"JBIG2Decode" | b"CCITTFaxDecode" | b"CCF");
    let filter = match dict
        .get::<Object<'_>>(b"Filter")
        .or_else(|| dict.get::<Object<'_>>(b"F"))
    {
        Some(Object::Name(n)) => one_bit(n.as_ref()),
        Some(Object::Array(a)) => a.iter::<Name<'_>>().any(|n| one_bit(n.as_ref())),
        _ => false,
    };
    bits == Some(1) || filter
}

/// The device that keeps glyphs and picture boxes. It aborts the page with a panic payload of
/// [`Abort`] when the stop callback says so or the glyph cap is reached.
struct TextDevice<'d> {
    glyphs: Vec<Gl>,
    text: String,
    /// ActualText strings the glyphs refer to.
    actuals: Vec<Rc<str>>,
    images: Vec<[f32; 4]>,
    images_code: Vec<bool>,
    images_px: Vec<(u32, u32)>,
    images_id: Vec<u64>,
    /// Filled rectangles that may be modules or bars of a code drawn as paths (at most
    /// [`crate::codes::MAX_CELLS`]).
    cells: Vec<[f32; 4]>,
    /// More filled rectangles were drawn than are kept.
    cells_cut: bool,
    /// What the cells hold of the object pool.
    cells_held: u64,
    /// Filled bars the page draws in the shape of a mark (see
    /// [`crate::marks::mark_shaped`]), at most [`crate::marks::MAX_MARKS`].
    drawn_marks: Vec<[f32; 4]>,
    /// More marks were drawn than are kept.
    drawn_marks_cut: bool,
    /// What the marks hold of the object pool.
    drawn_marks_held: u64,
    /// The boxes of the drawn paths that are no rule (see [`PageItems::shapes`]), at most
    /// [`MAX_SHAPES`], and whether more were drawn.
    shapes: Vec<[f32; 4]>,
    shapes_cut: bool,
    /// The boxes of the drawn paths that are rules and curves or slanted pieces both (see
    /// [`PageItems::drawings`]), at most [`MAX_SHAPES`], and whether more were drawn.
    drawings: Vec<[f32; 4]>,
    drawings_cut: bool,
    /// The about square rectangles the page fills, in the order drawn, at most
    /// [`crate::ticks::MAX_FILLS`] (see [`crate::ticks::TickInput::fills`]).
    fills: Vec<crate::ticks::Fill>,
    /// For each of `shapes`, whether it is open straight strokes (see
    /// [`crate::ticks::straight_strokes`]): the ink that may prove a tick.
    shape_strokes: Vec<bool>,
    /// The straight strokes the page draws, each from end to end, at most
    /// [`crate::ticks::MAX_STROKES`], and whether more were drawn (see
    /// [`crate::ticks::TickInput::strokes`]).
    strokes: Vec<[f32; 4]>,
    strokes_cut: bool,
    /// The cap height share of the font of each glyph that may tick a box, by the glyph's place
    /// (see [`crate::ticks::glyph_ink`]).
    tick_caps: HashMap<(u32, u32), f32>,
    images_mcid: Vec<Option<u32>>,
    /// The image object of each stencil mask dictionary the walk met, `None` when several
    /// objects share it.
    stencils: HashMap<u128, Option<ObjectIdentifier>>,
    /// Raster image objects by their identity (see [`picture_id`]).
    pictures: &'d mut Pictures,
    page: u32,
    rules: Vec<Rule>,
    /// The rules of boxes shaped like marks ([`crate::marks::mark_shaped`]), held back until
    /// the page's text tells which of them are marks: each with the place in `rules` it was
    /// drawn at and its box. The others go back into `rules` there.
    mark_rules: Vec<(usize, [f32; 4], Rule)>,
    /// Lines were drawn past the cap and are not kept.
    rules_cut: bool,
    open: Vec<Open>,
    marks: &'d [Mark],
    next_mark: usize,
    /// Sequences whose ActualText was not used because they did not match the walk.
    out_of_step: u64,
    /// Sequences of switched-off layers that did not match the walk.
    layers_out_of_step: u64,
    /// The tags the walk gave rewritten switched-off sequences.
    layer_tags: HashSet<u64>,
    fonts: &'d HashMap<u128, FontInfo>,
    origin: Origin<'d>,
    programs: &'d mut Programs,
    /// Fonts whose embedded program did not load and a stand-in is in use.
    stand_ins: HashSet<u128>,
    /// Glyph tables were not read on this page: the copy budget is spent.
    tables_cut: bool,
    stop: &'d dyn Fn() -> bool,
    calls: u64,
    cap: usize,
    /// The key (glyphs and place on the page) of the glyph run drawn last, to read a run that
    /// is filled and then stroked once.
    last: Option<u64>,
    /// The first glyph of that run.
    last_from: usize,
    unmapped: u64,
    unmapped_visible: u64,
    mapped: u64,
    /// Glyphs read through the Adobe Symbol encoding.
    symbol: u64,
    /// What the outlines of a font's glyphs showed so far (see [`crate::barfont`]): a font
    /// with a glyph that is no bars is a text font for the page, one whose runs of bars fit
    /// a code is a barcode font.
    bar_fonts: HashMap<u128, BarFont>,
    /// The outline of each glyph looked at, by font and glyph id.
    bar_outlines: HashMap<(u128, u32), Rc<crate::barfont::Outline>>,
    /// The runs whose glyphs are all bars or spaces, in the order drawn: their glyphs are in
    /// `glyphs` until the page is drawn, when [`TextDevice::take_bars`] decides (at most
    /// [`crate::barfont::MAX_GLYPHS`] glyphs).
    bar_runs: Vec<BarRun>,
    /// Glyphs of `bar_runs`.
    bar_glyphs: usize,
    /// The glyphs of barcodes the page prints with a font: no text, the places of codes.
    bars: Vec<crate::barfont::Placed>,
    /// More glyphs of bars were drawn than are looked at.
    bars_cut: bool,
    /// What `bar_runs` holds of the object pool.
    bars_held: u64,
    /// What `bar_outlines` holds of the object pool.
    outlines_held: u64,
    /// More different glyphs drawn as bars than are kept (see [`MAX_OUTLINES`]), or the
    /// object pool held no more of them: their runs are not read as codes.
    outlines_cut: bool,
    /// The glyphs (first and number) of runs of bars whose outlines were not kept, with
    /// whether an ActualText gives their text: they are no text and are not read as codes.
    bars_unread: Vec<(usize, usize, bool)>,
    /// The Code 128 value each code printed with a font prints, read from the glyphs'
    /// geometry, for the codes that are one.
    bar_texts: Vec<(u32, String)>,
    /// The boxes of the clips in force, innermost last (`None` for one that is no number).
    clips: Vec<Option<[f32; 4]>>,
    /// The values of form fields drawn in `/Tx` marked content: the clip the sequence opened
    /// in and the range of its glyphs (see [`field_boxes`]).
    tx: Vec<(Option<[f32; 4]>, std::ops::Range<usize>)>,
}

/// What the outlines of a font showed (see [`TextDevice::bar_run`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BarFont {
    Text,
    Bars,
}

/// One glyph of bars: its font, id, transform (font units to the page), outline and advance
/// in font units.
struct BarGlyph {
    font: u128,
    id: u32,
    t: Affine,
    outline: Rc<crate::barfont::Outline>,
    advance: Option<f32>,
}

/// A run whose glyphs are all bars or spaces: where its glyphs stand in `TextDevice::glyphs`,
/// the glyphs, whether a glyph's font is named for codes, and whether an ActualText gives its
/// text (then the text stays).
struct BarRun {
    from: usize,
    glyphs: Vec<BarGlyph>,
    named: bool,
    keep: bool,
}

/// What one glyph of [`BarRun`] holds, about.
const BAR_GLYPH_BYTES: u64 = std::mem::size_of::<BarGlyph>() as u64;

/// Different glyph outlines (by font and glyph) a page keeps while it looks for runs of bars,
/// at most: a barcode font draws about a hundred.
const MAX_OUTLINES: usize = 8_192;

/// What one kept outline holds besides its bars, about: the outline and its place in the map.
const OUTLINE_BYTES: u64 = std::mem::size_of::<crate::barfont::Outline>() as u64 + 48;

impl TextDevice<'_> {
    fn tick(&mut self) {
        self.calls += 1;
        if self.calls.is_multiple_of(POLL) && (self.stop)() {
            panic::resume_unwind(Box::new(Abort::Stop));
        }
    }

    /// The text of a glyph from the font's own tables, for an embedded font whose program
    /// loaded. The tables are read once per program and charged to the copy budget.
    fn fallback(&mut self, g: &Glyph<'_>) -> Option<String> {
        let Glyph::Outline(o) = g else {
            return None;
        };
        let key = o.font_cache_key();
        let info = self.fonts.get(&key)?;
        if !info.embedded {
            // The program in use is a stand-in; its tables say nothing about this font.
            return None;
        }
        let program = match self.programs.of_font.get(&key) {
            Some(p) => *p,
            None => {
                let data = o.font_data();
                // A program of another size than the embedded one is a stand-in for a
                // program that did not load.
                let size_in_use = data.as_ref().map(|d| d.data.as_ref().as_ref().len() as u64);
                let p = match (info.program, size_in_use) {
                    (Some((id, size)), Some(used)) if used == size => Some(id),
                    (Some(_), Some(_)) => {
                        self.stand_ins.insert(key);
                        None
                    }
                    // The interpreter gives no program data for this font kind.
                    _ => None,
                };
                self.programs.of_font.insert(key, p);
                if let Some(id) = p
                    && !self.programs.tables.contains_key(&id)
                {
                    let tables = if self.programs.spent {
                        self.tables_cut = true;
                        GlyphNames::default()
                    } else {
                        let cmap = match &info.collection {
                            Some(family) => collection_cmap(&mut self.programs.collections, family),
                            None => None,
                        };
                        let built = o
                            .font_data()
                            .map(|d| GlyphNames::read(d.data.as_ref().as_ref(), cmap.as_deref()))
                            .unwrap_or_default();
                        if self.origin.charge_copy(built.bytes()) {
                            built
                        } else {
                            self.programs.spent = true;
                            self.tables_cut = true;
                            GlyphNames::default()
                        }
                    };
                    self.programs.tables.insert(id, Rc::new(tables));
                }
                p
            }
        };
        let tables = self.programs.tables.get(&program?)?;
        tables.by_gid.get(&o.glyph_id().to_u32()).cloned()
    }

    /// Keeps a glyph with its text. Rezzer's placeholders (U+FDD0 to U+FDEF) are dropped from
    /// it, whatever gave the text (a glyph name, a font table), so a placeholder in the text
    /// is always Rezzer's own.
    /// Keeps the value of a form field that a `/Tx` sequence drew from glyph `from` on, in the
    /// clip `clip` it opened in. At most one entry a glyph: the glyph cap bounds them.
    fn field_value(&mut self, clip: Option<[f32; 4]>, from: usize) {
        let to = self.glyphs.len();
        if to > from {
            self.tx.push((clip, from..to));
        }
    }

    fn push_glyph(&mut self, text: &str, g: Gl) {
        let start = u32::try_from(self.text.len()).unwrap_or(u32::MAX);
        let before = self.text.len();
        if text.contains(crate::marks::is_placeholder) {
            self.text
                .extend(text.chars().filter(|&c| !crate::marks::is_placeholder(c)));
        } else {
            self.text.push_str(text);
        }
        let len = u32::try_from(self.text.len() - before).unwrap_or(0);
        self.glyphs.push(Gl { start, len, ..g });
    }

    /// The glyphs of `run` (drawn with `transform`) when each is bars or a space and at least
    /// one is bars (see [`crate::barfont::outline`]), with whether a font's name says it is a
    /// barcode font. One glyph that is anything else makes its font a text font for the page.
    /// Also whether an outline of the run could not be kept ([`MAX_OUTLINES`] or the object
    /// pool): such a run is not read as a code.
    fn bar_run(
        &mut self,
        run: &GlyphRun<'_, '_>,
        transform: Affine,
    ) -> Option<(Vec<BarGlyph>, bool, bool)> {
        use crate::barfont::Outline;
        let glyphs = run.glyphs();
        let mut seen: Vec<BarGlyph> = Vec::with_capacity(glyphs.len());
        let mut named = false;
        let mut bars = false;
        let mut unkept = false;
        for g in glyphs {
            self.tick();
            let Glyph::Outline(o) = &**g else {
                return None;
            };
            let key = o.font_cache_key();
            if self.bar_fonts.get(&key) == Some(&BarFont::Text) {
                return None;
            }
            let id = o.glyph_id().to_u32();
            let outline = match self.bar_outlines.get(&(key, id)) {
                Some(o) => o.clone(),
                None => {
                    let read = Rc::new(crate::barfont::outline(&o.outline()));
                    // Each outline kept is charged; past the bound or the pool it is looked at
                    // and not kept.
                    let bytes = OUTLINE_BYTES
                        + match &*read {
                            Outline::Bars { bars, .. } => {
                                (bars.len() * std::mem::size_of::<(f64, f64)>()) as u64
                            }
                            _ => 0,
                        };
                    if !self.outlines_cut
                        && self.bar_outlines.len() < MAX_OUTLINES
                        && self.origin.charge_copy(bytes)
                    {
                        self.outlines_held += bytes;
                        self.bar_outlines.insert((key, id), read.clone());
                    } else {
                        self.outlines_cut = true;
                        unkept = true;
                    }
                    read
                }
            };
            match *outline {
                Outline::Other => {
                    self.bar_fonts.insert(key, BarFont::Text);
                    return None;
                }
                Outline::Bars { .. } => bars = true,
                Outline::Empty => {}
            }
            named |= self.fonts.get(&key).is_some_and(|i| i.barcode);
            seen.push(BarGlyph {
                font: key,
                id,
                t: transform * g.transform(),
                outline,
                advance: o.advance_width(),
            });
        }
        bars.then_some((seen, named, unkept))
    }

    /// Keeps the run of bars `run`, if the page may hold its glyphs (in the object pool, a
    /// block at a time, up to [`crate::barfont::MAX_GLYPHS`]); past that its glyphs stay
    /// text and a note says so.
    fn keep_bar_run(&mut self, run: BarRun) {
        let n = run.glyphs.len();
        if self.bars_cut || self.bar_glyphs + n > crate::barfont::MAX_GLYPHS {
            self.bars_cut = true;
            return;
        }
        while (self.bar_glyphs + n) as u64 * BAR_GLYPH_BYTES > self.bars_held {
            if self.origin.reserve_copy(CELL_BLOCK * BAR_GLYPH_BYTES) {
                self.bars_held += CELL_BLOCK * BAR_GLYPH_BYTES;
            } else {
                self.bars_cut = true;
                return;
            }
        }
        self.bar_glyphs += n;
        self.bar_runs.push(run);
    }

    /// Decides, once the page is drawn, which runs of bars print codes, on the evidence of
    /// their shape ([`crate::barfont::bars_fit`]): runs that continue one another along one
    /// baseline (a code shown a glyph or a few at a time) are looked at as one; a font whose
    /// runs fit is a barcode font for the page, and its other runs are taken too. The glyphs
    /// of a code are taken out of the text (unless an ActualText gives it), and kept as the
    /// places of codes with the Code 128 value their bars print, when they print one.
    fn take_bars(&mut self) {
        use crate::barfont::Outline;
        let runs = std::mem::take(&mut self.bar_runs);
        let unread = std::mem::take(&mut self.bars_unread);
        if runs.is_empty() && unread.is_empty() {
            return;
        }
        // Whether the run `b` continues the run `a`: the same size and direction, its first
        // glyph where the last of `a` ends, on its baseline.
        let continues = |a: &BarRun, b: &BarRun| {
            let (Some(x), Some(y)) = (a.glyphs.last(), b.glyphs.first()) else {
                return false;
            };
            let (p, q) = (x.t.as_coeffs(), y.t.as_coeffs());
            let (lp, lq) = (p[0].hypot(p[1]), q[0].hypot(q[1]));
            if lp <= 0.0 || (lp - lq).abs() > 0.02 * lp {
                return false;
            }
            let (dx, dy) = (p[0] / lp, p[1] / lp);
            if (q[0] / lq) * dx + (q[1] / lq) * dy < 0.999 {
                return false;
            }
            let adv = f64::from(x.advance.unwrap_or(0.0));
            let end = (p[4] + p[0] * adv, p[5] + p[1] * adv);
            let d = (q[4] - end.0, q[5] - end.1);
            let size = lp * 1000.0;
            let along = d.0 * dx + d.1 * dy;
            let across = (d.1 * dx - d.0 * dy).abs();
            across <= 0.1 * size && along >= -0.05 * size && along <= 0.6 * size
        };
        let mut groups: Vec<Vec<usize>> = Vec::new();
        for i in 0..runs.len() {
            match groups.last_mut() {
                Some(g) if continues(&runs[*g.last().unwrap_or(&i)], &runs[i]) => g.push(i),
                _ => groups.push(vec![i]),
            }
        }
        let looked = |g: &[usize]| -> Vec<(u32, Affine, &Outline)> {
            g.iter()
                .flat_map(|&i| runs[i].glyphs.iter())
                .map(|b| (b.id, b.t, b.outline.as_ref()))
                .collect()
        };
        // A group of shows that gives no code is looked at show by show.
        let mut split: Vec<Vec<usize>> = Vec::with_capacity(groups.len());
        let mut parts: Vec<Vec<crate::barfont::Part>> = Vec::with_capacity(groups.len());
        for g in groups {
            self.tick();
            let named = |g: &[usize]| g.iter().any(|&i| runs[i].named);
            let found = crate::barfont::code_parts(&looked(&g), named(&g));
            if found.is_empty() && g.len() > 1 {
                for i in g {
                    parts.push(crate::barfont::code_parts(&looked(&[i]), named(&[i])));
                    split.push(vec![i]);
                }
            } else {
                parts.push(found);
                split.push(g);
            }
        }
        let groups = split;
        let mut taken = vec![false; groups.len()];
        // The parts of each group that are codes; a group taken as a run of a barcode font
        // without a part of its own is one code.
        for (k, g) in groups.iter().enumerate() {
            if !parts[k].is_empty() {
                taken[k] = true;
                for &i in g {
                    for b in &runs[i].glyphs {
                        self.bar_fonts.insert(b.font, BarFont::Bars);
                    }
                }
            }
        }
        // The other runs of a font found to be a barcode font are codes too.
        for (k, g) in groups.iter().enumerate() {
            if !taken[k]
                && g.iter().all(|&i| {
                    runs[i]
                        .glyphs
                        .iter()
                        .all(|b| self.bar_fonts.get(&b.font) == Some(&BarFont::Bars))
                })
            {
                taken[k] = true;
            }
        }
        let mut drop_glyph = vec![false; self.glyphs.len()];
        // Runs of bars whose outlines were not kept are no text either (unless an ActualText
        // gives it); a note says they are not read.
        for (from, n, keep) in unread {
            if !keep && let Some(d) = drop_glyph.get_mut(from..from + n) {
                d.fill(true);
            }
        }
        let mut next_code = 0u32;
        for (k, g) in groups.iter().enumerate() {
            if !taken[k] {
                continue;
            }
            let all = looked(g);
            // Each part that is a code is a code of its own; bars past a quiet zone that are
            // no part of one are no text and no code. A group with no part of its own is one
            // code.
            let first = next_code;
            let spans = crate::barfont::glyph_spans(&all);
            let mut code_of = vec![None; all.len()];
            if parts[k].is_empty() {
                if let Some(text) = crate::barfont::code128_text(&all) {
                    self.bar_texts.push((first, text));
                }
                code_of.fill(Some(first));
                next_code += 1;
            } else {
                for part in &parts[k] {
                    let id = next_code;
                    next_code += 1;
                    if let Some(text) = &part.text {
                        self.bar_texts.push((id, text.clone()));
                    }
                    let slack = 0.01 * (part.to - part.from);
                    for (c, span) in code_of.iter_mut().zip(&spans) {
                        if let Some((a, z)) = span
                            && *a >= part.from - slack
                            && *z <= part.to + slack
                        {
                            *c = Some(id);
                        }
                    }
                }
            }
            let mut at = 0;
            for &i in g {
                let run = &runs[i];
                for (j, b) in run.glyphs.iter().enumerate() {
                    let code = code_of.get(at).copied().flatten();
                    at += 1;
                    if !run.keep
                        && let Some(d) = drop_glyph.get_mut(run.from + j)
                    {
                        *d = true;
                    }
                    if let Some(code) = code
                        && let Some((bx, module)) = crate::barfont::place(b.t, &b.outline)
                    {
                        self.bars.push(crate::barfont::Placed {
                            b: bx,
                            module,
                            glyph: b.id,
                            font: b.font,
                            run: code,
                        });
                    }
                }
            }
        }
        // Their glyphs are no text: taken out, and no more counted as read characters.
        let mut k = 0;
        let (text, mut mapped, mut unmapped) = (&self.text, 0u64, 0u64);
        self.glyphs.retain(|g| {
            let out = drop_glyph.get(k).copied().unwrap_or(false);
            k += 1;
            if out {
                let t = &text[g.start as usize..(g.start + g.len) as usize];
                if t == "\u{FFFD}" {
                    unmapped += 1;
                } else if !t.is_empty() {
                    mapped += 1;
                }
            }
            !out
        });
        self.mapped = self.mapped.saturating_sub(mapped);
        self.unmapped = self.unmapped.saturating_sub(unmapped);
        self.unmapped_visible = self.unmapped_visible.saturating_sub(unmapped);
    }
}

/// Puts the rules of boxes shaped like marks (`held`, each with the place in `rules` it was
/// drawn at) back into `rules` at their places, but not those of the boxes `mark` takes for
/// marks.
fn restore_mark_rules(
    rules: &mut Vec<Rule>,
    held: Vec<(usize, [f32; 4], Rule)>,
    mark: impl Fn(&[f32; 4]) -> bool,
) {
    let mut back = held.into_iter().filter(|(_, b, _)| !mark(b)).peekable();
    if back.peek().is_none() {
        return;
    }
    let drawn = std::mem::take(rules);
    rules.reserve(drawn.len());
    for (k, r) in drawn.into_iter().enumerate() {
        while let Some((_, _, h)) = back.next_if(|(at, ..)| *at <= k) {
            rules.push(h);
        }
        rules.push(r);
    }
    rules.extend(back.map(|(_, _, h)| h));
}

/// Whether `b` is one of the marks `used` (sorted by their left side), within float noise:
/// the box of a mark's rule and of its fill are computed from the same points.
fn is_used(used: &[[f32; 4]], b: &[f32; 4]) -> bool {
    const NOISE: f32 = 0.01;
    let first = used.partition_point(|u| u[0] < b[0] - NOISE);
    used[first..]
        .iter()
        .take_while(|u| u[0] <= b[0] + NOISE)
        .any(|u| (0..4).all(|k| (u[k] - b[k]).abs() <= NOISE))
}

/// A filled rectangle at most this many points thick is a rule, not a shaded area.
pub(crate) const THIN: f32 = 2.0;

/// Straight segments shorter than this many points are not rules.
const SHORTEST: f32 = 1.0;

/// Elements a subpath with corner curves may have to be read as a box: four sides and four
/// corners, each corner drawn in up to two curves.
const BOX_ELEMENTS: usize = 16;

/// How far a corner curve of a box may move along each axis, in points; it moves at most a
/// quarter of the box's shorter side too.
const CORNER: f32 = 10.0;

/// A subpath being drawn: its stroked lines held back until it is known whether it is a box
/// with rounded corners, and what that takes.
struct Subpath {
    /// The first points of the subpath (a rectangle has at most five) and how many it has.
    corners: [Point; 5],
    count: usize,
    curved: bool,
    start: Point,
    last: Point,
    closed: bool,
    /// Lines of a stroked subpath not handed on yet; `None` once the subpath is too long to
    /// be a box, and its lines go out as they come.
    held: Option<Vec<Rule>>,
    /// Every straight segment lies along an axis, so far.
    square: bool,
    /// The largest move of a curve, its control points too, along either axis.
    bend: f32,
    lo: Point,
    hi: Point,
}

impl Subpath {
    fn new(p: Point) -> Subpath {
        let mut corners = [Point::ZERO; 5];
        corners[0] = p;
        Subpath {
            corners,
            count: 1,
            curved: false,
            start: p,
            last: p,
            closed: false,
            held: Some(Vec::new()),
            square: true,
            bend: 0.0,
            lo: p,
            hi: p,
        }
    }

    fn reach(&mut self, p: Point) {
        self.lo = Point::new(self.lo.x.min(p.x), self.lo.y.min(p.y));
        self.hi = Point::new(self.hi.x.max(p.x), self.hi.y.max(p.y));
        if self.count < self.corners.len() {
            self.corners[self.count] = p;
        }
        self.count += 1;
        if self.count > BOX_ELEMENTS + 1 {
            self.square = false;
        }
        self.last = p;
    }

    /// The box this subpath draws when it is made of sides along the axes and small corner
    /// curves, and is closed.
    fn rounded_box(&self, stroke: bool) -> Option<Rule> {
        let closed = self.closed
            || !stroke
            || ((self.last.x - self.start.x).abs() <= 0.5
                && (self.last.y - self.start.y).abs() <= 0.5);
        if !self.curved || !self.square || !closed {
            return None;
        }
        let (w, h) = (
            (self.hi.x - self.lo.x) as f32,
            (self.hi.y - self.lo.y) as f32,
        );
        if self.bend > CORNER.min(0.25 * w.min(h)) {
            return None;
        }
        bounds_rule(
            self.lo.x as f32,
            self.lo.y as f32,
            self.hi.x as f32,
            self.hi.y as f32,
        )
    }

    /// Hands on what the subpath draws once it ends.
    fn end(self, stroke: bool, keep: &mut dyn FnMut(Rule, Option<[f32; 4]>)) {
        if let Some(r) = self.rounded_box(stroke) {
            keep(r, None);
            return;
        }
        let corners = &self.corners[..self.count.min(self.corners.len())];
        let four = !self.curved && (4..=5).contains(&self.count);
        // A mark is a separator of a boxed number field, never a rule: neither its fill nor
        // the sides of its stroke (a print run fills and strokes it with a hairline). Whether
        // a box of its shape is one is known once the page's text is: its rules go with it.
        let mark = four
            .then(|| axis_box(corners))
            .flatten()
            .filter(|b| crate::marks::mark_shaped(*b));
        for r in self.held.into_iter().flatten() {
            keep(r, mark);
        }
        if !stroke
            && four
            && let Some(r) = rectangle(corners)
        {
            keep(r, mark);
        }
    }
}

/// The rules a path draws once `transform` maps it into the page box: each straight
/// horizontal or vertical segment of a stroked path is a line, a filled axis-aligned
/// rectangle is a line when thin and a rectangle otherwise. The rules of a box shaped like a
/// mark ([`crate::marks::mark_shaped`]) come with that box, as they are none when it is a
/// mark. A closed subpath of sides along the axes and small corner curves, stroked or
/// filled, is the rectangle of its bounds (a box with rounded corners). Other curves and
/// slanted segments are not rules.
fn rules_of(
    path: &BezPath,
    transform: Affine,
    stroke: bool,
    keep: &mut dyn FnMut(Rule, Option<[f32; 4]>),
) {
    use kurbo::PathEl;
    let segment = |a: Point, b: Point| -> Option<Rule> {
        let (dx, dy) = ((b.x - a.x).abs() as f32, (b.y - a.y).abs() as f32);
        let line = |x0: f64, y0: f64, x1: f64, y1: f64| Rule {
            x0: x0 as f32,
            y0: y0 as f32,
            x1: x1 as f32,
            y1: y1 as f32,
            kind: RuleKind::Line,
        };
        if dy <= 0.5 && dx >= SHORTEST {
            let y = (a.y + b.y) / 2.0;
            Some(line(a.x.min(b.x), y, a.x.max(b.x), y))
        } else if dx <= 0.5 && dy >= SHORTEST {
            let x = (a.x + b.x) / 2.0;
            Some(line(x, a.y.min(b.y), x, a.y.max(b.y)))
        } else {
            None
        }
    };
    // A straight piece from the subpath's last point to `p`.
    let straight = |sub: &mut Subpath, p: Point, keep: &mut dyn FnMut(Rule, Option<[f32; 4]>)| {
        let a = sub.last;
        if (p.x - a.x).abs() > 0.5 && (p.y - a.y).abs() > 0.5 {
            sub.square = false;
        }
        if stroke && let Some(r) = segment(a, p) {
            match sub.held.as_mut() {
                Some(held) if held.len() < BOX_ELEMENTS => held.push(r),
                Some(_) => {
                    // Too long to be a box: what was held goes out, and the rest as it comes.
                    for h in sub.held.take().into_iter().flatten() {
                        keep(h, None);
                    }
                    keep(r, None);
                }
                None => keep(r, None),
            }
        }
    };
    let mut sub: Option<Subpath> = None;
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                if let Some(done) = sub.take() {
                    done.end(stroke, keep);
                }
                sub = Some(Subpath::new(transform * p));
            }
            PathEl::LineTo(p) => {
                let p = transform * p;
                let s = sub.get_or_insert_with(|| Subpath::new(Point::ZERO));
                straight(s, p, keep);
                s.reach(p);
            }
            PathEl::QuadTo(..) | PathEl::CurveTo(..) => {
                // The end point and the control points: a corner curve stays near its corner.
                let (points, n): ([Point; 3], usize) = match *el {
                    PathEl::QuadTo(c, p) => ([c, p, p], 2),
                    PathEl::CurveTo(c1, c2, p) => ([c1, c2, p], 3),
                    _ => unreachable!("a curve"),
                };
                let s = sub.get_or_insert_with(|| Subpath::new(Point::ZERO));
                s.curved = true;
                let a = s.last;
                for q in &points[..n] {
                    let q = transform * *q;
                    s.bend = s
                        .bend
                        .max((q.x - a.x).abs() as f32)
                        .max((q.y - a.y).abs() as f32);
                }
                s.reach(transform * points[n - 1]);
            }
            PathEl::ClosePath => {
                if let Some(s) = sub.as_mut() {
                    let start = s.start;
                    straight(s, start, keep);
                    s.last = start;
                    s.closed = true;
                }
            }
        }
    }
    if let Some(done) = sub {
        done.end(stroke, keep);
    }
}

/// Whether `path` (drawn through `transform`) has a curve or a slanted straight piece: a
/// piece that moves more than half a point along both axes, the bound within which
/// [`rules_of`] takes a piece for one along an axis. Linear in its elements.
fn drawn_path(path: &BezPath, transform: Affine) -> bool {
    use kurbo::PathEl;
    let curved = path
        .elements()
        .iter()
        .any(|el| matches!(el, PathEl::QuadTo(..) | PathEl::CurveTo(..)));
    let mut slanted = false;
    crate::ticks::straight_pieces(path, transform, &mut |[x0, y0, x1, y1]| {
        slanted |= (x1 - x0).abs() > 0.5 && (y1 - y0).abs() > 0.5;
    });
    curved || slanted
}

/// Shapes one page keeps (see [`PageItems::shapes`]): 128 KiB of boxes at most, so they need
/// no share of the object pool. An icon is a handful of paths; a page that draws more paths
/// of curves than this is a drawing (a map, a chart), and what it holds in the cells of a
/// table past them is said as not looked at.
pub(crate) const MAX_SHAPES: usize = 8_192;

/// The box of the points of `path` on the page (the control points of its curves too: a
/// curve lies inside them), `None` for a path without a point.
fn shape_box(path: &BezPath, transform: Affine) -> Option<[f32; 4]> {
    use kurbo::PathEl;
    let mut b: Option<[f64; 4]> = None;
    let mut add = |p: Point| {
        let p = transform * p;
        b = Some(match b {
            Some([x0, y0, x1, y1]) => [x0.min(p.x), y0.min(p.y), x1.max(p.x), y1.max(p.y)],
            None => [p.x, p.y, p.x, p.y],
        });
    };
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) | PathEl::LineTo(p) => add(p),
            PathEl::QuadTo(c, p) => {
                add(c);
                add(p);
            }
            PathEl::CurveTo(c, d, p) => {
                add(c);
                add(d);
                add(p);
            }
            PathEl::ClosePath => {}
        }
    }
    b.map(|b| b.map(|v| v as f32))
}

/// What one kept filled rectangle takes, and how many are reserved at a time.
const CELL_BYTES: u64 = 16;
const CELL_BLOCK: u64 = 8_192;

/// The filled subpaths of `path` that are rectangles with horizontal and vertical sides, as
/// boxes: the modules or bars of a code drawn as paths.
fn cells_of(path: &BezPath, transform: Affine, keep: &mut dyn FnMut([f32; 4])) {
    use kurbo::PathEl;
    let mut points: Vec<Point> = Vec::with_capacity(6);
    let mut plain = true;
    let mut flush = |points: &mut Vec<Point>, plain: bool| {
        if plain
            && (4..=5).contains(&points.len())
            && let Some(b) = axis_box(points)
        {
            keep(b);
        }
        points.clear();
    };
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                flush(&mut points, plain);
                plain = true;
                points.push(transform * p);
            }
            PathEl::LineTo(p) => {
                if points.len() < 6 {
                    points.push(transform * p);
                } else {
                    plain = false;
                }
            }
            PathEl::QuadTo(..) | PathEl::CurveTo(..) => plain = false,
            PathEl::ClosePath => {
                flush(&mut points, plain);
                plain = false;
            }
        }
    }
    flush(&mut points, plain);
}

/// The box of four (or five, the last back at the first) corners whose sides are horizontal
/// and vertical.
fn axis_box(points: &[Point]) -> Option<[f32; 4]> {
    let mut points = points.to_vec();
    if points.len() == 5 {
        let (a, b) = (points[0], points[4]);
        if (a.x - b.x).abs() > 0.01 || (a.y - b.y).abs() > 0.01 {
            return None;
        }
        points.pop();
    }
    for k in 0..4 {
        let (a, b) = (points[k], points[(k + 1) % 4]);
        if (a.x - b.x).abs() > 0.01 && (a.y - b.y).abs() > 0.01 {
            return None;
        }
    }
    let x0 = points.iter().map(|p| p.x).fold(f64::MAX, f64::min);
    let x1 = points.iter().map(|p| p.x).fold(f64::MIN, f64::max);
    let y0 = points.iter().map(|p| p.y).fold(f64::MAX, f64::min);
    let y1 = points.iter().map(|p| p.y).fold(f64::MIN, f64::max);
    (x1 > x0 && y1 > y0 && [x0, y0, x1, y1].iter().all(|v| v.is_finite()))
        .then_some([x0 as f32, y0 as f32, x1 as f32, y1 as f32])
}

/// The rule a filled four-cornered path is when its sides are horizontal and vertical.
fn rectangle(points: &[Point]) -> Option<Rule> {
    let mut points = points.to_vec();
    if points.len() == 5 {
        let (a, b) = (points[0], points[4]);
        if (a.x - b.x).abs() > 0.5 || (a.y - b.y).abs() > 0.5 {
            return None;
        }
        points.pop();
    }
    for k in 0..4 {
        let (a, b) = (points[k], points[(k + 1) % 4]);
        if (a.x - b.x).abs() > 0.5 && (a.y - b.y).abs() > 0.5 {
            return None;
        }
    }
    let x0 = points.iter().map(|p| p.x).fold(f64::MAX, f64::min) as f32;
    let x1 = points.iter().map(|p| p.x).fold(f64::MIN, f64::max) as f32;
    let y0 = points.iter().map(|p| p.y).fold(f64::MAX, f64::min) as f32;
    let y1 = points.iter().map(|p| p.y).fold(f64::MIN, f64::max) as f32;
    bounds_rule(x0, y0, x1, y1)
}

/// The rule an area of these bounds is: a line when it is thin, a rectangle otherwise. A line
/// runs along its longer side: a short dash thin both ways (a dash of a dashed rule) is a line
/// across the page when it is wider than high and down the page when it is higher than wide,
/// so a page turned a quarter reads its dashes as it reads them upright.
fn bounds_rule(x0: f32, y0: f32, x1: f32, y1: f32) -> Option<Rule> {
    let (w, h) = (x1 - x0, y1 - y0);
    if w.max(h) < SHORTEST {
        return None;
    }
    Some(if h <= THIN && (w > THIN || w >= h) {
        let y = (y0 + y1) / 2.0;
        Rule {
            x0,
            y0: y,
            x1,
            y1: y,
            kind: RuleKind::Line,
        }
    } else if w <= THIN {
        let x = (x0 + x1) / 2.0;
        Rule {
            x0: x,
            y0,
            x1: x,
            y1,
            kind: RuleKind::Line,
        }
    } else {
        Rule {
            x0,
            y0,
            x1,
            y1,
            kind: RuleKind::Rect,
        }
    })
}

/// Glyphs of one text show whose font tells no advance (Type3) get the distance to the next
/// glyph along the baseline; the last one gets the advance of the one before it.
fn advances_from_positions(run: &mut [Gl]) {
    for i in 0..run.len() {
        if run[i].adv.is_some() {
            continue;
        }
        let g = run[i];
        let next = run
            .get(i + 1)
            .map(|n| (n.x - g.x) * g.dx + (n.y - g.y) * g.dy);
        run[i].adv = match next {
            Some(d) if d > 0.0 => Some(d),
            _ if i > 0 => run[i - 1].adv,
            _ => None,
        };
    }
}

/// The CID to Unicode table of a CID collection, parsed once.
fn collection_cmap(
    cache: &mut HashMap<Vec<u8>, Option<Rc<CMap>>>,
    family: &CidFamily,
) -> Option<Rc<CMap>> {
    let name = family.ucs2_cmap()?;
    let key = name.to_bytes().to_vec();
    cache
        .entry(key)
        .or_insert_with(|| {
            let data = hayro_cmap::load_embedded(name)?;
            CMap::parse(data, hayro_cmap::load_embedded).map(Rc::new)
        })
        .clone()
}

impl<'a> Device<'a> for TextDevice<'_> {
    fn draw_path(&mut self, path: &BezPath, props: DrawProps<'a>, mode: &DrawMode) {
        self.tick();
        // Lines in a switched-off layer are not on the page.
        if matches!(mode, DrawMode::Invisible) || self.open.iter().any(|o| o.layer.is_some()) {
            return;
        }
        let stroke = !matches!(mode, DrawMode::Fill(_));
        // Modules and bars are solid fills of any color (a code may be orange, or white
        // modules on a dark field): the code pattern decides. Pattern fills and fills that
        // are mostly see-through are not looked at.
        let dark = match &props.paint {
            hayro_interpret::Paint::Color(c) => c.to_rgba().to_rgba8()[3] > 127,
            _ => false,
        };
        // Marks are dark too, and are also cells: a bar of a code can have their shape.
        if !stroke && dark && !(self.cells_cut && self.drawn_marks_cut) {
            let origin = self.origin;
            let (cells, cut, held) = (&mut self.cells, &mut self.cells_cut, &mut self.cells_held);
            let (marks, marks_cut, marks_held) = (
                &mut self.drawn_marks,
                &mut self.drawn_marks_cut,
                &mut self.drawn_marks_held,
            );
            cells_of(path, props.transform, &mut |c| {
                // Cells and marks are held in the object pool, a block at a time, up to their
                // caps.
                let keep = |list: &mut Vec<[f32; 4]>, cut: &mut bool, held: &mut u64, cap| {
                    if list.len() >= cap {
                        *cut = true;
                    } else if list.len() as u64 * CELL_BYTES >= *held {
                        if origin.reserve_copy(CELL_BLOCK * CELL_BYTES) {
                            *held += CELL_BLOCK * CELL_BYTES;
                        } else {
                            *cut = true;
                        }
                    }
                    if !*cut {
                        list.push(c);
                    }
                };
                if !*cut {
                    keep(cells, cut, held, crate::codes::MAX_CELLS);
                }
                if !*marks_cut && crate::marks::mark_shaped(c) {
                    keep(marks, marks_cut, marks_held, crate::marks::MAX_MARKS);
                }
            });
        }
        // The fills of about square rectangles, light or dark, for the look at check boxes: a
        // square whose last fill is dark is a filled square, no box to tick. A square is at
        // most twice as long as high here; the engine looks closer.
        if !stroke || matches!(mode, DrawMode::FillAndStroke(..)) {
            // How dark the fill is on white paper: a pattern or a shading is a shade, no ink.
            let dark = match &props.paint {
                hayro_interpret::Paint::Color(c) => {
                    let [r, g, b, a] = c.to_rgba().to_rgba8();
                    crate::ticks::darkness([r, g, b, a])
                }
                _ => 0.0,
            };
            let fills = &mut self.fills;
            cells_of(path, props.transform, &mut |c| {
                if fills.len() < crate::ticks::MAX_FILLS && crate::ticks::squarish(c) {
                    fills.push(crate::ticks::Fill { b: c, dark });
                }
            });
        }
        let (rules, mark_rules, cap) = (&mut self.rules, &mut self.mark_rules, self.cap);
        let mut cut = false;
        let mut ruled = false;
        rules_of(path, props.transform, stroke, &mut |r, mark| {
            ruled = true;
            if rules.len() + mark_rules.len() >= cap {
                cut = true;
            } else if let Some(b) = mark {
                mark_rules.push((rules.len(), b, r));
            } else {
                rules.push(r);
            }
        });
        self.rules_cut |= cut;
        // A path that is no rule and no rectangle (curves, slanted lines) and puts ink on the
        // page is a shape. A stroke or a fill in pure white or with no opacity at all draws
        // nothing on paper; a pattern does.
        let inked = match &props.paint {
            hayro_interpret::Paint::Color(c) => {
                let [r, g, b, a] = c.to_rgba().to_rgba8();
                a > 0 && (r, g, b) != (255, 255, 255)
            }
            _ => true,
        };
        // The straight strokes, for the look at the marks in check boxes.
        if stroke && inked && !self.strokes_cut {
            let (strokes, cut) = (&mut self.strokes, &mut self.strokes_cut);
            crate::ticks::straight_pieces(path, props.transform, &mut |l| {
                if strokes.len() >= crate::ticks::MAX_STROKES {
                    *cut = true;
                } else {
                    strokes.push(l);
                }
            });
        }
        if !ruled && inked && !self.shapes_cut {
            if self.shapes.len() >= MAX_SHAPES {
                self.shapes_cut = true;
            } else if let Some(b) = shape_box(path, props.transform) {
                self.shapes.push(b);
                self.shape_strokes.push(
                    matches!(mode, DrawMode::Stroke(_)) && crate::ticks::straight_strokes(path),
                );
            }
        }
        // A path with curves or slanted pieces is a drawing even when it also has pieces along
        // the axes, which went to the rules: a stamp drawn with its frame, letters of zigzag
        // strokes or slanted polygons, a signature with a flat flourish.
        if ruled && inked && !self.drawings_cut && drawn_path(path, props.transform) {
            if self.drawings.len() >= MAX_SHAPES {
                self.drawings_cut = true;
            } else if let Some(b) = shape_box(path, props.transform) {
                self.drawings.push(b);
            }
        }
    }

    fn push_clip_path(&mut self, clip: &ClipPath) {
        // The clip's box, for the value of a form field drawn in it (see `field_value`). A
        // stack as deep as the clips the content pushes, which the interpreter bounds.
        let b = kurbo::Shape::bounding_box(&clip.path);
        let b = [b.x0 as f32, b.y0 as f32, b.x1 as f32, b.y1 as f32];
        self.clips
            .push(b.iter().all(|v| v.is_finite()).then_some(b));
        // Every form the interpreter runs starts with a clip; forms can be costly.
        self.calls += 1;
        if (self.stop)() {
            panic::resume_unwind(Box::new(Abort::Stop));
        }
    }

    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode) {
        self.tick();
    }

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, mode: &DrawMode) {
        self.tick();
        let glyphs = run.glyphs();
        let Some(first) = glyphs.first() else {
            return;
        };
        let mut h = DefaultHasher::new();
        glyphs.len().hash(&mut h);
        // The place is the text matrix and the CTM: a print run moves each line with its own
        // `cm` and shows it at the text origin, so two equal lines differ only in the CTM.
        props.transform.as_coeffs().map(f64::to_bits).hash(&mut h);
        first.transform().as_coeffs().map(f64::to_bits).hash(&mut h);
        for g in glyphs {
            match &**g {
                Glyph::Outline(o) => o.glyph_id().to_u32().hash(&mut h),
                Glyph::Type3(t) => t.cache_key().hash(&mut h),
            }
        }
        let key = h.finish();
        if self.last == Some(key) {
            // Fill and stroke of one text show, or the same glyphs drawn twice in one place.
            // A copy drawn a little apart (a fake bold) is kept here and dropped in order.rs.
            // The tags may name the content of the second draw only.
            let mcid = self.open.iter().rev().find_map(|o| o.mcid);
            let same = self.glyphs.get_mut(self.last_from..).unwrap_or_default();
            if mcid.is_some() && same.first().is_some_and(|g| g.mcid.is_none()) {
                same.iter_mut().for_each(|g| g.mcid = mcid);
            }
            return;
        }
        self.last = Some(key);
        self.last_from = self.glyphs.len();
        let layer = self.open.iter().rev().find_map(|o| o.layer);
        let invisible = matches!(mode, DrawMode::Invisible) || layer.is_some();
        // A run whose glyphs are all bars may print a code: whether it does is decided when
        // the page is drawn ([`TextDevice::take_bars`]); until then its glyphs are text.
        let bar_run = if invisible {
            None
        } else {
            self.bar_run(run, props.transform)
        };
        let mcid = self.open.iter().rev().find_map(|o| o.mcid);
        let from = self.glyphs.len();
        for g in glyphs {
            if self.glyphs.len() >= self.cap {
                panic::resume_unwind(Box::new(Abort::Cap));
            }
            if (self.glyphs.len() as u64 + 1).is_multiple_of(POLL) && (self.stop)() {
                panic::resume_unwind(Box::new(Abort::Stop));
            }
            let t = (props.transform * g.transform()).as_coeffs();
            let along = (t[0] * 1000.0, t[1] * 1000.0);
            let up = (t[2] * 1000.0, t[3] * 1000.0);
            let along_len = along.0.hypot(along.1);
            let up_len = up.0.hypot(up.1);
            let size = if up_len > 0.0 { up_len } else { along_len } as f32;
            let (dx, dy) = if along_len > 0.0 {
                ((along.0 / along_len) as f32, (along.1 / along_len) as f32)
            } else {
                (1.0, 0.0)
            };
            let (adv, info) = match &**g {
                Glyph::Outline(o) => {
                    let adv = o
                        .advance_width()
                        .filter(|w| *w > 0.0)
                        .map(|w| (f64::from(w) / 1000.0 * along_len) as f32);
                    (adv, self.fonts.get(&o.font_cache_key()).cloned())
                }
                // A Type3 glyph tells no advance and no font style here.
                Glyph::Type3(_) => (None, None),
            };
            let info = info.unwrap_or_default();
            let mut gl = Gl {
                start: 0,
                len: 0,
                x: t[4] as f32,
                y: t[5] as f32,
                dx,
                dy,
                size,
                adv,
                bold: info.bold,
                italic: info.italic,
                family: info.family,
                mcid,
                invisible,
                layer,
                vertical: info.vertical,
                joined: false,
                head: self.glyphs.len() == from,
                actual: None,
                link: None,
            };
            // ActualText of the outermost sequence that has one replaces the glyphs in it.
            if let Some(o) = self.open.iter_mut().find(|o| o.actual.is_some()) {
                if o.used {
                    gl.joined = true;
                    self.push_glyph("", gl);
                } else {
                    o.used = true;
                    // The text is referred to, not copied.
                    if let Some(a) = o.actual.clone() {
                        gl.actual = u32::try_from(self.actuals.len()).ok();
                        self.actuals.push(a);
                    }
                    self.push_glyph("", gl);
                }
                continue;
            }
            let mut text = g
                .as_unicode()
                .and_then(clean_bf)
                .or_else(|| self.fallback(g));
            if info.symbol
                && let Some(read) = text.as_deref().and_then(symbol_text)
            {
                self.symbol += 1;
                text = Some(read);
            }
            if text.is_none()
                && info.dingbats
                && let Some(tick) = crate::ticks::dingbat_tick(adv, size)
            {
                text = Some(tick.to_string());
            }
            match text {
                Some(t) => {
                    if !invisible {
                        self.mapped += 1;
                    }
                    // At most one entry a glyph: the glyph cap bounds them.
                    if let Some(cap) = info.cap
                        && crate::ticks::is_tick(&t)
                    {
                        self.tick_caps.insert((gl.x.to_bits(), gl.y.to_bits()), cap);
                    }
                    self.push_glyph(&t, gl);
                }
                None => {
                    self.unmapped += 1;
                    if !invisible {
                        self.unmapped_visible += 1;
                    }
                    self.push_glyph("\u{FFFD}", gl);
                }
            }
        }
        advances_from_positions(&mut self.glyphs[from..]);
        if let Some((glyphs, named, unkept)) = bar_run {
            let keep = self.open.iter().any(|o| o.actual.is_some());
            if unkept {
                self.bars_unread
                    .push((from, self.glyphs.len() - from, keep));
            } else {
                self.keep_bar_run(BarRun {
                    from,
                    glyphs,
                    named,
                    keep,
                });
            }
        }
    }

    fn draw_image(&mut self, image: Image<'a, '_>, props: ImageDrawProps<'a>) {
        self.tick();
        // The transform maps the image's pixel grid onto the page.
        let t = props.transform;
        let (w, h) = (f64::from(image.width()), f64::from(image.height()));
        let corners = [
            t * Point::new(0.0, 0.0),
            t * Point::new(w, 0.0),
            t * Point::new(0.0, h),
            t * Point::new(w, h),
        ];
        let xs = corners.map(|p| p.x as f32);
        let ys = corners.map(|p| p.y as f32);
        let min = |v: [f32; 4]| v.into_iter().fold(f32::MAX, f32::min);
        let max = |v: [f32; 4]| v.into_iter().fold(f32::MIN, f32::max);
        self.images.push([min(xs), min(ys), max(xs), max(ys)]);
        self.images_code.push(code_pixels(&image));
        self.images_px.push((image.width(), image.height()));
        let id = picture_id(
            &image,
            &self.stencils,
            self.pictures,
            (self.page, self.images.len()),
        );
        self.images_id.push(id);
        let mcid = self.open.iter().rev().find_map(|o| o.mcid);
        self.images_mcid.push(mcid);
    }

    fn pop_clip(&mut self) {
        self.tick();
        self.clips.pop();
    }

    fn pop_transparency_group(&mut self) {
        self.tick();
    }

    fn begin_marked_content(&mut self, tag: &[u8], mcid: Option<i32>) {
        self.tick();
        // The walk met the sequences in the order the interpreter meets them. A match further
        // on is trusted only with an MCID; otherwise the glyphs are read.
        let want = tag_hash(tag);
        let mut actual = None;
        let mut layer = None;
        let id = |mcid: Option<i32>| mcid.and_then(|m| u32::try_from(m).ok());
        let mut own_id = id(mcid);
        match match_mark(self.marks, self.next_mark, want, mcid) {
            MarkMatch::Found { at, skipped_actual } => {
                let m = &self.marks[at];
                actual = m.actual.clone();
                // A layer comes only from the sequence the walk rewrote, never from a tag
                // that only looks the same.
                layer = m.layer;
                own_id = match m.content {
                    Content::Page => own_id.or(id(m.own_mcid)),
                    Content::Form(id) => Some(id),
                    Content::Unnamed => None,
                };
                self.next_mark = at + 1;
                // The marks passed over are never matched again: their ActualText is not used.
                self.out_of_step += skipped_actual;
            }
            MarkMatch::Refused { actual: true } => self.out_of_step += 1,
            MarkMatch::Refused { actual: false } => {}
            MarkMatch::None => {
                if self.layer_tags.contains(&want) {
                    self.layers_out_of_step += 1;
                }
            }
        }
        let field =
            (tag == b"Tx").then(|| (self.clips.last().copied().flatten(), self.glyphs.len()));
        self.open.push(Open {
            field,
            mcid: own_id,
            layer,
            actual,
            used: false,
        });
    }

    fn end_marked_content(&mut self) {
        self.tick();
        if let Some(Open {
            field: Some((clip, from)),
            ..
        }) = self.open.pop()
        {
            self.field_value(clip, from);
        }
    }
}

/// Whether a font's base name (lowercase, subset prefix removed) is the font Symbol: `symbol`
/// or `symbolmt`, alone or with a style part after a comma or a hyphen (`symbol,bold`,
/// `symbolmt-bold`).
fn is_symbol(name: &str) -> bool {
    let base = name.split([',', '-']).next().unwrap_or(name);
    matches!(base, "symbol" | "symbolmt")
}

/// The text a glyph of the font `Symbol` stands for, when its `text` is one printable ASCII
/// character that the Adobe Symbol encoding reads as another character.
fn symbol_text(text: &str) -> Option<String> {
    let mut chars = text.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return None;
    };
    let code = u8::try_from(c).ok().filter(|b| (0x20..=0x7e).contains(b))?;
    crate::symbol::to_unicode(code)
        .filter(|read| *read != c)
        .map(String::from)
}

/// Marks each glyph with the first of `links` whose box holds the glyph's middle (half its
/// advance along the baseline, a quarter of its size above it), so a run ends where a link
/// does. `x0`, `y0` move the glyphs into the links' user space. The boxes are looked up by
/// height; past [`LINK_WORK`] tests no glyph keeps a link and the result is false. A word
/// that a box edge cuts takes the link whole: the box is drawn around words.
fn link_glyphs(glyphs: &mut [Gl], text: &Texts<'_>, links: &[Link], x0: f64, y0: f64) -> bool {
    let mut order: Vec<usize> = (0..links.len()).collect();
    order.sort_by(|&a, &b| links[a].0[1].total_cmp(&links[b].0[1]));
    let bottoms: Vec<f64> = order.iter().map(|&k| f64::from(links[k].0[1])).collect();
    let tallest = links
        .iter()
        .map(|(b, _)| f64::from(b[3] - b[1]))
        .fold(0.0f64, f64::max);
    let mut work = 0usize;
    for g in glyphs.iter_mut() {
        let size = f64::from(g.size.max(0.1));
        let half = f64::from(g.adv.unwrap_or(g.size.max(0.1) * 0.5)) / 2.0;
        let (dx, dy) = (f64::from(g.dx), f64::from(g.dy));
        let cx = f64::from(g.x) + dx * half - dy * size / 4.0 + x0;
        let cy = f64::from(g.y) + dy * half + dx * size / 4.0 + y0;
        let lo = bottoms.partition_point(|b| *b < cy - tallest);
        let hi = bottoms.partition_point(|b| *b <= cy);
        work = work.saturating_add(hi.saturating_sub(lo));
        if work > LINK_WORK {
            glyphs.iter_mut().for_each(|g| g.link = None);
            return false;
        }
        g.link = order[lo.min(hi)..hi]
            .iter()
            .copied()
            .filter(|&k| {
                let b = &links[k].0;
                cx >= f64::from(b[0])
                    && cx <= f64::from(b[2])
                    && cy >= f64::from(b[1])
                    && cy <= f64::from(b[3])
            })
            .min()
            .and_then(|k| u32::try_from(k).ok());
    }
    // One ActualText span is one unit: its text stands on its first glyph, the others hold
    // none. A link on any glyph of the span goes to all of them.
    let mut k = 0;
    while k < glyphs.len() {
        if glyphs[k].actual.is_none() {
            k += 1;
            continue;
        }
        let mut e = k + 1;
        while e < glyphs.len() && glyphs[e].joined && glyphs[e].actual.is_none() {
            e += 1;
        }
        let span = &mut glyphs[k..e];
        let mut found = span.iter().filter_map(|g| g.link);
        if let Some(first) = found.next()
            && found.all(|l| l == first)
        {
            span.iter_mut().for_each(|g| g.link = Some(first));
        }
        k = e;
    }
    // Words: glyphs with ink that follow each other along one baseline without a gap.
    let ink = |g: &Gl| {
        let t = text.of(g);
        !t.is_empty() && !t.chars().all(char::is_whitespace)
    };
    // `b` stands right after `a` along the baseline.
    let follows = |a: &Gl, b: &Gl| {
        let size = a.size.max(b.size).max(0.1);
        let adv = a.adv.unwrap_or(a.size.max(0.1) * 0.5);
        let (ex, ey) = (a.x + a.dx * adv, a.y + a.dy * adv);
        let along = (b.x - ex) * a.dx + (b.y - ey) * a.dy;
        let across = -(b.x - ex) * a.dy + (b.y - ey) * a.dx;
        (a.dx - b.dx).abs() < 0.01
            && (a.dy - b.dy).abs() < 0.01
            && along.abs() <= 0.15 * size
            && across.abs() <= 0.25 * size
    };
    // Glyphs of one word follow each other in content order, also when a line is drawn from
    // right to left.
    let joins = |a: &Gl, b: &Gl| follows(a, b) || follows(b, a);
    let mut k = 0;
    while k < glyphs.len() {
        if !ink(&glyphs[k]) {
            k += 1;
            continue;
        }
        let mut e = k + 1;
        while e < glyphs.len() && ink(&glyphs[e]) && joins(&glyphs[e - 1], &glyphs[e]) {
            e += 1;
        }
        // A box edge that cuts inside the word: the link grows to the word's edges, but not
        // over punctuation at an edge (a full stop after an address, a bracket before it). A
        // box that ends where letters meet punctuation (an apostrophe, a hyphen) stays.
        let linked: Vec<usize> = (k..e).filter(|&i| glyphs[i].link.is_some()).collect();
        if let (Some(&a), Some(&z)) = (linked.first(), linked.last())
            && linked.iter().all(|&i| glyphs[i].link == glyphs[a].link)
        {
            let link = glyphs[a].link;
            let letter = |g: &Gl| text.of(g).chars().all(char::is_alphanumeric);
            let exact = |inside: usize, outside: usize| {
                letter(&glyphs[inside]) && !letter(&glyphs[outside])
            };
            let mut from = a;
            if a > k && !exact(a, a - 1) {
                from = k;
                while from < a && !letter(&glyphs[from]) {
                    from += 1;
                }
            }
            let mut to = z + 1;
            if z + 1 < e && !exact(z, z + 1) {
                to = e;
                while to > z + 1 && !letter(&glyphs[to - 1]) {
                    to -= 1;
                }
            }
            glyphs[from..to].iter_mut().for_each(|g| g.link = link);
        }
        k = e;
    }
    true
}

/// The targets of the links `glyphs` carry that no run with text carries, each once, in the
/// order of the links. A link's target is cut to 200 characters for the loss.
fn unplaced_links(glyphs: &[Gl], runs: &[Run], links: &[Link]) -> Vec<String> {
    let mut on_glyphs = vec![false; links.len()];
    for g in glyphs {
        if let Some(k) = g.link.and_then(|k| on_glyphs.get_mut(k as usize)) {
            *k = true;
        }
    }
    let placed: HashSet<*const UriTarget> = runs
        .iter()
        .filter(|r| !r.text.trim().is_empty())
        .filter_map(|r| r.uri.as_ref().map(Rc::as_ptr))
        .collect();
    let mut said: HashSet<*const UriTarget> = HashSet::new();
    links
        .iter()
        .zip(on_glyphs)
        .filter(|((_, u), on)| *on && !placed.contains(&Rc::as_ptr(u)))
        .filter(|((_, u), _)| said.insert(Rc::as_ptr(u)))
        .map(|((_, u), _)| u.uri.chars().take(200).collect())
        .collect()
}

/// The frame a page is read in: when most of its `visible` text reads in one other
/// direction, that direction.
fn page_turn<'g>(visible: impl Iterator<Item = &'g Gl>) -> Turn {
    let mut by_dir = [0usize; 4];
    for g in visible {
        if g.vertical {
            continue;
        }
        if let Some(t) = Turn::of(g.dx, g.dy) {
            by_dir[t as usize] += g.len as usize;
        }
    }
    let total: usize = by_dir.iter().sum();
    [Turn::Up, Turn::Half, Turn::Down]
        .into_iter()
        .find(|&t| total > 0 && by_dir[t as usize] * 2 > total)
        .unwrap_or(Turn::None)
}

/// The order that the tags of the file state for the marked content `ids` of page `n`, those of
/// `in_forms` among them: by the elements in tree order and, inside one element, by its own
/// order. Content of an element that holds other elements too shares one place with all that
/// they hold: the tree does not keep how the two follow each other. `listed` keeps the lists
/// of the elements for the later pages.
fn told_order(
    origin: Origin<'_>,
    n: u32,
    in_forms: &[InForm],
    ids: BTreeSet<u32>,
    listed: &mut Listed,
) -> Told {
    let mut told = Told::new();
    let Origin::Canonical(pdf) = origin else {
        return told;
    };
    let Some(tree) = pdf.tagged().then(|| pdf.struct_tree()).flatten() else {
        return told;
    };
    // The ids by the highest element over them that has content of its own.
    let mut held: BTreeMap<usize, BTreeSet<u32>> = BTreeMap::new();
    for id in ids {
        let Some(own) = role_of(pdf, n, in_forms, id) else {
            continue;
        };
        let mut top = own;
        let mut at = Some(own);
        // The tree has no loops: a parent stands before its children.
        while let Some(e) = at.and_then(|e| tree.elems.get(e)) {
            crate::work::add(1);
            if !e.mcids.is_empty() {
                top = at.unwrap_or(top);
            }
            at = e.parent.filter(|p| at.is_some_and(|e| *p < e));
        }
        held.entry(top).or_default().insert(id);
    }
    let mut place = 0u32;
    for (e, ids) in held {
        let elem = &tree.elems[e];
        if elem.children.is_empty() {
            // An element lists the numbers of its content. One that the page and a form, or two
            // forms, both show in it stands for neither: it has no place.
            let mut by_number: HashMap<u32, Option<u32>> = HashMap::new();
            for id in ids {
                let of_form = id.checked_sub(IN_FORM);
                let form = of_form.and_then(|at| in_forms.get(at as usize));
                by_number
                    .entry(form.map_or(id, |f| f.number))
                    .and_modify(|one| *one = None)
                    .or_insert(Some(id));
            }
            let numbers: HashSet<u32> = by_number.keys().copied().collect();
            let places = listed.places(tree, e, &numbers, n);
            let place_of = |(m, id): (&u32, &Option<u32>)| Some((places.get(m)?.1, (*id)?));
            let mut in_order: Vec<(usize, u32)> = by_number.iter().filter_map(place_of).collect();
            in_order.sort_unstable();
            for (_, id) in in_order {
                told.entry(id).or_insert(place);
                place += 1;
            }
        } else {
            told.extend(ids.into_iter().map(|id| (id, place)));
            place += 1;
        }
    }
    told
}

/// From the glyphs of a page to its items. Coordinates are already in the visible page box;
/// `x0`, `y0` move user space links into it; `width` and `height` are its size.
#[allow(clippy::too_many_arguments)]
fn lay_out(
    page: u32,
    glyphs: &[Gl],
    text: &Texts<'_>,
    links: &[Link],
    (x0, y0, width, height): (f64, f64, f32, f32),
    layers: &[String],
    boxes: &[[f32; 4]],
    rules: &[Rule],
    told: &dyn Fn() -> Told,
) -> PageItems {
    let mut by_layer: Vec<Vec<Gl>> = vec![Vec::new(); layers.len()];
    let mut rest: Vec<Gl> = Vec::with_capacity(glyphs.len());
    for g in glyphs {
        match g.layer {
            Some(k) if k < by_layer.len() => by_layer[k].push(*g),
            _ => rest.push(*g),
        }
    }
    let glyphs = &rest[..];
    let (mut visible, hidden): (Vec<Gl>, Vec<Gl>) = glyphs.iter().partition(|g| !g.invisible);
    let turn = page_turn(visible.iter());
    let mut items = PageItems {
        page,
        turned: turn != Turn::None,
        turn,
        ..PageItems::default()
    };
    // Links are matched glyph by glyph in the page's own frame, along each glyph's
    // direction, so a turned frame does not change which words they cover.
    if !links.is_empty() {
        items.links_cut = !link_glyphs(&mut visible, text, links, x0, y0);
    }
    let linked = !items.links_cut && !links.is_empty();
    let order = |told: &Told| runs_in(page, &visible, text, turn, links, boxes, rules, told);
    let mut ordered = order(&Told::new());
    // The tags are asked only where the words had to say how two columns go on: on most pages
    // of tagged files they need not be read here.
    if ordered.ties + ordered.joined > 0 {
        let told = told();
        if !told.is_empty() {
            ordered = order(&told);
        }
    }
    (items.runs, items.boxes_unused) = (ordered.runs, ordered.boxes_unused);
    items.ties = ordered.ties;
    if linked {
        for uri in unplaced_links(&visible, &items.runs, links) {
            items.notes.push(Note::Unsupported(format!(
                "a URI link on page {page} to {uri} is not placed on its words: its glyphs \
                 are in no run with text"
            )));
        }
    }
    items.invisible = runs_of(page, &hidden, text, turn, links);
    for (name, list) in layers.iter().zip(&by_layer) {
        if !list.is_empty() {
            items
                .hidden_layers
                .push((name.clone(), runs_of(page, list, text, turn, links)));
        }
    }
    // A turned frame is moved so the page lies between 0 and its turned size, as the page
    // box does: running headers and footers are found by height there.
    let (sx, sy) = turn.shift(width, height);
    // The boxes the runs were read in, in the same frame as the runs.
    if items.boxes_unused.is_none() {
        items.boxes = boxes
            .iter()
            .map(|b| {
                let (a, c) = (turn.apply(b[0], b[1]), turn.apply(b[2], b[3]));
                [
                    a.0.min(c.0) + sx,
                    a.1.min(c.1) + sy,
                    a.0.max(c.0) + sx,
                    a.1.max(c.1) + sy,
                ]
            })
            .collect();
    }
    if (sx, sy) != (0.0, 0.0) {
        let runs = items
            .runs
            .iter_mut()
            .chain(items.invisible.iter_mut())
            .chain(
                items
                    .hidden_layers
                    .iter_mut()
                    .flat_map(|(_, l)| l.iter_mut()),
            );
        for r in runs {
            r.x += sx;
            r.y += sy;
            for g in r.gaps.iter_mut() {
                g.from += sx;
                g.to += sx;
            }
        }
    }
    if items.runs.is_empty() && !items.invisible.is_empty() {
        // A page that is only an invisible text layer.
        let mut lines: Vec<String> = Vec::new();
        let mut last = None;
        for r in std::mem::take(&mut items.invisible) {
            if last == Some(r.line) {
                if let Some(l) = lines.last_mut() {
                    l.push_str(&r.text);
                }
            } else {
                lines.push(r.text.trim_start().to_string());
            }
            last = Some(r.line);
        }
        items.hidden_layer = lines
            .into_iter()
            .map(|l| l.trim_end().to_string())
            .filter(|l| !l.is_empty())
            .collect();
    }
    items
}

/// Pages that need OCR or a look at the picture, with the reasons. Only `pages` are read.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn needs_ocr(
    pdf: &Pdf,
    pages: &[u32],
    caps: Caps,
    stop: &dyn Fn() -> bool,
) -> Vec<(u32, Vec<String>)> {
    let found = self::pages(pdf, pages, &[], &Marked::new(), &Widgets::new(), caps, stop);
    let sizes: HashMap<u32, (f32, f32)> = pdf
        .pages(stop)
        .into_iter()
        .map(|p| (p.number, (p.width, p.height)))
        .collect();
    found
        .pages
        .iter()
        .filter_map(|items| {
            let (w, h) = sizes.get(&items.page).copied()?;
            let reasons = ocr_reasons(items, w, h);
            (!reasons.is_empty()).then_some((items.page, reasons))
        })
        .collect()
}

/// Why a page needs OCR: no text but pictures over half of it, glyphs that all lack a
/// Unicode mapping, or only invisible text over a picture (an OCR layer).
pub(crate) fn ocr_reasons(items: &PageItems, width: f32, height: f32) -> Vec<String> {
    let area = (width * height).max(1.0);
    let covered: f32 = items
        .images
        .iter()
        .map(|b| {
            let w = (b[2].min(width) - b[0].max(0.0)).max(0.0);
            let h = (b[3].min(height) - b[1].max(0.0)).max(0.0);
            w * h
        })
        .sum::<f32>()
        .min(area);
    let picture = covered / area > 0.5;
    let mut reasons = Vec::new();
    let visible_text = items.mapped > 0;
    let invisible_text = !items.hidden_layer.is_empty() || !items.invisible.is_empty();
    if !visible_text && !invisible_text && picture {
        reasons.push("no text layer: a picture covers most of the page".to_string());
    }
    if items.mapped == 0 && items.unmapped_visible > 0 {
        reasons.push("the glyphs on the page have no Unicode mapping".to_string());
    }
    if !visible_text && invisible_text && picture {
        reasons.push("only an invisible text layer over a picture".to_string());
    }
    reasons
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Glyphs of `words` (text, x, monospaced) on one baseline at 10 points, 6 points each,
    /// and their text.
    fn line_glyphs(words: &[(&str, f32, bool)]) -> (Vec<Gl>, String) {
        let mut text = String::new();
        let mut out = Vec::new();
        for &(word, x, mono) in words {
            for (k, c) in word.chars().enumerate() {
                let start = text.len() as u32;
                text.push(c);
                out.push(Gl {
                    start,
                    len: c.len_utf8() as u32,
                    x: x + 6.0 * k as f32,
                    y: 700.0,
                    dx: 1.0,
                    dy: 0.0,
                    size: 10.0,
                    adv: Some(6.0),
                    bold: false,
                    italic: false,
                    family: if mono { MONOSPACED | 1 } else { 2 },
                    mcid: None,
                    invisible: false,
                    layer: None,
                    vertical: false,
                    joined: false,
                    head: false,
                    actual: None,
                    link: None,
                });
            }
        }
        (out, text)
    }

    fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> crate::tables::Rule {
        crate::tables::Rule {
            x0,
            y0,
            x1,
            y1,
            kind: crate::tables::RuleKind::Rect,
        }
    }

    #[test]
    fn the_background_of_code_in_a_line_of_text_is_no_box() {
        let look = |glyphs: &[Gl], texts: &Texts<'_>, rules: &[crate::tables::Rule]| {
            let (found, short) = code_backgrounds(glyphs, texts, rules, &|| false);
            assert!(!short);
            found
        };
        // `see` then the code `key_name` from 100 on a box that pads it by 1.5 points.
        let (glyphs, text) = line_glyphs(&[("see", 76.0, false), ("key_name", 100.0, true)]);
        let texts = Texts {
            text: &text,
            actuals: &[],
        };
        let boxed = |h: f32| rect(98.5, 697.5, 149.5, 697.5 + h);
        // A box a line tall: a background, with its side drawn as a bar of its own.
        let side = crate::tables::Rule {
            kind: crate::tables::RuleKind::Line,
            ..rect(98.5, 697.5, 149.5, 698.0)
        };
        let found = look(&glyphs, &texts, &[boxed(12.0), side]);
        assert_eq!(found, [true, true]);
        // A bar off the box: within BOX_SIDE of the code's size a side of it, further off a
        // rule of its own (the code is set at 10).
        let off = |by: f32| crate::tables::Rule {
            kind: crate::tables::RuleKind::Line,
            ..rect(98.5, 697.5 - by, 149.5, 698.0 - by)
        };
        let reach = BOX_SIDE * 10.0;
        let found = look(&glyphs, &texts, &[boxed(12.0), off(reach * 0.8)]);
        assert_eq!(found, [true, true]);
        let found = look(&glyphs, &texts, &[boxed(12.0), off(reach * 1.5)]);
        assert_eq!(found, [true, false]);
        // Taller than SPAN_BOX_LINES sizes: a box of its own.
        let tall = 10.0 * SPAN_BOX_LINES * 1.1;
        assert_eq!(look(&glyphs, &texts, &[boxed(tall)]), [false]);
        let near = 10.0 * SPAN_BOX_LINES * 0.9;
        assert_eq!(look(&glyphs, &texts, &[boxed(near)]), [true]);
        // A comma of the text right after the code, from 148 to 154: in the box when the box
        // ends less than IN_BOX_TIE of its size before the comma's end, and then the box holds
        // more than code; further before it, the comma stands beside the box.
        let (glyphs, text) = line_glyphs(&[
            ("see", 76.0, false),
            ("key_name", 100.0, true),
            (",", 148.0, false),
        ]);
        let texts = Texts {
            text: &text,
            actuals: &[],
        };
        let narrow = |by: f32| rect(98.5, 697.5, 154.0 - by, 709.5);
        let tie = 10.0 * IN_BOX_TIE;
        assert_eq!(look(&glyphs, &texts, &[narrow(tie * 0.8)]), [false]);
        assert_eq!(look(&glyphs, &texts, &[narrow(tie * 1.5)]), [true]);
        // After a label that ends in a colon: a form's field.
        let (glyphs, text) = line_glyphs(&[("Name:", 64.0, false), ("key_name", 100.0, true)]);
        let texts = Texts {
            text: &text,
            actuals: &[],
        };
        assert_eq!(look(&glyphs, &texts, &[boxed(12.0)]), [false]);
        // A cell gap from the text: a form's value in its box.
        let (glyphs, text) = line_glyphs(&[("see", 40.0, false), ("key_name", 100.0, true)]);
        let texts = Texts {
            text: &text,
            actuals: &[],
        };
        assert_eq!(look(&glyphs, &texts, &[boxed(12.0)]), [false]);
        // Code on two baselines in one box: no background of one line.
        let (mut glyphs, text) = line_glyphs(&[("see", 76.0, false), ("key_name", 100.0, true)]);
        glyphs[5].y += 10.0 * ONE_BASELINE * 1.5;
        let texts = Texts {
            text: &text,
            actuals: &[],
        };
        assert_eq!(look(&glyphs, &texts, &[boxed(12.0)]), [false]);
        glyphs[5].y = 700.0 + 10.0 * ONE_BASELINE * 0.5;
        assert_eq!(look(&glyphs, &texts, &[boxed(12.0)]), [true]);
    }

    #[test]
    fn the_look_for_backgrounds_stops_past_background_work_steps() {
        // `n` glyphs of the face, each on a baseline of its own within a tenth of a point, under
        // `n` boxes over all of them: each box walks every baseline in its three looks (in it,
        // beside it, before it), about 3 n * n steps against a bound of BACKGROUND_WORK * 2n, so
        // the look stops short from about n = 2 * BACKGROUND_WORK / 3 on.
        let short = |n: usize| {
            let word = "k".repeat(n);
            let (mut glyphs, text) = line_glyphs(&[(word.as_str(), 100.0, true)]);
            for (k, g) in glyphs.iter_mut().enumerate() {
                g.x = 100.0;
                g.y = 700.0 + 0.1 * k as f32 / n as f32;
            }
            let texts = Texts {
                text: &text,
                actuals: &[],
            };
            let boxes = vec![rect(98.0, 699.0, 108.0, 711.0); n];
            code_backgrounds(&glyphs, &texts, &boxes, &|| false).1
        };
        let even = 2 * BACKGROUND_WORK as usize / 3;
        assert!(!short(even / 3));
        assert!(short(even * 3));
    }

    #[test]
    fn the_look_for_backgrounds_stops_at_its_bound_and_says_so() {
        let (glyphs, text) = line_glyphs(&[("see", 76.0, false), ("key_name", 100.0, true)]);
        let texts = Texts {
            text: &text,
            actuals: &[],
        };
        let boxed = rect(98.5, 697.5, 149.5, 709.5);
        let (found, short) = code_backgrounds(&glyphs, &texts, &[boxed], &|| true);
        assert!(short);
        assert_eq!(found, [false]);
    }

    #[test]
    fn a_cid_font_is_monospaced_by_its_widths_with_enough_glyphs() {
        use WItem::{List, Number};
        let n = SAME_CID_WIDTHS as f32;
        // `first last w` and `first [w ...]` of one width, enough glyphs: monospaced.
        assert!(same_cid_widths(&[
            Number(3.0),
            Number(3.0 + n - 3.0),
            Number(600.0),
            Number(40.0),
            List(vec![600.0, 600.0, 0.0]),
        ]));
        // One glyph fewer: a subset of digits and signs may share one width.
        assert!(!same_cid_widths(&[
            Number(3.0),
            Number(3.0 + n - 4.0),
            Number(600.0),
            Number(40.0),
            List(vec![600.0, 600.0]),
        ]));
        // One other width among many: proportional.
        let mut list = vec![600.0; 2 * SAME_CID_WIDTHS];
        list.push(500.0);
        assert!(!same_cid_widths(&[Number(1.0), List(list)]));
        // A fault in the array ends it.
        assert!(!same_cid_widths(&[Number(1.0), WItem::Other]));
    }

    #[test]
    fn the_family_of_a_name_never_has_the_bit_of_a_monospaced_face() {
        for name in ["helvetica", "courier", "notosans", "x", "zz-top"] {
            assert!(!is_monospaced(family_of(name)), "{name}");
            assert_ne!(family_of(name), 0, "{name}");
        }
    }

    #[test]
    fn a_link_on_glyphs_but_on_no_run_is_named() {
        let a = UriTarget::new("https://example.org/a");
        let b = UriTarget::new("https://example.org/b");
        let links: Vec<Link> = vec![([0.0; 4], a.clone()), ([0.0; 4], b.clone())];
        let glyph = |link: Option<u32>| Gl {
            start: 0,
            len: 0,
            x: 0.0,
            y: 0.0,
            dx: 1.0,
            dy: 0.0,
            size: 10.0,
            adv: None,
            bold: false,
            italic: false,
            family: 0,
            mcid: None,
            invisible: false,
            layer: None,
            vertical: false,
            joined: false,
            head: false,
            actual: None,
            link,
        };
        let run = |text: &str, uri: Option<Rc<UriTarget>>| Run {
            page: 1,
            text: text.into(),
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 10.0,
            size: 10.0,
            bold: false,
            italic: false,
            family: 0,
            mcid: None,
            uri,
            line: 0,
            off_axis: false,
            note: false,
            gaps: crate::layout::Gaps::default(),
        };
        // Link 0 is on a run with text; link 1 only on a run of white space.
        let glyphs = [glyph(Some(0)), glyph(Some(1)), glyph(None)];
        let runs = [run("word", Some(a)), run(" ", Some(b))];
        assert_eq!(
            unplaced_links(&glyphs, &runs, &links),
            ["https://example.org/b"]
        );
    }
    use crate::fixtures::{Page as FixturePage, pdf, show};

    fn open(bytes: &[u8]) -> Pdf {
        Pdf::open(bytes, None, &pdfparts::Limits::default(), &|| false).expect("opens")
    }

    /// The places the tags state: by the tree, not by the numbers of the content. All that an
    /// element with content of its own holds shares its place, and content that no element
    /// names has none. A file without tags states nothing.
    #[test]
    fn the_tags_state_an_order_by_the_tree() {
        let file = |marked: bool| {
            let mut b = crate::fixtures::Builder::default();
            let catalog = b.reserve();
            let tree = b.reserve();
            let page = b.reserve();
            let root = b.reserve();
            let (one, two, inner) = (b.reserve(), b.reserve(), b.reserve());
            let next = b.reserve();
            b.set(
                next,
                format!("<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] >>"),
            );
            let content = b.stream("", b"");
            b.set(
                page,
                format!(
                    "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] \
                     /StructParents 0 /Contents {content} 0 R >>"
                ),
            );
            b.set(
                tree,
                format!("<< /Type /Pages /Kids [{page} 0 R {next} 0 R] /Count 2 >>"),
            );
            // Paragraph `one` holds 4 and 3, after the number 3 of the next page; `two` holds
            // 0, an element with 1, and 2.
            b.set(
                root,
                format!(
                    "<< /Type /StructTreeRoot /K [{one} 0 R {two} 0 R] /ParentTree << /Nums \
                     [0 [{two} 0 R {inner} 0 R {two} 0 R {one} 0 R {one} 0 R]] >> >>"
                ),
            );
            let elem = |up: u32, kind: &str, kids: String| {
                format!("<< /Type /StructElem /S /{kind} /P {up} 0 R /Pg {page} 0 R /K {kids} >>")
            };
            let later = format!("<< /Type /MCR /Pg {next} 0 R /MCID 3 >>");
            b.set(one, elem(root, "P", format!("[{later} 4 3]")));
            b.set(two, elem(root, "P", format!("[0 {inner} 0 R 2]")));
            b.set(inner, elem(two, "Span", "1".into()));
            let tags = if marked {
                format!("/MarkInfo << /Marked true >> /StructTreeRoot {root} 0 R")
            } else {
                String::new()
            };
            b.set(
                catalog,
                format!("<< /Type /Catalog /Pages {tree} 0 R {tags} >>"),
            );
            open(&b.finish(catalog))
        };
        let pdf = file(true);
        let told = told_order(
            Origin::Canonical(&pdf),
            1,
            &[],
            (0..6).collect(),
            &mut Listed::default(),
        );
        let mut places: Vec<(u32, u32)> = told.into_iter().collect();
        places.sort_unstable();
        assert_eq!(places, [(0, 2), (1, 2), (2, 2), (3, 1), (4, 0)]);
        // Paragraph `one` holds content of a form by its number too: in the order of the
        // element, and with no place for a number that the page and the form both show.
        let form = |number| InForm { number, elem: 0 };
        let in_forms = [form(4), form(3)];
        for (ids, want) in [
            (
                [IN_FORM + 1, IN_FORM].as_slice(),
                [(IN_FORM, 0), (IN_FORM + 1, 1)].as_slice(),
            ),
            (&[3, IN_FORM], &[(3, 1), (IN_FORM, 0)]),
            (&[3, 4, IN_FORM], &[(3, 0)]),
        ] {
            let ids = ids.iter().copied().collect();
            let told = told_order(
                Origin::Canonical(&pdf),
                1,
                &in_forms,
                ids,
                &mut Listed::default(),
            );
            let mut places: Vec<(u32, u32)> = told.into_iter().collect();
            places.sort_unstable();
            assert_eq!(places, want);
        }
        let plain = file(false);
        assert!(
            told_order(
                Origin::Canonical(&plain),
                1,
                &[],
                (0..6).collect(),
                &mut Listed::default()
            )
            .is_empty()
        );
    }

    fn corpus(name: &str) -> Pdf {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../tests/corpus/pdf")
            .join(name);
        open(&std::fs::read(path).expect("corpus file"))
    }

    const CAPS: Caps = Caps {
        max_items: 2_000_000,
        max_glyphs: 1_000_000,
        max_kept: 1 << 30,
    };

    /// The rules of page 1 of a file whose page draws `content`, with `/Fm1` a form that
    /// draws `form`.
    fn rules_of_page(content: &str, form: &str, caps: Caps) -> PageItems {
        let mut b = crate::fixtures::Builder::default();
        let catalog = b.reserve();
        let tree = b.reserve();
        let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
        let fm = b.stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 595 842]",
            form.as_bytes(),
        );
        let cs = b.stream("", content.as_bytes());
        let kid = b.add(format!(
            "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] \
             /Resources << /Font << /F1 {font} 0 R >> /XObject << /Fm1 {fm} 0 R >> >> \
             /Contents {cs} 0 R >>"
        ));
        b.set(
            tree,
            format!("<< /Type /Pages /Kids [{kid} 0 R] /Count 1 >>"),
        );
        b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
        let pdf = open(&b.finish(catalog));
        let mut found = pages(
            &pdf,
            &[1],
            &pdf.links(),
            &Marked::new(),
            &Widgets::new(),
            caps,
            &|| false,
        );
        assert!(found.failed.is_empty(), "{:?}", found.failed);
        found.pages.remove(0)
    }

    #[test]
    fn rules_from_content_stream() {
        let items = rules_of_page(
            "q 2 0 0 2 0 0 cm 10 10 100 50 re S 100 350 m 250 350 l S Q \
             q 1 0 0 1 20 0 cm /Fm1 Do Q BT /F1 12 Tf 72 780 Td (Text) Tj ET",
            "50 100 200 0.5 re f 60 300 m 60 400 l S 80 500 m 150 560 l S",
            CAPS,
        );
        let line = |x0: f32, y0: f32, x1: f32, y1: f32| (x0, y0, x1, y1, RuleKind::Line);
        let mut got: Vec<(f32, f32, f32, f32, RuleKind)> = items
            .rules
            .iter()
            .map(|r| {
                let k = |v: f32| (v * 4.0).round() / 4.0;
                (k(r.x0), k(r.y0), k(r.x1), k(r.y1), r.kind)
            })
            .collect();
        got.sort_by(|a, b| a.partial_cmp(b).expect("numbers"));
        let mut want = vec![
            // The rectangle stroked under a scale of two: its four sides.
            line(20.0, 20.0, 220.0, 20.0),
            line(220.0, 20.0, 220.0, 120.0),
            line(20.0, 120.0, 220.0, 120.0),
            line(20.0, 20.0, 20.0, 120.0),
            line(200.0, 700.0, 500.0, 700.0),
            // In the form, moved 20 points: a thin filled bar and a stroked line. The slanted
            // line is no rule.
            line(70.0, 100.25, 270.0, 100.25),
            line(80.0, 300.0, 80.0, 400.0),
        ];
        want.sort_by(|a, b| a.partial_cmp(b).expect("numbers"));
        assert_eq!(got, want);
        assert_eq!(
            items
                .runs
                .iter()
                .map(|r| r.text.as_str())
                .collect::<String>(),
            "Text"
        );
    }

    /// A dash thin both ways is a line along its longer side, upright or turned a quarter:
    /// the dashes of a rule on a turned page read as they read upright.
    #[test]
    fn a_thin_dash_runs_along_its_longer_side() {
        let flat = bounds_rule(100.0, 200.0, 101.08, 200.5).expect("a rule");
        assert_eq!((flat.y0, flat.y1), (200.25, 200.25));
        assert!((flat.x1 - flat.x0 - 1.08).abs() < 1e-4);
        let upright = bounds_rule(100.0, 200.0, 100.5, 201.08).expect("a rule");
        assert_eq!((upright.x0, upright.x1), (100.25, 100.25));
        assert!((upright.y1 - upright.y0 - 1.08).abs() < 1e-4);
        assert_eq!(upright.kind, RuleKind::Line);
        // Longer than thin one way: a line that way, whichever is higher.
        let long = bounds_rule(100.0, 200.0, 101.5, 210.0).expect("a rule");
        assert_eq!((long.x0, long.x1), (100.75, 100.75));
        assert!(bounds_rule(100.0, 200.0, 100.5, 200.9).is_none());
    }

    /// A separator drawn as a mark (0.24 by 2 points, or a little taller) is no rule; its
    /// rules come with its box, as whether it is a mark is known with the page's text.
    #[test]
    fn mark_rules_come_with_their_box() {
        use kurbo::Shape;
        let drawn = |path: &kurbo::BezPath, stroke: bool| {
            let mut rules = Vec::new();
            rules_of(path, Affine::IDENTITY, stroke, &mut |r, b| {
                rules.push((r, b))
            });
            rules
        };
        for h in [2.0, 2.05] {
            let path = kurbo::Rect::new(100.0, 700.0, 100.24, 700.0 + h).to_path(0.1);
            let rules = drawn(&path, false);
            assert!(
                !rules.is_empty() && rules.iter().all(|(_, b)| b.is_some()),
                "{h}: {rules:?}"
            );
        }
        // A mark drawn as four lines and a close, filled and then stroked with a hairline
        // (`B*`): both passes give the same box.
        let mut path = kurbo::BezPath::new();
        path.move_to((100.24, 702.16));
        path.line_to((100.0, 702.16));
        path.line_to((100.0, 700.0));
        path.line_to((100.24, 700.0));
        path.close_path();
        for stroke in [false, true] {
            let rules = drawn(&path, stroke);
            assert!(
                rules
                    .iter()
                    .all(|(_, b)| *b == Some([100.0, 700.0, 100.24, 702.16])),
                "{stroke}: {rules:?}"
            );
        }
        // A box of another shape gives its rules on their own.
        let path = kurbo::Rect::new(100.0, 700.0, 101.0, 701.5).to_path(0.1);
        assert!(drawn(&path, false).iter().all(|(_, b)| b.is_none()));
    }

    /// On a page of 9.5 point digits a mark of 2 points is no rule, and a bar of the same
    /// width 20 points long is one; with digits of 4 points, a bar of 2 points is a rule too.
    #[test]
    fn marks_are_measured_by_the_page_text() {
        let digits = |size: f32| format!("BT /F1 {size} Tf 300 500 Td (123456) Tj ET\n");
        let bars = "0 0 0 rg 0 w 100 700 0.24 2 re B 200 700 0.24 20 re f\n";
        let items = rules_of_page(&(digits(9.5) + bars), "", CAPS);
        assert_eq!(items.rules.len(), 1, "{:?}", items.rules);
        assert!((items.rules[0].y1 - items.rules[0].y0 - 20.0).abs() < 0.01);
        let items = rules_of_page(&(digits(4.0) + bars), "", CAPS);
        assert!(
            items.rules.iter().any(|r| (r.y1 - r.y0 - 2.0).abs() < 0.01),
            "{:?}",
            items.rules
        );
    }

    #[test]
    fn a_filled_box_is_a_rectangle_rule() {
        let items = rules_of_page("1 0 0 rg 100 100 50 30 re f", "", CAPS);
        assert_eq!(
            items.rules,
            [Rule {
                x0: 100.0,
                y0: 100.0,
                x1: 150.0,
                y1: 130.0,
                kind: RuleKind::Rect
            }]
        );
    }

    #[test]
    fn a_rounded_box_is_a_rectangle_rule() {
        // Stroked and filled boxes with corner curves of 10 points: each is one rectangle.
        // A circle and a box whose corners move more than a quarter of its short side are
        // not.
        let rounded = |x0: f32, y0: f32, x1: f32, y1: f32, r: f32, op: &str| {
            let k = 0.552 * r;
            format!(
                "{a} {y0} m {b} {y0} l {c} {y0} {x1} {d} {x1} {e} c {x1} {f} l {x1} {g} {c} {y1} \
                 {b} {y1} c {a} {y1} l {h} {y1} {x0} {g} {x0} {f} c {x0} {e} l {x0} {d} {h} {y0} \
                 {a} {y0} c h {op} ",
                a = x0 + r,
                b = x1 - r,
                c = x1 - r + k,
                d = y0 + r - k,
                e = y0 + r,
                f = y1 - r,
                g = y1 - r + k,
                h = x0 + r - k,
            )
        };
        let content = rounded(40.0, 600.0, 240.0, 720.0, 10.0, "S")
            + &rounded(300.0, 600.0, 520.0, 720.0, 10.0, "f")
            + &rounded(100.0, 100.0, 120.0, 120.0, 10.0, "S")
            + &rounded(200.0, 100.0, 240.0, 130.0, 9.0, "S");
        // Corners whose curves bulge 30 points out through their control points.
        let bulge = "405 100 m 495 100 l 530 70 500 105 500 105 c 500 195 l 530 230 495 200 495 200 c \
                     405 200 l 370 230 400 195 400 195 c 400 105 l 370 70 405 100 405 100 c h S ";
        let content = content + bulge;
        let items = rules_of_page(&content, "", CAPS);
        let rects: Vec<(f32, f32, f32, f32)> = items
            .rules
            .iter()
            .filter(|r| r.kind == RuleKind::Rect)
            .map(|r| (r.x0.round(), r.y0.round(), r.x1.round(), r.y1.round()))
            .collect();
        assert_eq!(
            rects,
            [(40.0, 600.0, 240.0, 720.0), (300.0, 600.0, 520.0, 720.0)],
            "{:?}",
            items.rules
        );
        // The stroked rounded box gives no side lines of its own besides the rectangle.
        assert!(
            !items.rules.iter().any(|r| r.kind == RuleKind::Line
                && r.x0 >= 40.0
                && r.x1 <= 240.0
                && r.y0 >= 600.0),
            "{:?}",
            items.rules
        );
    }

    #[test]
    fn rules_bounded() {
        // More lines than a page may keep: the first ones are kept and a loss says the rest
        // are not used.
        let caps = Caps {
            max_glyphs: 1_000,
            ..CAPS
        };
        let items = rules_of_page(&"10 10 m 100 10 l S\n".repeat(5_000), "", caps);
        assert_eq!(items.rules.len(), 1_000);
        assert!(
            items
                .notes
                .iter()
                .any(|n| matches!(n, Note::Limit(w) if w.contains("drawn lines of page 1"))),
            "{:?}",
            items.notes
        );
        // An operator bomb inside the object limit: the walk cuts it with a loss, and the
        // rules kept stay under the cap.
        let start = std::time::Instant::now();
        let items = rules_of_page(&"10 10 m 100 10 l S\n".repeat(1_000_000), "", CAPS);
        assert!(start.elapsed().as_secs() < 30, "{:?}", start.elapsed());
        assert!(items.rules.len() <= CAPS.max_glyphs);
        assert!(
            items.notes.iter().any(|n| matches!(n, Note::Limit(_))),
            "{:?}",
            items.notes
        );
    }

    #[test]
    fn marks_passed_over_count_their_actual_text() {
        let mark = |tag: &[u8], mcid: Option<i32>, actual: Option<&str>| Mark {
            tag: tag_hash(tag),
            mcid,
            own_mcid: mcid,
            place: None,
            key: None,
            own_key: true,
            shows: true,
            content: Content::Page,
            actual: actual.map(Rc::from),
            layer: None,
        };
        let marks = [
            mark(b"Span", None, Some("first")),
            mark(b"Span", None, None),
            mark(b"Span", None, Some("third")),
            mark(b"P", Some(7), Some("own")),
        ];
        // The sequence with MCID 7 is trusted further on; two of the marks passed over had
        // ActualText.
        assert_eq!(
            match_mark(&marks, 0, tag_hash(b"P"), Some(7)),
            MarkMatch::Found {
                at: 3,
                skipped_actual: 2
            }
        );
        // The next mark is its own, with nothing passed over.
        assert_eq!(
            match_mark(&marks, 0, tag_hash(b"Span"), None),
            MarkMatch::Found {
                at: 0,
                skipped_actual: 0
            }
        );
        // Without an MCID a match further on is refused.
        let refused = [mark(b"P", None, None), mark(b"Span", None, Some("x"))];
        assert_eq!(
            match_mark(&refused, 0, tag_hash(b"Span"), None),
            MarkMatch::Refused { actual: true }
        );
        assert_eq!(match_mark(&marks, 0, tag_hash(b"Q"), None), MarkMatch::None);
    }

    #[test]
    fn scanned_page_needs_ocr() {
        let found = needs_ocr(&corpus("scan-truman-letter-nara.pdf"), &[1], CAPS, &|| {
            false
        });
        assert!(
            found.iter().any(|(p, why)| *p == 1 && !why.is_empty()),
            "{found:?}"
        );
    }

    #[test]
    fn text_page_needs_no_ocr() {
        let found = needs_ocr(&corpus("pypdf-multicolumn.pdf"), &[1], CAPS, &|| false);
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn unmapped_invisible_glyphs_do_not_ask_for_ocr() {
        let items = PageItems {
            unmapped: 5,
            unmapped_visible: 0,
            ..PageItems::default()
        };
        assert!(ocr_reasons(&items, 595.0, 842.0).is_empty());
        let items = PageItems {
            unmapped: 5,
            unmapped_visible: 5,
            ..PageItems::default()
        };
        assert_eq!(
            ocr_reasons(&items, 595.0, 842.0),
            ["the glyphs on the page have no Unicode mapping"]
        );
    }

    #[test]
    fn stop_is_asked_before_each_page() {
        let page = FixturePage::text(show("F1", 12.0, 72.0, 700.0, "Some words."));
        let pdf = open(&pdf(&vec![page; 10], ""));
        let asked = std::cell::Cell::new(0);
        // Yes from the fifth question on: four pages are read.
        let stop = || {
            asked.set(asked.get() + 1);
            asked.get() > 4
        };
        let all: Vec<u32> = (1..=10).collect();
        let found = pages(
            &pdf,
            &all,
            &pdf.links(),
            &Marked::new(),
            &Widgets::new(),
            CAPS,
            &stop,
        );
        assert_eq!(found.pages.len(), 4);
        assert_eq!(found.stopped_at, Some(5));
        assert_eq!(asked.get(), 5);
    }

    #[test]
    fn a_failing_page_keeps_its_neighbours() {
        // Page 2's content takes more work than a page may: it alone is cut.
        let words = |n: u32| show("F1", 12.0, 72.0, 700.0, &format!("Page {n} words."));
        let flood = format!("{}{}", words(2), "0 0 m\n".repeat(5_000));
        let pages_in = [
            FixturePage::text(words(1)),
            FixturePage::text(flood),
            FixturePage::text(words(3)),
        ];
        let pdf = open(&pdf(&pages_in, ""));
        let caps = Caps {
            max_items: 1_000,
            max_glyphs: 1_000,
            max_kept: 1 << 30,
        };
        let found = pages(
            &pdf,
            &[1, 2, 3],
            &pdf.links(),
            &Marked::new(),
            &Widgets::new(),
            caps,
            &|| false,
        );
        let read: Vec<u32> = found.pages.iter().map(|p| p.page).collect();
        assert_eq!(read, [1, 2, 3]);
        assert!(found.failed.is_empty(), "{:?}", found.failed);
        let text = |n: usize| -> String {
            found.pages[n]
                .runs
                .iter()
                .map(|r| r.text.as_str())
                .collect()
        };
        assert_eq!(text(0), "Page 1 words.");
        assert_eq!(text(1), "Page 2 words.");
        assert_eq!(text(2), "Page 3 words.");
        assert!(found.pages[0].notes.is_empty());
        assert!(
            matches!(found.pages[1].notes.as_slice(), [Note::Limit(_)]),
            "{:?}",
            found.pages[1].notes
        );
        assert!(found.pages[2].notes.is_empty());
    }

    #[test]
    fn render_modes_and_layers_are_rewritten_in_place() {
        let mut data =
            b"BT /F1 12 Tf 7 Tr 72 650 Td (x) Tj 4.0 Tr 0 Tr ET /OC /L1 BDC EMC".to_vec();
        let rewrites = HashMap::from([
            (2, Rewrite::Mode(3)),
            (5, Rewrite::Mode(0)),
            (8, Rewrite::Layer(0)),
        ]);
        assert_eq!(edit(&mut data, None, &rewrites), (true, vec![]));
        assert_eq!(
            String::from_utf8_lossy(&data),
            "BT /F1 12 Tf 3 Tr 72 650 Td (x) Tj 0   Tr 0 Tr ET /Rz0 BMC    EMC"
        );
        let mut data = b"q 1 0 0 1 0 0 cm Q BT ET".to_vec();
        assert_eq!(edit(&mut data, Some(3), &HashMap::new()), (true, vec![]));
        assert_eq!(String::from_utf8_lossy(&data), "q 1 0 0 1 0 0 cm Q");
    }

    #[test]
    fn glyph_names_give_text() {
        assert_eq!(name_text("a").as_deref(), Some("a"));
        assert_eq!(name_text("f_i").as_deref(), Some("fi"));
        assert_eq!(name_text("uni00410042").as_deref(), Some("AB"));
        assert_eq!(name_text("A.swash").as_deref(), Some("A"));
        assert_eq!(name_text("square"), None);
        assert_eq!(name_text("g12"), None);
    }

    #[test]
    fn ligatures_are_written_out() {
        assert_eq!(clean_bf(BfString::Char('\u{FB01}')).as_deref(), Some("fi"));
        assert_eq!(clean_bf(BfString::Char('\u{FFFD}')), None);
        assert_eq!(clean_bf(BfString::Char('\t')).as_deref(), Some(" "));
    }

    #[test]
    fn tex_bold_fonts_by_name() {
        for name in [
            "cmbx12", "cmssbx10", "cmb10", "ecbx1200", "cmmib10", "ecrb1000", "ecbi1000",
            "ecbl1000",
        ] {
            assert!(tex_bold(name), "{name}");
        }
        for name in ["cmr10", "cmbright", "cmti10", "cmtt10", "helvetica"] {
            assert!(!tex_bold(name), "{name}");
        }
    }

    /// The bold and the regular font of a family are of one family; another family is not.
    #[test]
    fn fonts_of_one_family_by_name() {
        for (a, b) in [
            ("courier", "courier-bold"),
            ("helvetica", "helvetica-boldoblique"),
            ("arialmt", "arial-boldmt"),
            ("timesnewromanpsmt", "timesnewromanps-bolditalicmt"),
            ("verdana", "verdana,bold"),
        ] {
            assert_eq!(family_of(a), family_of(b), "{a} {b}");
        }
        assert_ne!(family_of("courier-bold"), family_of("helvetica-bold"));
        assert_eq!(family_of(""), 0);
    }
}
