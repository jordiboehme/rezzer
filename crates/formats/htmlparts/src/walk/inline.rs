// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Inline content of the neutral walk.

/// A piece of inline content.
#[derive(Debug, Clone, PartialEq)]
pub enum HInline {
    Text {
        text: String,
        em: bool,
        strong: bool,
        strike: bool,
        code: bool,
    },
    /// A line break inside a block.
    Break,
}

/// Appends an inline, joining it to the last one when both are text with the same marks.
pub(super) fn append(items: &mut Vec<HInline>, inl: HInline) {
    if let (
        Some(HInline::Text {
            text,
            em,
            strong,
            strike,
            code,
        }),
        HInline::Text {
            text: more,
            em: e2,
            strong: s2,
            strike: k2,
            code: c2,
        },
    ) = (items.last_mut(), &inl)
        && (*em, *strong, *strike, *code) == (*e2, *s2, *k2, *c2)
    {
        text.push_str(more);
        return;
    }
    items.push(inl);
}

pub(super) fn plain(text: &str) -> HInline {
    HInline::Text {
        text: text.to_owned(),
        em: false,
        strong: false,
        strike: false,
        code: false,
    }
}

/// Drops line breaks at both ends.
pub(super) fn trimmed(mut items: Vec<HInline>) -> Vec<HInline> {
    while matches!(items.last(), Some(HInline::Break)) {
        items.pop();
    }
    let lead = items
        .iter()
        .take_while(|i| matches!(i, HInline::Break))
        .count();
    items.drain(..lead);
    items
}
