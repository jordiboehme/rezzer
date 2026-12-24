// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The cells of one sheet, read sparsely from calamine, and helpers for cell positions.

use std::collections::HashMap;
use std::io::{Read, Seek};

use calamine::{DataRef, Xlsx, XlsxFormulaMetadata};
use rezzer_limits::Budget;
use rezzer_model::{Block, Inline, column_letter};

use crate::logic::TextMeter;

/// Cells read between two checks of the time and the stop flag.
const CHECK_EVERY: u64 = 1_024;

/// A cell value as stored in the file.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Val {
    Empty,
    Num(f64),
    Text(String),
    Bool(bool),
    Error(String),
    /// A date, time or duration that the file stores as ISO 8601 text.
    Iso(String),
}

/// One cell with a value or a formula.
#[derive(Debug, Clone)]
pub(crate) struct RawCell {
    pub row: u32,
    pub col: u32,
    pub val: Val,
    /// The formula text without `=`, as stored (shared formulas expanded).
    pub formula: Option<String>,
    /// The cell belongs to a shared formula group.
    pub shared: bool,
    /// A shared formula cell whose text is unknown: its master cell was not seen first, or the
    /// master's text cannot be moved to it.
    pub shared_unknown: bool,
    /// The formula text was not kept: the workbook's formula text limit was reached.
    pub text_dropped: bool,
}

/// Why reading cells stopped early.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stop {
    Time,
    Elements,
}

/// The cells read from one sheet, sorted by row and column, each position once.
#[derive(Debug, Default)]
pub(crate) struct SheetCells {
    pub cells: Vec<RawCell>,
    /// calamine stopped with this error after the cells in `cells`.
    pub error: Option<String>,
    pub stop: Option<Stop>,
    /// Text cells cut at the text limit: count and the first cells.
    pub cut: (u64, Vec<(u32, u32)>),
    /// Cells that appeared twice; the first one is kept.
    pub duplicates: u64,
}

