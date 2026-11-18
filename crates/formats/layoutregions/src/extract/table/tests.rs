// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use std::collections::HashMap;

use super::grid::{Piece, Shape, VALUE_EDGE, grid_cells, pieces_of, title_cut, value_cut};
use super::ruled::{
    GridPart, PROVING_BANDS, PROVING_TITLES, RuledIn, column_cuts, ruled_cells,
    titles_prove_records,
};
use super::*;
use crate::input::{FontKind, GapIn, Shift, TextRun};
use crate::segment::drawn::Line;

fn seg(at: f32, from: f32, to: f32) -> Line {
    Line { at, from, to }
}

/// A run of `text` at `x` on the baseline `y` in the size 10, 6 points a character, on line
/// `line`, with a gap at each stretch of spaces.
fn run_at(text: &str, x: f32, y: f32, line: u32) -> TextRun {
    let mut gaps = Vec::new();
    let mut words = 0u32;
    let mut prev = ' ';
    for (k, c) in text.char_indices() {
        if c != ' ' && prev == ' ' && k > 0 {
            gaps.push(GapIn {
                words,
                from: x + 6.0 * (text[..k].trim_end().chars().count()) as f32,
                to: x + 6.0 * k as f32,
            });
        }
        if c != ' ' && prev == ' ' {
            words += 1;
        }
        prev = c;
    }
    TextRun {
        text: text.into(),
        x,
        y,
        w: 6.0 * text.chars().count() as f32,
        h: 10.0,
        size: 10.0,
        font: 0,
        font_kind: FontKind::Unknown,
        bold: false,
        italic: false,
        color: None,
        shift: Shift::Base,
        line,
        off_axis: false,
        gaps,
    }
}

/// A run of `text` on the baseline 100 at `x`, on line 0.
fn spaced(text: &str, x: f32) -> TextRun {
    run_at(text, x, 100.0, 0)
}

/// A grid of one row from 90 to 120 over the column edges `xs`, its rules drawn the full
/// height.
fn one_row(xs: &[f32]) -> (Vec<Line>, Vec<Line>) {
    let (left, right) = (xs[0], xs[xs.len() - 1]);
    (
        vec![seg(90.0, left, right), seg(120.0, left, right)],
        xs.iter().map(|&x| seg(x, 90.0, 120.0)).collect(),
    )
}

/// The cuts [`column_cuts`] finds in `runs` for the grid of one row over `xs`, within
/// `budget` steps.
fn cuts_of(runs: &[TextRun], xs: &[f32], budget: usize) -> (Vec<(usize, Vec<usize>)>, bool) {
    let (h, v) = one_row(xs);
    let parts = [GridPart {
        h: &h,
        v: &v,
        cut: false,
    }];
    column_cuts(runs, &parts, &[], budget)
}

#[test]
fn a_run_is_alone_on_its_line_wherever_the_others_stand() {
    // The runs of line 0 stand apart in the list, with a run of line 1 between them.
    let mut runs = vec![spaced("AA", 0.0), spaced("BB", 50.0), spaced("CC", 100.0)];
    runs[1].line = 1;
    let per_line = texted_per_line(&runs);
    assert!(!alone_on_line(&per_line, &runs[0]));
    assert!(alone_on_line(&per_line, &runs[1]));
    assert!(!alone_on_line(&per_line, &runs[2]));
}

#[test]
fn a_column_rule_cuts_a_run_between_two_words() {
    // "AA  BB CC" from 0: AA ends at 12, BB starts at 24; the rule at 20 lies in the gap,
    // the first gap of the run.
    let (cuts, done) = cuts_of(&[spaced("AA  BB CC", 0.0)], &[-10.0, 20.0, 100.0], 100);
    assert!(done);
    assert_eq!(cuts, [(0, vec![0])]);
}

#[test]
fn a_column_rule_inside_a_word_cuts_nothing() {
    let (cuts, done) = cuts_of(&[spaced("AAAA BB", 0.0)], &[-10.0, 9.0, 100.0], 100);
    assert!(done);
    assert!(cuts.is_empty());
}

#[test]
fn a_column_rule_cuts_only_at_its_heights() {
    let mut run = spaced("AA  BB", 0.0);
    run.y = 200.0;
    let (cuts, done) = cuts_of(&[run], &[-10.0, 20.0, 100.0], 100);
    assert!(done);
    assert!(cuts.is_empty());
}

/// A row of three drawn cells cuts the lines under it at its inner edges, as far as its
/// body reaches: a line more than [`BODY_GAP`] line heights under the one over it is not
/// its body.
#[test]
fn a_band_cuts_only_the_lines_of_its_body() {
    for (y, cut) in [(80.0, true), (20.0, false)] {
        let mut run = spaced("AA  BB", 0.0);
        run.y = y;
        let (cuts, done) = cuts_of(&[run], &[-10.0, 20.0, 60.0, 100.0], 100);
        assert!(done);
        assert_eq!(!cuts.is_empty(), cut, "{y}");
    }
}

#[test]
fn cuts_past_the_budget_are_left_out() {
    let runs: Vec<TextRun> = (0..3).map(|_| spaced("AA  BB", 0.0)).collect();
    let (cuts, done) = cuts_of(&runs, &[-10.0, 20.0, 100.0], 2);
    assert!(!done);
    // The first two runs are cut, the third stays whole.
    assert_eq!(cuts, [(0, vec![0]), (1, vec![0])]);
}

#[test]
fn column_rules_across_a_title_are_looked_for_within_a_budget() {
    let vs = [seg(100.0, 0.0, 50.0), seg(200.0, 60.0, 90.0)];
    let mut work = 0;
    assert!(column_across(&vs, (50.0, 300.0), (10.0, 20.0), &mut work));
    assert!(!column_across(&vs, (50.0, 300.0), (52.0, 58.0), &mut work));
    assert!(!column_across(&vs, (150.0, 300.0), (10.0, 20.0), &mut work));
    // Out of steps: the answer is yes, so no line is taken as a title.
    let mut work = TITLE_WORK;
    assert!(column_across(&vs, (50.0, 300.0), (52.0, 58.0), &mut work));
    assert!(work > TITLE_WORK);
}

/// A drawn grid of three rows and four columns: column edges 0, 100, 200, 300, 400, row edges
/// 300, 280, 260, 240 from the top. The header row draws no rule at 200, so its second cell
/// spans two columns. The rules come with the grid's runs: a header, two rows of items and
/// an empty last cell in the first row of items.
struct Grid {
    h: Vec<Line>,
    v: Vec<Line>,
    xs: Vec<f32>,
    ys: Vec<f32>,
    runs: Vec<TextRun>,
}

fn grid(rows: Vec<Vec<(&str, f32)>>) -> Grid {
    let xs = vec![0.0, 100.0, 200.0, 300.0, 400.0];
    let ys = vec![300.0, 280.0, 260.0, 240.0];
    let h = ys.iter().map(|&y| seg(y, 0.0, 400.0)).collect();
    let mut v: Vec<Line> = xs
        .iter()
        .filter(|&&x| x != 200.0)
        .map(|&x| seg(x, 240.0, 300.0))
        .collect();
    v.push(seg(200.0, 240.0, 280.0));
    let mut runs = Vec::new();
    for (r, row) in rows.into_iter().enumerate() {
        let y = ys[r] - 14.0;
        for (text, x) in row {
            runs.push(run_at(text, x, y, r as u32));
        }
    }
    Grid { h, v, xs, ys, runs }
}

/// The header and the two rows of items of the grid, the second item's name at `name_x`
/// with the text `name`.
fn items(name: &'static str) -> Grid {
    grid(vec![
        vec![("Name", 5.0), ("Amounts", 105.0), ("Note", 305.0)],
        vec![("Muster GmbH", 5.0), ("1.234,56", 105.0), ("12,50", 205.0)],
        vec![
            (name, 5.0),
            ("2.000,00", 140.0),
            ("3,00", 205.0),
            ("ok", 305.0),
        ],
    ])
}

/// The cells of the grid `g`, every run of it in the section.
fn read(g: &Grid) -> Cells {
    let all: Vec<usize> = (0..g.runs.len()).collect();
    let per_line = texted_per_line(&g.runs);
    ruled_cells(
        &g.runs,
        &RuledIn {
            h: &g.h,
            v: &g.v,
            xs: &g.xs,
            ys: &g.ys,
            open: &[],
            mine: &all,
            within: &all,
            per_line: &per_line,
        },
        &|| false,
        &|| None,
        &mut |_| false,
    )
}

/// Each run of `table` by the cell it is in: (row, cell).
fn placed(table: &TableOut) -> HashMap<usize, (usize, usize)> {
    let mut out = HashMap::new();
    for (r, row) in table.rows.iter().enumerate() {
        for (c, cell) in row.iter().enumerate() {
            for &i in &cell.runs {
                assert!(out.insert(i, (r, c)).is_none(), "run {i} twice");
            }
        }
    }
    out
}

#[test]
fn every_prim_of_a_table_once() {
    let g = items("Erika Mustermann");
    let Cells::Table(table) = read(&g) else {
        panic!("a table");
    };
    let at = placed(&table);
    // Every run once, in the cell it stands in, none left out.
    assert!(table.unplaced.is_empty());
    assert_eq!(at.len(), g.runs.len());
    let spans: Vec<Vec<(u32, u32)>> = table
        .rows
        .iter()
        .map(|r| r.iter().map(|c| (c.row_span, c.col_span)).collect())
        .collect();
    assert_eq!(
        spans,
        [
            vec![(1, 1), (1, 2), (1, 1)],
            vec![(1, 1), (1, 1), (1, 1), (1, 1)],
            vec![(1, 1), (1, 1), (1, 1), (1, 1)],
        ]
    );
    let texts: Vec<Vec<String>> = table
        .rows
        .iter()
        .map(|r| {
            r.iter()
                .map(|c| c.runs.iter().map(|&i| g.runs[i].text.as_str()).collect())
                .collect()
        })
        .collect();
    assert_eq!(
        texts,
        [
            vec!["Name", "Amounts", "Note"],
            vec!["Muster GmbH", "1.234,56", "12,50", ""],
            vec!["Erika Mustermann", "2.000,00", "3,00", "ok"],
        ]
    );
    // The header row is judged by its text once the cells are filled: no rule makes it one.
    assert_eq!(table.header_rows, 0);
    assert!(table.icons.is_empty());
}

#[test]
fn a_run_over_its_cell_side_into_white_space_goes_by_its_middle() {
    // The name runs from 5 to 119, over the rule at 100 inside a word (no cut there), into
    // white space: the amount of its row starts at 140.
    let g = items("Erika Mustermannsta");
    let Cells::Table(table) = read(&g) else {
        panic!("a table");
    };
    assert!(table.unplaced.is_empty());
    assert_eq!(placed(&table)[&6], (2, 0));
}

#[test]
fn unplaced_run_is_reported() {
    // Ruled: the name runs from 5 to 155, over the rule at 100 inside a word (where no rule
    // cuts it) and onto the amount at 140 on its line. It is in no cell, and the amount keeps
    // its own.
    let g = items("Erika Mustermannstadtteil");
    let part = GridPart {
        h: &g.h,
        v: &g.v,
        cut: false,
    };
    let (cuts, _) = column_cuts(&g.runs, &[part], &[], 1000);
    assert!(
        cuts.iter().all(|c| c.0 != 6),
        "no rule cuts the name: {cuts:?}"
    );
    let Cells::Table(table) = read(&g) else {
        panic!("a table");
    };
    assert_eq!(table.unplaced, [(6, RUNS_INTO_CELL)]);
    let at = placed(&table);
    assert!(!at.contains_key(&6));
    assert_eq!(at[&7], (2, 1));
    assert_eq!(at.len() + 1, g.runs.len());

    // Without rules: a line between two rows that runs over the gutter between two columns
    // is in no cell.
    let mut runs = Vec::new();
    let rows = [
        ["Name", "Qty", "Amount"],
        ["Muster GmbH", "2", "1.234,56"],
        ["Erika Mustermann", "1", "12,50"],
        ["Musterstadt", "3", "3,00"],
        ["Muster AG", "4", "2.000,00"],
    ];
    let mut line = 0u32;
    for (k, row) in rows.iter().enumerate() {
        let y = 700.0 - 20.0 * k as f32;
        for (text, x) in row.iter().zip([40.0, 200.0, 300.0]) {
            runs.push(run_at(text, x, y, line));
        }
        line += 1;
        if k == 2 {
            // A note under the second item, from the first column into the second.
            runs.push(run_at(
                "see the note below for the terms",
                40.0,
                y - 10.0,
                line,
            ));
            line += 1;
        }
    }
    let note = runs.iter().position(|r| r.text.starts_with("see")).unwrap();
    let mut pieces: Vec<Vec<Piece>> = Vec::new();
    let mut start = 0;
    while start < runs.len() {
        let end = start
            + runs[start..]
                .iter()
                .take_while(|r| r.line == runs[start].line)
                .count();
        pieces.push(pieces_of(&runs, start, end));
        start = end;
    }
    let table = grid_cells(&runs, &pieces, 3, false).expect("a table");
    assert_eq!(table.unplaced, [(note, RUNS_OVER_COLUMNS)]);
    let at = placed(&table);
    assert_eq!(at.len() + 1, runs.len());
    assert!(!at.contains_key(&note));
}

/// A sentence printed over a ruled row, in runs parted where its word gap falls on
/// a column rule (the rule at 100 between "wird" and "nach"), reads as a sentence across the
/// columns (`sentence_across`): its runs are in no cell, so the reader keeps the line as a
/// paragraph next to the table. The values of the rows above keep their cells.
#[test]
fn a_sentence_over_a_ruled_row_is_in_no_cell() {
    let g = grid(vec![
        vec![("Name", 5.0), ("Amounts", 105.0), ("Note", 305.0)],
        vec![("Muster GmbH", 5.0), ("1.234,56", 105.0), ("12,50", 205.0)],
        vec![
            ("die Ware wird", 22.0),
            ("nach dem Erhalt geliefert", 103.0),
        ],
    ]);
    let Cells::Table(table) = read(&g) else {
        panic!("a table");
    };
    assert_eq!(
        table.unplaced,
        [(6, SENTENCE_ACROSS), (7, SENTENCE_ACROSS)],
        "{table:#?}"
    );
    let at = placed(&table);
    assert_eq!(at.len() + 2, g.runs.len());
    assert_eq!(at[&3], (1, 0));
    assert_eq!(at[&4], (1, 1));
    // Its row held nothing else: it is no row of the table.
    assert_eq!(table.rows.len(), 2, "{table:#?}");
    // Two short titles in two cells of a row of more text, close enough to read as one piece:
    // the cells' own text, not a sentence printed over the row.
    let mut g = grid(vec![
        vec![("Name", 5.0), ("Amounts", 105.0), ("Note", 305.0)],
        vec![("Gezahlte Beträge", 4.0), ("Muster", 103.0)],
        vec![("Muster AG", 5.0), ("2.000,00", 105.0), ("3,00", 205.0)],
    ]);
    g.runs.push(run_at("im Jahr", 5.0, 256.0 + 14.0, 9));
    let Cells::Table(table) = read(&g) else {
        panic!("a table");
    };
    assert!(table.unplaced.is_empty(), "{table:#?}");
    // Values in the cells of a row are no sentence, wherever a run stands.
    let g = grid(vec![
        vec![("Name", 5.0), ("Amounts", 105.0), ("Note", 305.0)],
        vec![("Muster GmbH", 5.0), ("1.234,56", 105.0), ("12,50", 205.0)],
        vec![("Muster AG", 5.0), ("2.000,00", 105.0), ("3,00", 205.0)],
    ]);
    let Cells::Table(table) = read(&g) else {
        panic!("a table");
    };
    assert!(table.unplaced.is_empty(), "{table:#?}");
}

