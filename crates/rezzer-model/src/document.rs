// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::block::Block;
use crate::facet::{Facets, FileFacts, Role};
use crate::format::FormatId;
use crate::geometry::Geometry;
use crate::inline::Anchor;
use crate::loss::Loss;
use crate::picture::{PictureFacts, Reason, Verdict};
use crate::region::RegionNote;
use crate::value::Value;

/// Version of the model JSON. Bump it on every incompatible change.
pub const MODEL_VERSION: u32 = 1;

/// One read file: where it came from, its properties, its body, facets, assets and losses.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct Document {
    pub model_version: u32,
    pub source: SourceInfo,
    #[serde(default)]
    pub properties: Properties,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub body: Vec<Block>,
    #[serde(default)]
    pub facets: Facets,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assets: Vec<Asset>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub losses: Vec<Loss>,
    /// The regions a paged reader found on its pages, page by page (see [`RegionNote`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub regions: Vec<RegionNote>,
    /// The structured overview, filled by the enrich pass `overview`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overview: Option<Overview>,
    /// What a vision run read and could not read; `None` without a vision run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vision: Option<crate::VisionFacts>,
    /// Where a paged source puts its blocks, rules and pictures, when the read asked for it.
    /// Never serialized: not in the model JSON, the JSON schema or the cache.
    #[serde(skip)]
    #[schemars(skip)]
    pub geometry: Option<Box<Geometry>>,
}

impl Document {
    /// Whether the document is a mail (an EML, an Apple Mail message, a mail of an mbox or a
    /// Maildir, a forwarded mail): it has mail facts or a mail format. An HTML body is then a
    /// body of the mail, no page: its page addresses do not describe the document.
    pub fn is_mail(&self) -> bool {
        self.facets.mail.is_some()
            || matches!(
                self.source.format,
                FormatId::Eml | FormatId::Emlx | FormatId::Mbox
            )
    }

    /// An empty document of the current [`MODEL_VERSION`].
    pub fn new(source: SourceInfo) -> Document {
        Document {
            model_version: MODEL_VERSION,
            source,
            properties: Properties::default(),
            body: Vec::new(),
            facets: Facets::default(),
            assets: Vec::new(),
            losses: Vec::new(),
            regions: Vec::new(),
            overview: None,
            vision: None,
            geometry: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct SourceInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub name: String,
    /// Lowercase hex.
    pub sha256: String,
    pub size: u64,
    pub format: FormatId,
    pub detection: Detection,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<String>,
    /// The file's birth time from the file system, in the format of `modified`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<String>,
    /// The address the file was downloaded from, as the file system recorded it. Only
    /// `http`, `https` and `ftp`, without user and password.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub downloaded_from: Option<String>,
    /// Tags the file system keeps for the file (Finder tags, `user.xdg.tags`), as written.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub file_tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reader: Option<ReaderInfo>,
}

/// Why the detector chose a format.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct Detection {
    pub confidence: Confidence,
    pub evidence: String,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    Guess,
    Likely,
    Certain,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct ReaderInfo {
    pub id: String,
    pub version: String,
}

/// Document properties as typed values.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct Properties {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub authors: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keywords: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub custom: BTreeMap<String, Value>,
    /// Facts about the file as a whole (page count, signed, encrypted and so on).
    #[serde(default, skip_serializing_if = "FileFacts::is_empty")]
    pub facts: FileFacts,
    /// Where `title` was found when the file's own properties give none, in words (for
    /// example `largest heading in the top third of page 1`). `None` when the title is the
    /// file's own or there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_from: Option<String>,
    /// The date the document's own text gives as its date (a printed `Datum 01.02.2026`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_date: Option<FoundDate>,
}

/// A date found in the document's text, with where it was found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct FoundDate {
    /// The date as `YYYY-MM-DD`.
    pub date: String,
    /// Where it was found, in words (for example `date label Datum on page 1`).
    pub from: String,
}

