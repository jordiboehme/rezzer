// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What is known about a picture, and what follows from it: whether the calling agent should
//! look at it, and why.
//!
//! A reader fills only facts: [`PictureFacts`] of the picture itself, on its [`crate::Asset`],
//! and [`PlaceFacts`] of one place, on the block or cell that shows it. It never guesses one and
//! never sets a [`Verdict`] or a [`Reason`]: those are set once per picture, after all its
//! places are known.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Whether the calling agent should look at a picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// The picture shows something the document does not say in text.
    NeedsVision,
    /// There is positive evidence that the picture adds nothing.
    NotNeeded,
    /// What the picture says is in the document; look at it only when the layout matters.
    CheckLayout,
}

/// Why a picture has its [`Verdict`]: a closed list with fixed words. Each reason belongs to
/// one verdict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Reason {
    CodeFills,
    MarkedDecorative,
    /// Width and height in pixels.
    TinyPicture {
        width: u32,
        height: u32,
    },
    /// The same picture at one place on `pages` of the `of` pages read.
    PageFurniture {
        pages: u32,
        of: u32,
    },
    PageLogo,
    /// The number of places in the document that show the picture.
    SmallRepeated {
        places: u32,
    },
    SmallInChrome,
    SmallInSignature,
    DataInDocument,
    TextInDocument,
    TextKeptAsLaidOut,
    NothingCovers,
    NoTextLayer,
    UnmappedGlyphs,
    TextLayerCoversPart,
    CodeUnread,
    CodeFillsPart,
    TooManyPictures,
    DecorativeAtSomePlaces,
}

impl Reason {
    /// The verdict this reason stands for.
    pub fn verdict(&self) -> Verdict {
        match self {
            Reason::CodeFills
            | Reason::MarkedDecorative
            | Reason::TinyPicture { .. }
            | Reason::PageFurniture { .. }
            | Reason::PageLogo
            | Reason::SmallRepeated { .. }
            | Reason::SmallInChrome
            | Reason::SmallInSignature => Verdict::NotNeeded,
            Reason::DataInDocument | Reason::TextInDocument | Reason::TextKeptAsLaidOut => {
                Verdict::CheckLayout
            }
            Reason::NothingCovers
            | Reason::NoTextLayer
            | Reason::UnmappedGlyphs
            | Reason::TextLayerCoversPart
            | Reason::CodeUnread
            | Reason::CodeFillsPart
            | Reason::TooManyPictures
            | Reason::DecorativeAtSomePlaces => Verdict::NeedsVision,
        }
    }

    /// The reason in words, as the Markdown says it.
    pub fn words(&self) -> String {
        let fixed = match self {
            Reason::TinyPicture { width, height } => {
                return format!("too small to show content ({width} by {height} pixels)");
            }
            Reason::CodeFills => "the code fills the picture",
            Reason::MarkedDecorative => "marked decorative by the author",
            Reason::PageFurniture { .. } => "repeated page furniture",
            Reason::PageLogo => "small logo in the top or bottom band or a corner of the page",
            Reason::SmallRepeated { .. } => "small icon, repeated",
            Reason::SmallInChrome => "small logo in the page chrome",
            Reason::SmallInSignature => "small logo in the mail signature",
            Reason::DataInDocument => "its data is in this document",
            Reason::TextInDocument => "its text is in this document",
            Reason::TextKeptAsLaidOut => {
                "a picture of text kept as laid out; its text is in this document"
            }
            Reason::NothingCovers => "no text or data covers it",
            Reason::NoTextLayer => "no text layer",
            Reason::UnmappedGlyphs => "glyphs without a Unicode mapping",
            Reason::TextLayerCoversPart => "a text layer covers only part of it",
            Reason::CodeUnread => "a code could not be read",
            Reason::CodeFillsPart => "a code fills only part of it",
            Reason::TooManyPictures => "too many pictures on the page to tell them apart",
            Reason::DecorativeAtSomePlaces => "marked decorative at some places only",
        };
        fixed.to_string()
    }

    /// One of each reason, with example values: for a text that explains them all.
    pub fn examples() -> Vec<Reason> {
        vec![
            Reason::CodeFills,
            Reason::MarkedDecorative,
            Reason::TinyPicture {
                width: 1,
                height: 1,
            },
            Reason::PageFurniture { pages: 12, of: 12 },
            Reason::PageLogo,
            Reason::SmallRepeated { places: 3 },
            Reason::SmallInChrome,
            Reason::SmallInSignature,
            Reason::DataInDocument,
            Reason::TextInDocument,
            Reason::TextKeptAsLaidOut,
            Reason::NothingCovers,
            Reason::NoTextLayer,
            Reason::UnmappedGlyphs,
            Reason::TextLayerCoversPart,
            Reason::CodeUnread,
            Reason::CodeFillsPart,
            Reason::TooManyPictures,
            Reason::DecorativeAtSomePlaces,
        ]
    }
}

