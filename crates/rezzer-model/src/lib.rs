// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The document model every reader fills and the renderer reads, plus the [`Reader`] trait.
//!
//! The model is serialized as versioned JSON ([`MODEL_VERSION`]); names and shapes are part of
//! the contract with every reader and renderer.

mod block;
mod document;
mod facet;
mod format;
mod geometry;
mod inline;
mod layout;
mod loss;
mod main_content;
mod picture;
mod reader;
mod region;
mod registry;
mod sheet;
pub mod text;
mod value;
mod vision;
mod work;

pub use block::{
    Align, Block, CalloutKind, Cell, CellMedia, QuoteKind, SectionKind, SpatialGrid, SpatialLine,
    SpatialPiece, SpatialSpan, TaskState, column_letter, page_number, spatial_runs,
    without_part_tags,
};
pub use document::{
    Asset, Barcode, Confidence, Detection, Document, FoundDate, IMPORTED_ASSET_EXTENSIONS,
    MODEL_VERSION, Overview, OverviewPart, Properties, ReaderInfo, SourceInfo,
    UNTYPED_ASSET_EXTENSION, is_imported_asset_path, is_untyped_asset_path,
};
pub use facet::{
    Annotation, AttachmentFacts, DocLink, Edge, Embedded, Entity, EntityProperty, Event, Facets,
    FieldAction, FileFacts, FormField, Formula, FormulaKind, Graph, HeadLink, Landmark, LinkStats,
    MailAddress, MailAttachment, MailCopies, MailFacts, MailRef, MhtmlFacts, Node, OutlineEntry,
    Page, PageCounts, PageDate, PageLink, Parameter, PictureNote, Refresh, Role, Rule, SavedBy,
    Signature, SourceUrl, TableNote, is_web_address,
};
pub use format::{Completeness, FormatId};
pub use geometry::{BoxKind, Geometry, MAX_BOXES, MAX_BOXES_PER_PAGE, PageGeometry, PlacedBox};
pub use inline::{Anchor, Inline, Mark, StatusColor, link_target_written_len, plain_text};
pub use layout::{
    Certainty, Evidence, LayoutKind, RowKind, RowNote, RowRange, SheetCell, TableLayout,
    a1_position, join_ranges, sheet_cell, split_rows, table_key,
};
pub use loss::{
    BOX_FOUND_BY, FIELD_FOUND_BY, FOOTNOTE_FOUND_BY, FOOTNOTE_LINKED, FOOTNOTES_LINKED,
    FOUND_BY_ROLE, KEPT_AS_LAID_OUT, LAID_OUT_ABOUT_EQUALLY, LAID_OUT_NO_EVIDENCE,
    LAID_OUT_NOT_CLEARLY, Loss, LossReason, MARKED_IN_JSON_ONLY, READ_BY_MODEL, SIDE_FOUND_BY,
    STALE_RESULTS, STRIP_FOUND_BY, Severity, UNMAPPED_GLYPHS,
};
pub use main_content::{
    MainContent, field_form, is_data_table, is_moved_chrome, main_content, main_content_field_list,
    main_content_fields, only_field_marks,
};
pub use picture::{
    CodeScan, Cover, PageCause, PictureFacts, PixelColour, PlaceFacts, ReaderCall, Reason, Verdict,
    Zone,
};
pub use reader::{Blob, Bytes, ReadOptions, ReadOutcome, Reader, Source, source_info};
pub use region::{RegionAlternative, RegionKind, RegionNote};
pub use registry::Registry;
pub use sheet::{CellArea, locate_cells, table_headings};
pub use value::Value;
pub use vision::{
    CellDiff, ModelMark, Png, TargetKind, VISION_NOTE_ROLE, VisionFacts, VisionFailure,
    VisionSelection, VisionSkip, VisionTarget,
};
pub use work::work_steps;
