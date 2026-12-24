// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Formula texts moved to another cell.

use formulakit::{CellPos, Dialect, analyze, anchor_of, shift};

/// `text` moved by `rows` and `cols` from the cell K20.
fn moved(text: &str, rows: i32, cols: i32) -> String {
    let from = CellPos { row: 19, col: 10 };
    let to = CellPos {
        row: from.row.checked_add_signed(rows).unwrap(),
        col: from.col.checked_add_signed(cols).unwrap(),
    };
    shift(text, from, to).unwrap_or_else(|| panic!("{text} was not moved"))
}

#[track_caller]
fn down_and_right(cases: &[(&str, &str)]) {
    for (text, want) in cases {
        assert_eq!(moved(text, 1, 2), *want, "{text}");
        // No distance changes nothing.
        assert_eq!(moved(text, 0, 0), *text);
    }
}

#[test]
fn relative_parts_move_and_absolute_parts_stay() {
    down_and_right(&[
        ("A1", "C2"),
        ("$A1+A$1+$A$1", "$A2+C$1+$A$1"),
        ("SUM(A1:B5,$A$1:B5)", "SUM(C2:D6,$A$1:D6)"),
        ("A1 : B5", "C2 : D6"),
        ("-A1%^2&B2", "-C2%^2&D3"),
        ("A1#", "C2#"),
        ("B2 (C3)", "D3 (E4)"),
        ("Z9+AZ9+ZZ9", "AB10+BB10+AAB10"),
        ("A1:INDEX(B1:B9,2)", "C2:INDEX(D2:D10,2)"),
        ("{1,2;3,4}*A1", "{1,2;3,4}*C2"),
    ]);
}

#[test]
fn whole_rows_and_columns_move() {
    down_and_right(&[
        ("SUM(A:A)", "SUM(C:C)"),
        ("SUM($A:B)", "SUM($A:D)"),
        ("SUM(3:5)", "SUM(4:6)"),
        ("SUM($3:5)", "SUM($3:6)"),
        ("SUM('Q1'!A:B)", "SUM('Q1'!C:D)"),
        ("SUM(Data!3:5)", "SUM(Data!4:6)"),
    ]);
}

#[test]
fn sheet_names_that_look_like_cells_stay() {
    down_and_right(&[
        ("'Q1'!B2*2", "'Q1'!D3*2"),
        ("Q1!B2*2", "Q1!D3*2"),
        ("'Bob''s Q1'!B2", "'Bob''s Q1'!D3"),
        ("'Plan A1:B2 (C3)'!B2", "'Plan A1:B2 (C3)'!D3"),
        ("'say \"A1'!B2&\"B2\"", "'say \"A1'!D3&\"B2\""),
        ("'[Book.xlsx]Q1'!B2", "'[Book.xlsx]Q1'!D3"),
        ("[1]Q1!B2", "[1]Q1!D3"),
        ("[1]Q1:Q4!B2", "[1]Q1:Q4!D3"),
        ("SUM('Q1:Q4'!B2)", "SUM('Q1:Q4'!D3)"),
        ("SUM(Q1:Q4!B2:B5)", "SUM(Q1:Q4!D3:D6)"),
        ("SUM(Q1:'Q 4'!B2)", "SUM(Q1:'Q 4'!D3)"),
        ("Q1!A1:Q4!B2", "Q1!C2:Q4!D3"),
        ("Übersicht1!B2+ÜA1", "Übersicht1!D3+ÜA1"),
        ("2024!B2", "2024!D3"),
    ]);
}

#[test]
fn text_functions_names_and_columns_of_tables_stay() {
    down_and_right(&[
        ("LOG10(A1)+ATAN2(A1,B1)", "LOG10(C2)+ATAN2(C2,D2)"),
        ("A1:LOG10(B1)", "C2:LOG10(D2)"),
        (
            "\"A1\"&A1&\"say \"\"B2\"\"\"",
            "\"A1\"&C2&\"say \"\"B2\"\"\"",
        ),
        ("Table1[Q1]+A1", "Table1[Q1]+C2"),
        ("Q1[A1]", "Q1[A1]"),
        (
            "SUM(Sales[[#This Row],[Q1]:[Q4]])*A1",
            "SUM(Sales[[#This Row],[Q1]:[Q4]])*C2",
        ),
        ("Sales[It'[em'] B2]+A1", "Sales[It'[em'] B2]+C2"),
        ("Sales[Bob''s A1]+A1", "Sales[Bob''s A1]+C2"),
        ("tax.A1+rate_B2+_xlpm.x1", "tax.A1+rate_B2+_xlpm.x1"),
        // Past the last column and the last row: names, not cells.
        ("XFE1+A1048577+ABCD1", "XFE1+A1048577+ABCD1"),
        ("1.5E3+1E5+10", "1.5E3+1E5+10"),
        ("IF(TRUE,#N/A,#REF!)", "IF(TRUE,#N/A,#REF!)"),
    ]);
}

#[test]
fn a_reference_that_leaves_the_sheet_is_an_error() {
    assert_eq!(moved("A2", -1, 0), "A1");
    assert_eq!(moved("A1", -1, 0), "#REF!");
    assert_eq!(moved("B1", 0, -1), "A1");
    assert_eq!(moved("A1", 0, -1), "#REF!");
    assert_eq!(moved("'Q1'!A1*2", -1, 0), "'Q1'!#REF!*2");
    assert_eq!(moved("SUM(A1:B9)", -1, 0), "SUM(#REF!)");
    assert_eq!(moved("SUM(1:3)+SUM(A:B)", -1, 0), "SUM(#REF!)+SUM(A:B)");
    assert_eq!(moved("SUM(A:B)", 0, -1), "SUM(#REF!)");
    assert_eq!(moved("XFC1048575", 1, 1), "XFD1048576");
    assert_eq!(moved("XFD1", 0, 1), "#REF!");
    assert_eq!(moved("A1048576", 1, 0), "#REF!");
    assert_eq!(moved("$XFD$1048576", 1, 1), "$XFD$1048576");
}

#[test]
fn an_open_quote_or_bracket_is_not_moved() {
    let (from, to) = (CellPos { row: 0, col: 0 }, CellPos { row: 1, col: 0 });
    for text in [
        "\"A1",
        "'Q1!A1",
        "Table1[A1",
        "T[[a],[b]",
        "T[a']",
        "\"a\"\"",
    ] {
        assert_eq!(shift(text, from, to), None, "{text}");
    }
    assert_eq!(shift("", from, to).as_deref(), Some(""));
}

#[test]
fn a_moved_text_reads_the_moved_cells() {
    let at = CellPos { row: 20, col: 10 };
    let text = moved("SUM('Q1:Q4'!B2:B5)+'Q1'!B2+Sales[Q1]", 1, 0);
    let read = analyze(&text, Dialect::Excel, at).unwrap();
    let anchors: Vec<String> = read.refs.iter().map(|r| anchor_of("Main", r)).collect();
    assert_eq!(anchors[0], "'Q1:Q4'!B3:B6", "{anchors:?}");
    assert_eq!(anchors[1], "'Q1'!B3", "{anchors:?}");
}
