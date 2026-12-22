// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::inline::{Anchor, Inline};
use crate::value::Value;

/// Structured knowledge beside the body. Readers may leave any facet empty.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct Facets {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub formulas: Vec<Formula>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub graphs: Vec<Graph>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub timeline: Vec<Event>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub annotations: Vec<Annotation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub embedded: Vec<Embedded>,
    /// Inputs a reader recognized as parameters of the document (assumptions, rates, limits).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<Parameter>,
    /// Validation and conditional-format rules, attached to the range they apply to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<Rule>,
    /// Form fields with their value, role and actions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<FormField>,
    /// Digital signatures and signature-like marks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub signatures: Vec<Signature>,
    /// The document's outline (bookmarks), in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outline: Vec<OutlineEntry>,
    /// What a web page or HTML mail body says about itself and how it was read. Set by the
    /// HTML reader, and later by the mail reader for an HTML body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<Page>,
    /// What a mail says about itself, with its thread, folders and parts. Set by the mail
    /// reader.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mail: Option<MailFacts>,
    /// Links from this document to other documents of the same output (a mail and its
    /// attachments), in a fixed order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<DocLink>,
    /// Facts about a file that came as a mail attachment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachment: Option<AttachmentFacts>,
    /// For each page with visible text, in page order: the share of the page its text boxes
    /// cover, from 0 to 1. Pages without visible text have no entry, so a position here is no
    /// page number.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub text_cover: Vec<f32>,
}

/// One item of a document's outline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct OutlineEntry {
    /// How deep the item stands: 1 for the top level, one more per nested level.
    pub level: u8,
    /// The title on one line, as the document's outline shows it.
    pub title: String,
    /// The page the item points at: the 1-based page of the file, as the page anchor `p<n>`
    /// names it, not its label. `None` when it points at no page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct Formula {
    pub anchor: Anchor,
    /// The original formula text.
    pub expression: String,
    /// For example `excel`, `openformula`, `pdf-js`, `mathcad`, `cad-expression`.
    pub dialect: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<Anchor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
    /// Id of the group of formulas that share one pattern.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latex: Option<String>,
    /// Evidence or remarks, for example how often an observed relation holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// What sort of formula this is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<FormulaKind>,
    /// The area an array, spill or data table formula fills, or the cells a pattern group
    /// covers (set on every member).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<Anchor>,
    /// The formula text as stored, only when `expression` differs (OpenFormula `of:=[.B4]`
    /// shown as `=B4`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original: Option<String>,
}

impl Formula {
    /// True for a defined name or a lambda (kind `Name` or `Lambda`, or an anchor
    /// `name:<name>`): a named value or function, not a formula in a cell.
    pub fn is_name(&self) -> bool {
        matches!(self.kind, Some(FormulaKind::Name | FormulaKind::Lambda))
            || self.anchor.0.starts_with("name:")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FormulaKind {
    Cell,
    Shared,
    Array,
    Spill,
    DataTable,
    Name,
    Lambda,
}

/// An input a reader recognized as a parameter, with its label and unit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct Parameter {
    pub anchor: Anchor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// Where the unit came from: `label`, `unit-cell` (the cell right of the value),
    /// `number-format`, `convert` or `header`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit_source: Option<String>,
    /// How many formulas read this parameter.
    #[serde(default)]
    pub read_by: u32,
    /// The parts that name the parameter, from wide to narrow: for a cell in a sheet region
    /// the region's caption heading, its section headings, the column header path parts and
    /// the label of its row; else the one label found beside or above it. `label` is these
    /// parts joined with " / ".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub path: Vec<String>,
}

/// A validation or conditional-format rule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct Rule {
    /// `validation` or `conditional-format`.
    pub kind: String,
    /// The range the rule applies to.
    pub anchor: Anchor,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub formulas: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Input,
    Constant,
    Result,
    Intermediate,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct Graph {
    pub id: String,
    /// For example `dependency`, `link`, `reply`, `feature-tree`, `assembly`, `netlist`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nodes: Vec<Node>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edges: Vec<Edge>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct Node {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Anchor>,
}

/// A directed edge between two [`Node`] ids.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct Edge {
    pub from: String,
    pub to: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Anchor>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct Event {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    /// For example `revision`, `insert`, `delete`, `save`, `log`, `note`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Anchor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// A comment, highlight, note or other annotation, attached to its passage by anchor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct Annotation {
    /// For example `comment`, `highlight`, `note`, `ink`, `free-text`, `sticky`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Anchor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quoted: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub body: Vec<Inline>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replies: Vec<Annotation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved: Option<bool>,
}

/// Scripts, macros, embedded objects, attachments and external references. Never run or
/// followed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct Embedded {
    pub kind: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// A script's source. Listed, never run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// A form field. The anchor is `field:<full name>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct FormField {
    pub anchor: Anchor,
    pub name: String,
    /// The user-facing label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The label the page prints for the field (by its box), when one is clear.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub printed_label: Option<String>,
    /// The text a choice field shows for its value, when it differs from the value (an
    /// export value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
    /// `text`, `checkbox`, `radio`, `button`, `combo`, `list`, `signature` or `unknown`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
    /// What the format does to the value, in words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    /// Position in the calculation order, counted from 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calc_order: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<FieldAction>,
    /// For example `read-only`, `required`, `no-export`, `multiline`, `password`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    /// Physical pages (1-based) that show the field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pages: Vec<u32>,
    /// The group the field belongs to: the legend of the `fieldset` around an HTML form
    /// control. `None` when the field stands alone or the reader sets no group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

/// A script a field runs on an event. Listed, never run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct FieldAction {
    /// For example `calculate`, `format`, `keystroke`, `validate`, `focus`, `blur`, `mouse-up`.
    pub trigger: String,
    pub script: String,
    /// What the script does, in words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub words: Option<String>,
}

