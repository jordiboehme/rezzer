// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The neutral walk: the shown content of a [`Tree`] as blocks, in document order, with no
//! dependency on Rezzer's model.
//!
//! The walk is iterative (an explicit stack, no recursion), visits each node reachable from
//! the document at most once, charges one work step per node and asks `tick` before each one.
//! A node the hidden check marks is never shown: hidden content is counted by [`Hidden`] and
//! its count and first text are passed on in [`WalkFacts`].
//!
//! Inline content collects into the paragraph of the nearest open block container. An element
//! that breaks the line closes that paragraph and opens a new one after it, so a block inside
//! a paragraph splits it in place. Unknown and custom elements give their content, inline as
//! a browser shows them.
//!
//! `math` is a formula, `svg` a picture with its drawn text, `audio` and `video` are listed
//! with their poster as a picture (the `math`, `svg` and `media` modules). Scripts, data
//! blocks, frames, plug-ins, templates and custom elements are listed or counted (the
//! `listed` module); the fallback content of `object` and `canvas` is read in place, the
//! content of an `iframe` never (a browser never shows it). Form controls (`input`, `select`,
//! `textarea`, `button`, `output`) are read by [`crate::forms`] before the walk: the walk
//! places an [`HInline::Control`] where each one stands, from the [`ControlMap`] (R11), and
//! never shows the options of a `select` or the text of a `textarea` (a `select` or
//! `textarea` not in the map is counted in [`WalkFacts::not_read`]). A frameset page's
//! `noframes` content is read
//! as HTML by the parser (see [`crate::parse_html`]). Content that stayed raw text (a
//! `noframes` inside that content, `noembed`) is never shown: markup as characters, a
//! script's text among it. A frameset page's such `noframes` is counted in
//! [`WalkFacts::noframes_raw`].
//!
//! Below the depth cap (see `Caps::max_depth`) the tree is flat: runs of text that sat in
//! different elements become neighbours, and a run after a line-breaking element starts with
//! a line break the cap kept. The walk drops that break and decides itself: it collects the
//! line-breaking elements that ended before each flat node ([`Tree::cap_break`]) across the
//! runs it leaves out, and when one of them is shown it reads a block boundary before the
//! next shown run (in `pre`, one line break, never doubled and never leading the block). So
//! the page reads as it does above the cap. Inline elements there keep their marks, links
//! and values: the walk reads where each one ends from the parent it had in the page (see
//! the `inline` module), and an end of a line-breaking element inside one comes before it.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use crate::page_ids::PageIds;
use crate::{Caps, Hidden, LandmarkKind, Landmarks, NodeId, NodeKind, Ns, Tree, work};

mod inline;
mod layout;
mod listed;
mod math;
mod media;
mod notes;
mod rope;
mod shadow;
mod svg;
mod table;

pub use inline::{HInline, MAX_REL_WORD_BYTES, MAX_REL_WORDS};
use inline::{Inl, Inlines, append, plain, trimmed};
use layout::{CellShape, Chunks, TableMarks};
pub use listed::{Listed, MAX_CUSTOM_NAME_BYTES, MAX_CUSTOM_NAMES};
pub use media::{HPicture, SvgFacts};
pub use notes::{ENDNOTES_CLIMB, NoteMark};
use rope::Inls;
pub(crate) use shadow::{Flat, assign, can_host, is_slot};
pub use svg::{SvgFile, clean_svg};
use table::{CellBuild, Descriptions, GroupBuild, RowBuild, TableBuild};
pub use table::{HCell, HTable};

/// A block of shown content.
#[derive(Debug, Clone, PartialEq)]
pub enum HBlock {
    Heading {
        level: u8,
        inlines: Vec<HInline>,
        id: Option<String>,
    },
    /// `role` is `Some("address")` for the first paragraph of an `address` element (one in
    /// the address itself, not in a list or quote inside it).
    Paragraph {
        inlines: Vec<HInline>,
        role: Option<&'static str>,
        id: Option<String>,
    },
    /// Lists, `menu`, and `dl` as "term: definition" items. Every `li` is an item, an empty
    /// one too, so the numbers hold. `numbers` is `None` when an ordered list counts up from
    /// `start` (1 when `None`); else it holds each item's number, from `reversed`, a `value` on
    /// an item, or a `start` below 0. Always `None` for unordered lists.
    List {
        ordered: bool,
        start: Option<u32>,
        numbers: Option<Vec<i64>>,
        items: Vec<Vec<HBlock>>,
        id: Option<String>,
    },
    /// `cite` is the attribute as written, not resolved. `mail` is set for
    /// `type="cite"` (any case, white space trimmed), the mark mail programs put on quoted
    /// mail.
    Quote {
        blocks: Vec<HBlock>,
        cite: Option<String>,
        mail: bool,
        id: Option<String>,
    },
    /// `pre`: the text exactly as shown, highlight spans unwrapped.
    Code {
        lang: Option<String>,
        text: String,
        id: Option<String>,
    },
    Rule,
    Details {
        summary: Vec<HInline>,
        open: bool,
        blocks: Vec<HBlock>,
        id: Option<String>,
    },
    Figure {
        blocks: Vec<HBlock>,
        caption: Vec<HInline>,
        id: Option<String>,
    },
    /// An `aside` inside the main content.
    Aside {
        blocks: Vec<HBlock>,
        id: Option<String>,
    },
    /// An element the page marks as a note (see the `notes` module), with its content. `node`
    /// is the element, which a note reference's fragment names. `aside` is true when the
    /// element is an `aside`: the note then takes the place of the [`HBlock::Aside`] it would
    /// be, `id` holding that aside's id; for any other element `id` is `None` and the
    /// element's own block is inside (an endnote list item's note is inside its item). A note
    /// opens only where its content can leave the place: in the flow, not in a table, not in a
    /// heading, caption or `pre`, not inside another note and not below the depth cap; there it
    /// is read in place as an unmarked element.
    Note {
        blocks: Vec<HBlock>,
        id: Option<String>,
        node: NodeId,
        aside: bool,
    },
    /// A page landmark (spec 7.1), only when [`WalkOptions::regions`] is set. `label` is the
    /// text of its `aria-labelledby` targets, else its `aria-label`. The region wraps the
    /// block its element gives (a list, a table, a heading ...), which keeps its own id; an
    /// `aside` that is a landmark is the region itself and its id is the region's. An empty
    /// landmark gives no block, unless it holds an id: then it gives a region holding only a
    /// paragraph with the id (an empty landmark `aside` gives that paragraph without a region,
    /// as an empty `Aside` does). So there is not one region per landmark element, and a
    /// region may hold no content. A table part, list item, `dt`, `dd`, `figcaption`
    /// or `summary` inside its own structure is never a region, nor is a landmark below the
    /// depth cap, inside an inline-only container or `pre`, or on an element that is not a
    /// block: those are read in place and counted in [`WalkFacts::landmarks_in_place`].
    Region {
        kind: LandmarkKind,
        label: Option<String>,
        blocks: Vec<HBlock>,
        id: Option<String>,
    },
    Table(HTable),
    /// A display formula (`math display="block"`) in flow. `latex` is the TeX the page gives
    /// (an `annotation` of type `application/x-tex`, else an `alttext` that looks like TeX), with
    /// MediaWiki's `{\displaystyle ...}` and `{\textstyle ...}` wrappers removed; `text` the
    /// characters of the formula (annotations left out), white space folded; `fallback` the
    /// address of the picture of the formula the page shows instead (its `alt` equals the TeX),
    /// as written, which is then not a picture.
    Math {
        latex: Option<String>,
        text: String,
        display: bool,
        fallback: Option<String>,
    },
}

/// A form control, by its number in the forms read before the walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlRef(pub u32);

/// The form controls of a page by node, filled before the walk.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ControlMap(pub BTreeMap<NodeId, ControlRef>);

/// How the walk reads a page.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WalkOptions {
    /// Wrap each landmark element (see [`crate::Landmarks`]) in an [`HBlock::Region`].
    pub regions: bool,
}

/// The answer of [`walk`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Walked {
    pub blocks: Vec<HBlock>,
    /// Things the page holds that are listed, not read as text (audio and video, scripts,
    /// data blocks, frames and plug-ins), in page order.
    pub listed: Vec<Listed>,
    /// The text of each `application/ld+json` block, in page order: published metadata,
    /// read later (spec 6.3). No other script text leaves the walk.
    pub json_ld: Vec<String>,
    pub facts: WalkFacts,
}

/// Facts the walk found besides the blocks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WalkFacts {
    /// The text of the first hidden part with text ([`Hidden::first_hidden_text`]).
    pub hidden_first: Option<String>,
    /// The hidden parts left out ([`Hidden::count`]).
    pub hidden: u32,
    /// The hidden parts whose only text is raw text with markup
    /// ([`Hidden::parts_with_markup`]).
    pub hidden_markup: u32,
    /// `noframes` elements of a frameset page whose content was not read again as HTML (a
    /// `noframes` inside the content of another, whose content stays raw text for every
    /// parser). Left out: never shown, its text never named. Only counted when it holds more
    /// than white space.
    pub noframes_raw: u32,
    /// Shown `select` and `textarea` elements that are not in the [`ControlMap`] (the forms
    /// were not read, or a cap of [`crate::forms`] left them out): left out, their values not
    /// read.
    pub not_read: u32,
    /// Parts of an `svg` or `math` element that stand outside it (the depth cap lifted them
    /// out, or the page put them there): never shown as text, left out.
    pub foreign_parts: u32,
    /// Scripts, event handlers, script addresses, animations of an address or a handler,
    /// and style code that can load other files or run code, left out of the serialised
    /// inline SVG pictures.
    pub svg_scripts: u32,
    /// Link elements that hold nothing to show and have no accessible name (`aria-label`,
    /// `title`): each shows its address as its text.
    pub nameless_links: u32,
    /// Of [`WalkFacts::nameless_links`], those that hold a picture with no alt text.
    pub nameless_picture_links: u32,
    /// References inside inline SVG pictures left out of their bytes: `use` of a shape
    /// outside the picture, and `data:` references.
    pub svg_refs_out: u32,
    /// Other elements and attributes left out of the inline SVG pictures' bytes because they
    /// are not on the serialiser's lists (style sheets, `style` and `class` attributes,
    /// `url()` values naming other files, unknown names, `xml:base`).
    pub svg_left_out: u32,
    /// Links inside formulas (an `a` or a MathML `href`): their text is kept in the formula's
    /// characters, the link is not.
    pub math_links: u32,
    /// Links and pictures in the fallback of an `object` that is a picture: its fallback is
    /// the picture's alt text, they are not read.
    pub object_fallback_parts: u32,
    /// Event handler attributes (`on` and a name) on HTML elements, hidden ones included.
    pub handlers: u32,
    /// `template` elements in the tree (a declarative shadow root that attached is not one; one
    /// that did not attach is): never read.
    pub templates: u32,
    /// Light children of shadow hosts assigned to a slot the read never enters (inside the
    /// fallback of an `object` shown as a picture, or a `select`): left out. Their scripts and
    /// handlers are listed and counted.
    pub slotted_left_out: u32,
    /// Pictures among [`WalkFacts::slotted_left_out`] and inside them.
    pub slotted_pictures: u32,
    /// Below the depth cap: runs of text, links and pictures that stood in content the walk
    /// does not show and does not name otherwise (an annotation of a formula), left out.
    pub lifted_left_out: u32,
    /// Custom elements that hold no content in the file, by name, sorted, at most
    /// [`MAX_CUSTOM_NAMES`] names.
    pub custom_empty: Vec<(String, u32)>,
    /// Empty custom elements whose name is not in [`WalkFacts::custom_empty`]: over
    /// [`MAX_CUSTOM_NAME_BYTES`], or past [`MAX_CUSTOM_NAMES`] names.
    pub custom_names_over: u32,
    /// Empty elements of a custom-looking name (a lowercase ASCII letter first and a hyphen)
    /// that is no valid custom element name: a character the HTML standard does not allow
    /// there (a control, a direction mark). Counted, the name never kept.
    pub custom_names_invalid: u32,
    /// `tick` returned false: the walk stopped, and the blocks hold what was read before.
    pub stopped: bool,
    /// Table descriptions and picture captions (`aria-describedby` text) left out because the
    /// descriptions of the page already copied as much text as the page holds.
    pub descriptions_left_out: u32,
    /// Tables whose cell spans overlap (a table model error of the HTML standard): their
    /// header column and sort keys are not read.
    pub table_model_errors: u32,
    /// Blocks of content a table held outside its cells (XHTML only; HTML parsing moves them
    /// itself), shown before the table instead. A paragraph that holds only ids is not
    /// counted: its ids go into the next cell.
    pub table_stray_text: u32,
    /// Tables read as page layout by the evidence of their cells: no data mark, and a cell
    /// holding a heading, a nested table, a form, or a list next to other blocks; or no data
    /// mark and only one row or one column. Their content is read as flow. Tables with
    /// `role="presentation"` or `"none"` are unwrapped too but not counted: the page says so.
    pub layout_tables: u32,
    /// `figure` elements given as [`HBlock::Figure`], nested ones too: a consumer that
    /// flattens a figure into its pictures and caption keeps the count.
    pub figures: u32,
    /// Code blocks given with no language whose `pre` or `code` child has a class: a class
    /// that names no language this walk reads (only `language-*` is read, spec 8.3), such as
    /// `brush: js`. A code block without any class is not counted.
    pub code_language_unread: u32,
    /// Data tables inside a cell of a data table, flattened into that cell (cells joined
    /// with " / ", rows with "; ").
    pub nested_tables: u32,
    /// Tables whose own facts were left out because the table was unwrapped as layout or
    /// flattened into a cell: its description (`summary`, `aria-describedby`), header rows,
    /// header column, or sort keys (`data-sort-value`) that differ from the text. Each table
    /// counts once.
    pub table_facts_left_out: u32,
    /// Landmarks read in place with no [`HBlock::Region`] (only when
    /// [`WalkOptions::regions`] is set): a table part, list item, `dt`, `dd`, `figcaption`
    /// or `summary` inside its own structure (a region there would break the table or
    /// list), a landmark below the depth cap, one inside an inline-only container or `pre`,
    /// or a landmark role on an element that is not a block (`span`, a custom element),
    /// whose content is in line, and a region flattened into a data table cell with the cell's
    /// text. Their content stays where it is. A landmark role on a void element (`img`,
    /// `input`, `br` ...), on `select` or `textarea`, or on an embedded element (`video`,
    /// `audio`, `canvas`, `object`, `iframe`) that opens no region is
    /// not counted: such an element holds no content of the page's flow, so it names no part
    /// of the page. The page's `html` and `body` open regions as any block element does and
    /// are not counted.
    pub landmarks_in_place: u32,
    /// The `main` landmarks among [`WalkFacts::landmarks_in_place`], by the same rules: a
    /// page whose main content is not all in regions.
    pub mains_in_place: u32,
    /// `main` landmarks that hold nothing (only when [`WalkOptions::regions`] is set): no
    /// block of content, so no [`HBlock::Region`], and those flattened into a data cell that
    /// show nothing ([`shows_nothing`]). A main region holding only ids stays a region. A page shell
    /// whose script fills the main content shows one.
    pub empty_mains: u32,
    /// Pictures inside preformatted text (`pre`, `listing`, `xmp`), which holds text only:
    /// left out.
    pub pictures_in_code: u32,
}

