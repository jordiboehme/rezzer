// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A formula text moved to another cell, the way a copy or a shared formula moves it.

use crate::refs::{CellPos, MAX_COL, MAX_ROW, col_letters};

/// The text of `formula` (Excel A1 syntax, stored form) as it reads after a copy from the
/// cell `from` to the cell `to`: relative references move by the distance, absolute parts
/// (`$`) stay. A reference that would leave the sheet becomes `#REF!`, as in Excel.
///
/// Only references move. Sheet names and workbook prefixes (`'Q1'!`, `[1]Q1!`, `Q1:Q4!`),
/// string literals, structured references (`Table1[Q1]`), function names (`LOG10(`) and
/// defined names stay as they are, also when they look like a cell.
///
/// `None` when a quote or a bracket is not closed: then it is not known which part is a
/// reference.
///
/// ```
/// use formulakit::{CellPos, shift};
/// let from = CellPos { row: 1, col: 1 };
/// let to = CellPos { row: 2, col: 1 };
/// assert_eq!(shift("'Q1'!B2*$C$1", from, to).as_deref(), Some("'Q1'!B3*$C$1"));
/// ```
pub fn shift(formula: &str, from: CellPos, to: CellPos) -> Option<String> {
    let by = Offset {
        rows: i64::from(to.row) - i64::from(from.row),
        cols: i64::from(to.col) - i64::from(from.col),
    };
    let mut out = String::with_capacity(formula.len() + 8);
    let mut at = 0;
    // The text before `at` ends with a sheet prefix, so a word here is not a sheet name of a
    // 3D reference (`Q1!A1:Q4!B2` is a range of two cells).
    let mut prefixed = false;
    while let Some(c) = formula[at..].chars().next() {
        let rest = &formula[at..];
        let len = match c {
            '"' | '\'' => quoted(rest, c)?,
            '[' => bracketed(rest)?,
            _ if is_word(c) => {
                let word = word_at(rest);
                let (len, moved) = reference(rest, word, prefixed, by);
                match moved {
                    Some(text) => out.push_str(&text),
                    None => out.push_str(&rest[..len]),
                }
                at += len;
                prefixed = false;
                continue;
            }
            _ => c.len_utf8(),
        };
        out.push_str(&rest[..len]);
        at += len;
        prefixed = c == '!';
    }
    Some(out)
}

#[derive(Clone, Copy)]
struct Offset {
    rows: i64,
    cols: i64,
}

/// A character of a name, a number or a reference. Excel allows letters of every script in
/// names; other characters outside ASCII are taken as part of a word too, so a cell is never
/// cut out of a name.
fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(c, '_' | '.' | '$' | '\\' | '?')
        || (!c.is_ascii() && !c.is_whitespace())
}

fn word_at(text: &str) -> &str {
    let end = text.find(|c| !is_word(c)).unwrap_or(text.len());
    &text[..end]
}

/// The length of the quoted text at the start of `text`; a doubled quote stands for one.
fn quoted(text: &str, quote: char) -> Option<usize> {
    let mut at = quote.len_utf8();
    loop {
        at += text[at..].find(quote)? + quote.len_utf8();
        if !text[at..].starts_with(quote) {
            return Some(at);
        }
        at += quote.len_utf8();
    }
}