/// A digital signature or a signature-like mark.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct Signature {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Anchor>,
    /// `field`, [`Signature::USAGE_RIGHTS`] or `doc-mdp`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub_filter: Option<String>,
    pub covers_whole_file: bool,
    /// How many revisions were saved after this signature.
    #[serde(default)]
    pub later_revisions: u32,
}

impl Signature {
    /// The kind of a usage rights signature: it unlocks features of a viewer and does not
    /// sign the content.
    pub const USAGE_RIGHTS: &'static str = "usage-rights";
}

/// Facts about the file as a whole. A closed set of keys: only these can reach the frontmatter.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct FileFacts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pages: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tagged: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encrypted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signatures: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revisions: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form_fields: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_javascript: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layers: Option<u32>,
}

impl FileFacts {
    /// True when no fact is set.
    pub fn is_empty(&self) -> bool {
        *self == FileFacts::default()
    }
}

// The page facet: what an HTML page says about itself and how Rezzer read it. Every field
// is optional or a list, so a reader fills only what the page holds, and an empty field is
// left out of the JSON.

/// What a web page or HTML mail body says about itself, and how it was read. Strings that
/// come from the page are as written, except where a field says otherwise.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct Page {
    /// Which parser read the page: `html`, `xml` or `xml-then-html` (read as XML first, then
    /// again as HTML because it was not well-formed XML).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub parser: String,
    /// The document type declaration as written. `None` means there is none, so a browser
    /// would use quirks mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doctype: Option<String>,
    /// Where the text encoding came from: `bom`, `transport`, `meta`, `xml-declaration`,
    /// `xml-utf-16` (an XML page in UTF-16 without a byte order mark, known by the byte
    /// pattern of `<?xml`), `utf-8` or `detected`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub encoding_from: String,
    /// The encoding label the page or its transport declared, as written, when one was
    /// found (it may differ from the encoding used).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared_encoding: Option<String>,
    /// The text of the `title` element as written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The base address of the page: the first `base href`, resolved, else the address the
    /// input came with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// The `target` of the first `base` element that has one, as written: where the page's
    /// links open (`_blank`, a frame name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_target: Option<String>,
    /// The address the page claims for itself (`link rel=canonical`, else `og:url`): only an
    /// absolute http(s) address, or a relative one resolved against an http(s) base, login
    /// removed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical: Option<String>,
    /// The address the page was saved from, with the record it comes from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<SourceUrl>,
    /// Who saved the page and when, from a save record (MHTML headers or a SingleFile
    /// banner).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved: Option<SavedBy>,
    /// The `meta name` and `content` pairs in document order. The content of a secret
    /// name (a CSRF token, a cookie) is the text `value withheld`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub meta: Vec<(String, String)>,
    /// The Open Graph pairs (`og:` properties) as (property, content).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open_graph: Vec<(String, String)>,
    /// The Twitter card pairs (`twitter:` names) as (name, content).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub twitter: Vec<(String, String)>,
    /// A `meta http-equiv=refresh` redirect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh: Option<Refresh>,
    /// The `link` elements of the head (style sheets, feeds, alternates and so on).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<HeadLink>,
    /// Dates the page states about itself, each with where it was found.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dates: Vec<PageDate>,
    /// Things the page describes as structured data (JSON-LD and microdata).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entities: Vec<Entity>,
    /// The index in `entities` of the page's main entity (spec 6.6: the article, posting or
    /// other creative work the page is), when the page has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_entity: Option<u32>,
    /// JSON-LD blocks that did not parse, as written, each cut at 64 KiB.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub json_ld_raw: Vec<String>,
    /// The page regions (navigation, header, footer, sidebars) and what was done with them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub landmarks: Vec<Landmark>,
    /// The links of the body, in document order, up to a cap.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub link_list: Vec<PageLink>,
    /// How many links are not in `link_list`: they came after its entry cap, their address is
    /// over the byte cap, or they came after the list's addresses reached their total.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub more_links: u64,
    /// Counts and groupings over all the links of the body.
    #[serde(default, skip_serializing_if = "LinkStats::is_empty")]
    pub link_stats: LinkStats,
    /// Notes on the tables of the body.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tables: Vec<TableNote>,
    /// The pictures of the body, with how each is stored.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pictures: Vec<PictureNote>,
    /// The candidate addresses of each `picture` element's `source` elements, stored once
    /// for all its pictures (see [`PictureNote::source_list`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub picture_sources: Vec<Vec<String>>,
    /// Facts about the MHTML archive the page came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mhtml: Option<MhtmlFacts>,
    /// Counts of things the page holds that Rezzer lists but does not read as text.
    #[serde(default, skip_serializing_if = "PageCounts::is_empty")]
    pub counts: PageCounts,
}