/// Facts of a picture itself, the same at every place that shows it. Each one is optional: a
/// reader sets what its format gives.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct PictureFacts {
    /// Width in pixels, from the picture's own header or, in a PDF, its image dictionary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    /// Height in pixels, from the same source as `width`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// Bits per colour component.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bit_depth: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colour: Option<PixelColour>,
    /// How the picture is stored in the file, as the file names it (a PDF filter such as
    /// `CCITTFaxDecode`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<String>,
    /// What makes two pictures of one document the same picture: `sha256:` and the hash of the
    /// file's own bytes, or an identity of the reader's own where it has no such bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
    #[serde(default, skip_serializing_if = "CodeScan::is_not_tried")]
    pub codes: CodeScan,
    /// What in the document already says what the picture shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<Cover>,
    /// For a picture of a whole page: what is known about that page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<PageCause>,
    /// What the reader's own page rule found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reader: Option<ReaderCall>,
}

/// What the pixels of a picture stand for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PixelColour {
    Gray,
    GrayAlpha,
    Rgb,
    Rgba,
    /// Numbers into a palette.
    Indexed,
    Cmyk,
    /// A stencil that is painted in one colour (a PDF image mask).
    Mask,
}

/// The search for barcodes and QR codes in a picture. The codes themselves are in
/// [`crate::Asset::codes`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CodeScan {
    /// No search was due (a picture without pixels, such as SVG).
    #[default]
    NotTried,
    /// Codes were read.
    Read {
        /// The share of the picture's width and of its height that the codes cover, each
        /// from 0 to 1.
        cover: [f32; 2],
    },
    /// The whole search ran and read no code.
    NoneFound,
    /// The search was due but did not run or did not end.
    NotScanned {
        /// Why, in words.
        why: String,
    },
}

impl CodeScan {
    fn is_not_tried(&self) -> bool {
        matches!(self, CodeScan::NotTried)
    }
}

/// What in the document says the same as a picture.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Cover {
    /// The picture is the fallback of a formula that is in the document.
    Formula,
    /// The drawn text of the SVG is in the document.
    SvgText,
    /// The data of the chart is in the document.
    ChartData,
    /// Text lies over the picture, visible or not.
    TextLayer {
        /// The share of the picture's area that the text boxes cover, from 0 to 1.
        share: f32,
    },
}

/// What is known about the page a picture of a whole page shows.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct PageCause {
    /// The page has no text layer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_text_layer: bool,
    /// The page has glyphs without a Unicode mapping.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unmapped: bool,
    /// The page's text is an invisible layer over a scan.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ocr_layer: bool,
    /// How many pictures stand on the page.
    #[serde(default)]
    pub pictures: u32,
    /// The share of the page its pictures cover, from 0 to 1.
    #[serde(default)]
    pub share: f32,
}

/// What a reader's own page rule found about a picture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReaderCall {
    /// The picture stands at one place on `pages` of the `of` pages read.
    Furniture { pages: u32, of: u32 },
    /// A small logo, by its place on the page.
    Logo,
    /// The rule looked at the picture and found no logo and no furniture.
    Checked,
    /// The page has too many pictures for the rule to tell them apart.
    ManyPictures,
}

/// Facts of one place that shows a picture. Another place of the same picture has its own.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct PlaceFacts {
    /// The author marked the picture as decoration here.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub decorative: bool,
    /// The part of the document the place is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zone: Option<Zone>,
    /// The place is one where a page has its logo: the top or bottom band or a corner.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub logo_place: bool,
    /// The 1-based page of the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<u32>,
    /// The share of the page the picture covers here, from 0 to 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share: Option<f32>,
    /// Where the picture lies on its page, in points (left, bottom, right, top in the frame of
    /// the page's text, as [`crate::Barcode::bounds`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<[f32; 4]>,
    /// The width the markup gives the picture here, as written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<String>,
    /// The height the markup gives the picture here, as written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<String>,
}

/// The part of a document a picture stands in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Zone {
    /// The main content.
    Main,
    /// The page's own chrome: navigation, header, footer.
    Chrome,
    /// A quoted part.
    Quote,
    /// The signature of a mail.
    Signature,
}
