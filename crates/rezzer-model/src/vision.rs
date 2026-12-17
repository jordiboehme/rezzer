// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a reader offers a vision model: the parts of a file it can show as pictures, with
//! the render each one is cut from (never serialized and never cached, like [`crate::Blob`]),
//! and what a vision run put into the document.

use std::fmt;
use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::inline::Anchor;

/// Which targets a vision run reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VisionSelection {
    /// Every target marked as needing vision.
    Needs,
    /// Every target, except those a reader marks to skip (decorative pictures).
    All,
    /// Exactly these IDs: asset IDs (`page-7-pic-2`), or a page ID (`page-3`) for every
    /// target of that page.
    Ids(Vec<String>),
}

impl VisionSelection {
    /// Parses `needs`, `all`, or a comma list of IDs (each trimmed, empty items dropped). An
    /// empty list is an error.
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim() {
            "needs" => return Ok(VisionSelection::Needs),
            "all" => return Ok(VisionSelection::All),
            _ => {}
        }
        let ids: Vec<String> = s
            .split(',')
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_string)
            .collect();
        if ids.is_empty() {
            return Err(format!(
                "the vision selection {s:?} is neither needs, all nor a list of IDs"
            ));
        }
        Ok(VisionSelection::Ids(ids))
    }
}

/// What a vision target shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TargetKind {
    /// A whole page Rezzer cannot read (no text layer).
    ScanPage,
    Picture,
    /// A figure region of a page, read from the text layer and its drawings.
    Diagram,
    /// A table Rezzer read from the text layer.
    Table,
    /// A region of text kept as laid out.
    Region,
}

/// The bytes of a PNG, cheap to clone. Its Debug prints only the length.
#[derive(Clone, PartialEq, Eq)]
pub struct Png(pub Arc<[u8]>);

impl fmt::Debug for Png {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Png({} bytes)", self.0.len())
    }
}

/// One part of a file a vision model can read.
#[derive(Debug, Clone, PartialEq)]
pub struct VisionTarget {
    /// The existing asset ID: `page-N`, `page-N-pic-K` or `page-N-region-K`. Tables and
    /// diagrams carry the ID of their page. In a mail read inline the ID of an attachment's
    /// part has the attachment's prefix (`att1-page-2`).
    pub id: String,
    /// The internal ID for losses and progress (`page-3/table-1`, `page-3/picture-2`); equal
    /// to `id` when the target is the whole asset.
    pub part: String,
    /// The 1-based page.
    pub page: u32,
    pub kind: TargetKind,
    /// The render the target is cut from: the page render, or a small picture's own crop.
    pub render: Png,
    /// The box in `render` pixels, `x0, y0, x1, y1` from the top left corner (`x1`, `y1`
    /// past the last pixel); `None` for the whole render.
    pub bbox_px: Option<[u32; 4]>,
    pub needs_vision: bool,
    /// Why the target is not read even when every target is asked for (`logo`).
    pub skip: Option<String>,
    /// The anchor of the block a model's result goes after: the media block, or the table.
    pub after: Option<Anchor>,
    /// The part of a larger document the target lies in, as the losses of that part name it
    /// (`attachment scan.pdf`): a mail read inline holds its attachments as sections, and
    /// their losses at `<scope>: <location>`. `None` for the file itself.
    pub scope: Option<String>,
}

impl VisionTarget {
    /// The prefix of the ID before its page: `att2-` for `att2-page-1-pic-3`, empty for a
    /// part of the file itself.
    pub fn prefix(&self) -> &str {
        let page = format!("page-{}", self.page);
        match self.id.find(&page) {
            Some(at) if at == 0 || self.id[..at].ends_with('-') => &self.id[..at],
            _ => "",
        }
    }

    /// The ID of the page the target lies on, with the prefix: `att2-page-1`.
    pub fn page_id(&self) -> String {
        format!("{}page-{}", self.prefix(), self.page)
    }

    /// The anchor of the page section the target lies in, with the prefix: `att2-p1`.
    pub fn page_anchor(&self) -> Anchor {
        Anchor(format!("{}p{}", self.prefix(), self.page))
    }
}

/// A cell of a table Rezzer read whose text the model read otherwise: the row and column
/// (0-based, in the grid of each table, spans not counted) and both texts. Neither is changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct CellDiff {
    pub row: usize,
    pub column: usize,
    pub text_layer: String,
    pub model: String,
}

/// A block of a scanned page that a local model read: the block's anchor and the model's
/// certainty for it. The renderer marks such blocks as read by a model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct ModelMark {
    pub anchor: Anchor,
    pub certainty: f32,
}

/// A vision target the model could not read, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct VisionFailure {
    /// The target's ID (`page-3`, `page-3/table-1`).
    pub id: String,
    pub reason: String,
}

/// What a vision run did to the document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct VisionFacts {
    /// The model's ID; empty when the run had nothing to read and loaded no model.
    pub model: String,
    /// The asset IDs read (`page-3`, `page-3-pic-1`), in the order first read: an asset counts
    /// as read when every target of it in the file that needs vision was read in the run and
    /// none failed. A target that needs no vision (a table read from the text layer) never
    /// decides it, unless it is the whole asset (a logo named by its ID) and was read. An ID
    /// that names no asset is never listed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read: Vec<String>,
    /// The targets the model could not read, by their part ID (`page-3/picture-2`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<VisionFailure>,
    /// The blocks of scanned pages the model read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<ModelMark>,
    /// The targets the run left out on purpose, by their part ID, with the reason (`logo`,
    /// `read with the scanned page`). A note, not a loss: nothing was lost.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<VisionSkip>,
}

/// A vision target a run left out on purpose, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct VisionSkip {
    /// The target's ID (`page-3/picture-2`, `page-3-pic-1`).
    pub id: String,
    pub reason: String,
}

/// The role of a paragraph that says how a model reading was made (for example that a wide
/// picture was read in pieces). It is no text of the file and no text of the model.
pub const VISION_NOTE_ROLE: &str = "vision-note";
