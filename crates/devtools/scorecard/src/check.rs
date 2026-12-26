// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Whether a fact holds in a document. A fact never holds on a read that lost one of its
//! texts, and a pair holds only in the body.
//!
//! - `row`: one row of a table has a cell for each text, left to right in the order of the
//!   fact. A text is the whole text of its cell; with `@N` it is the N-th line of the cell.
//! - `same_row`: one row of a table has a cell of its own for each text, in any order.
//! - `not_row`: both texts stand in the document, and no row of any table holds both, in two
//!   cells or glued in one. A text that is lost fails the fact.
//! - `not_cell`: both texts stand in the document, and no table cell, no paragraph and no pair
//!   value holds both: a value is not glued to the label after it, a side note is not mixed
//!   into the text beside it. One row may hold both, in two cells. A
//!   text that is lost leaves the fact missing: the read says nothing about the cell.
//! - `cell_under`: a cell of a header row holds the header and a cell in a later row of the
//!   same table, whose columns all lie within the columns of the header cell, holds the
//!   value. A table that marks no header row has its first row as one.
//!   A value cut into a label and its value in two cells does not hold it (see [`only_cut`]).
//! - `pair`: a table row with two cells that hold text, the label then the value; or, in a
//!   table read as label and value pairs or as totals, two such cells side by side; or one
//!   line of text `LABEL: VALUE`, where the value is the text after the colon of that label,
//!   up to the next label with a colon or the end of the line; an amount is the first amount
//!   there and a contained text stands at its start (see [`line_pair`]). A colon at
//!   the end of a label does not count, and a colon between two digits parts nothing. Form
//!   fields listed beside the body are no pair: the body must show it.
//! - `heading`: a heading block with exactly this text, and this level when one is given.
//! - `order`: both texts are in the text of the document, and the first place of the first is
//!   before the first place of the second.
//! - `text`: one block or cell holds the text.
//! - `link`: a link has exactly this target.
//!
//! A text is compared with the text of a block or cell, and the first block of an item of an
//! ordered list also with its number in front (`16. Plain wages`); a term that names a line
//! is compared with that line alone.
//!
//! A fact that does not hold is wrong when a text is lost or the read says otherwise, and
//! missing when the read does not say it; see [`Verdict`] and the README of the crate.

use std::borrow::Cow;

use rezzer_model::RegionKind;

use crate::doc::{Placed, Stack, Table, Unit, View};
use crate::facts::{Fact, Kind, Mode, Term};
use crate::generate::LEAD_WORDS;
use crate::text::{
    Decimal, find_words, first_numbers, has_number, has_words, join_lines, starts_with_words,
};

/// What the read says about one fact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Verdict {
    /// The read holds the fact.
    Held,
    /// The read does not say it: the texts stand, but not in the structure the fact names.
    Missing,
    /// The read says something else: a text is lost, or it stands in a structure that
    /// contradicts the fact.
    Wrong,
}

impl Verdict {
    pub fn name(self) -> &'static str {
        match self {
            Verdict::Held => "held",
            Verdict::Missing => "missing",
            Verdict::Wrong => "wrong",
        }
    }
}

/// What the check of one fact found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Outcome {
    pub verdict: Verdict,
    /// Where the first text of the fact that the document holds stands.
    pub place: Place,
}

impl Outcome {
    /// Whether the read holds the fact.
    pub fn pass(&self) -> bool {
        self.verdict == Verdict::Held
    }
}

/// Where a fact's text stands in the document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Place {
    /// In a block of a region of this kind.
    Region(RegionKindName),
    /// In a block the document lists no region for.
    NoRegion,
    /// None of the fact's texts is in the document.
    NotFound,
}

/// A region kind by its name in the model JSON, so that it sorts and prints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RegionKindName(pub &'static str);

/// The name of `kind` as the model JSON writes it.
pub fn kind_name(kind: RegionKind) -> &'static str {
    match kind {
        RegionKind::HeaderBand => "header_band",
        RegionKind::FooterBand => "footer_band",
        RegionKind::TitleBlock => "title_block",
        RegionKind::Heading => "heading",
        RegionKind::Paragraph => "paragraph",
        RegionKind::List => "list",
        RegionKind::Table => "table",
        RegionKind::LabelValue => "label_value",
        RegionKind::Totals => "totals",
        RegionKind::Figure => "figure",
        RegionKind::Code => "code",
        RegionKind::Preformatted => "preformatted",
        RegionKind::FootnoteLegend => "footnote_legend",
        RegionKind::Spatial => "spatial",
    }
}

