// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Soft hyphens (U+00AD): a place where a word may be broken. Files write one where they broke
//! a word at a line end (drawn as a hyphen, or with no ink at all), some keep it inside a line,
//! some put a space after it, some call every hyphen glyph of a font soft. The reader never
//! writes one. Two steps settle it:
//!
//! - On the page ([`drawn_hyphens`]): a soft hyphen drawn with an advance that has ink after it
//!   on its line is a hyphen the page shows, inside a line where no word is broken (`Quill- und
//!   Ink`): it is written as a hyphen. A page that draws one so uses soft hyphens for its hard
//!   hyphens too, so there its soft hyphens at line ends are hyphens as well and keep the rule
//!   of a hyphen at a line end.
//! - In the text of each block ([`settle`]), once its lines are joined: the soft hyphens left
//!   end a line or were never drawn. One before white space and a small letter joins the two
//!   parts into one word (`Quil` and `ling` give `Quilling`); one before a capital, a digit or
//!   other text is dropped and the white space kept (a compound broken at its joint stays two
//!   words); one inside a word is dropped; one at the end of a block is dropped and the word
//!   part kept. A block holds the text of one region, so no word joins text of another region,
//!   column or page.
//! - In the texts the file stores of its own ([`settle_document`]: properties, outline titles,
//!   form fields, formulas, annotations): one value has no lines and no ink to judge by, so the
//!   text rule of a soft hyphen inside a line is all there is. A soft hyphen before white space
//!   and a small letter joins (`Tally<U+00AD> anteil` in a field label gives `Tallyanteil`);
//!   any other goes.

use rezzer_model::{Annotation, Asset, Block, Document, Inline, Value};

use layoutregions::line::PIECE_GAP;

use crate::layout::Run;

/// The soft hyphen.
pub(crate) const SOFT_HYPHEN: char = '\u{AD}';

/// Whether `text` is soft hyphens and nothing else but white space: the text of a glyph or an
/// ActualText that stands for a drawn hyphen the file calls soft.
pub(crate) fn only_soft(text: &str) -> bool {
    let t = text.trim();
    !t.is_empty() && t.chars().all(|c| c == SOFT_HYPHEN)
}

/// An ActualText `says` that ends in a soft hyphen over drawn text `shown` that ends in a
/// hyphen glyph (a glyph read as a soft hyphen was judged by its own room already): the soft
/// hyphen at its end is that drawn glyph, as [`only_soft`] is for one
/// that says nothing else. With `shown` unknown (an ActualText of the content, whose glyphs
/// give no text of their own) it is taken as drawn: the evidence is weak, and a hyphen kept
/// before more words of its line is better than two words joined into one. Gives the text with
/// its other soft hyphens settled (they are not drawn) and the one at the end kept, for
/// [`drawn_hyphens`] to judge by the ink after it: at a line end it still joins the next line.
/// None when `says` is no such text.
pub(crate) fn drawn_at_end(says: &str, shown: Option<&str>) -> Option<String> {
    let body = says.trim_end();
    let head = body.strip_suffix(SOFT_HYPHEN)?;
    let hyphen = shown.is_none_or(|s| s.trim_end().ends_with(['-', '\u{2010}', '\u{2011}']));
    if !hyphen || head.trim().is_empty() || head.ends_with(SOFT_HYPHEN) {
        return None;
    }
    let mut out = settled(head, false).0;
    out.push(SOFT_HYPHEN);
    out.push_str(&says[body.len()..]);
    Some(out)
}

/// A drawn soft hyphen that ends its piece of a line while more ink stands after it on the line,
/// past the gap that parts pieces: a hyphen when the block it lands in goes on with that ink on
/// the same line (a wide space of a justified line), a cut word when it goes on with the next
/// line (the next cell of a row stands after it). Only the place that joins a block's lines
/// knows which: it is written as two soft hyphens until then (see [`same_line_after`]); left
/// alone it reads as one soft hyphen. One of Rezzer's own placeholders (U+FDD0 to U+FDEF, dropped
/// from the text of a file), so no text of the file is taken for it.
pub(crate) const UNSURE: char = '\u{FDE8}';

