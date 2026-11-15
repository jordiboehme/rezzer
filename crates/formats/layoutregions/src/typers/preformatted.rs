// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The typer of preformatted blocks: lines in a monospaced face indented on the grid of the
//! face (see [`crate::segment::mono`]). Such a segment is typed by this typer alone (see
//! [`super::type_segments`]): no pair, table or list is read in code.

use crate::input::PrimId;
use crate::region::Kind;
use crate::segment::{Segment, Source};
use crate::typers::{PageView, Typed, signal};

/// `preformatted.indented_lines`: the text of the segment is one block of lines in a
/// monospaced face, indented on the grid of the face as a run.
pub const PREFORMATTED_LINES: u16 = 700;

/// Whether `seg` is one preformatted block: the cut parted it as one ([`Source::Mono`]), or
/// it is a leaf whose text all stands in one block of the page (a block in a drawn box of its
/// own, or the part of one a box holds). Its other primitives (a box or rules drawn around
/// it) are no text.
fn is_preformatted(view: &PageView<'_>, seg: &Segment) -> bool {
    if seg.source == Source::Mono {
        return true;
    }
    if !seg.children.is_empty() {
        return false;
    }
    let of = view.block_of();
    let mut block = None;
    crate::work::add(seg.prims.len() as u64);
    for p in &seg.prims {
        if let PrimId::Text(i) = *p {
            let b = of.get(i as usize).copied().unwrap_or(u32::MAX);
            if b == u32::MAX || block.is_some_and(|k| k != b) {
                return false;
            }
            block = Some(b);
        }
    }
    block.is_some()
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