impl Place {
    /// The name in the regions table of the scorecard.
    pub fn name(self) -> &'static str {
        match self {
            Place::Region(kind) => kind.0,
            Place::NoRegion => "(no region)",
            Place::NotFound => "(not found)",
        }
    }
}

/// The text a term is compared with: the line the term names, or the unit's whole text, with
/// its list number when it opens an item of an ordered list ([`Unit::label`]).
fn target<'a>(term: &Term, unit: &'a Unit) -> Option<Cow<'a, str>> {
    match term.line {
        None => Some(unit.said()),
        Some(n) => unit.lines.get(n - 1).map(|l| Cow::Borrowed(l.as_str())),
    }
}

/// Whether `text` is what `term` asks for, in a document that parts decimals with `decimal`.
fn fits(term: &Term, text: &str, decimal: Decimal) -> bool {
    match &term.mode {
        Mode::Exact => text == term.text,
        Mode::Contains => has_words(text, &term.text),
        Mode::Number(n) => has_number(text, n, decimal),
        // Any label: text with a letter and no digit, so that an amount beside an amount is
        // no pair.
        Mode::Any => {
            text.chars().any(char::is_alphabetic) && !text.chars().any(|c| c.is_ascii_digit())
        }
    }
}

/// Whether the unit is what `term` asks for: its text, or its list number and its text.
fn matches(view: &View, term: &Term, unit: &Unit) -> bool {
    let plain =
        || term.line.is_none() && unit.label.is_some() && fits(term, &unit.text, view.decimal);
    target(term, unit).is_some_and(|text| fits(term, &text, view.decimal)) || plain()
}

/// Whether the unit holds the text of `term` at all, among other text: in its text, or with
/// its list number in front when the match runs on into the text. A list number alone is no
/// text of the file and no amount: it never holds a term by itself.
fn holds(view: &View, term: &Term, unit: &Unit) -> bool {
    match &term.mode {
        Mode::Exact | Mode::Contains => {
            has_words(&unit.text, &term.text)
                || unit.label.as_deref().is_some_and(|label| {
                    let said = unit.said();
                    past_label(&said, label.len(), &term.text, 0).is_some()
                })
        }
        Mode::Number(n) => has_number(&unit.text, n, view.decimal),
        Mode::Any => false,
    }
}

/// The first place from `from` on where `needle` stands in `hay` at word bounds and runs past
/// the first `label` bytes of `hay` and the space after them: a match inside a list number is
/// no match.
fn past_label(hay: &str, label: usize, needle: &str, from: usize) -> Option<usize> {
    let mut from = from;
    while let Some(at) = find_words(hay, needle, from) {
        if at + needle.len() > label + 1 {
            return Some(at);
        }
        from = at + hay[at..].chars().next().map_or(1, char::len_utf8);
    }
    None
}

/// Whether the document holds the text of `term` in some block or cell.
fn stands(view: &View, term: &Term) -> bool {
    view.units.iter().any(|u| holds(view, term, u))
}

/// Whether the text of `term` stands split over adjacent units: over consecutive units with
/// text, in view order, the term starts at a word of the first unit and that unit's text from
/// there is a start of the term, every unit after it is a whole part of the term, and the last
/// unit starts with the rest of it; a unit's text is taken with its list number
/// ([`Unit::said`]). A term that is a whole block (an exact text, or a `~` text
/// of fewer than [`LEAD_WORDS`] words, the lead the generators write) ends where the last unit
/// ends. A unit that ends in a hyphen after a letter joins the next one without a space, as a
/// line does (see [`crate::text::join_lines`]). Units that are cells of one table row must be
/// all the filled cells of that row: a third cell of another column makes the read say
/// something else. This is the split of a `text` fact: the text stands, cut.
pub fn split(view: &View, term: &Term) -> bool {
    split_over(view, term, true)
}

/// [`split`] over units none of which is a table cell: the split a structure fact (`row`,
/// `same_row`, `not_row`, `cell_under`) accepts. Such a fact names a cell by its whole text,
/// and a read that has that text only cut over cells has no such cell.
/// [`only_cut`] is the one exception, from wrong to missing.
fn split_apart(view: &View, term: &Term) -> bool {
    split_over(view, term, false)
}