fn is_zero_u64(n: &u64) -> bool {
    *n == 0
}

fn is_zero_u32(n: &u32) -> bool {
    *n == 0
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// The address a page was saved from and the record that says so.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct SourceUrl {
    /// The address (`http` or `https`, user information removed).
    #[serde(default)]
    pub url: String,
    /// The record: `mhtml`, `saved-from comment` or `singlefile comment`.
    #[serde(default)]
    pub from: String,
}

/// Who saved a page and when.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct SavedBy {
    /// The program that saved the page, when the record names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    /// The save date as RFC 3339, only when the written date could be read as one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    /// The save date as the record wrote it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date_written: Option<String>,
}

/// A `meta http-equiv=refresh` instruction.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct Refresh {
    /// The wait in seconds before the browser follows it.
    #[serde(default)]
    pub seconds: u32,
    /// Where it goes, as written. `None` reloads the same page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

/// A `link` element of the head.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct HeadLink {
    /// The relation (`rel`) as written, for example `canonical` or `alternate`.
    #[serde(default)]
    pub rel: String,
    /// The address as written.
    #[serde(default)]
    pub href: String,
    /// The address resolved against the base, when there is a base and the address is
    /// relative.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved: Option<String>,
    /// The media type (`type`) the link declares.
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
    /// The language (`hreflang`) of the target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hreflang: Option<String>,
    /// The `title` of the link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

impl HeadLink {
    /// The link's web address: the resolved form, else the address as written, whichever is
    /// an absolute http(s) address ([`is_web_address`]). `None` for a `file:` path, a
    /// `javascript:` or `data:` address, or a relative one with no web base to resolve it.
    pub fn web_address(&self) -> Option<&str> {
        self.resolved
            .as_deref()
            .filter(|r| is_web_address(r))
            .or_else(|| Some(self.href.as_str()).filter(|h| is_web_address(h)))
    }
}