/// HTML elements that break the line: each closes the open paragraph where it starts and
/// where it ends. Every other element (inline, unknown or custom) gives its content in line,
/// as a browser shows it.
const BLOCKS: [&str; 54] = [
    "address",
    "article",
    "aside",
    "blockquote",
    "body",
    "caption",
    "center",
    "dd",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "frameset",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "hr",
    "html",
    "legend",
    "li",
    "listing",
    "main",
    "menu",
    "nav",
    "noframes",
    "ol",
    "optgroup",
    "p",
    "plaintext",
    "pre",
    "search",
    "section",
    "summary",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "ul",
    "xmp",
];

fn is_block(local: &str) -> bool {
    BLOCKS.contains(&local)
}

/// True when blocks show nothing a reader sees: only paragraphs of ids and rules, also inside
/// regions (an empty landmark with an id gives a region holding only its id). An id alone never
/// makes a region show content. Regions are looked into with a stack.
pub fn shows_nothing(blocks: &[HBlock]) -> bool {
    let mut stack: Vec<&HBlock> = blocks.iter().collect();
    while let Some(b) = stack.pop() {
        work::add(1);
        match b {
            HBlock::Paragraph { inlines, .. } => {
                if !inlines.iter().all(|i| matches!(i, HInline::Id(_))) {
                    return false;
                }
            }
            HBlock::Rule => {}
            HBlock::Region { blocks, .. } => stack.extend(blocks),
            _ => return false,
        }
    }
    true
}

/// Block elements that keep the open container: their content goes where they stand, so an id
/// waiting before them may wait for a region inside them. Every other element that opens a
/// container of its own (a quote, a figure, a list, a table, details, a non-landmark `aside`)
/// places waiting ids before it, as without regions, and stops the climb of the wrapper ids.
fn is_wrapper(local: &str) -> bool {
    matches!(
        local,
        "div"
            | "section"
            | "header"
            | "footer"
            | "article"
            | "center"
            | "form"
            | "search"
            | "dialog"
            | "nav"
            | "main"
    )
}

/// Other children of an element looked at to tell whether a region's element is its only
/// shown content (white space and hidden elements between). Reason: a wrapper holds its region
/// and at most a few blank text nodes or hidden helpers; past this many the element is taken
/// to hold more, so its id stays where it is, and the work per region stays bounded.
#[doc(hidden)]
pub const WRAPPER_SIBLINGS: usize = 16;

/// Levels of wrappers looked through from an element to a region inside it. Reason: pages
/// wrap a navigation or a footer in a few `div` levels for styling; past this many an id is
/// placed where it stands, as without regions, and the look-ahead of each element is bounded.
#[doc(hidden)]
pub const WRAPPER_DEPTH: usize = 16;

/// HTML void elements, the replaced form controls `select` and `textarea`, and the embedded
/// elements `video`, `audio`, `canvas`, `object` and `iframe` (whose children are fallback a
/// browser shows only when the element cannot play or draw): they hold no content of the
/// page's flow, so a landmark role on one that cannot open a region is not
/// counted in [`WalkFacts::landmarks_in_place`] (an `hr` in the flow still opens one around
/// its rule, as before).
fn holds_no_content(local: &str) -> bool {
    matches!(
        local,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "source"
            | "track"
            | "wbr"
            | "select"
            | "textarea"
            | "video"
            | "audio"
            | "canvas"
            | "object"
            | "iframe"
    )
}

/// True when an `input` is of type `image` (a picture that is a submit button). `type` is an
/// enumerated attribute: matched ASCII case-insensitively and not trimmed, so `" image"` is an
/// unknown value, which a browser reads as a text field.
fn image_input(tree: &Tree, id: NodeId) -> bool {
    tree.attr(id, "type")
        .is_some_and(|t| t.eq_ignore_ascii_case("image"))
}

/// The frames and plug-ins listed where they stand, besides `object` (which may be a
/// picture): their kind.
fn frame_kind(local: &str) -> Option<&'static str> {
    Some(match local {
        "iframe" => "iframe",
        "frame" => "frame",
        "embed" => "embed",
        "canvas" => "canvas",
        "portal" => "portal",
        "fencedframe" => "fencedframe",
        _ => return None,
    })
}

/// HTML elements whose content is a form value, read by [`crate::forms`]: never shown.
fn not_read(local: &str) -> bool {
    matches!(local, "select" | "textarea")
}

/// An integer by the HTML rules for parsing integers: leading white space, an optional sign,
/// then digits; anything after the digits is ignored. `None` without a digit or past `i64`.
fn parse_int(v: &str) -> Option<i64> {
    let v = v.trim_start_matches([' ', '\t', '\n', '\r', '\x0c']);
    let (neg, rest) = match v.as_bytes().first() {
        Some(b'-') => (true, &v[1..]),
        Some(b'+') => (false, &v[1..]),
        _ => (false, v),
    };
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let n: i64 = rest[..digits].parse().ok()?;
    Some(if neg { -n } else { n })
}

/// The number of each item of an ordered list, by the HTML rules: from `start` (else 1, or
/// the item count when reversed), each `li value` setting its item's number, counting down
/// when reversed. `None` when that is plain counting up from `start`.
fn item_numbers(start: Option<i64>, reversed: bool, values: &[Option<i64>]) -> Option<Vec<i64>> {
    let plain_start = start.is_none_or(|s| u32::try_from(s).is_ok());
    if !reversed && plain_start && values.iter().all(Option::is_none) {
        return None;
    }
    let count = i64::try_from(values.len()).unwrap_or(i64::MAX);
    let mut next = start.unwrap_or(if reversed { count } else { 1 });
    Some(
        values
            .iter()
            .map(|v| {
                let n = v.unwrap_or(next);
                next = if reversed {
                    n.saturating_sub(1)
                } else {
                    n.saturating_add(1)
                };
                n
            })
            .collect(),
    )
}

/// One dt-group of a `dl`: its terms and its definitions.
#[derive(Default)]
struct Group {
    terms: Vec<Vec<HInline>>,
    defs: Vec<Vec<HBlock>>,
}

enum Kind {
    Root,
    Quote {
        cite: Option<String>,
        mail: bool,
        id: Option<String>,
    },
    Aside {
        id: Option<String>,
    },
    /// See [`HBlock::Note`].
    Note {
        id: Option<String>,
        aside: bool,
    },
    Region {
        kind: LandmarkKind,
        label: Option<String>,
        id: Option<String>,
        /// Inside a table cell: what the blocks emitted into the region tell about the cell,
        /// given to the cell when the region ends (a region is not block structure of its
        /// own, so the cell reads as it does without regions).
        shape: Option<CellShape>,
    },
    Figure {
        id: Option<String>,
        caption: Option<Vec<HInline>>,
    },
    Details {
        id: Option<String>,
        open: bool,
        summary: Option<Vec<HInline>>,
    },
    List {
        ordered: bool,
        /// The `start` attribute as an integer.
        start: Option<i64>,
        reversed: bool,
        id: Option<String>,
        items: Vec<Vec<HBlock>>,
        /// The `value` of each item's `li`.
        values: Vec<Option<i64>>,
        /// Content before the first item: it goes before the list.
        before: Vec<HBlock>,
        /// The list stands in an endnote list: each of its items is a note.
        endnotes: bool,
    },
    Item {
        value: Option<i64>,
    },
    Dl {
        id: Option<String>,
        groups: Vec<Group>,
    },
    Dd,
    // Inline only: blocks inside are read in line.
    Heading {
        level: u8,
        id: Option<String>,
    },
    Caption,
    Summary,
    Dt,
    // Raw text.
    Code {
        lang: Option<String>,
        /// No language was read, but the `pre` or its `code` child has a class
        /// ([`WalkFacts::code_language_unread`]).
        class_unread: bool,
        id: Option<String>,
        text: String,
        /// A line-breaking element started or ended since the last text.
        brk: bool,
    },
    // Tables (see the `table` module). Blocks emitted into a table, a row group or a row
    // are content outside the cells.
    Table(Box<TableBuild>),
    Group(GroupBuild),
    Row(RowBuild),
    Cell(CellBuild),
    /// Inline only.
    TableCaption,
}