/// Whether `c` is a soft hyphen or one left [`UNSURE`].
fn is_soft(c: char) -> bool {
    c == SOFT_HYPHEN || c == UNSURE
}

/// Whether `text` holds a soft hyphen or one left [`UNSURE`].
fn has_soft(text: &str) -> bool {
    text.contains([SOFT_HYPHEN, UNSURE])
}

/// Writes the soft hyphens of `runs` that the page shows as hyphens as `-` (see the module
/// notes): `drawn[k]` says that run `k` holds a soft hyphen drawn with an advance. The runs of
/// one line are next to each other. A soft hyphen with ink after it in its piece of the line is
/// a hyphen; when one is found on the page, a drawn one that ends its piece is a hyphen too.
///
/// One that ends its piece with more ink after it on its line asks `same(k, j)` whether run `k`
/// and the next run with ink `j` stand in one block (the tags say so): yes is a hyphen, no is
/// the end of its block's line; with no answer it is written [`UNSURE`].
pub(crate) fn drawn_hyphens(
    runs: &mut [Run],
    drawn: &[bool],
    same: &dyn Fn(usize, usize) -> Option<bool>,
) {
    if !drawn.iter().any(|&d| d) {
        return;
    }
    // Where a drawn soft hyphen ends its line: run and byte.
    let mut ends: Vec<(usize, usize)> = Vec::new();
    let mut shown = false;
    let mut start = 0;
    while start < runs.len() {
        let key = (runs[start].page, runs[start].line);
        let end = (start..runs.len())
            .find(|&k| (runs[k].page, runs[k].line) != key)
            .unwrap_or(runs.len());
        for k in start..end {
            if !drawn.get(k).copied().unwrap_or(false) {
                continue;
            }
            // The next run with ink on the line, and whether it goes on the run's piece: it
            // starts within the engine's piece gap of its end.
            let (r, size) = (&runs[k], runs[k].size);
            let next = (k + 1..end).find(|&j| !runs[j].text.trim().is_empty());
            let near =
                next.is_some_and(|j| runs[j].x - (r.x + r.w) <= PIECE_GAP * size.max(runs[j].size));
            let far = match next {
                Some(j) if !near => same(k, j),
                _ => Some(false),
            };
            let mut text = String::with_capacity(runs[k].text.len() + 2);
            for (at, c) in runs[k].text.char_indices() {
                if c != SOFT_HYPHEN {
                    text.push(c);
                    continue;
                }
                let after = &runs[k].text[at + c.len_utf8()..];
                let inside = after
                    .chars()
                    .any(|c| !c.is_whitespace() && c != SOFT_HYPHEN);
                if inside || near || far == Some(true) {
                    shown = true;
                    text.push('-');
                } else if far.is_none() {
                    text.push(UNSURE);
                } else {
                    ends.push((k, text.len()));
                    text.push(c);
                }
            }
            runs[k].text = text;
        }
        start = end;
    }
    if shown {
        // Right to left, so the bytes of earlier ends in the same run stay where they are.
        for &(k, at) in ends.iter().rev() {
            runs[k]
                .text
                .replace_range(at..at + SOFT_HYPHEN.len_utf8(), "-");
        }
    }
}

/// Where a block's text goes on after `text` on the same line of the page: an [`UNSURE`] soft
/// hyphen at its end (white space after it aside) is a hyphen the line shows, written `-`.
pub(crate) fn same_line_after(text: &mut String) {
    let kept = text.trim_end().len();
    if text[..kept].ends_with(UNSURE) {
        text.replace_range(kept - UNSURE.len_utf8()..kept, "-");
    }
}