/// True for an absolute http(s) address with a host (`https://ex.org/a`, any case): the only
/// addresses that name a place on the web. A `file:` path names a folder on a machine, a
/// `javascript:` or `data:` address goes nowhere, and a relative or scheme-relative one
/// (`/a`, `//cdn.example/p`) or a scheme without `//` (`https:ex.org`) is no absolute address.
pub fn is_web_address(address: &str) -> bool {
    let Some((scheme, rest)) = address.split_once(':') else {
        return false;
    };
    let web = scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https");
    web && rest
        .strip_prefix("//")
        .and_then(|r| r.chars().next())
        .is_some_and(|c| !matches!(c, '/' | '?' | '#' | '\\'))
}

/// A date the page states about itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct PageDate {
    /// `published` or `modified`.
    #[serde(default)]
    pub key: String,
    /// The date as the page wrote it.
    #[serde(default)]
    pub value: String,
    /// Where it was found: the `meta` name or Open Graph property as the page writes it (for
    /// example `article:published_time` or `DC.date`), or `json-ld` for structured data.
    #[serde(default)]
    pub source: String,
}

/// A thing the page describes as structured data.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct Entity {
    /// The types (`@type` or `itemtype`), for example `Article`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub types: Vec<String>,
    /// For microdata: the full `itemtype` address of each type, in the order of `types`
    /// (`https://schema.org/Article`). Empty for JSON-LD.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub type_addresses: Vec<String>,
    /// The identifier (`@id` or `itemid`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The name, when the entity has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// True when the name was cut at its cap: it holds only the start of what the page wrote.
    #[serde(default, skip_serializing_if = "is_false")]
    pub name_cut: bool,
    /// `json-ld` or `microdata`.
    #[serde(default)]
    pub source: String,
    /// The properties kept, in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub properties: Vec<EntityProperty>,
    /// True when the entity's keys and types are not known to be schema.org terms: its JSON-LD
    /// block names a context of another vocabulary, or holds an inline context that was not
    /// read. Such an entity gives no schema.org author, publisher, date or main entity.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub foreign_context: bool,
    /// How many more properties the entity had than the cap kept.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub more_properties: u32,
}

/// One property of an [`Entity`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct EntityProperty {
    /// The property name.
    #[serde(default)]
    pub key: String,
    /// The value as text. Empty when the value is another entity.
    #[serde(default)]
    pub value: String,
    /// The index into `Page::entities` when the value is another entity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity: Option<u32>,
    /// True when the value was cut at its cap: it holds only the start of what the page wrote.
    #[serde(default, skip_serializing_if = "is_false")]
    pub cut: bool,
}

/// A region of the page (navigation, header, footer, a sidebar) and what was done with it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct Landmark {
    /// The kind, for example `main`, `navigation`, `header`, `footer`, `aside`.
    #[serde(default)]
    pub kind: String,
    /// The accessible label of the region, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The reserved name of the region (`chrome:outside`, `chrome:<n>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Anchor>,
    /// The anchor of the section in the body that holds the region's text (`h:<slug>`), so a
    /// reader of the facts finds the section.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<Anchor>,
    /// True when the region was moved from where it stands in the page.
    #[serde(default, skip_serializing_if = "is_false")]
    pub moved: bool,
    /// Where it stands in the page, in words, when it was moved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    /// How many characters of text the region holds.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub characters: u64,
}

/// A link of the body.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct PageLink {
    /// The address as stored: user information removed, a `javascript:` address reduced to
    /// its scheme, a `data:` address reduced to its type and size.
    #[serde(default)]
    pub href: String,
    /// The address resolved against the base, user information removed (the body writes an
    /// in-page link as the fragment of its heading instead).
    #[serde(default)]
    pub target: String,
    /// The link text.
    #[serde(default)]
    pub text: String,
    /// The `rel` words.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rel: Vec<String>,
    /// The anchor the link points at inside the page, when it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Anchor>,
}

/// Counts and groupings over all the links of the body.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct LinkStats {
    /// Links to the same page or the same site (the host of the page's address), and relative
    /// addresses of a page with no address.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub internal: u64,
    /// Links to other sites.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub external: u64,
    /// Links to an anchor or a fragment that does not exist in the page.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub broken: u64,
    /// The first few broken links, as written.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub broken_first: Vec<String>,
    /// Link counts by scheme, as (scheme, count), sorted by scheme name. Only the first 32
    /// schemes met are named, and only schemes of at most 40 bytes; the links of all others are
    /// summed in a last entry named `other schemes` (after the sorted ones).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub by_scheme: Vec<(String, u64)>,
    /// The external hosts linked most, as (host, count), most used first, equal counts by host
    /// name; at most ten.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub top_hosts: Vec<(String, u64)>,
}