/// The length of the bracketed text at the start of `text`: a structured reference with its
/// inner brackets, or a workbook prefix. `'` escapes the character after it.
fn bracketed(text: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut chars = text.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '\'' => {
                chars.next();
            }
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// Reads the word at the start of `rest`, with the second half of a range. Gives the length
/// read and the moved text, or `None` for the text when it is not a reference.
fn reference(rest: &str, word: &str, prefixed: bool, by: Offset) -> (usize, Option<String>) {
    let after = &rest[word.len()..];
    // A sheet name, a function or a table.
    if after.starts_with(['!', '(', '[']) {
        return (word.len(), None);
    }
    let first = Part::parse(word);
    // The range operator may have spaces around it.
    let gap = after.trim_start_matches(' ');
    if let Some(second) = gap.strip_prefix(':') {
        let second = second.trim_start_matches(' ');
        let start = rest.len() - second.len();
        let other = word_at(second);
        let end = start + other.len();
        // `Q1:Q4!A1` and `Q1:'Q 4'!A1` name sheets on both sides.
        let sheets = rest[end..].starts_with('!')
            || (second.starts_with('\'')
                && quoted(second, '\'').is_some_and(|n| second[n..].starts_with('!')));
        if !prefixed && sheets {
            return (word.len(), None);
        }
        if !rest[end..].starts_with(['!', '(', '['])
            && let (Some(a), Some(b)) = (first, Part::parse(other))
            && a.same_kind(&b)
        {
            let text = match (a.moved(by), b.moved(by)) {
                (Some(a), Some(b)) => format!("{a}{}{b}", &rest[word.len()..start]),
                _ => "#REF!".to_string(),
            };
            return (end, Some(text));
        }
    }
    // Outside a range only a whole cell is a reference: `5` is a number, `E` a name.
    let moved = first
        .filter(Part::is_cell)
        .map(|p| p.moved(by).unwrap_or_else(|| "#REF!".to_string()));
    (word.len(), moved)
}

/// A row or a column of a reference, 0-based.
#[derive(Clone, Copy)]
struct Axis {
    at: u32,
    absolute: bool,
}

impl Axis {
    fn moved(self, by: i64, max: u32) -> Option<Axis> {
        if self.absolute {
            return Some(self);
        }
        let at = u32::try_from(i64::from(self.at) + by).ok()?;
        (at <= max).then_some(Axis { at, ..self })
    }

    fn sign(self) -> &'static str {
        if self.absolute { "$" } else { "" }
    }
}

/// A cell (`$B$2`), a column (`B`) or a row (`2`): the last two are references only as the
/// halves of a range.
#[derive(Clone, Copy)]
struct Part {
    col: Option<Axis>,
    row: Option<Axis>,
}

impl Part {
    /// `None` when the word is no address on a sheet, such as a name or a decimal number.
    fn parse(word: &str) -> Option<Part> {
        let (col_abs, text) = match word.strip_prefix('$') {
            Some(t) => (true, t),
            None => (false, word),
        };
        let letters = text.bytes().take_while(u8::is_ascii_alphabetic).count();
        let (name, text) = text.split_at(letters);
        let (row_abs, digits) = match text.strip_prefix('$') {
            // `$$5` is no address.
            Some(_) if letters == 0 => return None,
            Some(t) => (true, t),
            None => (letters == 0 && col_abs, text),
        };
        if !digits.bytes().all(|b| b.is_ascii_digit()) || (row_abs && digits.is_empty()) {
            return None;
        }
        let col = match letters {
            0 => None,
            1..=3 => {
                let n = name.bytes().fold(0u32, |n, b| {
                    n * 26 + u32::from(b.to_ascii_uppercase() - b'A') + 1
                });
                Some(Axis {
                    at: (n - 1 <= MAX_COL).then_some(n - 1)?,
                    absolute: col_abs,
                })
            }
            _ => return None,
        };
        let row = if digits.is_empty() {
            None
        } else {
            let at = digits.parse::<u32>().ok()?.checked_sub(1)?;
            Some(Axis {
                at: (at <= MAX_ROW).then_some(at)?,
                absolute: row_abs,
            })
        };
        (col.is_some() || row.is_some()).then_some(Part { col, row })
    }

    fn is_cell(&self) -> bool {
        self.col.is_some() && self.row.is_some()
    }

    fn same_kind(&self, other: &Part) -> bool {
        self.col.is_some() == other.col.is_some() && self.row.is_some() == other.row.is_some()
    }

    /// The moved address, `None` when it leaves the sheet.
    fn moved(&self, by: Offset) -> Option<String> {
        let mut out = String::new();
        if let Some(col) = self.col {
            let col = col.moved(by.cols, MAX_COL)?;
            out.push_str(col.sign());
            out.push_str(&col_letters(col.at));
        }
        if let Some(row) = self.row {
            let row = row.moved(by.rows, MAX_ROW)?;
            out.push_str(row.sign());
            out.push_str(&(row.at + 1).to_string());
        }
        Some(out)
    }
}