/// [`split`], over cells too when `cells`.
fn split_over(view: &View, term: &Term, cells: bool) -> bool {
    let whole = match term.mode {
        Mode::Exact => true,
        Mode::Contains => term.text.split(' ').count() < LEAD_WORDS,
        Mode::Number(_) | Mode::Any => return false,
    };
    let want = term.text.as_str();
    let filled: Vec<usize> = (0..view.units.len())
        .filter(|&u| !view.units[u].text.is_empty())
        .collect();
    let fits = |taken: &[usize]| {
        if cells {
            one_row(view, taken)
        } else {
            taken.iter().all(|&u| view.units[u].table.is_none())
        }
    };
    let starts_at_word = |text: &str, rest: &str| {
        text.starts_with(rest)
            && text[rest.len()..]
                .chars()
                .next()
                .is_none_or(|c| !c.is_alphanumeric())
    };
    for (k, &first) in filled.iter().enumerate() {
        let said = view.units[first].said();
        let text = said.as_ref();
        // Every word start of the first unit where its text runs into the term.
        let starts = std::iter::once(0).chain(text.match_indices(' ').map(|(at, _)| at + 1));
        for at in starts {
            let head = &text[at..];
            let Some(rest) = past(want, head) else {
                continue;
            };
            let mut rest = rest;
            let mut taken = vec![first];
            for &next in &filled[k + 1..] {
                let said = view.units[next].said();
                let unit = said.as_ref();
                taken.push(next);
                if starts_at_word(unit, rest) {
                    if (!whole || unit.len() == rest.len()) && fits(&taken) {
                        return true;
                    }
                    break;
                }
                match past(rest, unit) {
                    Some(r) => rest = r,
                    None => break,
                }
            }
        }
    }
    false
}

/// What of `text` is left after `piece` and the bound to the next unit: a space, or nothing
/// after a hyphen that follows a letter when a letter comes next (a word broken at a line end).
fn past<'a>(text: &'a str, piece: &str) -> Option<&'a str> {
    let rest = text.strip_prefix(piece)?;
    if let Some(r) = rest.strip_prefix(' ') {
        return Some(r);
    }
    let mut end = piece.chars().rev();
    let broken = end.next() == Some('-') && end.next().is_some_and(char::is_alphabetic);
    (broken && rest.chars().next().is_some_and(char::is_alphabetic)).then_some(rest)
}

/// Whether the text of `term` stands down one stack of a run of blocks kept as laid out
/// ([`crate::doc::Stack`]): as whole consecutive pieces of the stack, joined as lines join,
/// from any piece on (the model keeps no vertical gap between the lines of a run, so where
/// one cell ends and the next starts down a column is not known). A text compared by its start (`~`) may end inside its
/// last piece, at a word bound. Such a text stands in the read, but in no cell and no block:
/// it is not lost, and no fact holds by it.
fn in_stack(term: &Term, stacks: &[Stack]) -> bool {
    let want = term.text.as_str();
    let prefix = matches!(term.mode, Mode::Contains);
    if !matches!(term.mode, Mode::Exact | Mode::Contains) || want.is_empty() {
        return false;
    }
    stacks.iter().any(|s| {
        (0..s.pieces.len()).any(|i| {
            let mut joined: Vec<&str> = Vec::new();
            for piece in &s.pieces[i..] {
                joined.push(piece);
                let text = join_lines(&joined);
                if text == want {
                    return true;
                }
                if prefix
                    && text.starts_with(want)
                    && !text[want.len()..].starts_with(char::is_alphanumeric)
                {
                    return true;
                }
                if !want.starts_with(text.as_str()) {
                    return false;
                }
            }
            false
        })
    })
}

/// Whether the units, when they are all cells of one table row, are all the filled cells of
/// that row; units that are not so are always fine.
fn one_row(view: &View, units: &[usize]) -> bool {
    for table in &view.tables {
        for row in &table.rows {
            let cells: Vec<usize> = row.iter().map(|p| p.unit).collect();
            if units.iter().all(|u| cells.contains(u)) {
                let others = row
                    .iter()
                    .filter(|p| !units.contains(&p.unit) && !view.units[p.unit].text.is_empty())
                    .count();
                return others == 0;
            }
        }
    }
    true
}

