// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a reader offers a vision model: the parts of a file it can show as pictures, with
//! the render each one is cut from. Never serialized and never cached, like [`crate::Blob`].

use std::fmt;
use std::sync::Arc;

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
    /// diagrams carry the ID of their page.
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
}