impl Kind {
    /// A part of a table: below the depth cap it ends where its content in the page ends.
    fn table_part(&self) -> bool {
        matches!(
            self,
            Kind::Table(_) | Kind::Group(_) | Kind::Row(_) | Kind::Cell(_) | Kind::TableCaption
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Flow,
    Inline,
    Code,
}

struct Frame {
    /// The element that opened it.
    node: Option<NodeId>,
    kind: Kind,
    blocks: Vec<HBlock>,
    inl: Inl,
    /// Blocks emitted into it so far.
    emitted: u32,
    /// Opened below the depth cap by a flat element: it ends where that element's content in
    /// the page ends ([`Walker::end_flat_to`]), not at a step of the walk.
    flat: bool,
    /// It or a frame below it is a note or a part of a table: no note opens inside.
    fenced: bool,
    /// It or a frame below it is a note: no region opens inside (a landmark there is read in
    /// place, so the note's content stays together when it becomes a footnote).
    in_note: bool,
}

impl Frame {
    /// The inlines of the last block emitted into it, when that is a paragraph.
    fn last_paragraph(&mut self) -> Option<&mut Vec<HInline>> {
        let b = match &mut self.kind {
            Kind::List { items, before, .. } => match items.last_mut() {
                Some(item) => item.last_mut(),
                None => before.last_mut(),
            },
            Kind::Dl { groups, .. } => groups.last_mut()?.defs.last_mut()?.last_mut(),
            _ => self.blocks.last_mut(),
        };
        match b {
            Some(HBlock::Paragraph { inlines, .. }) => Some(inlines),
            _ => None,
        }
    }

    fn mode(&self) -> Mode {
        match self.kind {
            Kind::Heading { .. }
            | Kind::Caption
            | Kind::Summary
            | Kind::Dt
            | Kind::TableCaption => Mode::Inline,
            Kind::Code { .. } => Mode::Code,
            _ => Mode::Flow,
        }
    }

    /// Adds a finished block: a list puts it into its last item (before the first item, it
    /// goes before the list), a `dl` into its last definition (content outside `li`, `dt` and
    /// `dd` stays with what came before it).
    fn emit(&mut self, b: HBlock) {
        self.emitted = self.emitted.saturating_add(1);
        match &mut self.kind {
            Kind::List { items, before, .. } => match items.last_mut() {
                Some(item) => item.push(b),
                None => before.push(b),
            },
            Kind::Dl { groups, .. } => match groups.last_mut() {
                Some(g) => match g.defs.last_mut() {
                    Some(d) => d.push(b),
                    None => g.defs.push(vec![b]),
                },
                None => groups.push(Group {
                    terms: Vec::new(),
                    defs: vec![vec![b]],
                }),
            },
            Kind::Cell(c) => {
                c.shape.note(&b);
                self.blocks.push(b);
            }
            Kind::Region { shape: Some(s), .. } => {
                s.note(&b);
                self.blocks.push(b);
            }
            _ => self.blocks.push(b),
        }
    }

    /// Adds a block a cell rule has already accounted for: not noted again.
    fn emit_unnoted(&mut self, b: HBlock) {
        match self.kind {
            Kind::Cell(_) | Kind::Region { .. } => {
                self.emitted = self.emitted.saturating_add(1);
                self.blocks.push(b);
            }
            _ => self.emit(b),
        }
    }
}

#[derive(Clone, Copy)]
enum Close {
    Frame,
    /// End of a line-breaking element in flow.
    Flush,
    /// End of a `p`: its id does not pass to later text.
    Para,
    Address,
    /// End of a line-breaking element inside an inline-only container.
    Separate,
    /// End of a line-breaking element inside `pre`.
    CodeBreak,
    /// End of an inline element above the depth cap.
    Inline,
    /// End of the flat content of an element at the depth cap: the inline elements still
    /// open in it end.
    EndFlat,
    /// End of a shadow host's content (see [`Walker::drain_slotted`]).
    Host(NodeId),
}

enum Step {
    Enter(NodeId),
    Exit(Close),
}

/// Below the depth cap: how the content of an element the walk does not read is accounted
/// for, for what the cap lifted out of it ([`Walker::left_lifted`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unread {
    /// Read by the element itself (an `object` picture's alt text, a formula's TeX).
    Read,
    /// Named by a loss of the element whatever the depth (form controls, media fallback, a
    /// filled slot's fallback, frames).
    Named,
    /// Named nowhere else: what holds text, a link or a picture is counted in
    /// [`WalkFacts::lifted_left_out`].
    Lost,
}

/// The state of one flat run below the depth cap (see [`Walker::flat`] and the fields after
/// it), kept while a flat run inside it is read. [`Walker::vdepth`] is shared: its keys are
/// the nodes of each run.
struct FlatRun {
    flat: Option<NodeId>,
    flat_blocks: Vec<(NodeId, u32)>,
    flat_framers: Vec<u32>,
    ended_blocks: Vec<NodeId>,
    pending: Option<(Option<NodeId>, Vec<NodeId>)>,
    open_base: usize,
}

struct Walker<'a> {
    tree: &'a Tree,
    /// The landmark classifier, when regions are asked for.
    landmarks: Option<Landmarks<'a>>,
    frames: Vec<Frame>,
    hidden: &'a Hidden,
    /// Open `address` elements: the number of open containers where each started, and
    /// whether its first paragraph was given its role.
    address: Vec<(usize, bool)>,
    not_read: u32,
    /// Runs of raw text the hidden check passed (see [`Walker::text`]).
    raw_left_out: u32,
    /// Below the depth cap: the flat parent and the line-breaking elements that ended since
    /// the last shown run of text in it ([`Tree::cap_break`]), hidden runs between included.
    pending: Option<(Option<NodeId>, Vec<NodeId>)>,
    /// Open inline elements, marks and `abbr` first uses.
    inl_state: Inlines,
    /// Below the depth cap: the element whose content is flat, while the walk is in it.
    flat: Option<NodeId>,
    /// Below the depth cap: the shown line-breaking flat elements, with their depth, whose
    /// end the walk has not reached.
    flat_blocks: Vec<(NodeId, u32)>,
    /// For each of [`Walker::flat_blocks`]: how many of them, up to it, open a container of
    /// their own above the cap ([`opens_container`]). A list sits straight in a cell when
    /// none opened between them, as above the cap.
    flat_framers: Vec<u32>,
    /// Below the depth cap: shown line-breaking flat elements that ended, whose block
    /// boundary the walk has not read yet.
    ended_blocks: Vec<NodeId>,
    /// An id with no content after it, placed in the empty id slot of the block that starts
    /// right after it.
    slot_id: Option<String>,
    /// Below the depth cap: the depth of each element that was a parent in the page under
    /// the flat parent (1 for its children there).
    vdepth: BTreeMap<NodeId, u32>,
    /// Below the depth cap: the flat runs the walk is inside of besides the current one, each
    /// with its state. A flat run starts inside another where a slot's light child or an
    /// element of a shadow tree holds flat content of its own; it ends before the outer run
    /// goes on.
    flat_saved: Vec<FlatRun>,
    /// The number of open inline elements when the current flat run started: the ones below
    /// it belong to an outer run, which ends them.
    open_base: usize,
    /// `Caps::max_col_span` and `Caps::max_row_span`.
    spans: (u32, u32),
    /// The page's ids and the texts table descriptions name, read at the first one.
    desc: Option<Descriptions>,
    /// Tables whose spans overlap ([`WalkFacts::table_model_errors`]).
    table_model_errors: u32,
    /// Content outside cells moved before its table ([`WalkFacts::table_stray_text`]).
    table_stray: u32,
    /// The blocks of table cells, linked (the `layout` module).
    chunks: Chunks,
    /// [`WalkFacts::layout_tables`], [`WalkFacts::nested_tables`] and
    /// [`WalkFacts::table_facts_left_out`].
    layout_tables: u32,
    nested_tables: u32,
    table_facts_left_out: u32,
    /// [`WalkFacts::figures`].
    figures: u32,
    /// [`WalkFacts::code_language_unread`].
    code_language_unread: u32,
    /// Marked `data` values written into cells, and those their tables took.
    values_made: u32,
    values_taken: u32,
    /// The text of data table cells and the data tables kept inside cells (the `rope`
    /// module).
    inls: Inls,
    /// Table cells open now.
    open_cells: u32,
    /// The page's ids, read at the first lookup and shared.
    page_ids: Option<Rc<PageIds>>,
    /// [`WalkFacts::landmarks_in_place`] and [`WalkFacts::mains_in_place`].
    landmarks_in_place: u32,
    mains_in_place: u32,
    /// [`WalkFacts::empty_mains`].
    empty_mains: u32,
    /// Ids of the elements around a region's element whose only content it is, taken for the
    /// region about to open ([`Walker::carry_wrapper_ids`]).
    carried: Vec<HInline>,
    /// [`WalkFacts::pictures_in_code`].
    pictures_in_code: u32,
    /// The sources of each `picture` element met, read at its first `img`.
    picture_sources: std::collections::HashMap<NodeId, Rc<[String]>>,
    /// The fallback pictures of formulas met so far: not read as pictures.
    fallbacks: std::collections::HashSet<NodeId>,
    /// Parents whose children's places are in `sibling_at`.
    indexed: std::collections::HashSet<NodeId>,
    sibling_at: std::collections::HashMap<NodeId, usize>,
    /// [`Walked::listed`].
    listed: Vec<Listed>,
    /// Bytes of the inline SVG pictures serialised so far, and `Caps::max_svg_bytes`.
    svg_bytes: usize,
    max_svg_bytes: usize,
    /// [`WalkFacts::svg_scripts`], [`WalkFacts::svg_refs_out`], [`WalkFacts::foreign_parts`].
    svg_scripts: u32,
    /// [`WalkFacts::nameless_links`], [`WalkFacts::nameless_picture_links`].
    nameless_links: u32,
    nameless_picture_links: u32,
    svg_refs_out: u32,
    foreign_parts: u32,
    /// [`WalkFacts::svg_left_out`], [`WalkFacts::math_links`],
    /// [`WalkFacts::object_fallback_parts`].
    svg_left_out: u32,
    math_links: u32,
    object_fallback_parts: u32,
    /// What the `listed` module counts.
    counts: listed::Counts,
    /// `tick` returned false: frames still open close without flattening.
    stopped: bool,
    /// Slots of the shadow trees entered so far that take light children, with them (see
    /// [`Walker::push_content`]).
    composed: Flat,
    /// Below the depth cap: elements whose content the walk does not read (a `select`, an
    /// `object` shown as a picture, an annotation ...), and the flat nodes the cap lifted out
    /// of them. A flat node whose parent in the page (or slot) is one of them is left out as it
    /// is above the cap ([`Walker::left_lifted`]).
    unread: BTreeMap<NodeId, Unread>,
    /// The part of [`Walker::unread`] that is a slot's light child or inside one.
    unread_light: BTreeSet<NodeId>,
    /// Below the depth cap: `math` elements whose content the cap lifted out, and the flat
    /// elements that stood in them. A host's light child no slot takes is left out there as
    /// the formula reader leaves it out above the cap (the hidden check does not judge
    /// formula content).
    math_lifted: BTreeSet<NodeId>,
    /// [`WalkFacts::slotted_left_out`], [`WalkFacts::slotted_pictures`].
    slotted_left_out: u32,
    slotted_pictures: u32,
    /// [`WalkFacts::lifted_left_out`].
    lifted_left_out: u32,
    /// The form controls of the page, by node (read before the walk, R11).
    controls: &'a ControlMap,
    /// The name reader of links (`aria-labelledby`), set up at the first one.
    names: Option<crate::landmarks::Names<'a>>,
}

/// Elements that open a container of their own above the depth cap (a list is not counted:
/// see [`Walker::list_in_cell`]).
fn opens_container(local: &str) -> bool {
    matches!(
        local,
        "blockquote"
            | "aside"
            | "figure"
            | "figcaption"
            | "details"
            | "summary"
            | "li"
            | "dt"
            | "dd"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "pre"
            | "xmp"
            | "listing"
            | "plaintext"
            | "table"
            | "caption"
            | "thead"
            | "tbody"
            | "tfoot"
            | "tr"
            | "td"
            | "th"
    )
}

/// Elements whose own block keeps their id in flow: every other element gives its id as an
/// [`HInline::Id`] where it starts.
fn keeps_id(local: &str) -> bool {
    matches!(
        local,
        "h1" | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "p"
            | "pre"
            | "xmp"
            | "listing"
            | "plaintext"
            | "ul"
            | "ol"
            | "menu"
            | "dir"
            | "dl"
            | "blockquote"
            | "aside"
            | "figure"
            | "details"
            | "table"
    )
}

