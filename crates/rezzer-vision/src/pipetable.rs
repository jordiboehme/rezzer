// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Markdown pipe tables in a model's text answer. pagevision's text parse keeps a pipe
//! table as the text of a paragraph, and its drawing parse keeps it in a picture's
//! description. This finds the tables in that text, so a reading of any target (a scanned
//! page, a picture, a table) gives real tables, and a table reading can be compared cell by
//! cell.
//!
//! A table is a header row, a delimiter row with the same number of cells (each `---`, with
//! an optional `:` at either end) and the body rows after it, up to an empty line or a line
//! without `|`. Every row must have the cells of the delimiter row: a row with more or fewer
//! is not padded or cut, the answer then has no valid table.

use pagevision::{Cell, Content, Table};

/// The answer `text` split into paragraphs and tables, in order. None when it holds no table,
/// or a table with a row of a different cell count.
pub(crate) fn split(text: &str) -> Option<Vec<Content>> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    let mut prose: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let head = row(lines[i]);
        let delimiter = lines.get(i + 1).and_then(|l| delimiter(l));
        let (Some(head), Some(columns)) = (head, delimiter) else {
            prose.push(lines[i]);
            i += 1;
            continue;
        };
        if head.len() != columns {
            return None;
        }
        let mut rows = vec![head];
        i += 2;
        while let Some(r) = lines.get(i).and_then(|l| row(l)) {
            if r.len() != columns {
                return None;
            }
            rows.push(r);
            i += 1;
        }
        flush(&mut prose, &mut out);
        out.push(Content::Table(Table {
            rows: rows
                .into_iter()
                .map(|r| {
                    r.into_iter()
                        .map(|text| Cell {
                            text,
                            row_span: 1,
                            col_span: 1,
                        })
                        .collect()
                })
                .collect(),
            header_rows: 1,
        }));
    }
    if !out.iter().any(|c| matches!(c, Content::Table(_))) {
        return None;
    }
    flush(&mut prose, &mut out);
    Some(out)
}

/// The text lines gathered so far as paragraphs, one per run of non-empty lines.
fn flush(prose: &mut Vec<&str>, out: &mut Vec<Content>) {
    for part in prose.join("\n").split("\n\n") {
        let t = part.trim();
        if !t.is_empty() {
            out.push(Content::Paragraph {
                text: t.to_string(),
            });
        }
    }
    prose.clear();
}

/// The cells of a table row: a line with a `|`, split at each `|` that is not escaped, with
/// one leading and one trailing `|` dropped and `\|` as a `|` in the cell text.
fn row(line: &str) -> Option<Vec<String>> {
    let t = line.trim();
    if t.is_empty() || !t.contains('|') {
        return None;
    }
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut chars = t.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                cell.push('|');
                chars.next();
            }
            '|' => cells.push(std::mem::take(&mut cell)),
            _ => cell.push(c),
        }
    }
    cells.push(cell);
    if t.starts_with('|') {
        cells.remove(0);
    }
    if t.ends_with('|') && !t.ends_with("\\|") {
        cells.pop();
    }
    Some(cells.into_iter().map(|c| c.trim().to_string()).collect())
}

/// The number of cells of a delimiter row (`| --- | :-: |`), or None when `line` is not one.
fn delimiter(line: &str) -> Option<usize> {
    let cells = row(line)?;
    let ok = !cells.is_empty()
        && cells.iter().all(|c| {
            let d = c.strip_prefix(':').unwrap_or(c);
            let d = d.strip_suffix(':').unwrap_or(d);
            !d.is_empty() && d.chars().all(|ch| ch == '-')
        });
    ok.then_some(cells.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(c: &[Content]) -> Vec<String> {
        c.iter()
            .map(|c| match c {
                Content::Paragraph { text } => format!("p:{text}"),
                Content::Table(t) => format!(
                    "t:{}",
                    t.rows
                        .iter()
                        .map(|r| r
                            .iter()
                            .map(|c| c.text.as_str())
                            .collect::<Vec<_>>()
                            .join(","))
                        .collect::<Vec<_>>()
                        .join(";")
                ),
                other => format!("{other:?}"),
            })
            .collect()
    }

    #[test]
    fn rows_without_outer_pipes_count() {
        let c = split("a | 1\n--|--\nb | 2").unwrap();
        assert_eq!(texts(&c), ["t:a,1;b,2"]);
    }

    #[test]
    fn a_table_ends_at_an_empty_line() {
        let c = split("| a |\n|---|\n| b |\n\n| not a row |").unwrap();
        assert_eq!(texts(&c), ["t:a;b", "p:| not a row |"]);
    }

    #[test]
    fn two_tables_with_text_between() {
        let c = split("| a |\n|---|\n| b |\nnote\n| c |\n|:-:|\n| d |").unwrap();
        assert_eq!(texts(&c), ["t:a;b", "p:note", "t:c;d"]);
    }

    #[test]
    fn a_header_that_does_not_fit_its_delimiter_is_no_table() {
        assert!(split("| a | b |\n|---|\n| c |").is_none());
    }

    #[test]
    fn a_delimiter_needs_dashes() {
        assert!(split("| a |\n| :: |\n| b |").is_none());
        assert!(split("| a |\n| x |\n| b |").is_none());
    }

    #[test]
    fn empty_cells_are_kept() {
        let c = split("| a | |\n|---|---|\n| | 2 |").unwrap();
        assert_eq!(texts(&c), ["t:a,;,2"]);
    }
}