/// Settles the soft hyphens in the text of `blocks` (see the module notes): none is left.
pub(crate) fn settle(blocks: &mut [Block]) {
    for b in blocks {
        match b {
            Block::Section { title, blocks, .. } => {
                settle_opt(title);
                settle(blocks);
            }
            Block::Heading { inlines, .. }
            | Block::Paragraph { inlines, .. }
            | Block::Task { inlines, .. } => settle_inlines(inlines),
            Block::List { items, .. } => items.iter_mut().for_each(|i| settle(i)),
            Block::Table { caption, rows, .. } => {
                settle_opt(caption);
                for c in rows.iter_mut().flatten() {
                    settle_inlines(&mut c.inlines);
                    c.media.iter_mut().for_each(|m| settle_opt(&mut m.alt));
                }
            }
            Block::Code { text, .. } => settle_string(text),
            Block::Spatial { lines, .. } => {
                // A piece with another after it on its line goes on with that ink.
                for l in lines.iter_mut() {
                    let n = l.pieces.len();
                    for p in l.pieces.iter_mut().take(n.saturating_sub(1)) {
                        same_line_after(&mut p.text);
                    }
                }
                for p in lines.iter_mut().flat_map(|l| &mut l.pieces) {
                    if !has_soft(&p.text) {
                        continue;
                    }
                    let (text, at) = settled(&p.text, false);
                    for s in &mut p.spans {
                        s.start = at[(s.start as usize).min(at.len() - 1)] as u32;
                        s.end = at[(s.end as usize).min(at.len() - 1)] as u32;
                    }
                    p.text = text;
                }
            }
            Block::Quote { blocks, .. } | Block::ModelRead { blocks, .. } => settle(blocks),
            Block::Callout { title, blocks, .. } => {
                settle_opt(title);
                settle(blocks);
            }
            Block::Media { alt, .. } => settle_opt(alt),
            Block::Math { .. } | Block::Rule { .. } => {}
        }
    }
}

/// [`settle`] for the whole document: the body, the pictures and every text the file stores of
/// its own (properties, outline titles, form field names and values, annotations, signatures,
/// embedded files, losses). Inside one stored value a soft hyphen goes, and joins its word only
/// by the rule of a soft hyphen inside a line (see [`settled`]).
pub(crate) fn settle_document(doc: &mut Document) {
    settle(&mut doc.body);
    settle_assets(&mut doc.assets);
    let p = &mut doc.properties;
    settle_opt(&mut p.title);
    settle_opt(&mut p.description);
    settle_opt(&mut p.language);
    settle_opt(&mut p.title_from);
    p.authors.iter_mut().for_each(settle_string);
    p.keywords.iter_mut().for_each(settle_string);
    p.custom.values_mut().for_each(settle_value);
    if let Some(v) = p.created.as_mut() {
        settle_value(v);
    }
    if let Some(v) = p.modified.as_mut() {
        settle_value(v);
    }
    if let Some(d) = p.document_date.as_mut() {
        settle_string(&mut d.date);
        settle_string(&mut d.from);
    }
    let f = &mut doc.facets;
    for o in &mut f.outline {
        settle_string(&mut o.title);
    }
    for a in &mut f.annotations {
        settle_annotation(a);
    }
    for x in &mut f.fields {
        settle_string(&mut x.name);
        settle_opt(&mut x.label);
        settle_opt(&mut x.printed_label);
        settle_opt(&mut x.display);
        settle_opt(&mut x.format);
        if let Some(v) = x.value.as_mut() {
            settle_value(v);
        }
        x.options.iter_mut().for_each(settle_string);
        for a in &mut x.actions {
            settle_string(&mut a.script);
            settle_opt(&mut a.words);
        }
    }
    for s in &mut f.signatures {
        settle_opt(&mut s.signer);
        settle_opt(&mut s.reason);
        settle_opt(&mut s.location);
    }
    for e in &mut f.embedded {
        settle_string(&mut e.name);
        settle_opt(&mut e.detail);
        settle_opt(&mut e.target);
        settle_opt(&mut e.text);
    }
    for e in &mut f.timeline {
        settle_opt(&mut e.time);
        settle_opt(&mut e.actor);
        settle_opt(&mut e.text);
    }
    for x in &mut f.parameters {
        settle_opt(&mut x.name);
        settle_opt(&mut x.label);
        if let Some(v) = x.value.as_mut() {
            settle_value(v);
        }
        settle_opt(&mut x.unit);
        settle_opt(&mut x.unit_source);
        x.path.iter_mut().for_each(settle_string);
    }
    for r in &mut f.rules {
        settle_string(&mut r.detail);
        settle_opt(&mut r.message);
        r.formulas.iter_mut().for_each(settle_string);
    }
    for x in &mut f.formulas {
        settle_string(&mut x.expression);
        settle_opt(&mut x.pattern);
        settle_opt(&mut x.latex);
        settle_opt(&mut x.note);
        settle_opt(&mut x.original);
        if let Some(v) = x.cached.as_mut() {
            settle_value(v);
        }
    }
    for g in &mut f.graphs {
        for n in &mut g.nodes {
            settle_string(&mut n.label);
        }
    }
    for l in &mut doc.losses {
        settle_string(&mut l.location);
        settle_string(&mut l.what);
    }
    for o in doc.overview.iter_mut() {
        for (k, v) in &mut o.facts {
            settle_string(k);
            settle_string(v);
        }
        for p in &mut o.parts {
            settle_string(&mut p.name);
            p.reads.iter_mut().for_each(settle_string);
        }
    }
}