/// Walks the shown content of `tree` into blocks. `controls` places the form controls (from
/// [`crate::forms`]), `opts` and `caps` set the landmark regions and the tables. `tick` is asked before
/// each node; when it returns false the walk stops and returns the blocks read so far, every
/// open container closed with what it holds ([`WalkFacts::stopped`]).
pub fn walk(
    tree: &Tree,
    hidden: &Hidden,
    controls: &ControlMap,
    opts: &WalkOptions,
    caps: &Caps,
    tick: &mut dyn FnMut() -> bool,
) -> Walked {
    let mut w = Walker {
        tree,
        landmarks: opts.regions.then(|| Landmarks::new(tree, hidden)),
        frames: vec![Frame {
            node: None,
            kind: Kind::Root,
            blocks: Vec::new(),
            inl: Inl::default(),
            emitted: 0,
            flat: false,
            fenced: false,
            in_note: false,
        }],
        hidden,
        address: Vec::new(),
        not_read: 0,
        raw_left_out: 0,
        pending: None,
        inl_state: Inlines {
            // As many open links, raised runs, readings and values as the tree may be deep:
            // past the depth cap the parser has already reported the loss, and the bound
            // keeps the work at each block boundary small.
            max_ranged: caps.max_depth.max(1),
            ..Inlines::default()
        },
        vdepth: BTreeMap::new(),
        flat_saved: Vec::new(),
        open_base: 0,
        flat: None,
        flat_blocks: Vec::new(),
        flat_framers: Vec::new(),
        ended_blocks: Vec::new(),
        slot_id: None,
        spans: (caps.max_col_span, caps.max_row_span),
        desc: None,
        table_model_errors: 0,
        table_stray: 0,
        chunks: Chunks::default(),
        layout_tables: 0,
        nested_tables: 0,
        table_facts_left_out: 0,
        figures: 0,
        code_language_unread: 0,
        values_made: 0,
        values_taken: 0,
        inls: Inls::default(),
        open_cells: 0,
        page_ids: None,
        landmarks_in_place: 0,
        mains_in_place: 0,
        empty_mains: 0,
        carried: Vec::new(),
        pictures_in_code: 0,
        picture_sources: std::collections::HashMap::new(),
        fallbacks: std::collections::HashSet::new(),
        indexed: std::collections::HashSet::new(),
        sibling_at: std::collections::HashMap::new(),
        listed: Vec::new(),
        svg_bytes: 0,
        max_svg_bytes: caps.max_svg_bytes,
        svg_scripts: 0,
        nameless_links: 0,
        nameless_picture_links: 0,
        svg_refs_out: 0,
        foreign_parts: 0,
        svg_left_out: 0,
        math_links: 0,
        object_fallback_parts: 0,
        counts: listed::Counts::default(),
        stopped: false,
        composed: Flat::default(),
        unread: BTreeMap::new(),
        unread_light: BTreeSet::new(),
        math_lifted: BTreeSet::new(),
        slotted_left_out: 0,
        slotted_pictures: 0,
        lifted_left_out: 0,
        controls,
        names: None,
    };
    let mut stopped = false;
    let mut stack: Vec<Step> = tree
        .children(tree.document())
        .iter()
        .rev()
        .map(|&c| Step::Enter(c))
        .collect();
    while let Some(step) = stack.pop() {
        let id = match step {
            Step::Exit(close) => {
                // Ends are steps too: closing a table does work, and a stop request is heard
                // between them.
                if !tick() {
                    stopped = true;
                    break;
                }
                w.close(close);
                continue;
            }
            Step::Enter(id) => id,
        };
        if !tick() {
            stopped = true;
            break;
        }
        work::add(1);
        w.collect_breaks(id);
        let flat = w.flat_depth(id);
        if flat.is_some()
            && let Some(p) = lifted_above(tree, id)
        {
            if w.unread.contains_key(&p) {
                w.left_lifted(id, p, false);
                continue;
            }
            if w.math_lifted.contains(&p) {
                if tree.lifted_slot(id) == Some(None) {
                    w.left_out_child(id, true);
                    continue;
                }
                if tree.element(id).is_some() {
                    w.math_lifted.insert(id);
                }
            }
        }
        // An element that was a parent in the page below the cap: an inline element there
        // stays open across its flat siblings.
        let vdepth = flat.filter(|_| tree.lifted_parents.contains(&id));
        match tree.kind(id) {
            NodeKind::Text(t) => {
                // Text the depth cap lifted out of an svg or math part: that part is counted
                // (`foreign_parts`), its text never shown. Text lifted out of an element whose
                // content never shows as text (an `iframe`, a `textarea`, see
                // `Tree::hides_text`) is left out by `text`.
                let foreign = tree
                    .lifted_from(id)
                    .and_then(|p| tree.element(p))
                    .is_some_and(|e| e.ns == Ns::Svg || e.ns == Ns::MathMl);
                if !hidden.is_hidden(id) && w.inl_state.skip == 0 && !foreign {
                    w.text(id, t);
                }
            }
            NodeKind::Element(e) => {
                // Scripts, templates, handlers and custom elements count shown or not.
                w.list_any(id);
                if hidden.is_hidden(id) || w.inl_state.skip > 0 {
                    // Not shown. Its children are hidden too, except a frameset page's
                    // `noframes` in `head`, which the hidden check shows. Inside an `rp`
                    // nothing is shown. A hidden table cell keeps its slot.
                    if hidden.is_hidden(id) {
                        w.hidden_table_part(id);
                    }
                    w.push_content(id, &mut stack);
                    continue;
                }
                if let Some(d) = flat
                    && !crate::tree::inline(e)
                {
                    w.flat_blocks.push((id, d));
                    let framer = e.ns == Ns::Html && opens_container(&e.local);
                    let before = w.flat_framers.last().copied().unwrap_or(0);
                    w.flat_framers.push(before + u32::from(framer));
                }
                if e.ns == Ns::Svg || e.ns == Ns::MathMl {
                    let root = (e.ns == Ns::Svg && e.local == "svg")
                        || (e.ns == Ns::MathMl && e.local == "math");
                    if !root {
                        // A part of an svg or math outside it: never shown as text. An
                        // annotation is not shown in a formula either: what the cap lifted
                        // out of it is left out.
                        w.foreign_parts = w.foreign_parts.saturating_add(1);
                        if e.ns == Ns::MathMl
                            && matches!(e.local.as_str(), "annotation" | "annotation-xml")
                        {
                            w.unread.insert(id, Unread::Lost);
                        }
                        continue;
                    }
                    w.apply_pending();
                    if e.ns == Ns::MathMl {
                        if tree.lifted_parents.contains(&id) {
                            w.math_lifted.insert(id);
                        }
                        if !w.math(id, &mut *tick) {
                            stopped = true;
                            break;
                        }
                        continue;
                    }
                    let Some(foreign) = w.svg(id, &mut *tick) else {
                        stopped = true;
                        break;
                    };
                    // `foreignObject` content is HTML, read in place after the picture.
                    for f in foreign.into_iter().rev() {
                        stack.extend(tree.children(f).iter().rev().map(|&c| Step::Enter(c)));
                    }
                    continue;
                }
                if e.ns == Ns::Html && not_read(&e.local) {
                    // A `select` or `textarea`: its options and text are its value, read by
                    // `forms` before the walk; the walk marks its place. One the forms did not
                    // read (over a cap, or no forms were read) is counted, never silent.
                    if !w.control(id) {
                        w.not_read = w.not_read.saturating_add(1);
                    }
                    w.list_unread(id);
                    // Named by the form fields, or by the loss of elements not read.
                    w.unread.insert(id, Unread::Named);
                    continue;
                }
                let local = if e.ns == Ns::Html {
                    e.local.as_str()
                } else {
                    ""
                };
                w.apply_pending();
                // A sort value inside a cell (the cell's own is read when the cell opens).
                if w.open_cells > 0
                    && !matches!(local, "td" | "th")
                    && let Some(v) = tree.attr(id, "data-sort-value")
                {
                    w.sort_value_in_cell(v);
                }
                let flow = w.mode() == Mode::Flow;
                let kind = w.landmark_kind(id, local);
                if flow && (is_block(local) || local == "hr") {
                    if kind.is_some() && w.region_opens(id, local) {
                        w.carry_wrapper_ids(id);
                    }
                    w.place_ids(id, local);
                }
                let (close, region) = w.enter(id, local, kind);
                // Below the depth cap a table part with content ends where its content in
                // the page ends.
                let flat_frame = vdepth.is_some()
                    && matches!(close, Some(Close::Frame))
                    && w.frames
                        .last()
                        .is_some_and(|f| f.node == Some(id) && f.kind.table_part());
                if flat_frame {
                    w.top().flat = true;
                }
                if !(flow && keeps_id(local)) {
                    w.id_marks(id, local);
                }
                let mut skip_children = false;
                if matches!(local, "input" | "button" | "output") {
                    // A control's place; a button's or output's own text follows it, unless
                    // the control is a secret: its text is its value, never shown.
                    w.control(id);
                    if local != "input" && crate::forms::is_secret_control(tree, id) {
                        skip_children = true;
                    }
                }
                if local == "img" || (local == "input" && image_input(tree, id)) {
                    // A formula's fallback picture is not a picture of its own.
                    if !w.fallbacks.contains(&id) {
                        w.picture(id);
                    }
                } else if local == "video" || local == "audio" {
                    w.media(id, if local == "video" { "video" } else { "audio" });
                    skip_children = true;
                } else if local == "object" {
                    skip_children = w.object_picture(id);
                    if !skip_children {
                        // A frame or plug-in (or a script address, which is not run): listed,
                        // its fallback read in place.
                        w.frame(id, "object");
                    }
                } else if let Some(kind) = frame_kind(local) {
                    w.frame(id, kind);
                    // An `iframe`'s content is raw markup a browser never shows (in XHTML,
                    // elements a browser never shows either).
                    skip_children = kind == "iframe";
                }
                if skip_children {
                    w.list_unread(id);
                    // An object picture read its fallback (its alt text and parts) itself;
                    // the fallback of media is named by their loss; a frame's content is
                    // no text.
                    w.unread.entry(id).or_insert(Unread::Named);
                }
                if region {
                    // The region around the element ends after the element's own end.
                    stack.push(Step::Exit(Close::Frame));
                }
                if let Some(close) = close {
                    // Below the depth cap a `p` with content has its content after it, not
                    // inside: its end is read from the collected line breaks, so its id stays
                    // with that content.
                    if !(matches!(close, Close::Para) && vdepth.is_some()) && !flat_frame {
                        stack.push(Step::Exit(close));
                    }
                } else if !local.is_empty()
                    && !is_block(local)
                    && (if w.mode() == Mode::Code {
                        w.open_code_inline(id, local, vdepth)
                    } else {
                        w.open_inline(id, local, vdepth)
                    })
                    && vdepth.is_none()
                {
                    stack.push(Step::Exit(Close::Inline));
                }
                // A host's content is its shadow tree: below the depth cap that tree's root
                // holds the flat list.
                let owner = e.shadow.unwrap_or(id);
                if !tree.lifted_parents.is_empty()
                    && tree
                        .children(owner)
                        .iter()
                        .any(|c| tree.lifted_parents.contains(c))
                {
                    w.start_flat(owner);
                    stack.push(Step::Exit(Close::EndFlat));
                }
                if !skip_children {
                    w.push_content(id, &mut stack);
                }
            }
            NodeKind::Document
            | NodeKind::Doctype { .. }
            | NodeKind::ProcessingInstruction { .. } => {}
        }
    }
    w.stopped = stopped;
    // Inline elements still open (the walk stopped, or the page ended inside them) end with
    // what they hold.
    while !w.inl_state.opens.is_empty() {
        w.close_inline();
    }
    while w.frames.len() > 1 {
        w.close_frame();
    }
    w.flush_end();
    let mut root = w.frames.pop().map(|f| f.blocks).unwrap_or_default();
    if w.values_made > w.values_taken {
        // A marked value no table took (its cell ended without its table): written as flow.
        layout::resolve(&mut root);
    }
    // A data table kept for flattening that reached the page another way: built now.
    w.inls.build_in(&mut root);
    Walked {
        blocks: root,
        listed: std::mem::take(&mut w.listed),
        json_ld: std::mem::take(&mut w.counts.json_ld),
        facts: WalkFacts {
            hidden_first: hidden.first_hidden_text(),
            hidden: hidden.count(),
            hidden_markup: hidden.parts_with_markup(),
            noframes_raw: hidden.noframes_raw().saturating_add(w.raw_left_out),
            not_read: w.not_read,
            foreign_parts: w.foreign_parts,
            svg_scripts: w.svg_scripts,
            nameless_links: w.nameless_links,
            nameless_picture_links: w.nameless_picture_links,
            svg_refs_out: w.svg_refs_out,
            svg_left_out: w.svg_left_out,
            math_links: w.math_links,
            object_fallback_parts: w.object_fallback_parts,
            handlers: w.counts.handlers,
            templates: w.counts.templates,
            slotted_left_out: w.slotted_left_out,
            slotted_pictures: w.slotted_pictures,
            lifted_left_out: w.lifted_left_out,
            custom_empty: std::mem::take(&mut w.counts.custom).into_iter().collect(),
            custom_names_over: w.counts.custom_over,
            custom_names_invalid: w.counts.custom_invalid,
            stopped,
            descriptions_left_out: w.desc.as_ref().map_or(0, |d| d.left_out),
            table_model_errors: w.table_model_errors,
            table_stray_text: w.table_stray,
            layout_tables: w.layout_tables,
            figures: w.figures,
            code_language_unread: w.code_language_unread,
            nested_tables: w.nested_tables,
            table_facts_left_out: w.table_facts_left_out,
            landmarks_in_place: w.landmarks_in_place,
            mains_in_place: w.mains_in_place,
            empty_mains: w.empty_mains,
            pictures_in_code: w.pictures_in_code,
        },
    }
}

fn id_attr(tree: &Tree, id: NodeId) -> Option<String> {
    tree.attr(id, "id")
        .filter(|v| !v.is_empty())
        // An element in a shadow tree is never the target of a page's fragment.
        .filter(|_| tree.tree_root(id).is_none())
        .map(str::to_owned)
}

/// Below the depth cap: what a flat node stood in in the page: the slot that takes it (a
/// light child of a flattened host), else the parent it was lifted from.
pub(super) fn lifted_above(tree: &Tree, id: NodeId) -> Option<NodeId> {
    match tree.lifted_slot(id) {
        Some(Some(slot)) => Some(slot),
        _ => tree.lifted.get(&id).copied(),
    }
}

/// An element that is a picture where it stands, for [`WalkFacts::slotted_pictures`].
fn is_picture(e: &crate::tree::Element) -> bool {
    match e.ns {
        Ns::Html => matches!(
            e.local.as_str(),
            "img" | "picture" | "video" | "object" | "embed"
        ),
        Ns::Svg => e.local == "svg",
        _ => false,
    }
}

/// The name after `language-` in a class attribute.
fn language(class: Option<&str>) -> Option<String> {
    class?
        .split_ascii_whitespace()
        .find_map(|w| w.strip_prefix("language-"))
        .filter(|n| !n.is_empty())
        .map(str::to_owned)
}