/// Whether the text of `term` stands nowhere in the document, with or without a colon at its
/// end (a label is matched so), and not split over adjacent units: for a text fact as
/// [`split`] reads it, for a structure fact (`structure`) as [`split_apart`] does. `*` names no
/// text and is never lost.
fn lost(view: &View, term: &Term, structure: bool) -> bool {
    let cut = if structure {
        split_apart(view, term)
    } else {
        split(view, term)
    };
    if term.mode == Mode::Any || stands(view, term) || cut || in_stack(term, &view.stacks) {
        return false;
    }
    match term.text.strip_suffix(':') {
        Some(bare) if !bare.trim_end().is_empty() => {
            let bare = Term {
                text: bare.trim_end().to_string(),
                ..term.clone()
            };
            !stands(view, &bare)
        }
        _ => true,
    }
}

/// `text` without a colon at its end.
fn label_text(text: &str) -> &str {
    text.strip_suffix(':').unwrap_or(text).trim_end()
}

/// Whether `text` is the label `term` asks for: a colon at the end of either does not count.
fn fits_label(term: &Term, text: &str, decimal: Decimal) -> bool {
    match &term.mode {
        Mode::Exact => label_text(text) == label_text(&term.text),
        _ => fits(term, text, decimal),
    }
}

/// The cells of `row` that hold text, left to right.
fn filled<'a>(view: &'a View, row: &[Placed]) -> Vec<&'a Unit> {
    row.iter()
        .map(|p| &view.units[p.unit])
        .filter(|u| !u.text.is_empty())
        .collect()
}

/// Whether the terms can each take a cell of their own among `cells`: `taken` marks the cells
/// in use.
fn assign(view: &View, terms: &[Term], cells: &[&Unit], taken: &mut Vec<bool>) -> bool {
    let Some((first, rest)) = terms.split_first() else {
        return true;
    };
    for (k, cell) in cells.iter().enumerate() {
        if !taken[k] && matches(view, first, cell) {
            taken[k] = true;
            if assign(view, rest, cells, taken) {
                return true;
            }
            taken[k] = false;
        }
    }
    false
}

fn row(view: &View, terms: &[Term]) -> bool {
    view.tables.iter().flat_map(|t| &t.rows).any(|row| {
        let mut cells = row.iter().map(|p| &view.units[p.unit]);
        // The leftmost cell for each text in turn: if any choice fits, this one does.
        terms
            .iter()
            .all(|t| cells.any(|cell| matches(view, t, cell)))
    })
}

fn same_row(view: &View, terms: &[Term]) -> bool {
    view.tables.iter().flat_map(|t| &t.rows).any(|row| {
        let cells: Vec<&Unit> = row.iter().map(|p| &view.units[p.unit]).collect();
        assign(view, terms, &cells, &mut vec![false; cells.len()])
    })
}

fn shares_a_row(view: &View, a: &Term, b: &Term) -> bool {
    view.tables.iter().flat_map(|t| &t.rows).any(|row| {
        let mut cells = row.iter().map(|p| &view.units[p.unit]);
        let mut others = cells.clone();
        cells.any(|c| holds(view, a, c)) && others.any(|c| holds(view, b, c))
    })
}

/// Whether one table cell, one paragraph, or the value of one line `LABEL: VALUE`, holds both
/// texts. A pair read from a table has a cell as its value, so the cells cover it. A line kept
/// as laid out is no paragraph: its pieces stand in their columns.
fn shares_a_cell(view: &View, a: &Term, b: &Term) -> bool {
    let in_span = |t: &Term, span: &str| match &t.mode {
        Mode::Number(n) => has_number(span, n, view.decimal),
        Mode::Exact | Mode::Contains => has_words(span, &t.text),
        Mode::Any => false,
    };
    view.units
        .iter()
        .any(|u| (u.table.is_some() || u.paragraph) && holds(view, a, u) && holds(view, b, u))
        || line_pairs_of(view)
            .iter()
            .any(|(_, value)| in_span(a, value) && in_span(b, value))
}

/// The verdict on a `not_cell` fact: missing when a text is lost, wrong when a cell, a
/// paragraph or a pair value holds both, held when both stand apart.
fn not_cell(view: &View, a: &Term, b: &Term) -> Verdict {
    if lost(view, a, false) || lost(view, b, false) {
        Verdict::Missing
    } else if shares_a_cell(view, a, b) {
        Verdict::Wrong
    } else if stands(view, a) && stands(view, b) {
        Verdict::Held
    } else {
        Verdict::Missing
    }
}