/// [`settle_document`] for one annotation and its replies.
fn settle_annotation(a: &mut Annotation) {
    settle_opt(&mut a.author);
    settle_opt(&mut a.quoted);
    settle_inlines(&mut a.body);
    for r in &mut a.replies {
        settle_annotation(r);
    }
}

/// [`settle_document`] for a stored value: its texts.
fn settle_value(v: &mut Value) {
    match v {
        Value::Text { value } | Value::Date { value } | Value::DateTime { value } => {
            settle_string(value)
        }
        Value::Number { unit, .. } => settle_opt(unit),
        Value::List { value } => value.iter_mut().for_each(settle_value),
        Value::Percent { .. } | Value::Bool { .. } => {}
    }
}

/// [`settle`] for the words of pictures: their alt text (a figure's `/Alt` of the tags) and
/// caption.
pub(crate) fn settle_assets(assets: &mut [Asset]) {
    for a in assets {
        settle_opt(&mut a.alt);
        settle_opt(&mut a.caption);
        for c in &mut a.codes {
            settle_opt(&mut c.text);
        }
    }
}

/// [`settle`] for a text of its own: a title, a caption, a found title.
pub(crate) fn settle_string(text: &mut String) {
    if has_soft(text) {
        *text = settled(text, false).0;
    }
}

fn settle_opt(text: &mut Option<String>) {
    if let Some(t) = text {
        settle_string(t);
    }
}

/// [`settle`] for one list of inlines: a soft hyphen at the end of a text joins the text of the
/// next text inline over white space and one line break, as it would inside one text. One pass:
/// the inlines that go (a line break joined over, a text that was only a soft hyphen) are
/// marked and taken out at the end.
fn settle_inlines(inlines: &mut Vec<Inline>) {
    let mut gone = vec![false; inlines.len()];
    for k in 0..inlines.len() {
        match &mut inlines[k] {
            Inline::Link { inlines: inner, .. } => settle_inlines(inner),
            Inline::Image { alt, title, .. } => {
                settle_string(alt);
                settle_opt(title);
            }
            Inline::Code { text } | Inline::Status { text, .. } => settle_string(text),
            _ => {}
        }
        let Inline::Text { text, .. } = &inlines[k] else {
            continue;
        };
        if !has_soft(text) {
            continue;
        }
        // The text that follows this inline's end: past one line break, the next text.
        let mut next = k + 1;
        let broken = matches!(inlines.get(next), Some(Inline::LineBreak));
        if broken {
            next += 1;
        }
        let goes_on = match inlines.get(next) {
            Some(Inline::Text { text, .. }) => text.trim_start().starts_with(char::is_lowercase),
            _ => false,
        };
        let Inline::Text { text, .. } = &mut inlines[k] else {
            unreachable!("checked above")
        };
        // A soft hyphen at the end joins the next text: the white space and the line break
        // between them go.
        let joined = goes_on && ends_soft(text);
        *text = settled(text, goes_on).0;
        // A text that was only a soft hyphen (a run of its own) goes with it.
        gone[k] = text.is_empty();
        if joined {
            gone[k + 1] |= broken;
            if let Some(Inline::Text { text, .. }) = inlines.get_mut(next) {
                let start = text.len() - text.trim_start().len();
                text.replace_range(..start, "");
            }
        }
    }
    if gone.iter().any(|&g| g) {
        let mut k = 0;
        inlines.retain(|_| {
            k += 1;
            !gone[k - 1]
        });
    }
}