/// A figure's name and number alone in a cell beside other cells names a figure, it
/// captions none; a caption alone on its line, or with caption words in the runs that go on
/// from it, is one.
#[test]
fn a_figure_reference_in_a_cell_is_no_caption_inside() {
    use super::caption::caption_inside;
    let reference = [
        run_at("Abb. 3", 5.0, 100.0, 0),
        run_at("Muster", 105.0, 100.0, 0),
    ];
    assert!(!caption_inside(&reference));
    let alone = [
        run_at("Abb. 3", 5.0, 100.0, 0),
        run_at("Muster", 105.0, 80.0, 1),
    ];
    assert!(caption_inside(&alone));
    // "Abb. 3:" then its words in a run of their own, a word gap after it, then a cell.
    let split = [
        run_at("Abb. 3:", 5.0, 100.0, 0),
        run_at("Muster Teile", 50.0, 100.0, 0),
        run_at("4", 205.0, 100.0, 0),
    ];
    assert!(caption_inside(&split));
}

#[test]
fn a_header_row_is_judged_by_its_text() {
    let cell = |text: &str, bold: bool| {
        let mut r = spaced(text, 0.0);
        r.bold = bold;
        vec![r]
    };
    // A word over numbers.
    let rows = [
        vec![cell("Qty", false), cell("Name", false)],
        vec![cell("12", false), cell("Muster GmbH", false)],
    ];
    let view: Vec<Vec<&[TextRun]>> = rows
        .iter()
        .map(|r| r.iter().map(Vec::as_slice).collect())
        .collect();
    assert_eq!(header_of(&view), 1);
    // Words over words, the first row bold and the rest not.
    let rows = [
        vec![cell("Name", true), cell("Town", true)],
        vec![cell("Muster GmbH", false), cell("Musterstadt", false)],
    ];
    let view: Vec<Vec<&[TextRun]>> = rows
        .iter()
        .map(|r| r.iter().map(Vec::as_slice).collect())
        .collect();
    assert_eq!(header_of(&view), 1);
    // Words over words in one weight: no header.
    let rows = [
        vec![cell("Name", false), cell("Town", false)],
        vec![cell("Muster GmbH", false), cell("Musterstadt", false)],
    ];
    let view: Vec<Vec<&[TextRun]>> = rows
        .iter()
        .map(|r| r.iter().map(Vec::as_slice).collect())
        .collect();
    assert_eq!(header_of(&view), 0);
}

#[test]
fn close_titles_are_cut_between_runs_and_by_characters() {
    // Runs of size 8, 5 points a character, without glyph gaps.
    let run = |text: &str, x: f32| {
        let mut r = run_at(text, x, 600.0, 0);
        r.w = 5.0 * text.chars().count() as f32;
        (r.h, r.size, r.gaps) = (8.0, 8.0, Vec::new());
        r
    };
    let (left, right) = ((300.0, 305.0), (330.0, 345.0));
    let piece = |runs: &[TextRun]| Piece {
        x0: runs[0].x,
        x1: runs.iter().map(|r| r.x + r.w).fold(f32::MIN, f32::max),
        start: 0,
        end: runs.len(),
    };
    // Two runs: between them, from the end of the first to the start of the second.
    let two = [run("Menge", 300.0), run("Einheit", 328.0)];
    assert_eq!(
        title_cut(&two, &piece(&two), (left, right), true),
        Some((1, 0))
    );
    // One run without glyph gaps: its 13 characters share its width of 65, so the space
    // lies from 325 to 330, over the gutter.
    let one = [run("Menge Einheit", 300.0)];
    assert_eq!(
        title_cut(&one, &piece(&one), (left, right), true),
        Some((0, 6))
    );
    // A space that lies over the left column (the words after it start in it) is none.
    assert_eq!(
        title_cut(&one, &piece(&one), ((300.0, 331.0), (335.0, 345.0)), true),
        None
    );
    // Columns of one shape allow no cut.
    assert_eq!(title_cut(&one, &piece(&one), (left, right), false), None);
}

#[test]
fn values_have_shapes() {
    use Shape::{Date, Number, Percent, Text};
    for (text, shape) in [
        // Numbers: whole, decimal, amounts, thousands marks, signs and currencies.
        ("2", Some(Number)),
        ("-12", Some(Number)),
        ("+5", Some(Number)),
        ("-6,98", Some(Number)),
        ("3.50", Some(Number)),
        ("1.234,56", Some(Number)),
        ("1,234.56", Some(Number)),
        ("1.200", Some(Number)),
        ("1,200", Some(Number)),
        ("1 200", Some(Number)),
        ("1.234.567", Some(Number)),
        ("12,50 EUR", Some(Number)),
        ("12,50 \u{20ac}", Some(Number)),
        ("\u{20ac} 12,50", Some(Number)),
        ("EUR 12,50", Some(Number)),
        ("$3.50", Some(Number)),
        // Percentages.
        ("19%", Some(Percent)),
        ("19 %", Some(Percent)),
        // Dates: a year of four digits, or of two after a day and a month of two.
        ("01.01.2026", Some(Date)),
        ("31.01.26", Some(Date)),
        ("2026-01-01", Some(Date)),
        ("1/31/2026", Some(Date)),
        ("31/12/2026", Some(Date)),
        // Text: letters and no digits.
        ("Stk", Some(Text)),
        ("Std", Some(Text)),
        // No shape: digits in a form no shape knows, or neither digits nor letters.
        ("12,-", None),
        ("6,98-", None),
        ("(6,98)", None),
        ("8:00", None),
        ("50 ct", None),
        ("1.2.24", None),
        ("32.01.2026", None),
        ("01.13.2026", None),
        ("1..2", None),
        ("12.34.56", None),
        ("Jan 26", None),
        ("-", None),
        ("", None),
        // Currencies are stripped once each, in the order of `file::CURRENCIES` (codes before
        // signs): a sign before a code at the end is stripped, a sign before a code at the
        // start is not.
        ("12 \u{20ac} EUR", Some(Number)),
        ("\u{20ac} EUR 12", None),
    ] {
        assert_eq!(Shape::of(text), shape, "{text:?}");
    }
    let (n, t) = (Some(Number), Some(Text));
    assert_eq!(Shape::most(&[n, t, n]), Some(Number));
    assert_eq!(Shape::most(&[n, t, n, t]), None, "a tie");
    assert_eq!(Shape::most(&[n, t, Some(Percent)]), None, "no majority");
    assert_eq!(Shape::most(&[None, None, n]), None, "most have no shape");
    assert_eq!(Shape::most(&[]), None);
}

/// The pieces and lines of `runs` (one line each by line number, in order).
fn lined(runs: &[TextRun]) -> (Vec<RunRange>, Vec<Vec<Piece>>) {
    let lines = run_ranges(runs);
    let pieces = lines
        .iter()
        .map(|l| pieces_of(runs, l.start, l.end))
        .collect();
    (lines, pieces)
}

#[test]
fn captions_name_tables_and_figures() {
    use super::caption::caption;
    assert_eq!(caption("Table 3: Muster"), Some(true));
    assert_eq!(caption("Figure 2 Muster"), Some(false));
    assert_eq!(caption("Fig. A. Muster"), Some(false));
    assert_eq!(caption("Abb. 3: Muster"), Some(false));
    assert_eq!(caption("Abbildung 2 Muster"), Some(false));
    assert_eq!(caption("Abbildungen der Muster GmbH"), None);
    assert_eq!(caption("Abb Muster"), None);
    assert_eq!(caption("Tables of Muster"), None);
    assert_eq!(caption("Muster"), None);
}

#[test]
fn titles_over_values_need_titles_over_a_row_with_a_digit() {
    use super::grid::titles_over_values;
    let runs = vec![
        run_at("Pos", 100.0, 200.0, 0),
        run_at("Datum", 200.0, 200.0, 0),
        run_at("Betrag", 320.0, 200.0, 0),
        run_at("1", 100.0, 186.0, 1),
        run_at("15.01.2026", 200.0, 186.0, 1),
        run_at("9,99", 320.0, 186.0, 1),
    ];
    let (lines, pieces) = lined(&runs);
    assert!(titles_over_values(&runs, &lines, &pieces));
    // Words over words are no titles over values.
    let words = vec![
        run_at("Pos", 100.0, 200.0, 0),
        run_at("Datum", 200.0, 200.0, 0),
        run_at("Betrag", 320.0, 200.0, 0),
        run_at("Eins", 100.0, 186.0, 1),
        run_at("Zwei", 200.0, 186.0, 1),
        run_at("Drei", 320.0, 186.0, 1),
    ];
    let (lines, pieces) = lined(&words);
    assert!(!titles_over_values(&words, &lines, &pieces));
}

#[test]
fn a_line_set_full_in_pieces_is_prose() {
    use super::grid::set_full;
    // Three lines of four words set to one measure from 100 to 400: even gaps on each line,
    // wider on the first, words in small letters.
    let line = |words: &[&str], y: f32, line: u32| -> Vec<TextRun> {
        let width: f32 = words.iter().map(|w| 6.0 * w.chars().count() as f32).sum();
        let gap = (300.0 - width) / (words.len() - 1) as f32;
        let mut x = 100.0;
        words
            .iter()
            .map(|w| {
                let r = run_at(w, x, y, line);
                x += r.w + gap;
                r
            })
            .collect()
    };
    let mut runs = line(&["die", "Ware", "geht", "an"], 200.0, 0);
    runs.extend(line(&["den", "Kunden", "noch", "heute"], 186.0, 1));
    runs.extend(line(&["und", "wird", "dort", "bezahlt"], 172.0, 2));
    let (lines, pieces) = lined(&runs);
    assert!(set_full(&runs, &pieces, &lines));
    // Rows of a table: no line ends where the others do.
    let table = vec![
        run_at("Muster", 100.0, 200.0, 0),
        run_at("2", 200.0, 200.0, 0),
        run_at("12,50", 300.0, 200.0, 0),
        run_at("Beispiel", 100.0, 186.0, 1),
        run_at("10", 200.0, 186.0, 1),
        run_at("3,00", 306.0, 186.0, 1),
    ];
    let (lines, pieces) = lined(&table);
    assert!(!set_full(&table, &pieces, &lines));
}

/// Two runs of one line with a gap of 20 points (two sizes) between them: `first` ends at its
/// last character, `second` starts after the gap.
fn two_runs(first: &str, second: &str) -> Vec<TextRun> {
    let a = run_at(first, 0.0, 100.0, 1);
    let x = 6.0 * first.chars().count() as f32 + 20.0;
    vec![a, run_at(second, x, 100.0, 1)]
}

#[test]
fn a_wide_gap_after_a_full_stop_in_a_justified_line_parts_no_pieces() {
    // Word gaps of 12 points: the line is stretched, the 20 after the full stop goes with them.
    let runs = two_runs(
        "vitae,  felis.  Curabitur  dictum  mauris.",
        "Nam  arcu  libero,",
    );
    assert_eq!(pieces_of(&runs, 0, runs.len()).len(), 1);
    assert_eq!(grid::piece_count(&runs, 0, runs.len()), 1);
}

#[test]
fn a_wide_gap_stays_a_cell_gap_without_wide_word_gaps_or_a_sentence_end() {
    // Word gaps of 6 points: 20 is over twice them, two cells.
    let runs = two_runs("vitae, felis. Curabitur dictum mauris.", "Nam arcu libero,");
    assert_eq!(pieces_of(&runs, 0, runs.len()).len(), 2);
    // A number before the full stop is no sentence end ("Sa 1." of a calendar).
    let runs = two_runs("Sa  1.  So  2.  Mo  3.", "Di  4.  Mi  5.");
    assert_eq!(pieces_of(&runs, 0, runs.len()).len(), 2);
    // A small letter after the gap starts no sentence.
    let runs = two_runs(
        "vitae,  felis.  Curabitur  dictum  mauris.",
        "nam  arcu  libero,",
    );
    assert_eq!(grid::piece_count(&runs, 0, runs.len()), 2);
    // Too few word gaps to judge the line by.
    let runs = two_runs("dictum  mauris.", "Nam  arcu");
    assert_eq!(pieces_of(&runs, 0, runs.len()).len(), 2);
}

/// The runs of `lines` (each its runs: text, x, baseline, bold) and the pieces of each line.
fn grid_input(lines: &[&[(&str, f32, f32, bool)]]) -> (Vec<TextRun>, Vec<Vec<Piece>>) {
    let mut runs = Vec::new();
    for (k, line) in lines.iter().enumerate() {
        for &(t, x, y, bold) in line.iter() {
            let mut r = run_at(t, x, y, k as u32);
            r.bold = bold;
            runs.push(r);
        }
    }
    let mut pieces: Vec<Vec<Piece>> = Vec::new();
    let mut start = 0;
    while start < runs.len() {
        let end = start
            + runs[start..]
                .iter()
                .take_while(|r| r.line == runs[start].line)
                .count();
        pieces.push(pieces_of(&runs, start, end));
        start = end;
    }
    (runs, pieces)
}