fn cell_under(view: &View, header: &Term, value: &Term) -> bool {
    let in_table = |table: &Table| {
        let head = table.header_rows.max(1).min(table.rows.len());
        table.rows[..head].iter().enumerate().any(|(h, row)| {
            row.iter()
                .filter(|p| fits_label(header, &view.units[p.unit].text, view.decimal))
                .any(|top| {
                    // The value's columns lie within the header's: a wide cell over several
                    // headers stands under none of them.
                    table.rows[h + 1..].iter().flatten().any(|p| {
                        p.unit != top.unit
                            && top.first <= p.first
                            && p.end <= top.end
                            && matches(view, value, &view.units[p.unit])
                    })
                })
        })
    };
    view.tables.iter().any(in_table)
}

/// Whether the value of a `cell_under`, a label and its value (`Netto: 100,00`, an exact text
/// with one colon that parts them), is only cut into two cells: one row of a table has the
/// label with its colon and the value as neighbouring filled cells, and no table with the words
/// of the header holds the words of the label or of the value. The fact is then missing, not
/// wrong; a cut pair never holds it.
///
/// The title over the pair is not in its table, so no one checks it: a pair under a wrong title
/// counts as missing too.
fn only_cut(view: &View, header: &Term, value: &Term) -> bool {
    if value.mode != Mode::Exact || value.line.is_some() {
        return false;
    }
    let [colon] = colons(&value.text)[..] else {
        return false;
    };
    let (label, value) = value.text.split_at(colon + 1);
    let value = value.trim_start();
    let pair = |row: &Vec<Placed>| {
        filled(view, row)
            .windows(2)
            .any(|w| w[0].text == label && w[1].text == value)
    };
    let holds = |table: &Table, of: &dyn Fn(&str) -> bool| {
        let mut cells = table.rows.iter().flatten();
        cells.any(|p| of(&view.units[p.unit].text))
    };
    let titled = |text: &str| {
        fits_label(header, text, view.decimal) || has_words(text, label_text(&header.text))
    };
    let named = |text: &str| has_words(text, label_text(label)) || has_words(text, value);
    let mut tables = view.tables.iter();
    tables.clone().any(|t| t.rows.iter().any(pair))
        && !tables.any(|t| holds(t, &titled) && holds(t, &named))
}

/// Where the colons of `line` part a label from a value: every colon but one between two
/// digits (a time, a ratio).
fn colons(line: &str) -> Vec<usize> {
    let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
    line.match_indices(':')
        .map(|(at, _)| at)
        .filter(|&at| {
            !(digit(line[..at].chars().next_back()) && digit(line[at + 1..].chars().next()))
        })
        .collect()
}

/// A segment between two colons of a line, parted in the value of the label before it and
/// the next label: the next label is the last words that hold no digit (at least the last
/// word), the value is the words before them. Where a value ends and a label starts is not
/// stated by the line, so a value of words alone before another label is not read: the fact
/// fails there, which is the safe side.
fn value_and_label(segment: &str) -> (String, String) {
    let words: Vec<&str> = segment.split(' ').filter(|w| !w.is_empty()).collect();
    let digitless = |w: &&&str| !w.chars().any(|c| c.is_ascii_digit());
    let label = words
        .iter()
        .rev()
        .take_while(digitless)
        .count()
        .max(1)
        .min(words.len());
    let (value, label) = words.split_at(words.len() - label);
    (value.join(" "), label.join(" "))
}

/// Whether one line reads `LABEL: VALUE`. The colons of the line part it into segments. The
/// label is the text before its colon: at the start of the line the whole segment, after an
/// earlier colon the label part of the segment (see [`value_and_label`]). The value is the
/// text after that colon: after the last colon the whole rest of the line, before another
/// colon the value part of the segment. An amount (`#`) is the first amount of that span and a
/// contained text (`~`) stands at its start (see [`fits_line_value`]). So `Netto: 100,00
/// Brutto: 119,00` pairs `Netto` with 100,00 and `Brutto` with 119,00, and never `Netto` with
/// 119,00, with or without a colon after `Brutto`. The spans of every line are read once per
/// view ([`line_pairs_of`]); this checks one label and value span of them.
fn line_pair(before: &str, after: &str, label: &Term, value: &Term, decimal: Decimal) -> bool {
    fits_label(label, before, decimal) && fits_line_value(value, after, decimal)
}