/// Reads the cells of a sheet with calamine's streaming cell reader. Empty cells without a
/// formula are skipped; every kept cell costs one budget element.
pub(crate) fn read_cells<RS: Read + Seek>(
    cal: &mut Xlsx<RS>,
    sheet: &str,
    budget: &Budget,
    meter: &mut TextMeter,
) -> SheetCells {
    let mut out = SheetCells::default();
    let mut reader = match cal.worksheet_cells_reader(sheet) {
        Ok(r) => r,
        Err(e) => {
            out.error = Some(e.to_string());
            return out;
        }
    };
    let max_text = usize::try_from(budget.limits().max_text_bytes).unwrap_or(usize::MAX);
    // Shared formula masters by their index.
    let mut shared: HashMap<usize, Master<String>> = HashMap::new();
    let mut seen: u64 = 0;
    loop {
        seen += 1;
        if seen.is_multiple_of(CHECK_EVERY) && budget.check_time().is_err() {
            out.stop = Some(Stop::Time);
            break;
        }
        let record = match reader.next_cell_with_formula_metadata() {
            Ok(Some(r)) => r,
            Ok(None) => break,
            Err(e) => {
                out.error = Some(e.to_string());
                break;
            }
        };
        let (row, col) = record.pos;
        // An `f` element marks a formula cell even when its text is empty (a data table
        // master or an array cell) and no value was stored.
        let has_f = record.formula.is_some();
        let (mut formula, mut is_shared, mut unknown, mut dropped) = (None, false, false, false);
        match record.formula {
            Some(XlsxFormulaMetadata::Normal { formula: f }) => {
                if meter.take(f.len()) {
                    formula = Some(f);
                } else {
                    dropped = true;
                }
            }
            Some(XlsxFormulaMetadata::Shared {
                shared_index,
                formula: f,
                ..
            }) => {
                is_shared = true;
                // The text is the formula of the cell that holds it. That is not always the
                // first cell of the shared range: Excel keeps the range when its first cell
                // gets another formula.
                if meter.take(f.len()) {
                    formula = Some(f.clone());
                } else {
                    dropped = true;
                }
                shared.insert(shared_index, Master::new(f, (row, col)));
            }
            Some(XlsxFormulaMetadata::SharedDerived { shared_index }) => {
                is_shared = true;
                match shared
                    .get_mut(&shared_index)
                    .map(|m| m.copy_to((row, col), meter))
                {
                    Some(Copied::Text(f)) => formula = Some(f),
                    Some(Copied::NoRoom) => dropped = true,
                    Some(Copied::Unknown) | None => unknown = true,
                }
            }
            Some(_) => {}
            None => {}
        }
        // Data table masters and the inner cells of an array come back with empty text;
        // their meaning comes from the formula attributes.
        let formula = formula.filter(|f| !f.is_empty());
        let val = match record.value {
            DataRef::Empty => Val::Empty,
            DataRef::Int(i) => Val::Num(i as f64),
            DataRef::Float(f) => Val::Num(f),
            DataRef::Bool(b) => Val::Bool(b),
            DataRef::DateTime(d) => Val::Num(d.as_f64()),
            DataRef::DateTimeIso(s) | DataRef::DurationIso(s) => Val::Iso(s),
            DataRef::Error(e) => Val::Error(e.to_string()),
            DataRef::String(s) => Val::Text(s),
            DataRef::SharedString(s) => Val::Text(s.to_string()),
        };
        if val == Val::Empty && !has_f {
            continue;
        }
        let val = match val {
            Val::Text(s) if budget.charge_text(s.len()).is_err() => {
                out.cut.0 += 1;
                if out.cut.1.len() < 5 {
                    out.cut.1.push((row, col));
                }
                Val::Text(cut_text(s, max_text))
            }
            // The error text of a file can be any text, so it counts like one.
            Val::Error(s) if budget.charge_text(s.len()).is_err() => {
                out.cut.0 += 1;
                if out.cut.1.len() < 5 {
                    out.cut.1.push((row, col));
                }
                Val::Error(cut_text(s, max_text))
            }
            other => other,
        };
        if budget.add_elements(1).is_err() {
            out.stop = Some(Stop::Elements);
            break;
        }
        out.cells.push(RawCell {
            row,
            col,
            val,
            formula,
            shared: is_shared,
            shared_unknown: unknown,
            text_dropped: dropped,
        });
    }
    // Hostile files may repeat or reorder cells: sort, keep the first of each position.
    out.cells.sort_by_key(|c| (c.row, c.col));
    let before = out.cells.len();
    out.cells.dedup_by_key(|c| (c.row, c.col));
    out.duplicates = (before - out.cells.len()) as u64;
    out
}

/// The text of a shared formula and the cell that holds it (0-based row and column).
///
/// Whether a text can be moved at all depends on the text alone (a quote or a bracket that is
/// not closed), not on the cell it goes to. So a failure is found once and remembered: a file
/// can have a million cells that share one broken text.
pub(crate) struct Master<T> {
    text: T,
    from: (u32, u32),
    fixed: bool,
    /// Bytes of formula text read for all copies so far.
    #[cfg(test)]
    scanned: usize,
}

/// What a cell of a shared formula gets.
#[derive(Debug, PartialEq)]
pub(crate) enum Copied {
    Text(String),
    /// The text cannot be moved to another cell.
    Unknown,
    /// The limit for formula text is reached.
    NoRoom,
}

impl<T: AsRef<str>> Master<T> {
    pub fn new(text: T, from: (u32, u32)) -> Master<T> {
        Master {
            text,
            from,
            fixed: false,
            #[cfg(test)]
            scanned: 0,
        }
    }

    /// The formula text of the cell `to`, charged to `meter`. A copy is about as long as the
    /// master: that is checked before the copy is made, its real length is charged after. A
    /// failed copy is charged with the length read.
    ///
    /// Not calamine's `expand_shared_formula`: it also moves sheet names and table columns that
    /// look like a cell (`'Q1'!B2`).
    pub fn copy_to(&mut self, to: (u32, u32), meter: &mut TextMeter) -> Copied {
        if self.fixed {
            return Copied::Unknown;
        }
        let text = self.text.as_ref();
        if !meter.fits(text.len()) {
            return Copied::NoRoom;
        }
        #[cfg(test)]
        {
            self.scanned += text.len();
        }
        let pos = |(row, col)| formulakit::CellPos { row, col };
        match formulakit::shift(text, pos(self.from), pos(to)) {
            Some(copy) if meter.take(copy.len()) => Copied::Text(copy),
            Some(_) => Copied::NoRoom,
            None => {
                meter.take(text.len());
                self.fixed = true;
                Copied::Unknown
            }
        }
    }
}