impl LinkStats {
    /// True when nothing is counted.
    pub fn is_empty(&self) -> bool {
        *self == LinkStats::default()
    }
}

/// A note on one table of the body.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct TableNote {
    /// The anchor of the table block: the one a link gave it (`id:<id>`), else `table:<n>`
    /// (the HTML reader numbers the data tables of the body from 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Anchor>,
    /// True when the first column holds row headers.
    #[serde(default, skip_serializing_if = "is_false")]
    pub header_column: bool,
    /// Columns whose cells carry a hidden sort key (`data-sort-value` or a `data` value) that
    /// differs from the visible text, as (column heading, number of such cells). The keys
    /// themselves are not kept; there is no sort direction here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sort_keys: Vec<(String, u64)>,
    /// Set when the table was used for page layout, not data, and how it was read. The HTML
    /// reader does not fill it: it unwraps layout tables and counts them in a loss.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<String>,
    /// The description the page gives the table (`summary` or `aria-describedby`; the
    /// caption is written with the table, not here).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// A picture of the body and how it is stored.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct PictureNote {
    /// The address as stored (a `data:` address is reduced to its type and size).
    #[serde(default)]
    pub target: String,
    /// The alternative text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt: Option<String>,
    /// The width attribute as written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<String>,
    /// The height attribute as written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<String>,
    /// `data` (inline), `part` (a part of the archive), `part-missing`, `local`, `remote` or
    /// `svg` (inline SVG markup).
    #[serde(default)]
    pub kind: String,
    /// The candidate addresses of the picture's own `srcset`, as written.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<String>,
    /// The index (0-based) in [`Page::picture_sources`] of the source list of the
    /// `picture` element the picture stands in, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_list: Option<u32>,
    /// Why the page marks the picture as decoration, in the page's own terms: `alt` (an
    /// empty alt text), `role` (`presentation` or `none`), `aria-hidden`. Empty when it does
    /// not.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub decorative: Vec<String>,
    /// A `src` address the reader dropped for its size, reduced to its type (`data:image/png`),
    /// when the picture was read from another candidate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dropped: Option<String>,
}

/// Facts about the MHTML archive a page came from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct MhtmlFacts {
    /// Parts in the archive.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub parts: u32,
    /// Parts that nothing in the page refers to.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub unused_parts: u32,
    /// The `Content-Location` of the root part.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_location: Option<String>,
}

/// Counts of things a page holds that Rezzer lists but does not read as text.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct PageCounts {
    /// `script` elements (never run).
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub scripts: u64,
    /// Data blocks (`script` of a data type, `template` data).
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub data_blocks: u64,
    /// The largest data block whose size is known, as (name, size in bytes): the name its
    /// `Embedded` entry has (its `id`, else `data block <n>`). Only listed data blocks are
    /// looked at: one past the listing's limits is counted in `data_blocks` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub largest_data_block: Option<(String, u64)>,
    /// Event handler attributes (`on...`).
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub handlers: u64,
    /// Comments in the source.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub comments: u64,
    /// Head links that only serve the browser (icons, preload, prefetch, preconnect,
    /// dns-prefetch, modulepreload): counted, not listed (spec 6.1).
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub browser_links: u64,
    /// `template` elements.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub templates: u64,
    /// Tables used for page layout: unwrapped, their cells read as text (spec 9.2).
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub layout_tables: u64,
    /// `figure` elements of the whole page, nested ones too. A figure leaves no block of its
    /// own (its pictures and caption stand in the flow), so the reader counts them.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub figures: u64,
    /// Code blocks with no language whose element has a class the reader does not read for
    /// one (`brush: js`; the HTML reader reads only `language-*`), in the whole page.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub code_language_unread: u64,
    /// Frames (`iframe`, `frame`).
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub frames: u64,
    /// Pictures that are one pixel, so they only track the reader.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub tracking_pixels: u64,
    /// Spacer pictures and elements used only for spacing.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub spacers: u64,
    /// Values left out of the output on purpose (passwords and other secrets).
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub withheld: u64,
    /// Custom element names (`x-widget`) and how often each occurs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_elements: Vec<(String, u64)>,
}