/// The rows of `lines` (each its runs: text, x, baseline, bold) read as a grid without rules:
/// each row's cells as text, and how many of its lines stay lines of the row above them
/// without clear evidence.
fn grid_table(lines: &[&[(&str, f32, f32, bool)]]) -> (Vec<Vec<String>>, usize) {
    let (runs, pieces) = grid_input(lines);
    let table = grid_cells(&runs, &pieces, 2, false).expect("a table");
    let rows = table
        .rows
        .iter()
        .map(|r| {
            r.iter()
                .map(|c| {
                    let mut ids = c.runs.clone();
                    ids.sort_unstable();
                    ids.iter()
                        .map(|&i| runs[i].text.trim().to_string())
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .collect()
        })
        .collect();
    (rows, table.unsure_lines)
}

/// The rows of [`grid_table`].
fn grid_rows(lines: &[&[(&str, f32, f32, bool)]]) -> Vec<Vec<String>> {
    grid_table(lines).0
}

/// The columns of the sparse tables of amounts below: a name and four amounts.
const SPARSE_XS: [f32; 5] = [40.0, 200.0, 280.0, 360.0, 440.0];

/// A line of a sparse table at the baseline `y`: its name at `x` and its amounts in their
/// columns.
fn sparse_line<'a>(
    name: &'a str,
    x: f32,
    y: f32,
    amounts: [&'a str; 4],
) -> Vec<(&'a str, f32, f32, bool)> {
    let mut line = Vec::new();
    if !name.is_empty() {
        line.push((name, x, y, false));
    }
    for (k, a) in amounts.iter().enumerate() {
        if !a.is_empty() {
            line.push((*a, SPARSE_XS[k + 1], y, false));
        }
    }
    line
}

/// A sparse table of amounts with rows 14 points apart: a line of titles, two full rows, a
/// thin line `step` under the second (its name at `x`, its amounts `thin`), and two more
/// full rows at the pitch under it. Gives its rows and the lines kept without clear
/// evidence.
fn sparse_table(name: &str, x: f32, step: f32, thin: [&str; 4]) -> (Vec<Vec<String>>, usize) {
    let y = 572.0 - step;
    let lines = [
        sparse_line("Type", 40.0, 600.0, ["Hours", "Rate", "Amount", "Year"]),
        sparse_line("Salary", 40.0, 586.0, ["", "", "3.000,00", "36.000,00"]),
        sparse_line("Overtime", 40.0, 572.0, ["10,00", "25,00", "250,00", ""]),
        sparse_line(name, x, y, thin),
        sparse_line("Tax", 40.0, y - 14.0, ["", "", "650,00", "7.800,00"]),
        sparse_line("Rent", 40.0, y - 28.0, ["", "", "400,00", "4.800,00"]),
    ];
    let lines: Vec<&[(&str, f32, f32, bool)]> = lines.iter().map(Vec::as_slice).collect();
    grid_table(&lines)
}

/// A thin line of a sparse table (fewer than half of its columns hold text) is never a row
/// of its own, also when it starts at the edge of the first column a row step under the
/// line above with an amount in the column of its kind: the page cannot tell such a row
/// from the second line of the record above. It stays a line of that row, and the table
/// counts it for its note.
#[test]
fn a_thin_line_in_the_first_column_at_the_row_pitch_stays_a_line_and_is_counted() {
    let (rows, unsure) = sparse_table("Bonus", 40.0, 14.0, ["", "", "", "1.000,00"]);
    assert_eq!(rows.len(), 5, "{rows:?}");
    assert_eq!(
        rows[2],
        ["Overtime Bonus", "10,00", "25,00", "250,00", "1.000,00"]
    );
    assert_eq!(unsure, 1);
    // The first line under the titles too: it joins the line over it and is counted.
    let lines = [
        sparse_line("Type", 40.0, 600.0, ["Hours", "Rate", "Amount", "Year"]),
        sparse_line("Bonus", 40.0, 580.0, ["", "", "", "1.000,00"]),
        sparse_line("Salary", 40.0, 566.0, ["", "", "3.000,00", "36.000,00"]),
        sparse_line("Overtime", 40.0, 552.0, ["10,00", "25,00", "250,00", ""]),
        sparse_line("Tax", 40.0, 538.0, ["", "", "650,00", "7.800,00"]),
    ];
    let lines: Vec<&[(&str, f32, f32, bool)]> = lines.iter().map(Vec::as_slice).collect();
    let (rows, unsure) = grid_table(&lines);
    assert_eq!(rows.len(), 4, "{rows:?}");
    assert_eq!(unsure, 1);
}

/// A record whose name and whose text both wrap, in a table set at the leading of its
/// text: the second line starts at the edge of the first column a row step under the
/// first and has text in another column. Whatever that text is (words, a second article
/// number under the article numbers, the end of a range under the dates, an amount under
/// the amounts), the line stays a line of the row above, and the table says so. (The
/// cells under the record open with a capital: words that go on in a small letter under
/// it would read as prose, and the lines would be no table at all, as before.)
#[test]
fn a_wrapped_name_and_text_at_the_row_pitch_stay_in_their_record() {
    let xs = [40.0f32, 140.0, 300.0, 360.0, 440.0];
    let table = |second: [&'static str; 5]| {
        let line = |y: f32, cells: [&'static str; 5]| -> Vec<(&'static str, f32, f32, bool)> {
            cells
                .iter()
                .enumerate()
                .filter(|(_, t)| !t.is_empty())
                .map(|(k, t)| (*t, xs[k], y, false))
                .collect()
        };
        let lines = [
            line(600.0, ["Item", "Text", "Qty", "Price", "Total"]),
            line(588.0, ["Paper", "White", "2", "3,00", "6,00"]),
            line(
                576.0,
                ["Folders for", "Sheets of plain", "4", "90,00", "360,00"],
            ),
            line(564.0, second),
            line(552.0, ["Ink", "Black", "1", "5,00", "5,00"]),
            line(540.0, ["Tape", "Clear", "9", "0,10", "0,90"]),
        ];
        let lines: Vec<&[(&str, f32, f32, bool)]> = lines.iter().map(Vec::as_slice).collect();
        grid_table(&lines)
    };
    let (rows, unsure) = table(["the desk", "white stock", "", "", ""]);
    assert_eq!(rows.len(), 5, "{rows:?}");
    assert_eq!(
        rows[2],
        [
            "Folders for the desk",
            "Sheets of plain white stock",
            "4",
            "90,00",
            "360,00"
        ]
    );
    assert_eq!(unsure, 1);
    // A value on the line changes nothing, in the column of its kind or out of it: a second
    // number under the whole numbers (two article numbers of one record), an amount under
    // the amounts, a number or a year under the words.
    for second in [
        ["the desk", "", "", "", "45,00"],
        ["the desk", "", "2", "", ""],
        ["the desk", "2", "", "", ""],
        ["the desk", "2024", "", "", ""],
        ["the desk", "45,00", "", "", ""],
        ["the desk", "", "45,00", "", ""],
    ] {
        let (rows, unsure) = table(second);
        assert_eq!(rows.len(), 5, "{second:?}: {rows:?}");
        assert!(rows[2][0].ends_with("the desk"), "{second:?}: {rows:?}");
        assert_eq!(unsure, 1, "{second:?}");
    }
    // The same with a column of dates and a column of rates: the end of a range under the
    // dates and a rate under the rates stay lines of the record above, as they do under
    // the words.
    let wide = [40.0f32, 140.0, 270.0, 360.0, 440.0];
    let dated = |second: [&'static str; 5]| {
        let line = |y: f32, cells: [&'static str; 5]| -> Vec<(&'static str, f32, f32, bool)> {
            cells
                .iter()
                .enumerate()
                .filter(|(_, t)| !t.is_empty())
                .map(|(k, t)| (*t, wide[k], y, false))
                .collect()
        };
        let lines = [
            line(600.0, ["Item", "Text", "Day", "Rate", "Total"]),
            line(588.0, ["Paper", "White", "05.01.2026", "19 %", "6,00"]),
            line(
                576.0,
                [
                    "Folders for",
                    "Sheets of plain",
                    "06.01.2026",
                    "7 %",
                    "360,00",
                ],
            ),
            line(564.0, second),
            line(552.0, ["Ink", "Black", "07.01.2026", "19 %", "5,00"]),
            line(540.0, ["Tape", "Clear", "08.01.2026", "7 %", "0,90"]),
        ];
        let lines: Vec<&[(&str, f32, f32, bool)]> = lines.iter().map(Vec::as_slice).collect();
        grid_table(&lines)
    };
    for second in [
        ["the desk", "", "09.01.2026", "", ""],
        ["the desk", "", "", "7 %", ""],
        ["the desk", "09.01.2026", "", "", ""],
        ["the desk", "7 %", "", "", ""],
        ["the desk", "", "7 %", "", ""],
    ] {
        let (rows, unsure) = dated(second);
        assert_eq!(rows.len(), 5, "{second:?}: {rows:?}");
        assert_eq!(unsure, 1, "{second:?}");
    }
}

/// Thin lines make no table: the rows that show a table fill its columns. Two full rows and
/// thin lines at the row pitch are fewer than the three rows a table without a caption
/// needs.
#[test]
fn thin_lines_do_not_count_as_the_rows_a_table_needs() {
    let lines = [
        sparse_line("Bonus", 40.0, 600.0, ["", "", "", "1.000,00"]),
        sparse_line("Meal", 40.0, 586.0, ["", "3,50", "", ""]),
        sparse_line(
            "Overtime",
            40.0,
            572.0,
            ["10,00", "25,00", "250,00", "900,00"],
        ),
        sparse_line("Shift", 40.0, 558.0, ["12,00", "20,00", "240,00", "800,00"]),
        sparse_line("Rent", 40.0, 544.0, ["", "", "", "4.800,00"]),
    ];
    let lines: Vec<&[(&str, f32, f32, bool)]> = lines.iter().map(Vec::as_slice).collect();
    let (runs, pieces) = grid_input(&lines);
    assert_eq!(
        grid_cells(&runs, &pieces, 3, false).err(),
        Some("too few rows")
    );
    let table = grid_cells(&runs, &pieces, 2, false).expect("a table");
    assert_eq!(table.rows.len(), 2);
    assert_eq!(table.unsure_lines, 2);
}

/// A thin line always stays a line of the row above it. The table counts it for its note
/// unless the page shows that it goes on that row: it stands closer than the rows do
/// (`CLOSER`), it is indented against the first column (`TITLE_ALIGN`), or it has no text in
/// the first column.
#[test]
fn a_thin_line_is_counted_unless_the_page_shows_that_it_goes_on() {
    let joined = ["Overtime Bonus", "10,00", "25,00", "250,00", "1.000,00"];
    let thin = ["", "", "", "1.000,00"];
    // The step of the line against the row pitch of 14 points: under 0.9 of it the line is
    // closer and is not counted.
    for (step, unsure) in [(12.5, 0), (12.7, 1), (13.2, 1), (13.4, 1), (14.0, 1)] {
        let (rows, n) = sparse_table("Bonus", 40.0, step, thin);
        assert_eq!(rows[2], joined, "a step of {step}: {rows:?}");
        assert_eq!((rows.len(), n), (5, unsure), "a step of {step}");
    }
    // Indented by more than a quarter of the size (2.5 points at size 10): not counted.
    for (x, unsure) in [(42.0, 1), (43.0, 0)] {
        let (rows, n) = sparse_table("Bonus", x, 14.0, thin);
        assert_eq!(rows[2], joined, "at {x}: {rows:?}");
        assert_eq!((rows.len(), n), (5, unsure), "at {x}");
    }
    // No text in the first column: a word under the row's values goes on, not counted.
    let (rows, n) = sparse_table("", 40.0, 14.0, ["", "net", "", ""]);
    assert_eq!(rows[2], ["Overtime", "10,00", "25,00 net", "250,00", ""]);
    assert_eq!((rows.len(), n), (5, 0));
}

/// A thin line that holds a name alone at the row pitch may be the second line of the name
/// above or a row without amounts: it stays a line of the row above, and the table says so.
/// So do thin lines with an amount in a table that shows no row pitch (no two full rows
/// follow each other).
#[test]
fn a_thin_line_without_clear_evidence_stays_a_line_of_the_row_above() {
    let (rows, n) = sparse_table("Bonus", 40.0, 14.0, ["", "", "", ""]);
    assert_eq!(rows[2], ["Overtime Bonus", "10,00", "25,00", "250,00", ""]);
    assert_eq!((rows.len(), n), (5, 1));
    let lines = [
        sparse_line("Type", 40.0, 600.0, ["Hours", "Rate", "Amount", "Year"]),
        sparse_line("Bonus", 40.0, 586.0, ["", "", "", "1.000,00"]),
        sparse_line("Overtime", 40.0, 572.0, ["10,00", "25,00", "250,00", ""]),
        sparse_line("Meal", 40.0, 558.0, ["", "3,50", "", ""]),
        sparse_line("Tax", 40.0, 544.0, ["", "", "650,00", "7.800,00"]),
    ];
    let lines: Vec<&[(&str, f32, f32, bool)]> = lines.iter().map(Vec::as_slice).collect();
    let (rows, n) = grid_table(&lines);
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert_eq!(n, 2);
}

/// A description whose values stand on its second line: its first line stands
/// over the row's anchor after a blank under the bold header, so it goes with the row under it;
/// the lines under the values stay with that row.
#[test]
fn a_line_over_a_rows_values_after_a_blank_goes_with_that_row() {
    let rows = grid_rows(&[
        &[
            ("Pos", 40.0, 600.0, true),
            ("Text", 70.0, 600.0, true),
            ("Betrag", 400.0, 600.0, true),
        ],
        &[("Wartung der Anlage", 70.0, 582.0, false)],
        &[
            ("1", 40.0, 570.0, false),
            ("im Haus", 70.0, 570.0, false),
            ("250,00", 400.0, 570.0, false),
        ],
        &[("mit Anfahrt", 70.0, 558.0, false)],
        &[
            ("2", 40.0, 540.0, false),
            ("Pumpe", 70.0, 540.0, false),
            ("120,00", 400.0, 540.0, false),
        ],
    ]);
    assert_eq!(
        rows[1],
        ["1", "Wartung der Anlage im Haus mit Anfahrt", "250,00"]
    );
    assert_eq!(rows[2], ["2", "Pumpe", "120,00"]);
}

/// Without a header row, bold item names over plain detail
/// lines keep their detail lines (the first row is no header: its values are plain); and a
/// detail line set apart under its own row, not in a column of the row under it, stays.
#[test]
fn detail_lines_stay_with_their_rows() {
    let rows = grid_rows(&[
        &[
            ("Becher", 40.0, 600.0, true),
            ("2", 300.0, 600.0, false),
            ("12,50", 400.0, 600.0, false),
        ],
        &[("Steingut", 40.0, 588.0, false)],
        &[
            ("Kanne", 40.0, 576.0, true),
            ("1", 300.0, 576.0, false),
            ("34,56", 400.0, 576.0, false),
        ],
        &[("Glas", 40.0, 564.0, false)],
        &[
            ("Korb", 40.0, 552.0, true),
            ("4", 300.0, 552.0, false),
            ("7,80", 400.0, 552.0, false),
        ],
    ]);
    assert_eq!(rows[0], ["Becher Steingut", "2", "12,50"]);
    assert_eq!(rows[1], ["Kanne Glas", "1", "34,56"]);
    // A detail line under its row by more than the rows' step, indented past every column
    // start of the row under it: it stays.
    let rows = grid_rows(&[
        &[
            ("Becher", 40.0, 600.0, false),
            ("2", 300.0, 600.0, false),
            ("12,50", 400.0, 600.0, false),
        ],
        &[("Steingut", 60.0, 582.0, false)],
        &[
            ("Kanne", 40.0, 576.0, false),
            ("1", 300.0, 576.0, false),
            ("34,56", 400.0, 576.0, false),
        ],
        &[
            ("Korb", 40.0, 564.0, false),
            ("4", 300.0, 564.0, false),
            ("7,80", 400.0, 564.0, false),
        ],
    ]);
    assert_eq!(rows[0], ["Becher Steingut", "2", "12,50"]);
}

#[test]
fn a_joint_of_a_rule_parts_two_titles_less_than_a_cell_gap_apart() {
    // `No.` and `Article` 7 points apart at size 10 are one piece; the joint of the rule
    // under them at x 60 stands in that white space and parts them.
    let runs = [
        run_at("No.", 30.0, 100.0, 0),
        run_at("Article", 55.0, 100.0, 0),
        run_at("Count", 300.0, 100.0, 0),
    ];
    let pieces = vec![pieces_of(&runs, 0, 3)];
    assert_eq!(pieces[0].len(), 2);
    let cut = super::grid::cut_at_breaks(&runs, &pieces, &[51.5]);
    let ends: Vec<(usize, usize)> = cut[0].iter().map(|p| (p.start, p.end)).collect();
    assert_eq!(ends, [(0, 1), (1, 2), (2, 3)]);
    assert_eq!((cut[0][0].x1, cut[0][1].x0), (48.0, 55.0));
    // A joint at a word space, and one inside a run, part nothing.
    let sentence = [
        run_at("The", 30.0, 100.0, 0),
        run_at("old lamp", 51.0, 100.0, 0),
    ];
    let pieces = vec![pieces_of(&sentence, 0, 2)];
    for x in [49.5, 70.0] {
        let cut = super::grid::cut_at_breaks(&sentence, &pieces, &[x]);
        assert_eq!(cut[0].len(), 1, "{x}");
    }
    // No joints: the pieces as they are.
    assert_eq!(
        super::grid::cut_at_breaks(&sentence, &pieces, &[])[0].len(),
        1
    );
}

/// A label and its value a word space apart are cut where the value starts at
/// the left edge the values of the other lines share, never by the gap.
#[test]
fn a_value_a_word_space_after_its_label_is_cut_at_the_shared_edge() {
    // Runs of size 10, 6 points a character, with their glyph gaps.
    let one = [run_at("Customer reference 20481", 40.0, 600.0, 1)];
    // `20481` starts at 40 + 19 * 6 = 154.
    let (labels, values) = ([40.0f32, 40.0, 40.0], [154.0f32, 154.0, 154.0]);
    assert_eq!(value_cut(&one, (0, 1), &labels, &values), Some((0, 19)));
    // Two runs: between them.
    let two = [
        run_at("Customer reference", 40.0, 600.0, 1),
        run_at("20481", 154.0, 600.0, 1),
    ];
    assert_eq!(value_cut(&two, (0, 2), &labels, &values), Some((1, 0)));
    // The edge moved both ways: within the share of the size it is the edge, past it not.
    let near = VALUE_EDGE * 10.0;
    for (off, cut) in [(0.9 * near, true), (-0.9 * near, true), (1.2 * near, false)] {
        let values = [154.0 + off; 3];
        // A value starting left of the edge by more than the share is no edge either.
        assert_eq!(
            value_cut(&one, (0, 1), &labels, &values).is_some(),
            cut,
            "off {off}"
        );
    }
    // One other value at the edge is no shared edge; nor are values set flush right, whose
    // left edges differ; nor an edge the labels of the other lines do not start at.
    assert_eq!(value_cut(&one, (0, 1), &labels, &[154.0]), None);
    assert_eq!(
        value_cut(&one, (0, 1), &labels, &[154.0, 148.0, 142.0]),
        None
    );
    assert_eq!(value_cut(&one, (0, 1), &[52.0, 52.0], &values), None);
    // A line of text over both columns whose word starts at the edge by chance is no label
    // and its value: the word is no number, date or code, and no colon stands before it.
    let prose = [run_at("Customer reference hereby", 40.0, 600.0, 1)];
    assert_eq!(value_cut(&prose, (0, 1), &labels, &values), None);
    let colon = [run_at("Customer reference: hereby", 40.0, 600.0, 1)];
    assert_eq!(
        value_cut(&colon, (0, 1), &labels, &[160.0, 160.0, 160.0]),
        Some((0, 20))
    );
}

/// The lines of [`a_value_a_word_space_after_its_label_is_cut_at_the_shared_edge`] as a grid:
/// the glued line is a row of two cells, cut inside its run.
#[test]
fn a_grid_cuts_a_glued_label_and_value_at_the_value_column() {
    let runs = vec![
        run_at("Order", 40.0, 640.0, 0),
        run_at("4711", 154.0, 640.0, 0),
        run_at("Customer reference 20481", 40.0, 628.0, 1),
        run_at("Depot", 40.0, 616.0, 2),
        run_at("D-17", 154.0, 616.0, 2),
        run_at("Parcels", 40.0, 604.0, 3),
        run_at("12", 154.0, 604.0, 3),
    ];
    let lines = [(0, 2), (2, 3), (3, 5), (5, 7)];
    let pieces: Vec<Vec<Piece>> = lines.iter().map(|&(a, z)| pieces_of(&runs, a, z)).collect();
    assert_eq!(pieces[1].len(), 1, "the glued line is one piece");
    let grid = grid_cells(&runs, &pieces, 2, false).expect("a grid");
    assert_eq!(grid.rows.len(), 4);
    assert!(grid.rows.iter().all(|r| r.len() == 2), "two cells a row");
    // The cut inside the run of row 1: its cell 0, its first run, at the byte of `20481`.
    assert_eq!(grid.cuts, vec![(1, 0, 0, 19)]);
}

/// A grid drawn in full over the column edges 0, 120, 220, then every 100 points, one column
/// for each title: a header row with the lines of each column's title (`\n` parts them), then
/// one drawn band for each of `bands`, each cell its lines from the top, 12 points apart. Each
/// band is as high as its most lines.
fn drawn(titles: &[&str], bands: &[&[&[&str]]]) -> Grid {
    let title_lines: Vec<Vec<&str>> = titles.iter().map(|t| t.split('\n').collect()).collect();
    let mut rows: Vec<Vec<Vec<&str>>> = vec![title_lines];
    rows.extend(
        bands
            .iter()
            .map(|b| b.iter().map(|c| c.to_vec()).collect::<Vec<_>>()),
    );
    drawn_of(&rows)
}

/// The grid of [`drawn`] for `rows`, the header row among them, each row its cells, each cell
/// its lines.
fn drawn_of(rows: &[Vec<Vec<&str>>]) -> Grid {
    let cols = rows[0].len();
    let xs: Vec<f32> = (0..=cols)
        .map(|c| if c == 0 { 0.0 } else { 20.0 + 100.0 * c as f32 })
        .collect();
    let mut ys = vec![600.0f32];
    let mut runs = Vec::new();
    let mut line = 0u32;
    for row in rows {
        let top = *ys.last().unwrap();
        let most = row.iter().map(Vec::len).max().unwrap_or(1).max(1);
        for k in 0..most {
            let y = top - 12.0 - 12.0 * k as f32;
            for (c, cell) in row.iter().enumerate() {
                if let Some(text) = cell.get(k).filter(|t| !t.is_empty()) {
                    runs.push(run_at(text, xs[c] + 5.0, y, line));
                }
            }
            line += 1;
        }
        ys.push(top - 8.0 - 12.0 * most as f32);
    }
    let (left, right, bottom) = (xs[0], xs[xs.len() - 1], *ys.last().unwrap());
    let h = ys.iter().map(|&y| seg(y, left, right)).collect();
    let v = xs.iter().map(|&x| seg(x, bottom, 600.0)).collect();
    Grid { h, v, xs, ys, runs }
}

/// The table `drawn` makes of `g`: each cell its runs' texts in order, parted by `<br>`.
fn drawn_rows(g: &Grid) -> Vec<Vec<String>> {
    drawn_rows_open(g, &[])
}

/// [`drawn_rows`] with the rows whose top edge is in `open` read as open rows.
fn drawn_rows_open(g: &Grid, open: &[f32]) -> Vec<Vec<String>> {
    let all: Vec<usize> = (0..g.runs.len()).collect();
    let per_line = texted_per_line(&g.runs);
    let cells = ruled_cells(
        &g.runs,
        &RuledIn {
            h: &g.h,
            v: &g.v,
            xs: &g.xs,
            ys: &g.ys,
            open,
            mine: &all,
            within: &all,
            per_line: &per_line,
        },
        &|| false,
        &|| None,
        &mut |_| false,
    );
    let Cells::Table(table) = cells else {
        panic!("a table");
    };
    assert!(table.unplaced.is_empty());
    table
        .rows
        .iter()
        .map(|r| {
            r.iter()
                .map(|c| {
                    let texts: Vec<&str> =
                        c.runs.iter().map(|&i| g.runs[i].text.as_str()).collect();
                    texts.join("<br>")
                })
                .collect()
        })
        .collect()
}

/// Two bands of an item over its code beside two amounts over two amounts.
const ITEMS: [&[&[&str]]; 2] = [
    &[
        &["Bolt small", "Code 17"],
        &["100,00", "119,00"],
        &["200,00", "238,00"],
    ],
    &[
        &["Nut wide", "Code 18"],
        &["50,00", "59,50"],
        &["150,00", "178,50"],
    ],
];

/// The titles of the item columns: one of one line, two of two lines.
const ONE_TWO_TWO: [&str; 3] = ["Part", "Price plain\nwith fee", "Sum plain\nwith fee"];

/// The rows of [`ITEMS`] when each band is cut at its lines, under `head`.
fn items_cut(head: [&str; 3]) -> Vec<Vec<String>> {
    let rows: [[&str; 3]; 5] = [
        head,
        ["Bolt small", "100,00", "200,00"],
        ["Code 17", "119,00", "238,00"],
        ["Nut wide", "50,00", "150,00"],
        ["Code 18", "59,50", "178,50"],
    ];
    rows.iter()
        .map(|r| r.iter().map(|t| t.to_string()).collect())
        .collect()
}

#[test]
fn titles_of_one_two_two_lines_keep_bands_of_two_lines_whole() {
    let rows = drawn_rows(&drawn(&ONE_TWO_TWO, &ITEMS));
    assert_eq!(
        rows,
        [
            vec!["Part", "Price plain<br>with fee", "Sum plain<br>with fee"],
            vec![
                "Bolt small<br>Code 17",
                "100,00<br>119,00",
                "200,00<br>238,00"
            ],
            vec!["Nut wide<br>Code 18", "50,00<br>59,50", "150,00<br>178,50"],
        ]
    );
}

#[test]
fn one_two_line_title_among_one_line_titles_keeps_the_cut() {
    // Support 1: one title of two lines is often a long title that wraps.
    let rows = drawn_rows(&drawn(&["Part", "Price plain\nwith fee", "Sum"], &ITEMS));
    assert_eq!(rows, items_cut(["Part", "Price plain<br>with fee", "Sum"]));
}

/// [`PROVING_TITLES`] moved both ways: one column of evidence keeps the cut, two keep the
/// band whole; the support must also be more than half of the columns (2 of 3 holds, 2 of 5
/// does not, 3 of 5 does); and it breaks when one band or one column does not agree.
#[test]
fn two_columns_of_evidence_hold_and_one_does_not() {
    assert_eq!(PROVING_TITLES, 2);
    let bands = [vec![2, 2, 2], vec![2, 2, 2]];
    assert_eq!(titles_prove_records(&[1, 2, 1], &bands), None);
    assert_eq!(titles_prove_records(&[1, 2, 2], &bands), Some(2));
    // The share: 2 of 5 columns is no layout choice of the table, 3 of 5 is.
    let five = [vec![2, 2, 2, 2, 2], vec![2, 2, 2, 2, 2]];
    assert_eq!(titles_prove_records(&[1, 2, 2, 1, 1], &five), None);
    assert_eq!(titles_prove_records(&[1, 2, 2, 2, 1], &five), Some(2));
    // A column of a one-line title may hold any count (a name that wraps, or none): the
    // columns of the titles decide.
    assert_eq!(
        titles_prove_records(&[1, 2, 2], &[vec![2, 2, 2], vec![3, 2, 2]]),
        Some(2)
    );
    assert_eq!(
        titles_prove_records(&[1, 2, 2], &[vec![2, 2, 2], vec![0, 2, 2]]),
        Some(2)
    );
    // One band whose column of a two-line title holds one line breaks it.
    assert_eq!(
        titles_prove_records(&[1, 2, 2], &[vec![2, 2, 2], vec![2, 1, 2]]),
        None
    );
    // A column without a title or with a title of a third count is no evidence either way.
    assert_eq!(titles_prove_records(&[0, 2, 2], &bands), None);
    assert_eq!(titles_prove_records(&[3, 2, 2], &bands), None);
    // No band, no proof.
    assert_eq!(titles_prove_records(&[1, 2, 2], &[]), None);
    // The same through the grid: one band of three lines in a column of a two-line title
    // breaks the support, and every band is cut as today.
    let odd: [&[&[&str]]; 2] = [
        ITEMS[0],
        &[
            &["Nut wide", "Code 18"],
            &["50,00", "59,50", "9,50"],
            &["150,00", "178,50"],
        ],
    ];
    let rows = drawn_rows(&drawn(&ONE_TWO_TWO, &odd));
    assert!(rows.len() > 3, "{rows:?}");
    assert_eq!(rows[1], ["Bolt small", "100,00", "200,00"]);
    // Through the grid, the share both ways: five columns, two of two-line titles keep the
    // cut, three keep the bands whole.
    let wide: [&[&[&str]]; 2] = [
        &[
            &["Bolt small", "Code 17"],
            &["1,00", "2,00"],
            &["3,00", "4,00"],
            &["5,00", "6,00"],
            &["7,00", "8,00"],
        ],
        &[
            &["Nut wide", "Code 18"],
            &["9,00", "10,00"],
            &["11,00", "12,00"],
            &["13,00", "14,00"],
            &["15,00", "16,00"],
        ],
    ];
    let rows = drawn_rows(&drawn(&["Part", "Aa\nbb", "Cc\ndd", "Ee", "Ff"], &wide));
    assert_eq!(rows.len(), 5, "{rows:?}");
    assert_eq!(rows[1], ["Bolt small", "1,00", "3,00", "5,00", "7,00"]);
    let rows = drawn_rows(&drawn(&["Part", "Aa\nbb", "Cc\ndd", "Ee\nff", "Gg"], &wide));
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert_eq!(rows[1][0], "Bolt small<br>Code 17");
}

#[test]
fn titles_of_one_line_keep_the_cut() {
    let rows = drawn_rows(&drawn(&["Part", "Price", "Sum"], &ITEMS));
    assert_eq!(rows, items_cut(["Part", "Price", "Sum"]));
}

#[test]
fn titles_of_two_lines_over_bands_of_three_keep_the_cut() {
    let three: [&[&[&str]]; 2] = [
        &[
            &["Bolt small", "Code 17", "Lot 4"],
            &["100,00", "119,00", "1,00"],
            &["200,00", "238,00", "2,00"],
        ],
        &[
            &["Nut wide", "Code 18", "Lot 5"],
            &["50,00", "59,50", "3,00"],
            &["150,00", "178,50", "4,00"],
        ],
    ];
    let rows = drawn_rows(&drawn(&ONE_TWO_TWO, &three));
    assert_eq!(rows.len(), 7, "{rows:?}");
    assert_eq!(rows[3], ["Lot 4", "1,00", "2,00"]);
}

/// Two bands of two records each: a name over a name beside fees over fees.
const PAIRED: [&[&[&str]]; 2] = [
    &[
        &["Amber", "Birch"],
        &["11,00", "12,00"],
        &["21,00", "22,00"],
    ],
    &[
        &["Cedar", "Delta"],
        &["13,00", "14,00"],
        &["23,00", "24,00"],
    ],
];

/// The limit of the rule: a table with a drawn rule after every second record and titles of
/// two lines in two columns reads as one row for each band. Every value stays in its column
/// and in the order of the page; none goes to another record.
#[test]
fn a_rule_after_every_second_record_with_two_line_titles_reads_as_one_row() {
    let rows = drawn_rows(&drawn(&["Name", "First\nfee", "Second\nfee"], &PAIRED));
    assert_eq!(
        rows,
        [
            vec!["Name", "First<br>fee", "Second<br>fee"],
            vec!["Amber<br>Birch", "11,00<br>12,00", "21,00<br>22,00"],
            vec!["Cedar<br>Delta", "13,00<br>14,00", "23,00<br>24,00"],
        ]
    );
    // With titles of one line the same bands are cut into their records.
    let rows = drawn_rows(&drawn(&["Name", "First", "Second"], &PAIRED));
    assert_eq!(
        rows,
        [
            ["Name", "First", "Second"],
            ["Amber", "11,00", "21,00"],
            ["Birch", "12,00", "22,00"],
            ["Cedar", "13,00", "23,00"],
            ["Delta", "14,00", "24,00"],
        ]
    );
}

/// A fully drawn grid without a header takes its first band as the titles. When that band
/// holds two records like the others, it proves nothing: the body is cut into its records.
/// With a header whose item title has one line over the same bands, the bands stay whole.
#[test]
fn a_first_band_like_the_others_is_no_title_row() {
    let rows = drawn_rows(&drawn(
        &["Amber\nBirch", "11,00\n12,00", "21,00\n22,00"],
        &PAIRED[1..],
    ));
    assert_eq!(
        rows,
        [
            vec!["Amber<br>Birch", "11,00<br>12,00", "21,00<br>22,00"],
            vec!["Cedar", "13,00", "23,00"],
            vec!["Delta", "14,00", "24,00"],
        ]
    );
    let rows = drawn_rows(&drawn(&["Name", "First\nfee", "Second\nfee"], &PAIRED));
    assert_eq!(
        rows[2],
        ["Cedar<br>Delta", "13,00<br>14,00", "23,00<br>24,00"]
    );
}

/// A grid of field cells, each a label over its value, one column a label alone, and no
/// header: its first band is a record like the second, so no title proves the records and
/// the second band keeps the cut of a band of two full lines (the label row, then the value
/// row). This is the honest fallback of the rule on such a grid.
#[test]
fn field_cells_without_a_header_keep_the_cut() {
    let rows = drawn_rows(&drawn(
        &["Given name\nAmber", "Initial", "Family name\nBirch"],
        &[&[
            &["Other name", "Cedar"],
            &["Initial"],
            &["Family name", "Delta"],
        ]],
    ));
    assert_eq!(
        rows,
        [
            vec!["Given name<br>Amber", "Initial", "Family name<br>Birch"],
            vec!["Other name", "Initial", "Family name"],
            vec!["Cedar", "", "Delta"],
        ]
    );
}

/// The rows of a header of two rows: the item title alone over both, a group title over each
/// amount title (a rule between them in the amount columns only), over [`PAIRED`].
fn two_header_rows() -> Grid {
    let rows: Vec<Vec<Vec<&str>>> = vec![
        vec![vec!["Name"], vec!["Fees"], vec!["Dues"]],
        vec![vec![], vec!["first"], vec!["second"]],
        vec![
            vec!["Amber", "Birch"],
            vec!["11,00", "12,00"],
            vec!["21,00", "22,00"],
        ],
        vec![
            vec!["Cedar", "Delta"],
            vec!["13,00", "14,00"],
            vec!["23,00", "24,00"],
        ],
    ];
    drawn_of(&rows)
}

/// Titles of one line in two header rows are no titles of two lines: a group title over a sub
/// title in each amount column keeps the cut. The same lines as one cell over both header rows
/// (no rule between them) are one title of two lines each, and keep the bands whole.
#[test]
fn a_group_title_over_a_sub_title_is_no_title_of_two_lines() {
    let mut g = two_header_rows();
    let (y, right) = (g.ys[1], g.xs[3]);
    // The rule under the group titles stands in the amount columns only.
    g.h[1] = seg(y, g.xs[1], right);
    let rows = drawn_rows(&g);
    assert_eq!(rows.len(), 6, "{rows:?}");
    assert_eq!(rows[2][0], "Amber");
    assert_eq!(rows[3][0], "Birch");
    // Without the rule each amount title is one cell over both header rows.
    let mut g = two_header_rows();
    g.h.remove(1);
    let rows = drawn_rows(&g);
    let body: Vec<&Vec<String>> = rows
        .iter()
        .filter(|r| r.first().is_some_and(|c| c.contains("Amber")))
        .collect();
    assert_eq!(body.len(), 1, "{rows:?}");
    assert_eq!(
        *body[0],
        ["Amber<br>Birch", "11,00<br>12,00", "21,00<br>22,00"]
    );
}

/// A band of the body merged across two columns, or an open band, is no record of the grid's
/// columns: it leaves no proof, and the other bands keep the cut.
#[test]
fn a_merged_or_open_band_leaves_no_proof() {
    // The column rule at 220 left out in the second band: its amounts are one cell.
    let mut g = drawn(&ONE_TWO_TWO, &ITEMS);
    let (x, top) = (g.xs[2], g.ys[2]);
    g.v[2] = seg(x, top, 600.0);
    let rows = drawn_rows(&g);
    assert_eq!(rows[1], ["Bolt small", "100,00", "200,00"]);
    assert_eq!(rows[2], ["Code 17", "119,00", "238,00"]);
    // The second band open.
    let g = drawn(&ONE_TWO_TWO, &ITEMS);
    let rows = drawn_rows_open(&g, &[g.ys[2]]);
    assert_eq!(rows[1], ["Bolt small", "100,00", "200,00"]);
    // And as a check of the guard, the same grid without the open band keeps it whole.
    let rows = drawn_rows(&g);
    assert_eq!(rows[1][0], "Bolt small<br>Code 17");
}

/// The count of lines `g` keeps in a band for want of evidence, and the rows written by their
/// line slots.
fn drawn_unsure(g: &Grid) -> (usize, Vec<usize>) {
    let Cells::Table(table) = read(g) else {
        panic!("a table");
    };
    (table.unsure_lines, table.slotted)
}

/// A total band of one line in the amount columns has no second line to cut: it is left out
/// of the proof and keeps its own row, and the item bands stay whole.
#[test]
fn a_total_band_of_one_line_keeps_its_row_and_the_items_stay_whole() {
    let total: [&[&[&str]]; 3] = [ITEMS[0], ITEMS[1], &[&["Total"], &[""], &["350,00"]]];
    let rows = drawn_rows(&drawn(&ONE_TWO_TWO, &total));
    assert_eq!(
        rows,
        [
            vec!["Part", "Price plain<br>with fee", "Sum plain<br>with fee"],
            vec![
                "Bolt small<br>Code 17",
                "100,00<br>119,00",
                "200,00<br>238,00"
            ],
            vec!["Nut wide<br>Code 18", "50,00<br>59,50", "150,00<br>178,50"],
            vec!["Total", "", "350,00"],
        ]
    );
    // A total of two lines in the sum column, none in the price column, is a record of two
    // lines too: one row.
    let both: [&[&[&str]]; 3] = [
        ITEMS[0],
        ITEMS[1],
        &[&["Total"], &[""], &["350,00", "416,50"]],
    ];
    let rows = drawn_rows(&drawn(&ONE_TWO_TWO, &both));
    assert_eq!(rows.len(), 4, "{rows:?}");
    assert_eq!(rows[3], ["Total", "", "350,00<br>416,50"]);
}

/// An item name of three lines beside amounts of two lines is one record when its amount
/// columns agree with the titles: one row, the name its three lines.
#[test]
fn a_name_of_three_lines_beside_agreeing_amounts_stays_one_record() {
    let long: [&[&[&str]]; 2] = [
        ITEMS[0],
        &[
            &["Nut wide", "and flat", "Code 18"],
            &["50,00", "59,50"],
            &["150,00", "178,50"],
        ],
    ];
    let rows = drawn_rows(&drawn(&ONE_TWO_TWO, &long));
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert_eq!(
        rows[2],
        [
            "Nut wide<br>and flat<br>Code 18",
            "50,00<br>59,50",
            "150,00<br>178,50"
        ]
    );
}

/// [`PROVING_BANDS`] moved both ways: one band that agrees with the titles beside a total
/// band proves nothing and keeps the cut; two prove the records.
#[test]
fn two_agreeing_bands_prove_the_records_and_one_does_not() {
    assert_eq!(PROVING_BANDS, 2);
    let heads = [1, 2, 2];
    assert_eq!(
        titles_prove_records(&heads, &[vec![2, 2, 2], vec![1, 0, 1]]),
        None
    );
    assert_eq!(
        titles_prove_records(&heads, &[vec![2, 2, 2], vec![2, 2, 2], vec![1, 0, 1]]),
        Some(2)
    );
    let one: [&[&[&str]]; 2] = [ITEMS[0], &[&["Total"], &[""], &["350,00"]]];
    let rows = drawn_rows(&drawn(&ONE_TWO_TWO, &one));
    assert_eq!(rows[1], ["Bolt small", "100,00", "200,00"]);
    assert_eq!(rows[2], ["Code 17", "119,00", "238,00"]);
}

/// A band that neither agrees with the titles nor is a total (an item whose sum holds one line
/// beside a price of two) is kept whole when most bands prove the records: its lines stay in
/// its cells, and the table says that it is not sure of them. When such bands are not fewer
/// than the agreeing ones, nothing is proven and every band keeps the cut.
#[test]
fn a_band_that_does_not_agree_is_kept_whole_and_said() {
    let odd: &[&[&str]] = &[&["Pin short", "Code 19"], &["7,00", "8,33"], &["7,00"]];
    let three: [&[&[&str]]; 3] = [ITEMS[0], ITEMS[1], odd];
    let g = drawn(&ONE_TWO_TWO, &three);
    let rows = drawn_rows(&g);
    assert_eq!(rows.len(), 4, "{rows:?}");
    assert_eq!(rows[3], ["Pin short<br>Code 19", "7,00<br>8,33", "7,00"]);
    assert_eq!(drawn_unsure(&g), (1, vec![3]));
    // Two agreeing bands against two that do not: no proof.
    assert_eq!(
        titles_prove_records(
            &[1, 2, 2],
            &[vec![2, 2, 2], vec![2, 2, 2], vec![2, 2, 1], vec![2, 1, 2]]
        ),
        None
    );
    let four: [&[&[&str]]; 4] = [ITEMS[0], ITEMS[1], odd, odd];
    let g = drawn(&ONE_TWO_TWO, &four);
    let rows = drawn_rows(&g);
    assert_eq!(rows[1], ["Bolt small", "100,00", "200,00"]);
    assert_eq!(drawn_unsure(&g), (0, vec![]));
}

/// Lines in two columns (a label at 40, a cell at 260) in drawn rows: each band its lines, 12
/// points apart, a rule over each band and one under the last. The runs, the pieces of each
/// line and the heights of the rules, top to bottom.
fn drawn_bands(bands: &[&[(&str, &str)]]) -> (Vec<TextRun>, Vec<Vec<Piece>>, Vec<f32>) {
    let (mut runs, mut pieces, mut rules) = (Vec::new(), Vec::new(), Vec::new());
    let mut y = 700.0f32;
    let mut line = 0u32;
    for band in bands {
        rules.push(y + 10.0);
        for (label, cell) in band.iter() {
            let start = runs.len();
            if !label.is_empty() {
                runs.push(run_at(label, 40.0, y, line));
            }
            if !cell.is_empty() {
                runs.push(run_at(cell, 260.0, y, line));
            }
            pieces.push(pieces_of(&runs, start, runs.len()));
            line += 1;
            y -= 12.0;
        }
    }
    rules.push(y + 10.0);
    (runs, pieces, rules)
}

/// The rows of the grid of `bands` read with its drawn rows, each its cells' texts, or why it
/// is refused.
fn by_drawn_rows(
    bands: &[&[(&str, &str)]],
    rows_needed: usize,
    caption: bool,
) -> Result<Vec<Vec<String>>, &'static str> {
    let (runs, pieces, rules) = drawn_bands(bands);
    let around = super::grid::Around {
        rules: &rules,
        ..Default::default()
    };
    super::grid::grid_cells_with(&runs, &pieces, around, rows_needed, caption).map(|t| {
        t.rows
            .iter()
            .map(|r| {
                r.iter()
                    .map(|c| {
                        let mut ids = c.runs.clone();
                        ids.sort_unstable();
                        ids.iter()
                            .map(|&i| runs[i].text.trim())
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .collect()
            })
            .collect()
    })
}

/// Three drawn rows of tall cells: each line of a cell that goes on opens small or under an
/// empty label.
const TALL: [&[(&str, &str)]; 3] = [
    &[
        ("(5) Mark if kept with you", "(a) Aye in the town"),
        ("over most of the plorn", "(b) Also in the town"),
    ],
    &[
        ("(6) Mark if", "Fulltimer Lastingly pupil"),
        ("", "and wholly unfitted"),
    ],
    &[
        ("(7) Grants", "Small levy grant for the"),
        ("", "other relatives"),
    ],
];

/// A grid of tall cells cut into lines, in drawn rows, is rebuilt one row a drawn row; with a
/// rule between the lines of the last drawn row, where the text runs on across the rule, it
/// is not (the joined rows still run on), though most drawn rows still hold tall cells.
#[test]
fn a_grid_of_tall_cells_is_rebuilt_by_its_drawn_rows() {
    assert_eq!(
        by_drawn_rows(&TALL, 3, false),
        Ok(vec![
            vec![
                "(5) Mark if kept with you over most of the plorn".to_string(),
                "(a) Aye in the town (b) Also in the town".to_string()
            ],
            vec![
                "(6) Mark if".to_string(),
                "Fulltimer Lastingly pupil and wholly unfitted".to_string()
            ],
            vec![
                "(7) Grants".to_string(),
                "Small levy grant for the other relatives".to_string()
            ],
        ])
    );
    let cut: [&[(&str, &str)]; 5] = [TALL[0], TALL[1], TALL[1], &TALL[2][..1], &TALL[2][1..]];
    assert_eq!(by_drawn_rows(&cut, 3, false), Err(RUNS_ON));
}

/// Records of their own in one drawn row (the review's grouped records): a joined row with its
/// own key and a value that opens anew is a record, so the grid is refused, with a table
/// caption or without one.
#[test]
fn records_in_one_drawn_row_are_not_joined() {
    let grouped: [&[(&str, &str)]; 3] = [
        &[("Code", "Meaning")],
        &[
            ("A1", "Paid by the plan holder at"),
            ("", "the end of each month"),
        ],
        &[("B2", "Not paid"), ("C3", "Refund of the"), ("", "fee")],
    ];
    assert_eq!(by_drawn_rows(&grouped, 3, false), Err(RUNS_ON));
    let captioned: [&[(&str, &str)]; 2] = [
        &[("Code", "Meaning")],
        &[
            ("A1", "Paid by the plan holder at"),
            ("", "the end of each month"),
            ("B2", "Not paid"),
            ("C3", "Refund of the"),
            ("", "fee"),
        ],
    ];
    assert_eq!(by_drawn_rows(&captioned, 2, true), Err(RUNS_ON));
    // With the record's line going on in a small letter, it is a line of the cell above.
    let goes_on: [&[(&str, &str)]; 3] = [
        &[("Code", "Meaning")],
        &[
            ("A1", "Paid by the plan holder at"),
            ("", "the end of each month"),
        ],
        &[
            ("B2", "Not paid by the holder in"),
            ("", "full or in parts"),
        ],
    ];
    assert!(by_drawn_rows(&goes_on, 3, false).is_ok());
}

/// Grouped records between drawn rules, the group's label written once and no amounts: a
/// value under an empty label that opens with a capital is a record of its own (`Zarn` is
/// no line of `Wex main office of the gorm hall`), nor is a key in brackets, so the grid is
/// refused. The same groups whose joined lines open with a small letter, also after the marks
/// of `(b)`, are the lines of tall cells.
#[test]
fn grouped_records_under_a_label_written_once_are_not_joined() {
    let grouped: [&[(&str, &str)]; 3] = [
        &[
            ("Plim", "Wex main office of the"),
            ("", "gorm hall"),
            ("", "Zarn"),
        ],
        &[("Tolt", "Dorn"), ("", "Brask")],
        &[("Glim", "Fesk"), ("", "Trov")],
    ];
    assert_eq!(by_drawn_rows(&grouped, 3, false), Err(RUNS_ON));
    // A key in brackets opens anew too: `(B)` under `(A)` is a record of its own.
    let keyed: [&[(&str, &str)]; 3] = [
        &[
            ("Plim", "(A) Wex main office of the"),
            ("", "gorm hall"),
            ("", "(B) Zarn"),
        ],
        &[("Tolt", "Dorn and its"), ("", "outer towns")],
        &[("Glim", "Fesk with the"), ("", "border towns")],
    ];
    assert_eq!(by_drawn_rows(&keyed, 3, false), Err(RUNS_ON));
    let goes_on: [&[(&str, &str)]; 3] = [
        &[
            ("Plim", "Wex main office of the"),
            ("", "gorm hall"),
            ("", "(b) Zarn"),
        ],
        &[("Tolt", "Dorn and its"), ("", "outer towns")],
        &[("Glim", "Fesk with the"), ("", "border towns")],
    ];
    assert_eq!(
        by_drawn_rows(&goes_on, 3, false),
        Ok(vec![
            vec![
                "Plim".to_string(),
                "Wex main office of the gorm hall (b) Zarn".to_string()
            ],
            vec!["Tolt".to_string(), "Dorn and its outer towns".to_string()],
            vec!["Glim".to_string(), "Fesk with the border towns".to_string()],
        ])
    );
}

/// Two lines of one drawn row with an amount in the same column are two records; one amount
/// in the drawn row is the value of its tall cell.
#[test]
fn two_amounts_in_one_column_of_a_drawn_row_are_not_joined() {
    let two: [&[(&str, &str)]; 3] = [
        TALL[0],
        TALL[1],
        &[
            ("(7) Grants for the plorn", "12.50"),
            ("and other relatives", "13.00"),
        ],
    ];
    assert_eq!(by_drawn_rows(&two, 3, false), Err(RUNS_ON));
    let one: [&[(&str, &str)]; 3] = [
        TALL[0],
        TALL[1],
        &[
            ("(7) Grants for the plorn", "12.50"),
            ("and other relatives", ""),
        ],
    ];
    assert!(by_drawn_rows(&one, 3, false).is_ok());
}

/// Most drawn rows must hold two lines or more: with one tall drawn row among drawn rows of
/// one line the grid is refused; with two tall drawn rows of three it is rebuilt.
#[test]
fn most_drawn_rows_hold_lines_of_tall_cells() {
    let few: [&[(&str, &str)]; 3] = [&[("Plim", "Zarn")], &[("Gorm", "Wex")], TALL[0]];
    assert_eq!(by_drawn_rows(&few, 3, false), Err(RUNS_ON));
    let most: [&[(&str, &str)]; 3] = [&[("Plim", "Zarn")], TALL[1], TALL[0]];
    assert!(by_drawn_rows(&most, 3, false).is_ok());
}

/// A table caption lets two rows make a table, but the rebuild needs as many drawn rows as a
/// grid without a caption: two drawn rows are refused with a caption, three are rebuilt.
#[test]
fn a_caption_does_not_lower_the_drawn_rows_needed() {
    assert_eq!(by_drawn_rows(&TALL[..2], 2, true), Err(RUNS_ON));
    assert!(by_drawn_rows(&TALL, 2, true).is_ok());
}

/// Prose in narrow columns between drawn rules: a sentence that ends inside a joined cell
/// with more text after it is no tall cell, so the grid is refused; the same lines without the
/// end of a sentence inside are rebuilt.
#[test]
fn a_joined_cell_with_a_sentence_end_inside_is_prose() {
    let prose: [&[(&str, &str)]; 3] = [
        &[
            ("(5) Mark it. Then keep the", "(a) Aye in the town"),
            ("plorn with you", "(b) Also in the town"),
        ],
        TALL[1],
        TALL[2],
    ];
    assert_eq!(by_drawn_rows(&prose, 3, false), Err(RUNS_ON));
    assert!(by_drawn_rows(&TALL, 3, false).is_ok());
}

/// A stop after a word with a small letter, before a word that opens with a capital, ends a
/// sentence; after a word in capitals, or before a number or a small letter, it is an
/// abbreviation, as in a column title or a box label.
#[test]
fn a_stop_of_an_abbreviation_is_no_sentence_end() {
    use super::grid::sentence_inside;
    assert!(sentence_inside("Mark it. Then keep"));
    assert!(sentence_inside("Plim wex! Gorm"));
    assert!(!sentence_inside("PLIM NO. Wexed"));
    assert!(!sentence_inside("Plim desig. 12 Wexed"));
    assert!(!sentence_inside("Plim desig. and wexed"));
    assert!(!sentence_inside("Plim gorm wex."));
}

/// Joined rows that are all alike are no table, though the lines they are made of differ.
#[test]
fn joined_rows_all_alike_are_refused() {
    let band: &[(&str, &str)] = &[("Plim gorm wex tolt dorn", "Aye"), ("zarn", "")];
    assert_eq!(by_drawn_rows(&[band, band, band], 3, false), Err(RUNS_ON));
}

/// The rules across `x0..x1`: a rule whose ends fall short by up to the snap of drawn lines
/// is across, one shorter is not; a rule in touching pieces is across once merged.
#[test]
fn rules_across_take_ends_within_the_snap() {
    use crate::segment::drawn::{SNAP, merged};
    let across = |hs: &[Line]| super::grid::rules_across(hs, 40.0, 400.0);
    assert_eq!(across(&[seg(500.0, 40.0 + SNAP, 400.0 - SNAP)]), [500.0]);
    assert!(across(&[seg(500.0, 40.0 + 2.0 * SNAP, 400.0)]).is_empty());
    let pieces = vec![seg(500.0, 30.0, 200.0), seg(500.0, 200.0, 410.0)];
    assert!(across(&pieces).is_empty());
    assert_eq!(across(&merged(pieces)), [500.0]);
    assert_eq!(
        across(&[seg(300.0, 30.0, 410.0), seg(500.0, 30.0, 410.0)]),
        [500.0, 300.0]
    );
}

/// Lines of a label, a number and a second label of five words (word gaps of 6, enough for the
/// line's word gap), the number and the second label in one piece; `numbers` holds each line's number at x 100, the second
/// label starts at 126. A number of two digits ends at 112 (a gap of 14, over two word gaps),
/// one of four at 124, right at the second label.
fn close_pieces(numbers: &[&str]) -> (Vec<TextRun>, Vec<Vec<Piece>>) {
    close_pieces_at(numbers, 126.0)
}

/// [`close_pieces`] with the second label at `second`.
fn close_pieces_at(numbers: &[&str], second: f32) -> (Vec<TextRun>, Vec<Vec<Piece>>) {
    let mut runs = Vec::new();
    let mut pieces = Vec::new();
    for (k, n) in numbers.iter().enumerate() {
        let y = 700.0 - 14.0 * k as f32;
        let start = runs.len();
        runs.push(run_at("Plorn", 0.0, y, k as u32));
        runs.push(run_at(n, 100.0, y, k as u32));
        runs.push(run_at("Dorn kind of the wex", second, y, k as u32));
        pieces.push(vec![
            Piece {
                x0: 0.0,
                x1: 30.0,
                start,
                end: start + 1,
            },
            Piece {
                x0: 100.0,
                x1: second + 120.0,
                start: start + 1,
                end: start + 3,
            },
        ]);
    }
    (runs, pieces)
}

/// What the look for gutters inside pieces gives, as the number of runs of each piece of each
/// line when it cuts.
#[derive(Debug, PartialEq)]
enum GutterRead {
    Cut(Vec<Vec<usize>>),
    Unsure,
    Stopped,
}

fn gutter_read(runs: &[TextRun], pieces: &[Vec<Piece>]) -> Option<GutterRead> {
    super::grid::cut_at_gutters(runs, pieces).map(|g| match g {
        super::grid::Gutters::Cut(p) => GutterRead::Cut(
            p.iter()
                .map(|l| l.iter().map(|p| p.end - p.start).collect())
                .collect(),
        ),
        super::grid::Gutters::Unsure => GutterRead::Unsure,
        super::grid::Gutters::Stopped => GutterRead::Stopped,
    })
}

/// A gutter inside pieces needs [`super::grid::GUTTER_LINES`] lines that bound it: three
/// lines cut, two do not. A share of the lines (see `GUTTER_SHARE`): three of four and five of
/// six cut, four of six is unsure; and over `GUTTER_UNSURE`: four of seven is unsure, three of
/// six stays glued. A gap of two word gaps (see `GUTTER_WORDS`): 14 and 12 cut at a word gap
/// of 6, 11 and 10 do not. A cut line has the number and the label in pieces of their own.
#[test]
fn a_gutter_inside_pieces_needs_three_lines_and_most_of_them() {
    let cut_at = |numbers: &[&str], second: f32| {
        let (runs, pieces) = close_pieces_at(numbers, second);
        gutter_read(&runs, &pieces)
    };
    let cut = |numbers: &[&str]| cut_at(numbers, 126.0);
    let all_cut = |n: usize| Some(GutterRead::Cut(vec![vec![1, 1, 1]; n]));
    assert_eq!(cut(&["17", "42", "93"]), all_cut(3));
    assert_eq!(cut(&["17", "42"]), None);
    assert_eq!(cut(&["17", "42", "93", "9300", "3050", "4440"]), None);
    assert_eq!(
        cut(&["17", "42", "93", "58", "9300", "3050"]),
        Some(GutterRead::Unsure)
    );
    assert_eq!(
        cut(&["17", "42", "93", "58", "9300", "3050", "4440"]),
        Some(GutterRead::Unsure)
    );
    assert_eq!(cut_at(&["17", "42", "93"], 124.0), all_cut(3));
    assert_eq!(cut_at(&["17", "42", "93"], 123.0), None);
    assert_eq!(cut_at(&["17", "42", "93"], 122.0), None);
    let Some(GutterRead::Cut(three)) = cut(&["17", "42", "93", "4440"]) else {
        panic!("three of four lines cut");
    };
    assert_eq!(three[0], [1, 1, 1]);
    assert_eq!(three[3], [1, 2]);
    let Some(GutterRead::Cut(most)) = cut(&["17", "42", "93", "58", "61", "4440"]) else {
        panic!("five of six lines cut");
    };
    assert_eq!(most[0], [1, 1, 1]);
    assert_eq!(most[5], [1, 2]);
}

/// The look for gutters inside pieces costs work in line with the lines: gaps of the same
/// ends are one stretch, so a block of aligned lines is looked at once.
#[test]
fn the_look_for_gutters_costs_work_in_line_with_the_lines() {
    let steps = |n: usize| {
        let numbers = vec!["17"; n];
        let (runs, pieces) = close_pieces(&numbers);
        let before = crate::work::work_steps()?;
        assert!(matches!(
            super::grid::cut_at_gutters(&runs, &pieces),
            Some(super::grid::Gutters::Cut(_))
        ));
        Some(crate::work::work_steps()? - before)
    };
    let (Some(small), Some(large)) = (steps(1_000), steps(4_000)) else {
        // A release build does not count work.
        return;
    };
    assert!(
        large < 5 * small,
        "{small} steps for 1,000 lines, {large} for 4,000"
    );
}

/// A grid of `rows` rows and `cols` columns ruled square by square: each column edge drawn as
/// a segment for each row, each row edge as a segment for each column (a form whose boxes are
/// drawn one by one). Its rules, row rules first, and its column and row edges (from the top).
fn square_ruled(rows: usize, cols: usize) -> (Vec<Line>, Vec<Line>, Vec<f32>, Vec<f32>) {
    let xs: Vec<f32> = (0..=cols).map(|c| 20.0 * c as f32).collect();
    let ys: Vec<f32> = (0..=rows).map(|r| 10_000.0 - 10.0 * r as f32).collect();
    let h = (0..=rows)
        .flat_map(|r| (0..cols).map(move |c| (r, c)))
        .map(|(r, c)| seg(ys[r], xs[c], xs[c + 1]))
        .collect();
    let v = (0..=cols)
        .flat_map(|c| (0..rows).map(move |r| (c, r)))
        .map(|(c, r)| seg(xs[c], ys[r + 1], ys[r]))
        .collect();
    (h, v, xs, ys)
}

/// The drawn cells of a grid count each segment they look at: a column edge drawn row by row
/// holds a segment for each row, and each square scans its edge's segments. Bounds set before
/// the run: at least the column edges' segments of the inner squares, at most every square
/// with both its edges' segments.
#[test]
fn drawn_cells_count_each_segment_they_scan() {
    let (rows, cols) = (40usize, 4usize);
    let (h, v, xs, ys) = square_ruled(rows, cols);
    let borders = super::ruled::Borders::new(&h, &v, &xs, &ys);
    let before = crate::work::work_steps();
    let cells = super::ruled::drawn_cells(&borders, &xs, &ys, &|| false).expect("not stopped");
    let after = crate::work::work_steps();
    let mut distinct = cells.clone();
    distinct.sort_unstable();
    distinct.dedup();
    assert_eq!(
        distinct.len(),
        rows * cols,
        "every square is a cell of its own"
    );
    let (Some(before), Some(after)) = (before, after) else {
        // A release build does not count work.
        return;
    };
    let steps = (after - before) as usize;
    assert!(
        steps >= rows * (cols - 1) * rows,
        "{steps} steps: the segments scanned are not counted"
    );
    assert!(steps <= rows * cols * (1 + rows + cols), "{steps} steps");
}

/// The drawn cells of a grid stop at the time limit, as the owners of its squares do: a grid
/// of more rows than one look between two checks of the limit gives none when the limit is
/// reached, and its cells when not.
#[test]
fn drawn_cells_stop_at_the_time_limit() {
    let (h, v, xs, ys) = square_ruled(2_048, 2);
    let borders = super::ruled::Borders::new(&h, &v, &xs, &ys);
    assert!(super::ruled::drawn_cells(&borders, &xs, &ys, &|| true).is_none());
    assert!(super::ruled::drawn_cells(&borders, &xs, &ys, &|| false).is_some());
}

/// [`close_pieces`] with the second label of line `k` at `seconds[k]`.
fn close_pieces_each(numbers: &[&str], seconds: &[f32]) -> (Vec<TextRun>, Vec<Vec<Piece>>) {
    let at: Vec<(f32, f32)> = seconds.iter().map(|&s| (100.0, s)).collect();
    close_pieces_moved(numbers, &at)
}

/// [`close_pieces`] with the number of line `k` at `at[k].0` and its second label at `at[k].1`.
fn close_pieces_moved(numbers: &[&str], at: &[(f32, f32)]) -> (Vec<TextRun>, Vec<Vec<Piece>>) {
    let mut runs = Vec::new();
    let mut pieces = Vec::new();
    for (k, (n, &(number, second))) in numbers.iter().zip(at).enumerate() {
        let y = 700.0 - 14.0 * k as f32;
        let start = runs.len();
        runs.push(run_at("Plorn", 0.0, y, k as u32));
        runs.push(run_at(n, number, y, k as u32));
        runs.push(run_at("Dorn kind of the wex", second, y, k as u32));
        pieces.push(vec![
            Piece {
                x0: 0.0,
                x1: 30.0,
                start,
                end: start + 1,
            },
            Piece {
                x0: number,
                x1: second + 120.0,
                start: start + 1,
                end: start + 3,
            },
        ]);
    }
    (runs, pieces)
}

/// The steps of the look for gutters inside the pieces of [`close_pieces_moved`] for `n` lines
/// of the number `17` and the places `at(k, n)`, and what it read. `None` in a release build,
/// which does not count work.
fn gutter_steps(
    n: usize,
    at: impl Fn(usize, usize) -> (f32, f32),
) -> Option<(u64, Option<GutterRead>)> {
    let numbers = vec!["17"; n];
    let places: Vec<(f32, f32)> = (0..n).map(|k| at(k, n)).collect();
    let (runs, pieces) = close_pieces_moved(&numbers, &places);
    let before = crate::work::work_steps()?;
    let read = gutter_read(&runs, &pieces);
    Some((crate::work::work_steps()? - before, read))
}

/// The steps of the look for gutters on the region of [`close_pieces_moved`] at `BASE`
/// (1cb19baa, a look from each gap at the gaps of a near left end, with no look at a gap a look
/// before had matched): thirteen a line for one thousand and four thousand lines, in each shape
/// below. The look is bounded by twice that.
const GUTTER_BASE_STEPS: u64 = 13;

/// The look for gutters inside pieces costs work in line with the lines when the gaps share
/// one end, though each is of another width, so no two gaps are one stretch. Bounds derived
/// from the code before the run, for `n` lines of a label, a number and a label of five words:
/// each run is a step (3 a line); the word gap of a line takes its gaps, two between the runs
/// and four inside the label, and its runs (9); the gaps are put in order (2) and so are the
/// ends of the runs (3). The stretches are put in groups, a step each and two more for each
/// stretch alone at its left end. A look at a stretch takes a step for each group near it, and
/// as many marks when it is a gutter; the cut then takes a step for each group and for each
/// stretch of a marked group.
/// - Values set flush left (each number ends at 112) before labels that start anywhere from
///   113 to 125: the gaps after the first labels are one stretch, each gap after a number is a
///   stretch of the group of 112. Groups `n + 1` steps and 2 for the first stretch, alone at its
///   left end; a look meets the one group of 112 (a step and a mark at most, `2n`); the cut
///   takes the two groups and at most the `n` stretches of 112. At most `21n + 6` steps.
/// - Values set flush right with ends a little apart (each number ends at 112 + k / n) before
///   labels at 126: the gaps after the first labels share their left end, each gap after a
///   number is alone at its left end and shares its right end with the others. Groups `n` steps
///   for the first gaps, `3n` for the others; each look meets the one group of 126 (a step and a
///   mark, `2n`); the cut takes the two groups and the `n` stretches of 126. `24n + 2` steps.
///
/// Both are within twice the work of the look at `BASE` ([`GUTTER_BASE_STEPS`]), and both are
/// read whole at four thousand lines.
#[test]
fn the_look_for_gutters_costs_work_in_line_with_the_lines_of_mixed_widths() {
    let flush_left = |k: usize, n: usize| (100.0, 113.0 + 12.0 * k as f32 / n as f32);
    let flush_right = |k: usize, n: usize| (100.0 + k as f32 / n as f32, 126.0);
    for n in [1_000usize, 4_000] {
        let nn = n as u64;
        let Some((left, left_read)) = gutter_steps(n, flush_left) else {
            // A release build does not count work.
            return;
        };
        assert!(
            left <= 21 * nn + 6,
            "flush left: {left} steps for {n} lines"
        );
        assert_ne!(
            left_read,
            Some(GutterRead::Stopped),
            "flush left, {n} lines"
        );
        let Some((right, right_read)) = gutter_steps(n, flush_right) else {
            return;
        };
        assert!(
            right <= 24 * nn + 2,
            "flush right: {right} steps for {n} lines"
        );
        assert_eq!(
            right_read,
            Some(GutterRead::Cut(vec![vec![1, 1, 1]; n])),
            "flush right, {n} lines"
        );
        for steps in [left, right] {
            assert!(
                steps <= 2 * GUTTER_BASE_STEPS * nn,
                "{steps} steps for {n} lines"
            );
        }
    }
}

/// A column jittered at both ends (numbers that end anywhere from 112 to 113 before labels
/// that start anywhere from 126 to 127, in another order): no two gaps after the numbers share
/// an end, so each look meets every group, `n` steps, and the looks take `n * n` steps. The
/// bound of [`super::grid::GUTTER_WORK`] steps a gap (two gaps a line) holds them while
/// `n * n <= 2n * GUTTER_WORK`: a hundred lines (10,000 steps against 12,800) are cut, a
/// hundred and forty (19,600 against 17,920) stop and are kept as laid out, and so do four
/// thousand. A bound under fifty stops the hundred lines, one of seventy or more reads the
/// hundred and forty.
#[test]
fn a_column_jittered_at_both_ends_is_looked_at_up_to_the_bound() {
    let jittered = |k: usize, n: usize| {
        let second = ((k * 7919) % n) as f32 / n as f32;
        (100.0 + k as f32 / n as f32, 126.0 + second)
    };
    let read = |n: usize| {
        let numbers = vec!["17"; n];
        let places: Vec<(f32, f32)> = (0..n).map(|k| jittered(k, n)).collect();
        let (runs, pieces) = close_pieces_moved(&numbers, &places);
        gutter_read(&runs, &pieces)
    };
    assert_eq!(read(100), Some(GutterRead::Cut(vec![vec![1, 1, 1]; 100])));
    assert_eq!(read(140), Some(GutterRead::Stopped));
    assert_eq!(read(4_000), Some(GutterRead::Stopped));
}

/// Lines of a label, a number ending at 100 and a word starting `seconds[k]` after it (the
/// number and the word in one piece), one line for each entry, in the order `order` gives.
/// The number of runs of each piece of each line, by the line's place in `seconds`.
fn gutter_cut_in_order(seconds: &[f32], order: &[usize]) -> Vec<Vec<usize>> {
    let mut runs = Vec::new();
    let mut pieces = Vec::new();
    for &k in order {
        let y = 700.0 - 14.0 * k as f32;
        let start = runs.len();
        runs.push(run_at("Plorn", 0.0, y, k as u32));
        runs.push(run_at("17", 88.0, y, k as u32));
        runs.push(run_at("Dorn", 100.0 + seconds[k], y, k as u32));
        pieces.push(vec![
            Piece {
                x0: 0.0,
                x1: 30.0,
                start,
                end: start + 1,
            },
            Piece {
                x0: 88.0,
                x1: 124.0 + seconds[k],
                start: start + 1,
                end: start + 3,
            },
        ]);
    }
    let cut = match super::grid::cut_at_gutters(&runs, &pieces) {
        Some(super::grid::Gutters::Cut(cut)) => cut,
        None => pieces.clone(),
        other => panic!("{other:?}"),
    };
    let mut out = vec![Vec::new(); seconds.len()];
    for (at, &k) in order.iter().enumerate() {
        out[k] = cut[at].iter().map(|p| p.end - p.start).collect();
    }
    out
}

/// Which gaps inside pieces are cut does not depend on the order of the lines: gaps of 5, 10
/// and three of 17.5 points after numbers that end at one place (the reviewer's case of 1, 2
/// and 3.5, five times as wide, so that every gap is wider than a word space at size 10). The
/// line with the gap of 5 matches only the line with the gap of 10; the others match each
/// other. In the given order, reversed, and shuffled (the line with the gap of 10 first), the
/// cells are the same, and the lines of 17.5 are cut.
#[test]
fn the_gutters_inside_pieces_do_not_depend_on_the_order_of_the_lines() {
    let seconds = [5.0, 10.0, 17.5, 17.5, 17.5];
    let given = gutter_cut_in_order(&seconds, &[0, 1, 2, 3, 4]);
    assert_eq!(given[2], [1, 1, 1], "{given:?}");
    for order in [[4, 3, 2, 1, 0], [1, 0, 2, 3, 4], [3, 1, 4, 0, 2]] {
        assert_eq!(gutter_cut_in_order(&seconds, &order), given, "{order:?}");
    }
}

/// A long column of numbers before labels that start a little apart (labels drawn with a small
/// jitter) after numbers that end at one place: each gap is a stretch of its own, and every
/// stretch matches all the others. The stretches share their left end, so they are one group,
/// and a hundred lines are looked at whole and cut.
#[test]
fn a_long_column_of_values_ending_a_little_apart_is_looked_at_whole() {
    let n = 100;
    let numbers = vec!["17"; n];
    // The second labels start 13.5 to 14.5 after the numbers' end, in a hundred steps.
    let seconds: Vec<f32> = (0..n).map(|k| 125.5 + k as f32 / n as f32).collect();
    let (runs, pieces) = close_pieces_each(&numbers, &seconds);
    assert_eq!(
        gutter_read(&runs, &pieces),
        Some(GutterRead::Cut(vec![vec![1, 1, 1]; n]))
    );
}

/// Heads of three columns over their own boxes (size 10): a head of three lines at 0, heads of
/// two lines at 100 and 200, lines 12 apart from 700, and three boxes with their left edges
/// `shift` sizes left of the heads and their tops `gap` sizes under the last line. The rows of
/// the region read as a grid, each row's cells as text.
fn heads_over_boxes(shift: f32, gap: f32) -> Result<Vec<Vec<String>>, &'static str> {
    heads_over_boxes_stepped(shift, gap, 0.0)
}

/// [`heads_over_boxes`] with the top of the last box `step` sizes lower than the others.
fn heads_over_boxes_stepped(
    shift: f32,
    gap: f32,
    step: f32,
) -> Result<Vec<Vec<String>>, &'static str> {
    heads_over_boxes_with(shift, gap, step, None, 0)
}

/// [`heads_over_boxes_stepped`] with a row `Part one | Year end | Code` at the boxes' left
/// edges `above` sizes over the heads' first line, if any, and `more` boxes under each box at
/// its left edge, each a point lower than the one before.
fn heads_over_boxes_with(
    shift: f32,
    gap: f32,
    step: f32,
    above: Option<f32>,
    more: usize,
) -> Result<Vec<Vec<String>>, &'static str> {
    let mut lines: Vec<Vec<(&str, f32, f32, bool)>> = Vec::new();
    if let Some(d) = above {
        let y = 700.0 + d * 10.0;
        lines.push(vec![
            ("Part one", 0.0, y, false),
            ("Year end", 100.0, y, false),
            ("Code", 200.0, y, false),
        ]);
    }
    lines.extend(vec![
        vec![
            ("Plim", 0.0, 700.0, false),
            ("Wex dorn", 100.0, 700.0, false),
            ("Vell", 200.0, 700.0, false),
        ],
        vec![
            ("gorm", 0.0, 688.0, false),
            ("of the tolt", 100.0, 688.0, false),
            ("quib set", 200.0, 688.0, false),
        ],
        vec![("zarn", 0.0, 676.0, false)],
    ]);
    let refs: Vec<&[(&str, f32, f32, bool)]> = lines.iter().map(Vec::as_slice).collect();
    let (runs, pieces) = grid_input(&refs);
    let (x, top) = (-shift * 10.0, 676.0 - gap * 10.0);
    let mut boxes = vec![
        [x, top - 96.0, x + 60.0, top],
        [x + 100.0, top - 96.0, x + 180.0, top],
        [x + 200.0, top - 96.0, x + 280.0, top - step * 10.0],
    ];
    for k in 0..more {
        let t = top - 97.0 - k as f32;
        for e in [x, x + 100.0, x + 200.0] {
            boxes.push([e, t - 10.0, e + 60.0, t]);
        }
    }
    let around = super::grid::Around {
        boxes: &boxes,
        ..Default::default()
    };
    super::grid::grid_cells_with(&runs, &pieces, around, 3, false).map(|t| {
        t.rows
            .iter()
            .map(|r| {
                r.iter()
                    .map(|c| {
                        c.runs
                            .iter()
                            .map(|&i| runs[i].text.trim())
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .collect()
            })
            .collect()
    })
}

/// A stack of head lines over its own drawn box is one cell, the head of that box: the band of
/// stacks is one row. The head starts at its box's left edge within `HEAD_EDGE` sizes (0.2
/// sizes off: a head; 0.3 off: no head, the lines are rows of their own and too few for a
/// table), and the boxes start within `HEAD_GAP` sizes under the band (1.9: the heads' boxes,
/// 2.1: no head).
#[test]
fn a_stack_of_heads_over_its_own_box_is_one_cell() {
    let head = vec![vec![
        "Plim gorm zarn".to_string(),
        "Wex dorn of the tolt".to_string(),
        "Vell quib set".to_string(),
    ]];
    assert_eq!(heads_over_boxes(0.0, 1.0), Ok(head.clone()));
    assert_eq!(heads_over_boxes(0.2, 1.0), Ok(head.clone()));
    assert_eq!(heads_over_boxes(-0.2, 1.0), Ok(head.clone()));
    assert!(heads_over_boxes(0.3, 1.0).is_err());
    assert!(heads_over_boxes(-0.3, 1.0).is_err());
    assert_eq!(heads_over_boxes(0.0, 1.9), Ok(head));
    assert!(heads_over_boxes(0.0, 2.1).is_err());
}

/// Going up from the boxes, the band of head stacks ends at the first gap between its lines
/// wider than `HEAD_GAP` sizes: a row at the boxes' left edges five line pitches (6 sizes) or
/// 2.1 sizes over the heads is a row of its own, not glued to the heads; 1.9 sizes over them,
/// it goes on in them (the heads' own lines stand 1.2 sizes apart).
#[test]
fn a_row_far_over_head_stacks_is_no_line_of_the_heads() {
    let row = || {
        vec![
            "Part one".to_string(),
            "Year end".to_string(),
            "Code".to_string(),
        ]
    };
    let heads = || {
        vec![
            "Plim gorm zarn".to_string(),
            "Wex dorn of the tolt".to_string(),
            "Vell quib set".to_string(),
        ]
    };
    for above in [6.0, 2.1] {
        assert_eq!(
            heads_over_boxes_with(0.0, 1.0, 0.0, Some(above), 0),
            Ok(vec![row(), heads()]),
            "{above}"
        );
    }
    assert_eq!(
        heads_over_boxes_with(0.0, 1.0, 0.0, Some(1.9), 0),
        Ok(vec![vec![
            "Part one Plim gorm zarn".to_string(),
            "Year end Wex dorn of the tolt".to_string(),
            "Code Vell quib set".to_string(),
        ]])
    );
}

/// The look for a band of head stacks takes a step for each piece and one for each box at its
/// left edge, at most `HEAD_WORK` steps for each piece of the region: the seven pieces of the
/// heads over columns of forty-one boxes each are read (`7 * 42` steps), over columns of a
/// hundred and one each the look stops and says so (`7 * 102`, over `7 * 64`).
#[test]
fn the_look_for_head_stacks_stops_at_its_work_bound() {
    let head = vec![vec![
        "Plim gorm zarn".to_string(),
        "Wex dorn of the tolt".to_string(),
        "Vell quib set".to_string(),
    ]];
    assert_eq!(heads_over_boxes_with(0.0, 1.0, 0.0, None, 40), Ok(head));
    assert_eq!(
        heads_over_boxes_with(0.0, 1.0, 0.0, None, 100),
        Err(super::HEADS_STOPPED)
    );
}

/// The heads of three columns over their own boxes (size 10, lines 12 apart, as in
/// [`heads_over_boxes`]) with a change of style inside each head: `bold first` sets each
/// head's first line in bold, `number` puts a bold box number (`1`, `2`, `3`) in front of the
/// first line in the same piece, `small last` sets each head's last line at size 8, `italic
/// last` sets it in italics. The rows of the region as text.
fn styled_heads(style: &str) -> Result<Vec<Vec<String>>, &'static str> {
    let heads: [(f32, &[&str]); 3] = [
        (0.0, &["Plim", "gorm", "zarn"]),
        (100.0, &["Wex dorn", "of the tolt"]),
        (200.0, &["Vell", "quib set"]),
    ];
    let mut runs: Vec<TextRun> = Vec::new();
    for k in 0..3usize {
        let y = 700.0 - 12.0 * k as f32;
        for (n, (x, lines)) in heads.iter().enumerate() {
            let Some(text) = lines.get(k) else {
                continue;
            };
            let last = k + 1 == lines.len();
            let mut at = *x;
            if style == "number" && k == 0 {
                let mut r = run_at(&format!("{}", n + 1), at, y, k as u32);
                r.bold = true;
                runs.push(r);
                at += 9.0;
            }
            let mut r = run_at(text, at, y, k as u32);
            r.bold = style == "bold first" && k == 0;
            if style == "small last" && last {
                r.size = 8.0;
            }
            r.italic = style == "italic last" && last;
            runs.push(r);
        }
    }
    let mut pieces: Vec<Vec<Piece>> = Vec::new();
    let mut start = 0;
    while start < runs.len() {
        let end = start
            + runs[start..]
                .iter()
                .take_while(|r| r.line == runs[start].line)
                .count();
        pieces.push(pieces_of(&runs, start, end));
        start = end;
    }
    let top = 666.0;
    let boxes = [
        [0.0, top - 96.0, 60.0, top],
        [100.0, top - 96.0, 180.0, top],
        [200.0, top - 96.0, 280.0, top],
    ];
    let around = super::grid::Around {
        boxes: &boxes,
        ..Default::default()
    };
    super::grid::grid_cells_with(&runs, &pieces, around, 3, false).map(|t| {
        t.rows
            .iter()
            .map(|r| {
                r.iter()
                    .map(|c| {
                        let mut ids = c.runs.clone();
                        ids.sort_unstable();
                        ids.iter()
                            .map(|&i| runs[i].text.trim())
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .collect()
            })
            .collect()
    })
}

/// A head whose lines change style (a bold first line, a bold box number in front, a smaller or
/// italic last line) is still one head over its box: the band of head stacks reads one row,
/// each head one cell.
#[test]
fn heads_whose_lines_change_style_stay_one_row() {
    for (style, first) in [
        ("bold first", ["Plim", "Wex dorn", "Vell"]),
        ("number", ["1 Plim", "2 Wex dorn", "3 Vell"]),
        ("small last", ["Plim", "Wex dorn", "Vell"]),
        ("italic last", ["Plim", "Wex dorn", "Vell"]),
    ] {
        let head = vec![vec![
            format!("{} gorm zarn", first[0]),
            format!("{} of the tolt", first[1]),
            format!("{} quib set", first[2]),
        ]];
        assert_eq!(styled_heads(style), Ok(head), "{style}");
    }
}

/// A line over the heads whose boxes leave the row of the heads' boxes (its first piece over a
/// small box drawn between it and the heads) ends the band above it instead of voiding it: the
/// line is a row of its own, and the heads under it are still one head row.
#[test]
fn a_line_over_another_row_of_boxes_ends_the_band_above_it() {
    let lines: Vec<Vec<(&str, f32, f32, bool)>> = vec![
        vec![
            ("Part one", 0.0, 712.0, false),
            ("Year end", 100.0, 712.0, false),
            ("Code", 200.0, 712.0, false),
        ],
        vec![
            ("Plim", 0.0, 700.0, false),
            ("Wex dorn", 100.0, 700.0, false),
            ("Vell", 200.0, 700.0, false),
        ],
        vec![
            ("gorm", 0.0, 688.0, false),
            ("of the tolt", 100.0, 688.0, false),
            ("quib set", 200.0, 688.0, false),
        ],
        vec![("zarn", 0.0, 676.0, false)],
    ];
    let refs: Vec<&[(&str, f32, f32, bool)]> = lines.iter().map(Vec::as_slice).collect();
    let (runs, pieces) = grid_input(&refs);
    let top = 666.0;
    // A small box under `Part one`, over the heads' first line.
    let boxes = [
        [0.0, top - 96.0, 60.0, top],
        [100.0, top - 96.0, 180.0, top],
        [200.0, top - 96.0, 280.0, top],
        [0.0, 706.0, 60.0, 708.0],
    ];
    let around = super::grid::Around {
        boxes: &boxes,
        ..Default::default()
    };
    let read = super::grid::grid_cells_with(&runs, &pieces, around, 3, false).map(|t| {
        t.rows
            .iter()
            .map(|r| {
                r.iter()
                    .map(|c| {
                        c.runs
                            .iter()
                            .map(|&i| runs[i].text.trim())
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .collect::<Vec<String>>()
            })
            .collect::<Vec<_>>()
    });
    assert_eq!(
        read,
        Ok(vec![
            vec![
                "Part one".to_string(),
                "Year end".to_string(),
                "Code".to_string()
            ],
            vec![
                "Plim gorm zarn".to_string(),
                "Wex dorn of the tolt".to_string(),
                "Vell quib set".to_string()
            ],
        ])
    );
}

/// The boxes under a band of head stacks are one row of boxes when their tops lie within
/// `HEAD_TOPS` sizes of each other: a box 0.2 sizes lower than the others is in the row of the
/// heads' boxes, one 0.3 sizes lower is not, and the lines are rows of their own, too few for
/// a table.
#[test]
fn the_boxes_under_head_stacks_are_one_row_within_a_share_of_the_size() {
    let head = vec![vec![
        "Plim gorm zarn".to_string(),
        "Wex dorn of the tolt".to_string(),
        "Vell quib set".to_string(),
    ]];
    assert_eq!(heads_over_boxes_stepped(0.0, 1.0, 0.2), Ok(head));
    assert!(heads_over_boxes_stepped(0.0, 1.0, 0.3).is_err());
}

/// An item table whose header holds the titles of the first two columns in one piece (`Pos.`
/// and `Article` a little apart), three item lines with their number and their name in pieces
/// of their own, and under each a detail line that starts at the name's column: the detail
/// lines have no text at the white stretch between the titles and say nothing of it, so the
/// four lines that bound it are all the lines that speak, and the header is cut there. A
/// detail line that starts left of the stretch runs across it and speaks against it: with
/// three such lines, four of seven bound it, and the stretch is unsure.
#[test]
fn a_line_with_no_text_at_a_stretch_says_nothing_of_it() {
    let read = |detail_at: f32| {
        let mut lines: Vec<Vec<(&str, f32, f32, bool)>> = vec![vec![
            ("Pos.", 0.0, 700.0, false),
            ("Article", 40.0, 700.0, false),
        ]];
        for (k, (n, name)) in [("1", "Plorn"), ("2", "Wexle"), ("3", "Gormet")]
            .into_iter()
            .enumerate()
        {
            let y = 686.0 - 28.0 * k as f32;
            lines.push(vec![(n, 10.0, y, false), (name, 40.0, y, false)]);
            lines.push(vec![("AB12C / X12Y3", detail_at, y - 14.0, false)]);
        }
        let mut runs = Vec::new();
        let mut pieces = Vec::new();
        for (k, line) in lines.iter().enumerate() {
            let start = runs.len();
            runs.extend(line.iter().map(|&(t, x, y, _)| run_at(t, x, y, k as u32)));
            // The header's titles are one piece; every other run is a piece of its own.
            pieces.push(if k == 0 {
                vec![Piece {
                    x0: 0.0,
                    x1: 82.0,
                    start,
                    end: start + 2,
                }]
            } else {
                (start..runs.len())
                    .map(|i| Piece {
                        x0: runs[i].x,
                        x1: runs[i].x + runs[i].w,
                        start: i,
                        end: i + 1,
                    })
                    .collect()
            });
        }
        gutter_read(&runs, &pieces)
    };
    let Some(GutterRead::Cut(cut)) = read(40.0) else {
        panic!("{:?}", read(40.0));
    };
    assert_eq!(cut[0], [1, 1]);
    assert_eq!(read(20.0), Some(GutterRead::Unsure));
}

/// Lines of a table of places and counts at size 10, each word of a place a run of its own:
/// `New` and the second word `gap` points apart (a word space), the count at 100.
fn places_with_word_gap(gap: f32) -> Vec<Vec<String>> {
    let second = 18.0 + gap;
    grid_rows(&[
        &[("Place", 0.0, 700.0, false), ("Count", 100.0, 700.0, false)],
        &[
            ("New", 0.0, 686.0, false),
            ("York", second, 686.0, false),
            ("12", 100.0, 686.0, false),
        ],
        &[
            ("New", 0.0, 672.0, false),
            ("Jersey", second, 672.0, false),
            ("5", 100.0, 672.0, false),
        ],
        &[
            ("New", 0.0, 658.0, false),
            ("Mexico", second, 658.0, false),
            ("7", 100.0, 658.0, false),
        ],
    ])
}

/// A gap no wider than a word space (see `WORD_SPACE`) is never a gutter, though every line
/// that has text there bounds it and the lines have too few gaps to tell their word gap: two
/// runs a word space apart stay one cell. At size 10, a gap of 3.5 (0.35 sizes) keeps
/// `New York` whole; one of 4.5 (0.45 sizes) is wider than a word space, and the three lines
/// that bound it cut it.
#[test]
fn a_word_space_between_runs_is_never_a_gutter() {
    let rows = |second: &[&str], counts: &[&str]| -> Vec<Vec<String>> {
        let mut out = vec![vec!["Place".to_string(), "Count".to_string()]];
        for (s, c) in second.iter().zip(counts) {
            out.push(vec![format!("New {s}"), c.to_string()]);
        }
        out
    };
    assert_eq!(
        places_with_word_gap(3.0),
        rows(&["York", "Jersey", "Mexico"], &["12", "5", "7"])
    );
    assert_eq!(
        places_with_word_gap(3.5),
        rows(&["York", "Jersey", "Mexico"], &["12", "5", "7"])
    );
    assert_ne!(
        places_with_word_gap(4.5),
        rows(&["York", "Jersey", "Mexico"], &["12", "5", "7"])
    );
}

/// The word space of a gap is told by the sizes of the two runs beside it (the larger), not by
/// the largest size of its line: `New` and `York` at size 10, 4.5 apart (wider than a word
/// space at size 10), are cut where the lines bound the gap, though each line ends in a count
/// set at size 14 (a word space there would be 5.6); 3.5 apart they stay one cell.
#[test]
fn a_word_space_is_told_by_the_runs_beside_the_gap() {
    let read = |gap: f32| {
        let second = 18.0 + gap;
        let lines: Vec<Vec<(&str, f32, f32, bool)>> = ["York", "Jersey", "Mexico"]
            .iter()
            .enumerate()
            .map(|(k, w)| {
                let y = 686.0 - 14.0 * k as f32;
                vec![
                    ("New", 0.0, y, false),
                    (*w, second, y, false),
                    ("12", 100.0, y, false),
                ]
            })
            .collect();
        let refs: Vec<&[(&str, f32, f32, bool)]> = lines.iter().map(Vec::as_slice).collect();
        let (mut runs, pieces) = grid_input(&refs);
        for r in runs.iter_mut().filter(|r| r.text == "12") {
            r.size = 14.0;
        }
        gutter_read(&runs, &pieces)
    };
    assert!(
        matches!(read(4.5), Some(GutterRead::Cut(_))),
        "{:?}",
        read(4.5)
    );
    assert_eq!(read(3.5), None);
}

/// A word space that lines up in a share of the lines between `GUTTER_UNSURE` and
/// `GUTTER_SHARE` keeps the region unsure, though it is never cut: three lines `New York` and
/// so on bound a gap of 3.0 at size 10 (a word space), and two lines run across it, three of
/// five. With the two lines left out the three lines bound it alone (with `Place` across it,
/// three of four): a sure word gap, one cell (see `a_word_space_between_runs_is_never_a_gutter`).
#[test]
fn a_word_space_some_lines_deny_keeps_the_region_unsure() {
    let lines: Vec<Vec<(&str, f32, f32, bool)>> = vec![
        vec![("Place", 0.0, 700.0, false), ("Count", 100.0, 700.0, false)],
        vec![
            ("New", 0.0, 686.0, false),
            ("York", 21.0, 686.0, false),
            ("12", 100.0, 686.0, false),
        ],
        vec![
            ("New", 0.0, 672.0, false),
            ("Jersey", 21.0, 672.0, false),
            ("5", 100.0, 672.0, false),
        ],
        vec![
            ("New", 0.0, 658.0, false),
            ("Mexico", 21.0, 658.0, false),
            ("7", 100.0, 658.0, false),
        ],
        vec![
            ("Old Harbourtown", 0.0, 644.0, false),
            ("3", 100.0, 644.0, false),
        ],
    ];
    let refs: Vec<&[(&str, f32, f32, bool)]> = lines.iter().map(Vec::as_slice).collect();
    let (runs, pieces) = grid_input(&refs);
    assert_eq!(gutter_read(&runs, &pieces), Some(GutterRead::Unsure));
    let (runs, pieces) = grid_input(&refs[..4]);
    assert_eq!(gutter_read(&runs, &pieces), None);
}

/// A line whose gap holds the middle of a stretch but ends far right of it (a second label
/// set 48 points after its number, against 14 in the other lines) does not bound the
/// stretch, and no text of it runs across the stretch's middle: it neither counts for the
/// stretch nor against it (see `GUTTER_SHARE`). Three lines that bound it and two such lines
/// are cut (counted against, three of five would be unsure); two lines that bound it and one
/// such line are not (counted for, three lines would make a gutter). A pin: green before.
#[test]
fn a_line_with_a_gap_elsewhere_neither_counts_for_nor_against_a_stretch() {
    let read = |bound: usize, elsewhere: usize| {
        let mut places = vec![(100.0, 126.0); bound];
        places.extend(vec![(100.0, 160.0); elsewhere]);
        let numbers = vec!["17"; places.len()];
        let (runs, pieces) = close_pieces_moved(&numbers, &places);
        gutter_read(&runs, &pieces)
    };
    let Some(GutterRead::Cut(cut)) = read(3, 2) else {
        panic!(
            "three lines that bound the stretch and two elsewhere: {:?}",
            read(3, 2)
        );
    };
    assert_eq!(cut[..3], [vec![1, 1, 1], vec![1, 1, 1], vec![1, 1, 1]]);
    assert_eq!(cut[3..], [vec![1, 2], vec![1, 2]]);
    assert_eq!(read(2, 1), None);
}