/// Whether `text` ends in a soft hyphen, white space after it aside.
fn ends_soft(text: &str) -> bool {
    text.trim_end().ends_with(is_soft)
}

/// `text` with its soft hyphens settled, and for each byte of `text` (and its end) where it
/// stands in the new text. `goes_on` says whether the text after `text` goes on with a small
/// letter: a soft hyphen at the end (white space after it aside) then joins it, and the white
/// space after it goes.
fn settled(text: &str, goes_on: bool) -> (String, Vec<usize>) {
    let mut out = String::with_capacity(text.len());
    let mut at = vec![0; text.len() + 1];
    let mut skip_to = 0;
    for (i, c) in text.char_indices() {
        at[i..i + c.len_utf8()].fill(out.len());
        if i < skip_to {
            continue;
        }
        if !is_soft(c) {
            out.push(c);
            continue;
        }
        let after = &text[i + c.len_utf8()..];
        let rest = after.trim_start_matches(|c: char| c.is_whitespace() && c != '\n');
        let spaced = rest.len() < after.len();
        let join = if rest.is_empty() {
            goes_on
        } else {
            spaced && rest.starts_with(char::is_lowercase)
        };
        if join {
            // The white space between the two parts goes.
            skip_to = text.len() - rest.len();
        }
    }
    at[text.len()] = out.len();
    (out, at)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(text: &str) -> String {
        settled(text, false).0
    }

    #[test]
    fn the_text_rules() {
        // Before white space and a small letter: one word.
        assert_eq!(s("a quil\u{AD} ling pen"), "a quilling pen");
        assert_eq!(s("Bran\u{AD}   tafel"), "Brantafel");
        // Before a capital or a digit: dropped, the space kept.
        assert_eq!(s("Quill\u{AD} Tally"), "Quill Tally");
        assert_eq!(s("Form\u{AD} 12"), "Form 12");
        // Inside a word, at the end, before a sign or a line feed: dropped.
        assert_eq!(s("quil\u{AD}ling"), "quilling");
        assert_eq!(s("ends quil\u{AD}"), "ends quil");
        assert_eq!(s("quil\u{AD} (ling)"), "quil (ling)");
        assert_eq!(s("quil\u{AD}\nling"), "quil\nling");
        assert_eq!(s("\u{AD}\u{AD}"), "");
        // At the end, the text after it going on: joined.
        assert_eq!(settled("ends quil\u{AD} ", true).0, "ends quil");
    }

    fn text(t: &str) -> Inline {
        Inline::plain(t)
    }

    fn strong(t: &str) -> Inline {
        Inline::Text {
            text: t.into(),
            emphasis: false,
            strong: true,
            strike: false,
            mark: None,
            no_label: false,
        }
    }

    #[test]
    fn a_soft_hyphen_joins_over_inlines_and_one_line_break() {
        let mut cell = vec![text("Quill\u{AD}"), Inline::LineBreak, text("halter")];
        settle_inlines(&mut cell);
        assert_eq!(cell, vec![text("Quill"), text("halter")]);
        // A soft hyphen of a run of its own between two styled parts goes with its text.
        let mut parts = vec![strong("quil"), text("\u{AD} "), strong("ling pen")];
        settle_inlines(&mut parts);
        assert_eq!(parts, vec![strong("quil"), strong("ling pen")]);
        // Before a capital, a line break stays and so does the space.
        let mut capital = vec![text("Quill\u{AD}"), Inline::LineBreak, text("Tally")];
        settle_inlines(&mut capital);
        assert_eq!(
            capital,
            vec![text("Quill"), Inline::LineBreak, text("Tally")]
        );
        // Two line breaks are no line end of one text: nothing joins over them.
        let mut far = vec![
            text("Quill\u{AD}"),
            Inline::LineBreak,
            Inline::LineBreak,
            text("halter"),
        ];
        settle_inlines(&mut far);
        assert_eq!(far[0], text("Quill"));
        assert_eq!(far.len(), 4);
    }

    #[test]
    fn a_piece_kept_as_laid_out_keeps_its_spans() {
        use rezzer_model::{SpatialLine, SpatialPiece, SpatialSpan};
        let piece = SpatialPiece {
            col: 0,
            text: "Quil\u{AD} ling Ink".into(),
            spans: vec![SpatialSpan {
                start: 12,
                end: 15,
                strong: true,
                ..SpatialSpan::default()
            }],
        };
        let mut blocks = vec![Block::Spatial {
            lines: vec![SpatialLine {
                pieces: vec![piece],
            }],
            links: Vec::new(),
            grid: None,
            anchor: None,
        }];
        settle(&mut blocks);
        let Block::Spatial { lines, .. } = &blocks[0] else {
            unreachable!()
        };
        let p = &lines[0].pieces[0];
        assert_eq!(p.text, "Quilling Ink");
        assert_eq!(
            &p.text[p.spans[0].start as usize..p.spans[0].end as usize],
            "Ink"
        );
    }

    #[test]
    fn an_unsure_soft_hyphen_is_settled_by_what_follows_it() {
        // The block goes on with ink of the same line: a hyphen the line shows.
        let mut t = format!("Quill{UNSURE} ");
        same_line_after(&mut t);
        assert_eq!(t, "Quill- ");
        // Two soft hyphens of the file are no unsure mark: they settle as soft hyphens.
        let mut t = "Quill\u{AD}\u{AD} ".to_string();
        same_line_after(&mut t);
        assert_eq!(t, "Quill\u{AD}\u{AD} ");
        // The block goes on with its next line, or ends: one soft hyphen.
        assert_eq!(s(&format!("Quill{UNSURE} anteil")), "Quillanteil");
        assert_eq!(s(&format!("Quill{UNSURE} Tally")), "Quill Tally");
        assert_eq!(s(&format!("Quill{UNSURE}")), "Quill");
        // Laid out: a piece with another after it on its line.
        use rezzer_model::{SpatialLine, SpatialPiece};
        let piece = |text: &str| SpatialPiece {
            col: 0,
            text: text.into(),
            spans: Vec::new(),
        };
        let mut blocks = vec![Block::Spatial {
            lines: vec![SpatialLine {
                pieces: vec![
                    piece(&format!("Quill{UNSURE}")),
                    piece("und Ink"),
                    piece(&format!("Bran{UNSURE}")),
                ],
            }],
            links: Vec::new(),
            grid: None,
            anchor: None,
        }];
        settle(&mut blocks);
        let Block::Spatial { lines, .. } = &blocks[0] else {
            unreachable!()
        };
        let texts: Vec<&str> = lines[0].pieces.iter().map(|p| p.text.as_str()).collect();
        assert_eq!(texts, ["Quill-", "und Ink", "Bran"]);
    }

    #[test]
    fn the_bytes_follow_the_text() {
        let (t, at) = settled("ab\u{AD} cd", false);
        assert_eq!(t, "abcd");
        assert_eq!(at, vec![0, 1, 2, 2, 2, 2, 3, 4]);
    }
}
