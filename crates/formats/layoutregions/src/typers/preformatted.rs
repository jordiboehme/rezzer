// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The typer of preformatted blocks: lines in a monospaced face indented on the grid of the
//! face (see [`crate::segment::mono`]). Such a segment is typed by this typer alone (see
//! [`super::type_segments`]): no pair, table or list is read in code.

use crate::input::PrimId;
use crate::region::Kind;
use crate::segment::mono::mono_blocks;
use crate::segment::{Segment, Source};
use crate::typers::{PageView, Typed, signal};

/// `preformatted.indented_lines`: the text of the segment is one block of lines in a
/// monospaced face, indented on the grid of the face, without columns.
pub const PREFORMATTED_LINES: u16 = 700;

/// Whether `seg` is one preformatted block: the cut parted it as one ([`Source::Mono`]), or
/// it is a leaf whose text is one block as it stands (a block in a drawn box of its own). Its
/// other primitives (a box or rules drawn around it) are no text.
fn is_preformatted(view: &PageView<'_>, seg: &Segment) -> bool {
    if seg.source == Source::Mono {
        return true;
    }
    if !seg.children.is_empty() || !view.has_blocks() {
        return false;
    }
    let ids: Vec<u32> = seg
        .prims
        .iter()
        .filter_map(|p| match *p {
            PrimId::Text(i) => Some(i),
            _ => None,
        })
        .collect();
    crate::work::add(ids.len() as u64);
    if ids.len() < crate::segment::mono::MIN_BLOCK_LINES {
        return false;
    }
    let blocks = mono_blocks(&view.page.texts, &ids, &view.per_line);
    blocks.len() == 1 && blocks[0].len() == ids.len()
}

/// Preformatted: the segment is one block of lines in a monospaced face, indented on the grid
/// of the face (`preformatted.indented_lines`). A segment typed so is typed by no other typer
/// (see [`super::type_segments`]).
pub fn type_preformatted(view: &PageView<'_>, seg: &Segment) -> Option<Typed> {
    view.preformatted_of(seg)
}

/// [`type_preformatted`], worked out.
pub(crate) fn preformatted(view: &PageView<'_>, seg: &Segment) -> Option<Typed> {
    if !is_preformatted(view, seg) {
        return None;
    }
    let lines = {
        let mut lines: Vec<u32> = seg
            .prims
            .iter()
            .filter_map(|p| match *p {
                PrimId::Text(i) => view.page.texts.get(i as usize).map(|r| r.line),
                _ => None,
            })
            .collect();
        lines.dedup();
        lines.len()
    };
    Typed::of(
        Kind::Preformatted,
        vec![signal(
            "preformatted.indented_lines",
            format!("{lines} lines in a monospaced face, indented on its grid"),
            PREFORMATTED_LINES,
        )],
    )
}
