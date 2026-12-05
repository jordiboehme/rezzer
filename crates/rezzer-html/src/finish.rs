// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The one final pass over a body's blocks in output order (R1): it runs after every move of
//! blocks (the chrome move), so the heading slugs and, later, the in-page link targets follow
//! the order the reader sees.

use rezzer_model::{Anchor, Block, plain_text};

use crate::{BodyState, work};

/// The ids that a kept in-page link points at: only these get an anchor. Filled with the
/// in-page links.
#[derive(Debug, Default)]
pub(crate) struct IdTargets {}

/// The next thing a frame gives.
enum Next<'a> {
    Block(&'a mut Block),
    Item(&'a mut Vec<Block>),
}

/// What the pass is in: a list of blocks, or the items of a list.
enum Frame<'a> {
    Blocks(std::slice::IterMut<'a, Block>),
    Items(std::slice::IterMut<'a, Vec<Block>>),
}

/// Gives every heading the anchor `h:<slug>` in output order, with slugs from `state`, so they
/// stay unique across all bodies of one document; a section with a title and no anchor (a
/// chrome section) gets the slug of its title the same way. `h:` anchors never take
/// `anchor_prefix`. Walks with a stack, so nesting of any depth cannot overflow.
#[allow(
    clippy::ptr_arg,
    reason = "the interface of the final pass: later steps of it add blocks (a footnotes section)"
)]
pub(crate) fn finish(
    blocks: &mut Vec<Block>,
    targets: &IdTargets,
    state: &mut BodyState,
    anchor_prefix: &str,
) {
    // Both are read by the link resolution of this pass.
    let _ = (targets, anchor_prefix);
    let mut stack = vec![Frame::Blocks(blocks.iter_mut())];
    loop {
        let next = match stack.last_mut() {
            None => break,
            Some(Frame::Blocks(it)) => it.next().map(Next::Block),
            Some(Frame::Items(it)) => it.next().map(Next::Item),
        };
        let block = match next {
            None => {
                stack.pop();
                continue;
            }
            Some(Next::Item(item)) => {
                stack.push(Frame::Blocks(item.iter_mut()));
                continue;
            }
            Some(Next::Block(b)) => b,
        };
        work::add(1);
        match block {
            Block::Heading {
                inlines, anchor, ..
            } => {
                let slug = state.slugs.unique(&plain_text(inlines));
                *anchor = Some(Anchor(format!("h:{slug}")));
            }
            Block::Section {
                title,
                anchor,
                blocks,
                ..
            } => {
                if let (Some(t), None) = (title.as_deref(), anchor.as_ref()) {
                    let slug = state.slugs.unique(t);
                    *anchor = Some(Anchor(format!("h:{slug}")));
                }
                stack.push(Frame::Blocks(blocks.iter_mut()));
            }
            Block::Quote { blocks, .. } | Block::Callout { blocks, .. } => {
                stack.push(Frame::Blocks(blocks.iter_mut()));
            }
            Block::List { items, .. } => stack.push(Frame::Items(items.iter_mut())),
            _ => {}
        }
    }
}