impl Walker<'_> {
    fn top(&mut self) -> &mut Frame {
        let last = self.frames.len() - 1;
        &mut self.frames[last]
    }

    fn mode(&self) -> Mode {
        self.frames.last().map_or(Mode::Flow, Frame::mode)
    }

    /// Ends the open paragraph of the top container (flow containers only). Ids with no
    /// content after them yet stay for the next paragraph.
    fn flush(&mut self) {
        self.flush_with(false);
    }

    /// Ends the open paragraph at the end of its container: ids with no content after them
    /// are a paragraph of their own, so no id is lost.
    fn flush_end(&mut self) {
        self.flush_with(true);
    }

    fn flush_with(&mut self, end: bool) {
        let depth = self.frames.len();
        let first = matches!(self.address.last(), Some(&(d, false)) if d == depth);
        if self.top().mode() != Mode::Flow {
            return;
        }
        self.boundary();
        let f = self.top();
        let mut inlines = trimmed(f.inl.take());
        if inlines.iter().all(|i| matches!(i, HInline::Id(_))) {
            // No content: the `p` id is one more id that marks this place.
            if let Some(v) = f.inl.id.take() {
                inlines.insert(0, HInline::Id(v));
            }
            if inlines.is_empty() {
                return;
            }
            if !end {
                // They wait for content or a block ([`Walker::place_ids`]).
                work::add(inlines.len() as u64);
                for i in inlines {
                    f.inl.push(i);
                }
                return;
            }
        }
        let id = f.inl.id.take();
        let role = first.then_some("address");
        f.emit(HBlock::Paragraph { inlines, role, id });
        if first && let Some(a) = self.address.last_mut() {
            a.1 = true;
        }
    }

    /// A line-breaking element inside an inline-only container: a space where it stood.
    fn separate(&mut self) {
        self.top().inl.separate();
    }

    fn code_break(&mut self) {
        if let Kind::Code { brk, .. } = &mut self.top().kind {
            *brk = true;
        }
    }

    fn line_break(&mut self) {
        let f = self.top();
        if let Kind::Code { text, brk, .. } = &mut f.kind {
            text.push('\n');
            *brk = false;
        } else {
            f.inl.push(HInline::Break);
        }
    }

    fn push_frame(&mut self, node: NodeId, kind: Kind) -> Option<Close> {
        self.flush();
        let starts = self.inherited_starts();
        let note = matches!(kind, Kind::Note { .. });
        let in_note = note || self.frames.last().is_some_and(|f| f.in_note);
        let fenced = in_note || kind.table_part() || self.frames.last().is_some_and(|f| f.fenced);
        self.frames.push(Frame {
            node: Some(node),
            kind,
            blocks: Vec::new(),
            inl: Inl {
                starts,
                ..Inl::default()
            },
            emitted: 0,
            flat: false,
            fenced,
            in_note,
        });
        Some(Close::Frame)
    }

    /// Ids with no content after them never cross a block: before a block starts, they go
    /// into its empty id slot when it has one and there is one id (not a heading's: the id
    /// would then name the heading after it), else into a paragraph of their own here.
    fn place_ids(&mut self, id: NodeId, local: &str) {
        let tree = self.tree;
        let inl = &self.top().inl;
        if inl.started || inl.items.is_empty() {
            return;
        }
        work::add(inl.items.len() as u64);
        if !inl.items.iter().all(|i| matches!(i, HInline::Id(_))) {
            return;
        }
        let one = inl.items.len() == 1;
        if self.leads_to_region(id) {
            // The ids wait for the region inside: those of its wrappers go into it
            // ([`Walker::carry_wrapper_ids`]), the others are placed before it.
            return;
        }
        let slot = keeps_id(local)
            && !matches!(local, "h1" | "h2" | "h3" | "h4" | "h5" | "h6")
            && one
            && id_attr(tree, id).is_none();
        if slot {
            if let Some(HInline::Id(v)) = self.top().inl.take().pop() {
                self.slot_id = Some(v);
            }
        } else {
            self.flush_end();
        }
    }

    /// Settles a pending line break of `pre` before content that is not page text.
    fn code_settle(&mut self) {
        if let Kind::Code { text, brk, .. } = &mut self.top().kind {
            if *brk && !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            *brk = false;
        }
    }

    /// The length of the code text of the top `pre`.
    fn code_len(&self) -> usize {
        match self.frames.last().map(|f| &f.kind) {
            Some(Kind::Code { text, .. }) => text.len(),
            _ => 0,
        }
    }

    /// Takes the code text of the top `pre` from byte `start`; `None` when the top container
    /// is not a `pre`.
    fn code_split(&mut self, start: usize) -> Option<String> {
        match &mut self.top().kind {
            Kind::Code { text, .. } => {
                let start = start.min(text.len());
                text.is_char_boundary(start).then(|| text.split_off(start))
            }
            _ => None,
        }
    }

    /// Adds text to the top `pre`: one line break before it when a line-breaking element
    /// ended, not leading the block and never doubled.
    fn code_text(&mut self, s: &str) {
        if let Kind::Code { text, brk, .. } = &mut self.top().kind {
            if s.is_empty() {
                return;
            }
            if *brk && !text.is_empty() && !text.ends_with('\n') && !s.starts_with('\n') {
                text.push('\n');
            }
            *brk = false;
            text.push_str(s);
        }
    }

    /// The element's id, and the `name` of an `a`, as ids where it starts. A name that is
    /// also an element's id is left out: a browser finds an element by its id first, and an
    /// `a` by its name only when no element has that id. The page's ids are read once, at the
    /// first such name.
    fn id_marks(&mut self, id: NodeId, local: &str) {
        let tree = self.tree;
        let own = id_attr(tree, id);
        let name = (local == "a")
            .then(|| tree.attr(id, "name").filter(|v| !v.is_empty()))
            .flatten()
            .filter(|n| own.as_deref() != Some(*n));
        let name = match name {
            Some(n) if tree.tree_root(id).is_none() => {
                (!self.descriptions().has_id(n)).then(|| n.to_owned())
            }
            Some(_) => None,
            None => None,
        };
        for v in own.into_iter().chain(name) {
            self.top().inl.push(HInline::Id(v));
        }
    }

    /// Below the depth cap: the depth of a flat node under its flat parent, read from the
    /// parent it had in the page; ends what it is not inside. `None` for a node above the cap,
    /// whose ends the walk sees as steps.
    fn flat_depth(&mut self, id: NodeId) -> Option<u32> {
        let tree = self.tree;
        if self.flat.is_none() || tree.parent(id) != self.flat {
            return None;
        }
        // A light child a flattened slot takes stands inside that slot, as it is rendered.
        let above = match tree.lifted_slot(id) {
            Some(Some(slot)) => Some(slot),
            _ => tree.lifted.get(&id).copied(),
        };
        let depth = match above {
            Some(p) => self.vdepth.get(&p).copied().unwrap_or(0).saturating_add(1),
            None => 1,
        };
        self.end_flat_to(depth);
        if tree.lifted_parents.contains(&id) || tree.filled_slots.contains(&id) {
            self.vdepth.insert(id, depth);
        }
        Some(depth)
    }

    /// Starts the flat run of `owner`'s children, keeping the state of the run it is inside
    /// of (if any) for its end.
    fn start_flat(&mut self, owner: NodeId) {
        work::add(1);
        self.flat_saved.push(FlatRun {
            flat: self.flat.replace(owner),
            flat_blocks: std::mem::take(&mut self.flat_blocks),
            flat_framers: std::mem::take(&mut self.flat_framers),
            ended_blocks: std::mem::take(&mut self.ended_blocks),
            pending: self.pending.take(),
            open_base: self.open_base,
        });
        self.open_base = self.inl_state.opens.len();
    }

    /// Below the depth cap: ends the open inline elements and the shown line-breaking
    /// elements at `depth` or deeper, deepest first, as their ends come above the cap (a `p`
    /// inside an `abbr` ends before it). All of them are ancestors of the last flat node, so
    /// depth orders them. A line-breaking element that ended reads its block boundary before
    /// the next inline end and is then taken off the collected breaks; until then, and when
    /// no inline end comes, the collected breaks read it ([`Walker::apply_pending`]).
    /// Only the inline elements the current flat run opened are ended: an outer run ends its
    /// own.
    fn end_flat_to(&mut self, depth: u32) {
        let mut done: Vec<NodeId> = Vec::new();
        loop {
            // Only the inline elements this run opened: an outer run ends its own.
            let open = self
                .inl_state
                .opens
                .last()
                .filter(|_| self.inl_state.opens.len() > self.open_base)
                .and_then(|o| o.vdepth)
                .filter(|&v| v >= depth);
            let block = self.flat_blocks.last().copied().filter(|b| b.1 >= depth);
            match (open, block) {
                (None, None) => break,
                (Some(v), Some((b, d))) if d > v => {
                    self.flat_blocks.pop();
                    self.flat_framers.pop();
                    self.ended_blocks.push(b);
                    self.list_flat_end(b);
                    self.close_flat_frame(b);
                }
                (Some(_), _) => {
                    // Line-breaking elements that ended before it (now or at an earlier node
                    // with no inline end) are inside it: their boundary comes first.
                    if !self.ended_blocks.is_empty() {
                        self.line_boundary();
                        done.append(&mut self.ended_blocks);
                    }
                    self.close_inline();
                }
                (None, Some((b, _))) => {
                    self.flat_blocks.pop();
                    self.flat_framers.pop();
                    self.ended_blocks.push(b);
                    self.list_flat_end(b);
                    self.close_flat_frame(b);
                }
            }
        }
        if !done.is_empty()
            && let Some((_, by)) = &mut self.pending
        {
            by.retain(|e| !done.contains(e));
        }
    }

    /// Whether a list element starting here sits straight in a table cell: the cell is the
    /// open container, and below the depth cap (where containers close at once) no element
    /// that opens one came between.
    fn list_in_cell(&self) -> bool {
        let framers = self.flat_framers.last().copied().unwrap_or(0);
        matches!(self.below_regions().map(|f| &f.kind), Some(Kind::Cell(c)) if c.framers == framers)
    }

    /// The top frame that is no region: regions wrap their element and the cell rules look
    /// through them.
    fn below_regions(&self) -> Option<&Frame> {
        self.frames.iter().rev().find(|f| {
            work::add(1);
            !matches!(f.kind, Kind::Region { .. })
        })
    }

    /// The cell shape the frame at `i` keeps: a cell's own, or that of a region in a cell.
    fn shape_at(&mut self, i: usize) -> Option<&mut CellShape> {
        match &mut self.frames.get_mut(i)?.kind {
            Kind::Cell(c) => Some(&mut c.shape),
            Kind::Region { shape, .. } => shape.as_mut(),
            _ => None,
        }
    }

    /// A list element straight in a cell has opened its frame: the cell holds a list, and
    /// the blocks until it ends are its items.
    fn list_opened(&mut self, in_cell: bool, id: NodeId) {
        let n = self.frames.len();
        if in_cell
            && n >= 2
            && let Some(s) = self.shape_at(n - 2)
        {
            s.list = true;
            if s.in_list.is_none() {
                s.in_list = Some(id);
            }
        }
    }

    /// A list frame closed into its container: above the depth cap the list has ended. Below
    /// it (the element is still open as a flat element) its items come after, and its end is
    /// read by [`Walker::list_flat_end`].
    fn list_closed(&mut self, node: Option<NodeId>) {
        let Some(node) = node else {
            return;
        };
        if self.flat_blocks.last().is_some_and(|b| b.0 == node) {
            return;
        }
        let top = self.frames.len().saturating_sub(1);
        if let Some(s) = self.shape_at(top)
            && s.in_list == Some(node)
        {
            s.in_list = None;
        }
    }

    /// Below the depth cap: a list element straight in a cell ended. The paragraph being read
    /// is its last item.
    fn list_flat_end(&mut self, b: NodeId) {
        let Some(f) = self.frames.last() else {
            return;
        };
        let pending = f.inl.items.iter().any(|i| !matches!(i, HInline::Id(_)));
        let top = self.frames.len() - 1;
        if let Some(s) = self.shape_at(top)
            && s.in_list == Some(b)
        {
            s.in_list = None;
            s.list_tail = pending;
        }
    }

    /// Below the depth cap: ends the container a flat element opened, where its content in the
    /// page ended.
    fn close_flat_frame(&mut self, b: NodeId) {
        if self
            .frames
            .last()
            .is_some_and(|f| f.flat && f.node == Some(b))
        {
            self.close_frame();
        }
    }

    /// The page's ids, read once and shared.
    /// Marks the place of a form control the forms read; returns whether it is one. Inside
    /// preformatted text, which holds text only, no place is marked (its field is listed).
    fn control(&mut self, id: NodeId) -> bool {
        let Some(&r) = self.controls.0.get(&id) else {
            return false;
        };
        if self.mode() != Mode::Code {
            self.apply_pending();
            // It shows nothing: white space waiting before it stays waiting, and is written
            // before the next text, so it is written once.
            self.top().inl.push(HInline::Control(r));
        }
        true
    }

    fn page_ids(&mut self) -> Rc<PageIds> {
        let tree = self.tree;
        Rc::clone(
            self.page_ids
                .get_or_insert_with(|| Rc::new(PageIds::new(tree))),
        )
    }

    /// The table descriptions of the page, set up at the first one.
    pub(super) fn descriptions(&mut self) -> &mut Descriptions {
        let tree = self.tree;
        let page = self
            .page_ids
            .get_or_insert_with(|| Rc::new(PageIds::new(tree)));
        self.desc
            .get_or_insert_with(|| Descriptions::new(Rc::clone(page)))
    }

    /// The element is a part of the structure open now (an item of the open list, a cell of
    /// the open table ...): the guards of its own handling in [`Walker::enter_own`].
    fn part_in_place(&self, id: NodeId, local: &str) -> bool {
        let Some(f) = self.frames.last() else {
            return false;
        };
        let parent = self.tree.parent(id);
        match (local, &f.kind) {
            ("li", Kind::List { .. })
            | ("dt" | "dd", Kind::Dl { .. })
            | ("thead" | "tbody" | "tfoot", Kind::Table(_))
            | ("tr", Kind::Table(_) | Kind::Group(_))
            | ("td" | "th", Kind::Table(_) | Kind::Group(_) | Kind::Row(_)) => true,
            ("caption", Kind::Table(t)) => t.caption.is_none(),
            ("figcaption", Kind::Figure { caption: None, .. })
            | ("summary", Kind::Details { summary: None, .. }) => f.node == parent,
            _ => false,
        }
    }

    /// The landmark the element is, when regions are asked for. Every HTML element is asked:
    /// a landmark role on an inline or custom element opens no region (its content is in
    /// line), but it is counted.
    fn landmark_kind(&mut self, id: NodeId, local: &str) -> Option<LandmarkKind> {
        match self.landmarks.as_mut() {
            Some(l) if !local.is_empty() => l.kind(id),
            _ => None,
        }
    }

    /// A landmark element opens a region here: it is a block in the flow, not below the depth
    /// cap and not a part of the open table or list.
    fn region_opens(&self, id: NodeId, local: &str) -> bool {
        let flat_here = self.flat.is_some() && self.tree.parent(id) == self.flat;
        let in_note = self.frames.last().is_some_and(|f| f.in_note);
        is_block(local)
            && self.mode() == Mode::Flow
            && !flat_here
            && !in_note
            && !self.part_in_place(id, local)
    }

    /// Takes the ids of the elements around a region's element whose only content it is (a
    /// `div id="menu"` around a `nav`) from the ids waiting for the next block, so they go
    /// inside the region and stay with it when it moves. An id of an element that holds more,
    /// and an id before the element (`<a name="menu"></a><nav>`), stay where they are.
    fn carry_wrapper_ids(&mut self, id: NodeId) {
        let tree = self.tree;
        let mut wrappers: Vec<String> = Vec::new();
        let mut child = id;
        for _ in 0..WRAPPER_DEPTH {
            let Some(p) = tree.parent(child) else { break };
            work::add(1);
            match tree.element(p) {
                Some(e) if e.ns == Ns::Html && is_wrapper(&e.local) => {}
                _ => break,
            }
            if !self.only_child_shown(p, child) {
                break;
            }
            wrappers.extend(id_attr(tree, p));
            child = p;
        }
        if wrappers.is_empty() {
            return;
        }
        let inl = &mut self.top().inl;
        let mut n = 0;
        while n < inl.items.len() {
            match &inl.items[inl.items.len() - 1 - n] {
                HInline::Id(v) if wrappers.contains(v) => n += 1,
                _ => break,
            }
        }
        let keep = inl.items.len() - n;
        // An inline element open across the ids starts inside them: they stay.
        if n == 0 || inl.starts.iter().any(|&(_, at)| at > keep) {
            return;
        }
        self.carried = inl.items.split_off(keep);
    }

    /// True when `child` is the only shown content of `p`: every other child is white space or
    /// hidden. At most [`WRAPPER_SIBLINGS`] other children are looked at.
    fn only_child_shown(&self, p: NodeId, child: NodeId) -> bool {
        let tree = self.tree;
        let mut seen = 0usize;
        for &c in tree.children(p) {
            if c == child {
                continue;
            }
            seen += 1;
            work::add(1);
            if seen > WRAPPER_SIBLINGS {
                return false;
            }
            let empty = match tree.kind(c) {
                NodeKind::Text(t) => t
                    .chars()
                    .all(|ch| matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0c')),
                NodeKind::Element(_) => self.hidden.is_hidden(c),
                _ => true,
            };
            if !empty {
                return false;
            }
        }
        true
    }

    /// The only shown child of `p` when it is an HTML element and every other child is white
    /// space or hidden ([`Walker::only_child_shown`]).
    fn single_child(&self, p: NodeId) -> Option<NodeId> {
        let tree = self.tree;
        let mut found = None;
        for (k, &c) in tree.children(p).iter().enumerate() {
            work::add(1);
            if k > WRAPPER_SIBLINGS {
                return None;
            }
            let shown = match tree.kind(c) {
                NodeKind::Text(t) => !t
                    .chars()
                    .all(|ch| matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0c')),
                NodeKind::Element(_) => !self.hidden.is_hidden(c),
                _ => false,
            };
            if !shown {
                continue;
            }
            match (found, tree.element(c)) {
                (None, Some(e)) if e.ns == Ns::Html => found = Some(c),
                _ => return None,
            }
        }
        found
    }

    /// True when regions are read, the element is a wrapper ([`is_wrapper`]) and it holds,
    /// through wrappers whose only shown content is one element, a landmark block element at
    /// most [`WRAPPER_DEPTH`] levels below it.
    fn leads_to_region(&mut self, id: NodeId) -> bool {
        let wrapper = |tree: &Tree, n: NodeId| {
            tree.element(n)
                .is_some_and(|e| e.ns == Ns::Html && is_wrapper(&e.local))
        };
        if self.landmarks.is_none() || !wrapper(self.tree, id) {
            return false;
        }
        let mut at = id;
        for level in 0..WRAPPER_DEPTH {
            let Some(c) = self.single_child(at) else {
                return false;
            };
            let local = self.tree.element(c).map_or("", |e| e.local.as_str());
            if is_block(local) && self.landmark_kind(c, local).is_some() {
                return true;
            }
            // The region is at most `WRAPPER_DEPTH` levels below the element: the climb from
            // it ([`Walker::carry_wrapper_ids`]) reaches that far.
            if level + 1 == WRAPPER_DEPTH || !wrapper(self.tree, c) {
                return false;
            }
            at = c;
        }
        false
    }

    /// Puts the ids taken by [`Walker::carry_wrapper_ids`] into the region just opened.
    fn put_carried(&mut self) {
        let carried = std::mem::take(&mut self.carried);
        for i in carried {
            self.top().inl.push(i);
        }
    }

    /// Opens what the element starts. Returns what its end does, and whether a region opened
    /// around it (it ends after the element's own end).
    ///
    /// A landmark (when regions are asked for) opens a region that wraps the element's own
    /// handling, so a list stays a list and a table a table. A landmark aside is the region
    /// itself. Where a region would break a structure or cannot open (a part of the open
    /// table or list, below the depth cap, in an inline-only container or `pre`) the landmark
    /// is read in place and counted. `kind` is [`Walker::landmark_kind`].
    fn enter(
        &mut self,
        id: NodeId,
        local: &str,
        kind: Option<LandmarkKind>,
    ) -> (Option<Close>, bool) {
        let Some(kind) = kind else {
            return self.enter_note(id, local);
        };
        if !self.region_opens(id, local) {
            if holds_no_content(local) {
                // A void or replaced element holds no content of the page's flow: its role
                // names no part of the page, so it is not counted.
                return (self.enter_own(id, local), false);
            }
            self.landmarks_in_place = self.landmarks_in_place.saturating_add(1);
            if kind == LandmarkKind::Main {
                self.mains_in_place = self.mains_in_place.saturating_add(1);
            }
            return (self.enter_own(id, local), false);
        }
        if self.tree.attr(id, "aria-labelledby").is_some() {
            let ids = self.page_ids();
            if let Some(l) = self.landmarks.as_mut() {
                l.share_ids(&ids);
            }
        }
        let label = self.landmarks.as_mut().and_then(|l| l.label(id));
        if local == "aside" {
            // The aside's own container is the region; it keeps the aside's id. It reads as
            // the `Aside` it replaces: in a cell it is one block of the cell, which the cell
            // rules do not look through, so it has no shape of its own.
            let own = id_attr(self.tree, id).or_else(|| self.slot_id.take());
            let region = Kind::Region {
                kind,
                label,
                id: own,
                shape: None,
            };
            let close = self.push_frame(id, region);
            self.put_carried();
            return (close, false);
        }
        let shape = matches!(self.below_regions().map(|f| &f.kind), Some(Kind::Cell(_)))
            .then(CellShape::default);
        let region = Kind::Region {
            kind,
            label,
            id: None,
            shape,
        };
        self.push_frame(id, region);
        self.put_carried();
        (self.enter_own(id, local), true)
    }

    /// Opens a note around or inside the element's own handling when the page marks it as one
    /// and its content can leave the place (see [`HBlock::Note`]); else only the element's own
    /// handling. Returns what its end does, and whether a note frame opened besides it (it
    /// ends at one more step after the element's own end). A note `aside` is the note frame
    /// itself; an item of a list is the note's container, as an item holds blocks and a list
    /// takes only items.
    fn enter_note(&mut self, id: NodeId, local: &str) -> (Option<Close>, bool) {
        let tree = self.tree;
        let may = !local.is_empty()
            && self.mode() == Mode::Flow
            && self.flat.is_none()
            && !self.frames.last().is_some_and(|f| f.fenced);
        if !may {
            return (self.enter_own(id, local), false);
        }
        if local == "li" && self.part_in_place(id, local) {
            let endnotes = matches!(
                self.frames.last().map(|f| &f.kind),
                Some(Kind::List { endnotes: true, .. })
            );
            let close = self.enter_own(id, local);
            if endnotes || notes::is_note(tree, id) {
                self.push_frame(
                    id,
                    Kind::Note {
                        id: None,
                        aside: false,
                    },
                );
                return (close, true);
            }
            return (close, false);
        }
        // The page's `html` and `body` are the page, never a note of it.
        if !is_block(local)
            || matches!(local, "html" | "body")
            || holds_no_content(local)
            || self.part_in_place(id, local)
            || !notes::is_note(tree, id)
        {
            return (self.enter_own(id, local), false);
        }
        if local == "aside" {
            let own = id_attr(tree, id).or_else(|| self.slot_id.take());
            let close = self.push_frame(
                id,
                Kind::Note {
                    id: own,
                    aside: true,
                },
            );
            return (close, false);
        }
        self.push_frame(
            id,
            Kind::Note {
                id: None,
                aside: false,
            },
        );
        (self.enter_own(id, local), true)
    }

    /// Opens what the element's own handling starts; returns what its end does.
    fn enter_own(&mut self, id: NodeId, local: &str) -> Option<Close> {
        let tree = self.tree;
        match self.mode() {
            Mode::Code => match local {
                "br" => {
                    self.line_break();
                    None
                }
                l if is_block(l) => {
                    self.code_break();
                    Some(Close::CodeBreak)
                }
                _ => None,
            },
            Mode::Inline => match local {
                "br" => {
                    self.line_break();
                    None
                }
                l if is_block(l) => {
                    self.separate();
                    Some(Close::Separate)
                }
                _ => None,
            },
            Mode::Flow => {
                // Its own id, else the id placed in its empty slot ([`Walker::place_ids`]).
                let own = id_attr(tree, id).or_else(|| self.slot_id.take());
                let part = self.part_in_place(id, local);
                match local {
                    "br" => {
                        self.line_break();
                        None
                    }
                    "hr" => {
                        self.flush();
                        self.top().emit(HBlock::Rule);
                        None
                    }
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        self.mark_cell(true);
                        let level = local.as_bytes()[1] - b'0';
                        self.push_frame(
                            id,
                            Kind::Heading {
                                level,
                                id: own.clone(),
                            },
                        )
                    }
                    "p" => {
                        self.flush();
                        self.top().inl.id = own.clone();
                        Some(Close::Para)
                    }
                    "pre" | "xmp" | "listing" | "plaintext" => {
                        // The language: a `language-` class on a `code` child, else on `pre`.
                        let from_code = tree.children(id).iter().find_map(|&c| {
                            let e = tree.element(c)?;
                            (e.ns == Ns::Html && e.local == "code")
                                .then(|| language(tree.attr(c, "class")))
                                .flatten()
                        });
                        let lang = from_code.or_else(|| language(tree.attr(id, "class")));
                        // A class that names no language Rezzer reads (`brush: js`, `hljs`).
                        let has_class = |n| {
                            tree.attr(n, "class")
                                .is_some_and(|c: &str| !c.trim().is_empty())
                        };
                        let class_unread = lang.is_none()
                            && (has_class(id)
                                || tree.children(id).iter().any(|&c| {
                                    tree.element(c)
                                        .is_some_and(|e| e.ns == Ns::Html && e.local == "code")
                                        && has_class(c)
                                }));
                        self.push_frame(
                            id,
                            Kind::Code {
                                lang,
                                class_unread,
                                id: own.clone(),
                                text: String::new(),
                                brk: false,
                            },
                        )
                    }
                    "ul" | "ol" | "menu" | "dir" => {
                        let ordered = local == "ol";
                        let in_cell = self.list_in_cell();
                        let close = self.push_frame(
                            id,
                            Kind::List {
                                ordered,
                                start: ordered
                                    .then(|| tree.attr(id, "start").and_then(parse_int))
                                    .flatten(),
                                reversed: ordered && tree.attr(id, "reversed").is_some(),
                                id: own.clone(),
                                items: Vec::new(),
                                values: Vec::new(),
                                before: Vec::new(),
                                endnotes: notes::list_in_endnotes(tree, id),
                            },
                        );
                        self.list_opened(in_cell, id);
                        close
                    }
                    "li" if part => {
                        let value = tree.attr(id, "value").and_then(parse_int);
                        self.push_frame(id, Kind::Item { value })
                    }
                    "dl" => {
                        let in_cell = self.list_in_cell();
                        let close = self.push_frame(
                            id,
                            Kind::Dl {
                                id: own.clone(),
                                groups: Vec::new(),
                            },
                        );
                        self.list_opened(in_cell, id);
                        close
                    }
                    "dt" if part => self.push_frame(id, Kind::Dt),
                    "dd" if part => self.push_frame(id, Kind::Dd),
                    "blockquote" => self.push_frame(
                        id,
                        Kind::Quote {
                            cite: tree.attr(id, "cite").map(str::to_owned),
                            mail: tree
                                .attr(id, "type")
                                .is_some_and(|t| t.trim().eq_ignore_ascii_case("cite")),
                            id: own.clone(),
                        },
                    ),
                    "aside" => self.push_frame(id, Kind::Aside { id: own.clone() }),
                    "figure" => self.push_frame(
                        id,
                        Kind::Figure {
                            id: own.clone(),
                            caption: None,
                        },
                    ),
                    "figcaption" if part => self.push_frame(id, Kind::Caption),
                    "details" => self.push_frame(
                        id,
                        Kind::Details {
                            id: own.clone(),
                            open: tree.attr(id, "open").is_some(),
                            summary: None,
                        },
                    ),
                    "summary" if part => self.push_frame(id, Kind::Summary),
                    "table" => {
                        let description = self.table_description(id);
                        let marks = TableMarks::of(
                            tree.attr(id, "role"),
                            tree.attr(id, "summary").is_some(),
                            ["aria-label", "aria-labelledby", "aria-describedby"]
                                .iter()
                                .any(|a| tree.attr(id, a).is_some()),
                        );
                        self.push_frame(
                            id,
                            Kind::Table(Box::new(TableBuild::new(own.clone(), description, marks))),
                        )
                    }
                    "thead" | "tbody" | "tfoot" if part => {
                        self.push_frame(id, Kind::Group(GroupBuild::new(local)))
                    }
                    "tr" if part => self.push_frame(id, Kind::Row(RowBuild::new(id))),
                    "td" | "th" if part => self.open_cell(id, local),
                    "caption" if part => self.push_frame(id, Kind::TableCaption),
                    "address" => {
                        self.flush();
                        self.address.push((self.frames.len(), false));
                        Some(Close::Address)
                    }
                    "form" => {
                        // A form in a table cell is block structure a data cell does not hold.
                        self.mark_cell(false);
                        self.flush();
                        Some(Close::Flush)
                    }
                    l if is_block(l) => {
                        self.flush();
                        Some(Close::Flush)
                    }
                    _ => None,
                }
            }
        }
    }

    fn close(&mut self, close: Close) {
        match close {
            Close::Frame => self.close_frame(),
            Close::Flush => self.flush(),
            Close::Para => {
                self.flush();
                self.top().inl.id = None;
            }
            Close::Address => {
                self.flush();
                self.address.pop();
            }
            Close::Separate => self.separate(),
            Close::CodeBreak => self.code_break(),
            Close::Inline => self.close_inline(),
            Close::Host(host) => self.drain_slotted(host),
            Close::EndFlat => {
                self.end_flat_to(1);
                let outer = self.flat_saved.pop();
                let FlatRun {
                    flat,
                    flat_blocks,
                    flat_framers,
                    ended_blocks,
                    pending,
                    open_base,
                } = outer.unwrap_or(FlatRun {
                    flat: None,
                    flat_blocks: Vec::new(),
                    flat_framers: Vec::new(),
                    ended_blocks: Vec::new(),
                    pending: None,
                    open_base: 0,
                });
                self.flat = flat;
                self.flat_blocks = flat_blocks;
                self.flat_framers = flat_framers;
                self.ended_blocks = ended_blocks;
                self.pending = pending;
                self.open_base = open_base;
            }
        }
    }

    /// Pushes what the walk enters for the element `id`, so that it comes off the stack in
    /// order. For a host with a declarative shadow root (spec 13.5): the shadow tree's
    /// children in place of its own, then the light children no slot takes (the hidden check
    /// leaves them out; the walk still counts their scripts and handlers); the light children a
    /// slot takes wait for that slot. For such a slot: those light children, then its own
    /// children (its fallback, which the hidden check leaves out when the slot takes any).
    /// Else its children. Below the depth cap a host's shadow tree is already flat in this
    /// order ([`Tree::cap_depth`]).
    fn push_content(&mut self, id: NodeId, stack: &mut Vec<Step>) {
        let host = self.tree.element(id).is_some_and(|e| e.shadow.is_some());
        if host {
            // After the host's content: the light children of slots the walk never entered.
            stack.push(Step::Exit(Close::Host(id)));
        }
        let kids = self.composed.children(self.tree, id);
        // What is not rendered comes after what is: the hidden check leaves it out, the walk
        // still lists and counts its scripts and handlers.
        stack.extend(kids.left.iter().rev().map(|&c| Step::Enter(c)));
        stack.extend(kids.shown.iter().rev().map(|&c| Step::Enter(c)));
    }

    /// Below the depth cap: a flat node that stood in `above`, an element whose content the
    /// walk does not read. It is left out as above the cap: its scripts and handlers listed,
    /// a slot's light child counted in [`WalkFacts::slotted_left_out`], and content no other
    /// loss names counted in [`WalkFacts::lifted_left_out`]. Outside a formula (`in_formula`
    /// false) a part of an svg or math in such content is counted as such, as without the cap.
    fn left_lifted(&mut self, id: NodeId, above: NodeId, in_formula: bool) {
        let tree = self.tree;
        let kind = self.unread.get(&above).copied().unwrap_or(Unread::Named);
        let light = matches!(tree.lifted_slot(id), Some(Some(_)));
        let in_light = light || self.unread_light.contains(&above);
        match tree.kind(id) {
            NodeKind::Text(t) if !t.trim().is_empty() => {
                let foreign = tree
                    .element(above)
                    .is_some_and(|e| e.ns == Ns::Svg || e.ns == Ns::MathMl);
                if light {
                    self.slotted_left_out = self.slotted_left_out.saturating_add(1);
                } else if kind == Unread::Lost && !in_light && (in_formula || !foreign) {
                    self.lifted_left_out = self.lifted_left_out.saturating_add(1);
                }
            }
            NodeKind::Element(e) => {
                if light {
                    self.slotted_left_out = self.slotted_left_out.saturating_add(1);
                }
                self.list_any(id);
                let foreign = e.ns == Ns::Svg || e.ns == Ns::MathMl;
                // Only under content no other count or loss names (an annotation): what is
                // read (an object's alt text) or named (media, select) is not counted again.
                if kind == Unread::Lost && !in_formula && foreign && !in_light {
                    self.foreign_parts = self.foreign_parts.saturating_add(1);
                } else if kind == Unread::Lost
                    && !in_light
                    && (is_picture(e)
                        || (e.ns == Ns::Html && e.local == "a" && tree.attr(id, "href").is_some()))
                {
                    self.lifted_left_out = self.lifted_left_out.saturating_add(1);
                }
                if in_light && is_picture(e) {
                    self.slotted_pictures = self.slotted_pictures.saturating_add(1);
                }
                self.unread.insert(id, kind);
                if in_light {
                    self.unread_light.insert(id);
                }
            }
            _ => {}
        }
    }

    /// Below the depth cap: the flat nodes that stood in `id` in the page (the cap lifted
    /// them out of it; they follow it among its flat siblings), in order. Empty when the cap
    /// lifted nothing out of it. The places of the siblings are read once per parent.
    pub(super) fn lifted_content(&mut self, id: NodeId) -> Vec<NodeId> {
        let tree = self.tree;
        let mut out = Vec::new();
        if !tree.lifted_parents.contains(&id) {
            return out;
        }
        let Some(p) = tree.parent(id) else {
            return out;
        };
        if self.indexed.insert(p) {
            for (i, &c) in tree.children(p).iter().enumerate() {
                work::add(1);
                self.sibling_at.insert(c, i);
            }
        }
        let Some(&at) = self.sibling_at.get(&id) else {
            return out;
        };
        let mut inside = BTreeSet::from([id]);
        for &c in &tree.children(p)[at + 1..] {
            work::add(1);
            match lifted_above(tree, c) {
                Some(a) if inside.contains(&a) => {
                    inside.insert(c);
                    out.push(c);
                }
                _ => break,
            }
        }
        out
    }

    /// A child a formula does not show: a host's light child no slot takes (`light`, counted
    /// in [`WalkFacts::slotted_left_out`] unless it is white space) or a filled slot's
    /// fallback. Its scripts and handlers are listed; below the depth cap what the cap lifted
    /// out of it is left out with it.
    pub(super) fn left_out_child(&mut self, c: NodeId, light: bool) {
        let tree = self.tree;
        match tree.kind(c) {
            NodeKind::Text(t) if light && !t.trim().is_empty() => {
                self.slotted_left_out = self.slotted_left_out.saturating_add(1);
            }
            NodeKind::Element(e) => {
                if light {
                    self.slotted_left_out = self.slotted_left_out.saturating_add(1);
                    if is_picture(e) {
                        self.slotted_pictures = self.slotted_pictures.saturating_add(1);
                    }
                }
                self.list_any(c);
                self.list_unread(c);
                self.unread.insert(c, Unread::Named);
                if light {
                    self.unread_light.insert(c);
                }
            }
            _ => {}
        }
    }

    /// Light children whose slot the walk never entered (it stands in content that is not
    /// read, such as the fallback of an `object` shown as a picture): left out, counted, with
    /// their scripts and handlers listed.
    fn drain_slotted(&mut self, host: NodeId) {
        let tree = self.tree;
        for c in self.composed.left_at(host) {
            work::add(1);
            if let NodeKind::Text(t) = tree.kind(c)
                && t.trim().is_empty()
            {
                continue;
            }
            self.slotted_left_out = self.slotted_left_out.saturating_add(1);
            let mut stack = vec![c];
            while let Some(n) = stack.pop() {
                work::add(1);
                let Some(e) = tree.element(n) else {
                    continue;
                };
                self.list_any(n);
                if is_picture(e) {
                    self.slotted_pictures = self.slotted_pictures.saturating_add(1);
                }
                stack.extend(tree.children(n).iter().rev().copied());
            }
        }
    }

    /// Ends the top container and hands its block to the one below.
    fn close_frame(&mut self) {
        self.flush_end();
        if self.top().mode() == Mode::Inline {
            self.boundary();
        }
        let Some(mut f) = self.frames.pop() else {
            return;
        };
        if matches!(f.kind, Kind::Cell(_)) {
            self.open_cells = self.open_cells.saturating_sub(1);
        }
        // Ids inside `pre` stay with its code block.
        let code_ids: Vec<String> = if f.mode() == Mode::Code {
            f.inl
                .take()
                .into_iter()
                .filter_map(|i| match i {
                    HInline::Id(v) => Some(v),
                    _ => None,
                })
                .collect()
        } else {
            Vec::new()
        };
        let inlines = trimmed(f.inl.take());
        let blocks = f.blocks;
        let node = f.node;
        let kind = match f.kind {
            Kind::Table(t) => {
                let at = table::Ending {
                    in_cell: self.open_cells > 0,
                    stopped: self.stopped,
                };
                let (out, facts) = table::finish(*t, blocks, &mut self.chunks, &mut self.inls, at);
                self.table_model_errors = self
                    .table_model_errors
                    .saturating_add(u32::from(facts.model_error));
                self.table_stray = self.table_stray.saturating_add(facts.stray);
                self.layout_tables = self.layout_tables.saturating_add(u32::from(facts.layout));
                self.nested_tables = self.nested_tables.saturating_add(facts.nested);
                self.table_facts_left_out =
                    self.table_facts_left_out.saturating_add(facts.left_out);
                self.landmarks_in_place = self.landmarks_in_place.saturating_add(facts.regions);
                self.mains_in_place = self.mains_in_place.saturating_add(facts.mains);
                self.empty_mains = self.empty_mains.saturating_add(facts.empty_mains);
                self.values_taken = self.values_taken.saturating_add(facts.values);
                self.table_out(out);
                return;
            }
            k => k,
        };
        if let Kind::Region {
            kind: LandmarkKind::Main,
            ..
        } = &kind
            && blocks.is_empty()
        {
            self.empty_mains = self.empty_mains.saturating_add(1);
        }
        // A figure that gives a block ([`WalkFacts::figures`]), counted before the parent is
        // borrowed.
        if let Kind::Figure { caption, .. } = &kind
            && (!blocks.is_empty() || caption.as_ref().is_some_and(|c| !c.is_empty()))
        {
            self.figures = self.figures.saturating_add(1);
        }
        // A code block that gives a block with a class not read, counted the same way.
        if let Kind::Code {
            class_unread: true,
            text,
            ..
        } = &kind
            && !text.trim().is_empty()
        {
            self.code_language_unread = self.code_language_unread.saturating_add(1);
        }
        let parent = self.top();
        match kind {
            Kind::Root | Kind::Table(_) => {}
            Kind::Heading { level, id } => {
                if !inlines.is_empty() {
                    parent.emit(HBlock::Heading { level, inlines, id });
                } else if let Some(id) = id {
                    parent.emit(id_paragraph(id));
                }
            }
            Kind::Caption => {
                if let Kind::Figure { caption, .. } = &mut parent.kind {
                    *caption = Some(inlines);
                }
            }
            Kind::Summary => {
                if let Kind::Details { summary, .. } = &mut parent.kind {
                    *summary = Some(inlines);
                }
            }
            Kind::Dt => {
                if let Kind::Dl { groups, .. } = &mut parent.kind
                    && !inlines.is_empty()
                {
                    match groups.last_mut() {
                        Some(g) if g.defs.is_empty() => g.terms.push(inlines),
                        _ => groups.push(Group {
                            terms: vec![inlines],
                            defs: Vec::new(),
                        }),
                    }
                }
            }
            Kind::Dd => {
                if let Kind::Dl { groups, .. } = &mut parent.kind
                    && !blocks.is_empty()
                {
                    match groups.last_mut() {
                        Some(g) => g.defs.push(blocks),
                        None => groups.push(Group {
                            terms: Vec::new(),
                            defs: vec![blocks],
                        }),
                    }
                }
            }
            Kind::Item { value } => {
                // An empty item is kept: it still takes its number.
                if let Kind::List { items, values, .. } = &mut parent.kind {
                    items.push(blocks);
                    values.push(value);
                }
            }
            Kind::List {
                ordered,
                start,
                reversed,
                id,
                items,
                values,
                before,
                ..
            } => {
                for b in before {
                    parent.emit(b);
                }
                if !items.is_empty() {
                    let numbers = if ordered {
                        item_numbers(start, reversed, &values)
                    } else {
                        None
                    };
                    parent.emit(HBlock::List {
                        ordered,
                        start: start.and_then(|s| u32::try_from(s).ok()),
                        numbers,
                        items,
                        id,
                    });
                } else if let Some(id) = id {
                    parent.emit(id_paragraph(id));
                }
            }
            Kind::Dl { id, groups } => {
                let items: Vec<Vec<HBlock>> = groups.into_iter().filter_map(dl_item).collect();
                if !items.is_empty() {
                    parent.emit(HBlock::List {
                        ordered: false,
                        start: None,
                        numbers: None,
                        items,
                        id,
                    });
                } else if let Some(id) = id {
                    parent.emit(id_paragraph(id));
                }
            }
            Kind::Quote { cite, mail, id } => {
                if !blocks.is_empty() {
                    parent.emit(HBlock::Quote {
                        blocks,
                        cite,
                        mail,
                        id,
                    });
                } else if let Some(id) = id {
                    parent.emit(id_paragraph(id));
                }
            }
            Kind::Aside { id } => {
                if !blocks.is_empty() {
                    parent.emit(HBlock::Aside { blocks, id });
                } else if let Some(id) = id {
                    parent.emit(id_paragraph(id));
                }
            }
            Kind::Note { id, aside } => match node {
                Some(node) if !blocks.is_empty() => parent.emit(HBlock::Note {
                    blocks,
                    id,
                    node,
                    aside,
                }),
                _ => {
                    // An empty note says nothing: it is no note, as an empty aside is none.
                    for b in blocks {
                        parent.emit(b);
                    }
                    if let Some(id) = id {
                        parent.emit(id_paragraph(id));
                    }
                }
            },
            Kind::Region {
                kind,
                label,
                id,
                shape,
            } => {
                // In a cell, the region's blocks were noted as the cell's own: the region
                // block itself is not one more.
                if let Some(s) = shape {
                    match &mut parent.kind {
                        Kind::Cell(c) => c.shape.merge(s),
                        Kind::Region { shape: Some(p), .. } => p.merge(s),
                        _ => {}
                    }
                }
                if !blocks.is_empty() {
                    let b = HBlock::Region {
                        kind,
                        label,
                        blocks,
                        id,
                    };
                    if shape.is_some() {
                        parent.emit_unnoted(b);
                    } else {
                        parent.emit(b);
                    }
                } else if let Some(id) = id {
                    parent.emit(id_paragraph(id));
                }
            }
            Kind::Figure { id, caption } => {
                let caption = caption.unwrap_or_default();
                let mut blocks = blocks;
                media::caption_pictures(&mut blocks, &caption);
                if !blocks.is_empty() || !caption.is_empty() {
                    parent.emit(HBlock::Figure {
                        blocks,
                        caption,
                        id,
                    });
                } else if let Some(id) = id {
                    parent.emit(id_paragraph(id));
                }
            }
            Kind::Details { id, open, summary } => {
                let summary = summary.unwrap_or_default();
                if !blocks.is_empty() || !summary.is_empty() {
                    parent.emit(HBlock::Details {
                        summary,
                        open,
                        blocks,
                        id,
                    });
                } else if let Some(id) = id {
                    parent.emit(id_paragraph(id));
                }
            }
            Kind::TableCaption => {
                if let Kind::Table(t) = &mut parent.kind {
                    t.caption = Some(inlines);
                }
            }
            Kind::Cell(mut c) => {
                if let Some(n) = self.chunks.push(&mut c.seq, blocks) {
                    c.own.push(n);
                }
                let parent = self.frames.last_mut().map(|f| &mut f.kind);
                match parent {
                    Some(Kind::Row(r)) => r.cells.push(c),
                    Some(Kind::Group(g)) => g.loose_cell(c),
                    Some(Kind::Table(t)) => t.direct().loose_cell(c),
                    _ => {
                        let mut blocks = self.chunks.take(c.seq);
                        if self.open_cells == 0 {
                            self.inls.build_in(&mut blocks);
                        }
                        for b in blocks {
                            self.top().emit(b);
                        }
                    }
                }
            }
            Kind::Row(r) => {
                // Content outside the cells stays with the table.
                for b in blocks {
                    parent.emit(b);
                }
                match &mut parent.kind {
                    Kind::Group(g) => g.push_row(r),
                    Kind::Table(t) => t.direct().push_row(r),
                    _ => {}
                }
            }
            Kind::Group(g) => {
                for b in blocks {
                    parent.emit(b);
                }
                if let Kind::Table(t) = &mut parent.kind {
                    t.groups.push(g);
                }
            }
            Kind::Code { lang, id, text, .. } => {
                // A `pre` with no shown text (also one the depth cap lifted without its
                // content) gives no block. Ids inside it: the first in its empty id slot, the
                // others in a paragraph right after it.
                let mut ids = id.into_iter().chain(code_ids);
                if !text.trim().is_empty() {
                    let id = ids.next();
                    parent.emit(HBlock::Code { lang, text, id });
                }
                let rest: Vec<HInline> = ids.map(HInline::Id).collect();
                if !rest.is_empty() {
                    parent.emit(HBlock::Paragraph {
                        inlines: rest,
                        role: None,
                        id: None,
                    });
                }
            }
        }
        self.list_closed(node);
    }

    /// Gives what a table ended with to its container. The content of a layout table goes
    /// into a containing cell as linked chunks, so an outer table never copies it again.
    fn table_out(&mut self, out: table::Out) {
        match out {
            table::Out::Blocks(mut blocks) => {
                if self.open_cells == 0 {
                    self.inls.build_in(&mut blocks);
                }
                let parent = self.top();
                for b in blocks {
                    parent.emit(b);
                }
            }
            table::Out::Layout(seq) => {
                let chunks = &mut self.chunks;
                let last = self.frames.len() - 1;
                let f = &mut self.frames[last];
                if let Kind::Cell(c) = &mut f.kind {
                    if let Some(n) = chunks.push(&mut c.seq, std::mem::take(&mut f.blocks)) {
                        c.own.push(n);
                    }
                    c.shape.table = true;
                    c.shape.others = c.shape.others.saturating_add(seq.len);
                    chunks.join(&mut c.seq, seq);
                    // The last block is no longer the one a value may still add to.
                    f.emitted = f.emitted.saturating_add(1);
                } else if let Kind::Region { shape: Some(s), .. } = &mut f.kind {
                    // A region in a cell: the cell reads the table as it does without the
                    // region. The blocks move into the region once; deeper content is inside
                    // its own region blocks, so no level copies it again.
                    s.table = true;
                    s.others = s.others.saturating_add(seq.len);
                    for b in chunks.take(seq) {
                        f.emit_unnoted(b);
                    }
                } else {
                    let mut blocks = chunks.take(seq);
                    if self.open_cells == 0 {
                        // Out of cell context: data tables kept for flattening are built.
                        self.inls.build_in(&mut blocks);
                    }
                    for b in blocks {
                        f.emit(b);
                    }
                }
            }
        }
    }

    /// A shown text node.
    fn text(&mut self, id: NodeId, t: &str) {
        let tree = self.tree;
        // Text of an element whose content never shows as text (a script's, raw markup, a
        // form value), also when the depth cap lifted it out of its element. The hidden
        // check leaves most of it out already; this holds for any tree a caller walks with
        // another check. A `noframes` run is counted.
        if tree.text_hidden(id) {
            let noframes = tree
                .lifted_from(id)
                .or_else(|| tree.parent(id))
                .and_then(|p| tree.element(p))
                .is_some_and(|e| e.local == "noframes");
            if noframes && !t.trim().is_empty() {
                self.raw_left_out = self.raw_left_out.saturating_add(1);
            }
            return;
        }
        // Below the depth cap: the line break the cap added is replaced by the walk's own
        // decision. A line breaks before this run when one of the line-breaking elements that
        // ended since the last shown run is shown; when all of them are hidden, a browser
        // shows no break there.
        let mut t = t;
        if tree.cap_newline(id) {
            t = t.strip_prefix('\n').unwrap_or(t);
        }
        self.apply_pending();
        let marks = self.inl_state.marks.marks();
        match self.mode() {
            Mode::Code => self.code_text(t),
            Mode::Inline | Mode::Flow => self.top().inl.fold(t, marks),
        }
    }

    /// Below the depth cap: reads the block boundary of the line-breaking elements collected
    /// since the last shown node ([`Walker::collect_breaks`]) before the next shown content,
    /// a run of text or an element (so a `q` mark or a link starts after it, as above the
    /// cap). A line break happens when one of them is shown; when all of them are hidden, a
    /// browser shows no break there.
    fn apply_pending(&mut self) {
        let marker = self
            .pending
            .take()
            .is_some_and(|(_, by)| by.iter().any(|&e| !self.hidden.is_hidden(e)));
        if marker {
            self.line_boundary();
            self.ended_blocks.clear();
        }
    }

    /// A block boundary where the walk is: a new paragraph in flow, a space in an inline-only
    /// container, a line break in `pre`.
    fn line_boundary(&mut self) {
        match self.mode() {
            Mode::Code => self.code_break(),
            Mode::Inline => self.separate(),
            Mode::Flow => self.flush(),
        }
    }

    /// Collects the line-breaking elements the depth cap recorded before `id`, across the
    /// runs the walk leaves out, until the next shown run of the same flat parent.
    fn collect_breaks(&mut self, id: NodeId) {
        let parent = self.tree.parent(id);
        if self.pending.as_ref().is_some_and(|(p, _)| *p != parent) {
            self.pending = None;
        }
        if let Some(by) = self.tree.cap_break(id) {
            // Elements whose content the walk left out (the options of a `select`) break no
            // line: above the cap they are not read either.
            let shown = by.iter().filter(|e| !self.unread.contains_key(e));
            self.pending
                .get_or_insert_with(|| (parent, Vec::new()))
                .1
                .extend(shown);
        }
    }
}