/// `text` cut to at most `max` bytes at a char boundary.
pub(crate) fn cut_text(mut text: String, max: usize) -> String {
    if text.len() > max {
        let mut end = max;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

/// The A1 address of a 0-based position.
pub(crate) fn a1(row: u32, col: u32) -> String {
    format!("{}{}", column_letter(col as usize), u64::from(row) + 1)
}

/// A 0-based position from an A1 address (`B5`, `$B$5`).
pub(crate) fn parse_cell(text: &str) -> Option<(u32, u32)> {
    let text = text.trim().replace('$', "");
    let letters = text.chars().take_while(char::is_ascii_alphabetic).count();
    if letters == 0 || letters > 3 {
        return None;
    }
    let (l, d) = text.split_at(letters);
    if d.is_empty() || d.len() > 7 || !d.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut col = 0u32;
    for c in l.bytes() {
        col = col * 26 + u32::from(c.to_ascii_uppercase() - b'A' + 1);
    }
    let row: u32 = d.parse().ok()?;
    if !(1..=16_384).contains(&col) || !(1..=1_048_576).contains(&row) {
        return None;
    }
    Some((row - 1, col - 1))
}

/// A 0-based area from `A1:C9` or a single `A1`, start before end.
pub(crate) fn parse_area(text: &str) -> Option<((u32, u32), (u32, u32))> {
    let (a, b) = match text.split_once(':') {
        Some((a, b)) => (parse_cell(a)?, parse_cell(b)?),
        None => {
            let a = parse_cell(text)?;
            (a, a)
        }
    };
    Some(((a.0.min(b.0), a.1.min(b.1)), (a.0.max(b.0), a.1.max(b.1))))
}

/// `8 to 11, 15` from 0-based spans; `letters` writes columns as letters.
pub(crate) fn span_list(spans: &[sheetparts::RowSpan], letters: bool) -> String {
    let name = |n: u32| {
        if letters {
            column_letter(n as usize)
        } else {
            (u64::from(n) + 1).to_string()
        }
    };
    spans
        .iter()
        .map(|s| {
            if s.first == s.last {
                name(s.first)
            } else {
                format!("{} to {}", name(s.first), name(s.last))
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// A paragraph of plain text.
pub(crate) fn note(text: impl Into<String>) -> Block {
    Block::paragraph(vec![Inline::plain(text)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_master_that_cannot_be_moved_is_read_once() {
        let text = format!("{}C1[", "B1+".repeat(1_000));
        let mut meter = TextMeter::new(1 << 30);
        let mut master = Master::new(text.as_str(), (0, 0));
        for row in 1..5_000 {
            assert_eq!(master.copy_to((row, 0), &mut meter), Copied::Unknown);
        }
        assert_eq!(master.scanned, text.len());
        // What was read is charged: the same length fits only once more.
        let mut meter = TextMeter::new(2 * text.len() as u64 - 1);
        let mut master = Master::new(text.as_str(), (0, 0));
        assert_eq!(master.copy_to((1, 0), &mut meter), Copied::Unknown);
        assert!(!meter.fits(text.len()));
    }

    #[test]
    fn a_master_that_can_be_moved_is_read_up_to_the_text_limit() {
        // Every copy is 5 bytes: 20 of them fit.
        let mut meter = TextMeter::new(100);
        let mut master = Master::new("A1+B1", (0, 0));
        let mut texts = 0;
        for row in 1..=5_000 {
            match master.copy_to((row % 8, 0), &mut meter) {
                Copied::Text(_) => texts += 1,
                other => assert_eq!(other, Copied::NoRoom),
            }
        }
        assert_eq!((texts, master.scanned), (20, 100));
    }
}