/// The label and value spans of every line of the document, in reading order (see
/// [`line_pairs`]). They are read once per view: every pair fact asks for them.
pub fn line_pairs_of(view: &View) -> &[(String, String)] {
    view.line_pairs.get_or_init(|| {
        view.units
            .iter()
            .flat_map(|u| &u.lines)
            .flat_map(|line| line_pairs(line))
            .collect()
    })
}

/// The label and value spans of one line, as [`line_pair`] reads them; both hold text.
fn line_pairs(line: &str) -> Vec<(String, String)> {
    let at = colons(line);
    (0..at.len())
        .map(|k| {
            let before = if k == 0 {
                line[..at[0]].trim().to_string()
            } else {
                value_and_label(&line[at[k - 1] + 1..at[k]]).1
            };
            let after = match at.get(k + 1) {
                Some(&next) => value_and_label(&line[at[k] + 1..next]).0,
                None => line[at[k] + 1..].trim().to_string(),
            };
            (before, after)
        })
        .filter(|(before, after)| !before.is_empty() && !after.is_empty())
        .collect()
}

/// Whether the value span of a line (see [`line_pair`]) is what `term` asks for. A line does
/// not always mark where a value ends: a next label with no colon (`Netto: 100,00 Brutto
/// 119,00`) is still in the span. So an amount (`#`) is only the first amount of the span,
/// and a contained text (`~`) stands only at its start. An exact text is the whole span.
fn fits_line_value(term: &Term, span: &str, decimal: Decimal) -> bool {
    match &term.mode {
        Mode::Number(n) => first_numbers(span, decimal).contains(n),
        Mode::Contains => starts_with_words(span, &term.text),
        Mode::Exact | Mode::Any => fits(term, span, decimal),
    }
}

fn pair(view: &View, label: &Term, value: &Term) -> bool {
    let d = view.decimal;
    let in_row = |table: &Table, row: &Vec<Placed>| {
        let cells = filled(view, row);
        let is = |l: &Unit, v: &Unit| {
            target(label, l).is_some_and(|t| fits_label(label, &t, d)) && matches(view, value, v)
        };
        if cells.len() == 2 {
            return is(cells[0], cells[1]);
        }
        let pairs = matches!(
            table.region,
            Some(RegionKind::LabelValue | RegionKind::Totals)
        );
        // Side by side by place, so that an empty value does not shift the pairs after it.
        pairs
            && row.as_chunks::<2>().0.iter().any(|c| {
                let (l, v) = (&view.units[c[0].unit], &view.units[c[1].unit]);
                !l.text.is_empty() && !v.text.is_empty() && is(l, v)
            })
    };
    let in_tables = view
        .tables
        .iter()
        .any(|t| t.rows.iter().any(|row| in_row(t, row)));
    in_tables
        || line_pairs_of(view)
            .iter()
            .any(|(before, after)| line_pair(before, after, label, value, d))
}

/// One side of a pair the read holds: a unit, or a span of a line `LABEL: VALUE`.
enum Part<'a> {
    Unit(&'a Unit),
    Span(&'a str),
}

/// Every pair the read holds, as [`pair`] finds them: two-cell rows, cells side by side in a
/// table read as pairs or totals, and lines `LABEL: VALUE`.
fn pairs<'a>(view: &'a View) -> Vec<(Part<'a>, Part<'a>)> {
    let mut out = Vec::new();
    for table in &view.tables {
        let by_place = matches!(
            table.region,
            Some(RegionKind::LabelValue | RegionKind::Totals)
        );
        for row in &table.rows {
            let cells = filled(view, row);
            if cells.len() == 2 {
                out.push((Part::Unit(cells[0]), Part::Unit(cells[1])));
            } else if by_place {
                for c in row.as_chunks::<2>().0 {
                    let (l, v) = (&view.units[c[0].unit], &view.units[c[1].unit]);
                    if !l.text.is_empty() && !v.text.is_empty() {
                        out.push((Part::Unit(l), Part::Unit(v)));
                    }
                }
            }
        }
    }
    for (before, after) in line_pairs_of(view) {
        out.push((Part::Span(before), Part::Span(after)));
    }
    out
}