/// A paragraph holding only an id: the place of a block that gives no block of its own
/// (empty), so no id is lost.
fn id_paragraph(id: String) -> HBlock {
    HBlock::Paragraph {
        inlines: vec![HInline::Id(id)],
        role: None,
        id: None,
    }
}

/// One item of a `dl`: "term: definition", the later definitions as further blocks. A term that
/// ends in a colon of its own keeps it and gets none added.
fn dl_item(g: Group) -> Option<Vec<HBlock>> {
    let mut term: Vec<HInline> = Vec::new();
    for (i, t) in g.terms.into_iter().enumerate() {
        if i > 0 {
            append(&mut term, plain(", "));
        }
        for inl in t {
            append(&mut term, inl);
        }
    }
    let mut blocks: Vec<HBlock> = g.defs.into_iter().flatten().collect();
    if term.is_empty() {
        return (!blocks.is_empty()).then_some(blocks);
    }
    // A term that already ends in a colon ("By:") gets no second one.
    let colon = inline::text_of(&term)
        .trim_end()
        .ends_with([':', '\u{ff1a}']);
    match blocks.first_mut() {
        Some(HBlock::Paragraph { inlines, .. }) => {
            append(&mut term, plain(if colon { " " } else { ": " }));
            for inl in std::mem::take(inlines) {
                append(&mut term, inl);
            }
            *inlines = term;
        }
        Some(_) => {
            if !colon {
                append(&mut term, plain(":"));
            }
            blocks.insert(
                0,
                HBlock::Paragraph {
                    inlines: term,
                    role: None,
                    id: None,
                },
            );
        }
        None => blocks.push(HBlock::Paragraph {
            inlines: term,
            role: None,
            id: None,
        }),
    }
    Some(blocks)
}