impl PageCounts {
    /// True when nothing is counted.
    pub fn is_empty(&self) -> bool {
        *self == PageCounts::default()
    }
}

// The mail facets: what a mail says about itself (envelope, thread, parts) and how a
// document links to other documents. Every field is optional, a list or a string that may be
// empty, so a reader fills only what it has, and an empty field is left out of the JSON.

/// What a mail says about itself, from the mail alone, plus the folders it was read in.
/// Strings that come from the mail are decoded but otherwise as written, except where a
/// field says otherwise.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct MailFacts {
    /// The Message-ID without angle brackets. `None` when the mail has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The mail's key: the name of its document (`mail/<key>`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
    /// `content` when the key comes from the content because the mail has no Message-ID;
    /// `None` when it comes from the Message-ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id_from: Option<String>,
    /// The key of the thread the mail belongs to.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub thread: String,
    /// The `Date` header as RFC 3339, only when it could be read as a date.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    /// The `Date` header as written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date_written: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub from: Vec<MailAddress>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub to: Vec<MailAddress>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cc: Vec<MailAddress>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bcc: Vec<MailAddress>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reply_to: Vec<MailAddress>,
    /// The mailboxes the mail was read in, each path joined by `/`, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<String>,
    /// The account the mail was read in, as the store layout names it on disk (Apple Mail's
    /// `V<n>/<account>/` folder); `None` when the layout shows no account (a Maildir, a single
    /// mailbox or file). Never an address from the settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// `sent` or `received`, when the folders or the account tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<String>,
    /// Labels (Gmail labels, keywords, tags), folded, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    /// The file format the mail was read from: `eml`, `emlx`, `mbox` or `maildir`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source_format: String,
    /// Where the mail was found inside its source (a path in a store, a mailbox and its
    /// place), when the source holds more than one mail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource: Option<String>,
    /// The mails named by `In-Reply-To`, in header order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub in_reply_to: Vec<MailRef>,
    /// The mails named by `References`, in header order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<MailRef>,
    /// The attachments and inline parts that are files, in part order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<MailAttachment>,
    /// The mails attached as `message/rfc822` parts, in part order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forwards: Vec<MailRef>,
    /// How many copies of the mail one run met and whether they differ. `None` for one copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copies: Option<MailCopies>,
}

/// One item of an address list (`From`, `To`, `Cc`, `Bcc`, `Reply-To`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct MailAddress {
    /// The display name. For an item that is not an address (`address` is `None`), the item
    /// as written, not a display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The address (`local@domain`), when the item holds one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// The name of the group the item is in (`Team: a@x, b@y;`). `None` outside a group and
    /// for a group with no name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

/// A mail named by another mail: its Message-ID and the key of its document.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct MailRef {
    /// The Message-ID without angle brackets.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// The key of the mail's document (`mail/<key>`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
}

/// A part of a mail that is a file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct MailAttachment {
    /// The file name the part gives, decoded. `None` when it gives none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The media type of the part, lowercase, without parameters.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mime: String,
    /// The decoded size in bytes.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub size: u64,
    /// The SHA-256 of the decoded bytes, lowercase hex.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sha256: String,
    /// The key of the attachment's document (`attachment/<key>`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
    /// Where the part stands in the MIME tree (`2`, `1.3`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub part: String,
    /// True when the part is shown in the body (a picture the HTML body refers to).
    #[serde(default, skip_serializing_if = "is_false")]
    pub inline: bool,
}

/// How many copies of one mail a run met.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct MailCopies {
    /// The number of copies met, the chosen one included.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub count: u32,
    /// True when the copies differ in their bytes.
    #[serde(default, skip_serializing_if = "is_false")]
    pub differ: bool,
}

/// A link from this document to another document of the same output.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct DocLink {
    /// What the link means, for example `attachment-of`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kind: String,
    /// The target document as a wikilink target, for example `mail/<key>`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub target: String,
}

/// Facts about a file that came as a mail attachment.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct AttachmentFacts {
    /// The SHA-256 of the file's bytes, lowercase hex.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sha256: String,
    /// The names the file was attached under, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<String>,
}