/// Whether a pair the read holds has the label of the fact with another value, or its value
/// with another label. `*` names no label, so only the second counts for it.
fn paired_otherwise(view: &View, label: &Term, value: &Term) -> bool {
    let d = view.decimal;
    let label_fits = |part: &Part| match part {
        Part::Unit(u) => target(label, u).is_some_and(|t| fits_label(label, &t, d)),
        Part::Span(text) => fits_label(label, text, d),
    };
    let value_fits = |part: &Part| match part {
        Part::Unit(u) => matches(view, value, u),
        Part::Span(text) => fits_line_value(value, text, d),
    };
    pairs(view).iter().any(|(l, v)| {
        let (l_fits, v_fits) = (label_fits(l), value_fits(v));
        (label.mode != Mode::Any && l_fits && !v_fits) || (v_fits && !l_fits)
    })
}

fn heading(view: &View, text: &Term, level: Option<u8>) -> bool {
    view.units.iter().any(|u| {
        u.heading
            .is_some_and(|l| level.is_none_or(|want| want == l))
            && fits(text, &u.text, view.decimal)
    })
}

/// Whether the text is a heading of another level than `level`.
fn heading_of_another_level(view: &View, text: &Term, level: u8) -> bool {
    view.units
        .iter()
        .any(|u| u.heading.is_some_and(|l| l != level) && fits(text, &u.text, view.decimal))
}

/// Where the text of `term` stands first in the document's text.
fn first_place(view: &View, term: &Term) -> Option<usize> {
    match &term.mode {
        // A place inside a list number alone is no place of the text.
        Mode::Exact | Mode::Contains => {
            let mut from = 0;
            while let Some(at) = find_words(&view.stream, &term.text, from) {
                let end = at + term.text.len();
                if !view.labels.iter().any(|r| r.start <= at && end <= r.end) {
                    return Some(at);
                }
                from = at + view.stream[at..].chars().next().map_or(1, char::len_utf8);
            }
            None
        }
        // An amount stands where the first unit that holds it starts.
        Mode::Number(_) => {
            let mut at = 0;
            for unit in view.units.iter().filter(|u| !u.text.is_empty()) {
                if holds(view, term, unit) {
                    return Some(at);
                }
                at += unit.said().len() + 1;
            }
            None
        }
        Mode::Any => None,
    }
}

fn order(view: &View, a: &Term, b: &Term) -> bool {
    match (first_place(view, a), first_place(view, b)) {
        (Some(first), Some(second)) => first < second,
        _ => false,
    }
}

/// The unit that holds a text of the fact, the fact's first text first.
fn unit_of(view: &View, fact: &Fact) -> Option<usize> {
    if let Kind::Link(target) = &fact.kind {
        return view.links.iter().find(|(t, _)| t == target).map(|l| l.1);
    }
    fact.terms()
        .into_iter()
        .find_map(|t| view.units.iter().position(|u| holds(view, t, u)))
}

/// Whether the cells of one table hold every text, each as [`matches`] reads a cell; a
/// header (`header`) as a label, with a colon at its end or not.
fn cells_of_one_table(view: &View, header: Option<&Term>, values: &[&Term]) -> bool {
    view.tables.iter().any(|table| {
        let cells = || table.rows.iter().flatten().map(|p| &view.units[p.unit]);
        header.is_none_or(|h| cells().any(|c| fits_label(h, &c.text, view.decimal)))
            && values.iter().all(|t| cells().any(|c| matches(view, t, c)))
    })
}

/// The verdict on a fact the read does not hold, when none of its texts is lost.
fn not_held(view: &View, fact: &Fact) -> Verdict {
    let wrong_if = |wrong: bool| {
        if wrong {
            Verdict::Wrong
        } else {
            Verdict::Missing
        }
    };
    match &fact.kind {
        Kind::Row(terms) | Kind::SameRow(terms) => {
            let terms: Vec<&Term> = terms.iter().collect();
            wrong_if(cells_of_one_table(view, None, &terms))
        }
        Kind::CellUnder { header, value } => {
            wrong_if(cells_of_one_table(view, Some(header), &[value]))
        }
        Kind::Pair { label, value } => wrong_if(paired_otherwise(view, label, value)),
        Kind::Heading { text, level } => {
            wrong_if(level.is_some_and(|l| heading_of_another_level(view, text, l)))
        }
        Kind::Link(_) => Verdict::Missing,
        // A text split over adjacent units stands, but not in one: the read does not say it.
        // A text down a stack of pieces stands, but in no unit: the read does not say it.
        Kind::Text(text) => wrong_if(!split(view, text) && !in_stack(text, &view.stacks)),
        // A text split over adjacent units is not said as one text: whether a row holds it
        // with the other, the read does not say.
        Kind::NotRow(a, b) => {
            let split_only =
                |t: &Term| !stands(view, t) && (split_apart(view, t) || in_stack(t, &view.stacks));
            wrong_if(!split_only(a) && !split_only(b))
        }
        // An order that does not hold: the read says otherwise.
        Kind::Order(..) => Verdict::Wrong,
        Kind::NotCell(a, b) => not_cell(view, a, b),
    }
}