/// An extracted picture or file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct Asset {
    /// The asset's id, unique in its document. A convention of the model: an id of the shape
    /// `attachment-<n>` (`n` decimal digits only) is a file embedded in the document (a PDF's
    /// embedded file), not a picture: its bytes are the file, its `caption` is the file's own
    /// name and the document lists it as an `Embedded` entry of kind `attachment`. The mail
    /// writer reads such an asset as an attachment document of its own and removes it from
    /// the assets. A reader never gives a picture such an id (picture ids start with
    /// `page-`, `mail-` or `pic`, or with the prefix of the mail part they come from, and write
    /// the dots of a part id as dashes).
    pub id: String,
    /// Path inside the output bundle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub sha256: String,
    pub mime: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt: Option<String>,
    /// True when Rezzer cannot interpret the picture and the calling agent should look at it.
    #[serde(default)]
    pub needs_vision: bool,
    /// The barcodes and QR codes read from the picture, in the order they were found.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub codes: Vec<Barcode>,
    /// The picture looks like a barcode or QR code, or holds a part that does, but no code
    /// was read from it there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub code_unread: bool,
    /// The block this picture shows, when it is no picture of the file but a render of a part
    /// of a page: the anchor of a region of text kept as laid out. The calling agent looks at
    /// it to read what the lines of that block cannot say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shows: Option<Anchor>,
    /// Why a picture needs no vision, in a few words (`logo`, `code read`, `repeated on 4
    /// pages`), when `needs_vision` is false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vision_note: Option<String>,
    /// What is known about the picture itself. Set by the reader.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facts: Option<PictureFacts>,
    /// Whether the calling agent should look at the picture. Never set by a reader.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<Verdict>,
    /// Why the picture has its `verdict`. Never set by a reader.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<Reason>,
    /// How many places of the document show the picture; 0 when they were not counted.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub places: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// The extension of a written picture or file whose bytes show no type Rezzer can tell (the
/// pipeline names a file after the type its bytes confirm, never after its name or declared
/// type). Crystalline takes no file with this extension on import, so a link to it would lead
/// to no file there: the renderer names such a file in code and never links it.
pub const UNTYPED_ASSET_EXTENSION: &str = "bin";

/// Whether the asset path `path` names a file of [`UNTYPED_ASSET_EXTENSION`].
pub fn is_untyped_asset_path(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(stem, ext)| !stem.ends_with('/') && ext == UNTYPED_ASSET_EXTENSION)
}

/// The extensions of the written files a Crystalline import takes: the types of its
/// `attachment_mime` list (0.29.1) as Rezzer names them. A written file of any other
/// extension (`.bin`, or a type the bytes confirm such as `.svg` or `.mp4`) would be left out
/// of an import, so a link to it would lead to no file there: the renderer names it in code
/// and never links it.
pub const IMPORTED_ASSET_EXTENSIONS: [&str; 13] = [
    "png", "jpg", "gif", "webp", "pdf", "docx", "xlsx", "pptx", "odt", "ods", "odp", "json", "txt",
];

/// Whether the asset path `path` names a file of [`IMPORTED_ASSET_EXTENSIONS`]: only such a
/// file is linked.
pub fn is_imported_asset_path(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(stem, ext)| {
        !stem.ends_with('/') && !stem.is_empty() && IMPORTED_ASSET_EXTENSIONS.contains(&ext)
    })
}

/// A barcode or QR code read from a picture. Its payload is data from the file: it is never
/// followed or run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct Barcode {
    /// The kind of code: `QR Code`, `Data Matrix`, `Code 128`.
    pub symbology: String,
    /// The payload, when it is text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// The payload in base64, when it is bytes that are not text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base64: Option<String>,
    /// The size of the payload in bytes. A payload over the reader's limit has neither text
    /// nor base64, only its size.
    pub bytes: u64,
    /// About where the code lies on its page, in points (left, bottom, right, top in the
    /// frame of the page's text, which is turned on a page whose text was read turned,
    /// unlike [`crate::RegionNote::bounds`]), when the picture is the page. A code drawn as
    /// paths, or a picture that looks like a code, has the box of that drawing or picture when
    /// it is read again from its region and is the only code there (a linear code drawn as
    /// paths only when its bars fill that drawing); else a linear code has the box of its bars
    /// as the decoder sees them, a matrix code the box of its finder patterns. A small picture
    /// shared by several places has no box here: each place says where the picture is.
    #[serde(rename = "box", default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<[f32; 4]>,
    /// Where the code lies on its page in words, by thirds of the page in the frame of its
    /// text, for example `top left of the page`, when it has a box.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
}

/// A short map of the document: its parts and the main facts. Built by the enrich passes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct Overview {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<OverviewPart>,
    /// Label and value pairs in display order, for example `("Formulas", "12")`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub facts: Vec<(String, String)>,
}

/// One top-level part of the document, for example a sheet or a chapter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct OverviewPart {
    /// Unique id of the part: its anchor, else `part:<n>`. `reads` refers to it.
    pub id: String,
    pub name: String,
    /// The kind in words, for example `sheet` or `chapter`.
    pub kind: String,
    /// For example `12 rows x 4 columns` or `30 paragraphs`.
    pub size: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
    /// Ids of the parts this part reads from.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reads: Vec<String>,
}