/// Whether the read holds `fact`.
fn holds_fact(view: &View, fact: &Fact) -> bool {
    match &fact.kind {
        Kind::Row(terms) => row(view, terms),
        Kind::SameRow(terms) => same_row(view, terms),
        Kind::NotRow(a, b) => stands(view, a) && stands(view, b) && !shares_a_row(view, a, b),
        Kind::NotCell(a, b) => not_cell(view, a, b) == Verdict::Held,
        Kind::CellUnder { header, value } => cell_under(view, header, value),
        Kind::Pair { label, value } => pair(view, label, value),
        Kind::Heading { text, level } => heading(view, text, *level),
        Kind::Order(a, b) => order(view, a, b),
        Kind::Text(text) => stands(view, text),
        Kind::Link(target) => view.links.iter().any(|(t, _)| t == target),
    }
}

/// Checks `fact` against the document: held, or else wrong when one of its texts is lost
/// (`*` names no text) or the read says otherwise, and missing when the read does not say it.
///
/// A word the source broke with a soft hyphen holds two ways: joined (`Xy`, the soft hyphen
/// read) and with a hyphen (`X-y`, the drawn glyph read: a copy without tags cannot tell a soft
/// hyphen from a hard one). The fact holds when one way holds; else the way whose texts all
/// stand in the read says why (the hyphen way when both or neither do). Nothing else holds it:
/// not `X y`, and not a soft hyphen written in the read.
pub fn check(view: &View, fact: &Fact) -> Outcome {
    if !fact.has_soft() {
        return check_one(view, fact);
    }
    let (hard_fact, joined_fact) = (fact.soft_as("-"), fact.soft_as(""));
    let hard = check_one(view, &hard_fact);
    if hard.verdict == Verdict::Held {
        return hard;
    }
    let joined = check_one(view, &joined_fact);
    if joined.verdict == Verdict::Held {
        return joined;
    }
    let stand = |f: &Fact| f.terms().into_iter().all(|t| stands(view, t));
    if !stand(&hard_fact) && stand(&joined_fact) {
        joined
    } else {
        hard
    }
}

/// [`check`] for a fact with no word broken by a soft hyphen.
fn check_one(view: &View, fact: &Fact) -> Outcome {
    let held = holds_fact(view, fact);
    let verdict = match &fact.kind {
        // A lost text leaves it missing, not wrong: the read says nothing about one cell.
        Kind::NotCell(a, b) => Some(not_cell(view, a, b)),
        _ => None,
    };
    // A fact that says something is so holds only where its texts stand, so it is held as
    // before. A fact that says something is not so would hold on a read that lost a text:
    // there the lost text decides.
    let verdict = if let Some(v) = verdict {
        v
    } else if held && !fact.is_negative() {
        Verdict::Held
    } else if let Kind::CellUnder { header, value } = &fact.kind
        && !lost(view, header, true)
        && only_cut(view, header, value)
    {
        Verdict::Missing
    } else if fact.terms().into_iter().any(|t| {
        // A heading, an order or a link names no cell: only a structure fact does.
        let structure = matches!(
            fact.kind,
            Kind::Row(_) | Kind::SameRow(_) | Kind::NotRow(..) | Kind::CellUnder { .. }
        );
        lost(view, t, structure)
    }) {
        Verdict::Wrong
    } else if held {
        Verdict::Held
    } else {
        not_held(view, fact)
    };
    let place = match unit_of(view, fact) {
        None => Place::NotFound,
        Some(unit) => match view.region_of(unit) {
            Some(region) => Place::Region(RegionKindName(kind_name(region.kind))),
            None => Place::NoRegion,
        },
    };
    Outcome { verdict, place }
}
