// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Data tables in the neutral walk: spans and their clamps, header rows and the header
//! column, sort keys, hidden cells and rows, ids, cell blocks, and the bounds.

use htmlparts::{
    Caps, ControlMap, HBlock, HCell, HInline, HTable, Tree, WalkOptions, Walked, hidden,
    parse_html, parse_page, walk, work_steps,
};

fn tree(html: &str) -> Tree {
    parse_html(html, &Caps::default(), &mut || true).tree
}

fn walked_with(t: &Tree, caps: &Caps) -> Walked {
    let h = hidden(t, &[], &|_| false);
    walk(
        t,
        &h,
        &ControlMap::default(),
        &WalkOptions::default(),
        caps,
        &mut || true,
    )
}

fn blocks(html: &str) -> Vec<HBlock> {
    walked_with(&tree(html), &Caps::default()).blocks
}

fn tables_in(b: &[HBlock]) -> Vec<HTable> {
    b.iter()
        .filter_map(|b| match b {
            HBlock::Table(t) => Some(t.clone()),
            _ => None,
        })
        .collect()
}

/// The only table of the page.
fn table(html: &str) -> HTable {
    table_with(html, &Caps::default())
}

fn table_with(html: &str, caps: &Caps) -> HTable {
    let b = walked_with(&tree(html), caps).blocks;
    let mut t = tables_in(&b);
    assert_eq!(t.len(), 1, "{b:?}");
    t.remove(0)
}

fn text(inlines: &[HInline]) -> String {
    let mut out = String::new();
    for i in inlines {
        match i {
            HInline::Text { text, .. } => out.push_str(text),
            HInline::Break => out.push('|'),
            HInline::Link { inlines, .. } => out.push_str(&text(inlines)),
            HInline::Id(v) => out.push_str(&format!("#{v}")),
            HInline::Picture(_) => out.push_str("[picture]"),
            HInline::Math { text, .. } => out.push_str(text),
            HInline::Control(r) => out.push_str(&format!("[control {}]", r.0)),
        }
    }
    out
}

/// Each row as its cells' text, a cell's spans after it when they are not 1.
fn grid(t: &HTable) -> Vec<Vec<String>> {
    t.rows
        .iter()
        .map(|r| r.iter().map(cell).collect())
        .collect()
}

fn cell(c: &HCell) -> String {
    let mut s = text(&c.inlines);
    if c.row_span != 1 || c.col_span != 1 {
        s.push_str(&format!(" {}x{}", c.row_span, c.col_span));
    }
    s
}

fn rows(spec: &[&[&str]]) -> Vec<Vec<String>> {
    spec.iter()
        .map(|r| r.iter().map(|c| (*c).to_owned()).collect())
        .collect()
}

#[test]
fn spans_are_kept() {
    let t = table(
        "<table><tr><td rowspan=2>a</td><td colspan=2>b</td></tr>\
         <tr><td>c</td><td>d</td></tr></table>",
    );
    assert_eq!(grid(&t), rows(&[&["a 2x1", "b 1x2"], &["c", "d"]]));
    // rowspan=0 spans to the end of its row group, not into the next one.
    let t = table(
        "<table><tbody><tr><td rowspan=0>a</td><td>b</td></tr><tr><td>c</td></tr>\
         <tr><td>d</td></tr></tbody><tbody><tr><td>e</td><td>f</td></tr></tbody></table>",
    );
    assert_eq!(
        grid(&t),
        rows(&[&["a 3x1", "b"], &["c"], &["d"], &["e", "f"]])
    );
    // colspan=0 counts as 1; a rowspan past the end of its group ends there; values that
    // are not numbers, negative ones and empty ones are 1; digits with text after them are
    // read up to the text.
    let t = table(
        "<table><tbody><tr><td colspan=0>a</td><td rowspan=5>b</td><td colspan=-2>c</td>\
         <td rowspan=x colspan=\"\">d</td><td colspan=\" 2px\">e</td><td>z</td></tr>\
         <tr><td>f</td></tr></tbody><tbody><tr><td>g</td></tr></tbody></table>",
    );
    assert_eq!(
        grid(&t),
        rows(&[&["a", "b 2x1", "c", "d", "e 1x2", "z"], &["f"], &["g"]])
    );
    // A span past the last column any cell starts in ends there: no column is made up.
    let t = table(
        "<table><tr><td>a</td><td colspan=5>b</td></tr><tr><td>c</td><td>d</td><td>e</td></tr></table>",
    );
    assert_eq!(grid(&t), rows(&[&["a", "b 1x2"], &["c", "d", "e"]]));
    // Rows directly in a table (XHTML has no implicit tbody) are one row group.
    let (parsed, _) = parse_page(
        "<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><table>\
         <tr><td rowspan=\"0\">a</td><td>b</td></tr><tr><td>c</td></tr></table></body></html>",
        true,
        &Caps::default(),
        &mut || true,
    );
    let b = walked_with(&parsed.tree, &Caps::default()).blocks;
    assert_eq!(grid(&tables_in(&b)[0]), rows(&[&["a 2x1", "b"], &["c"]]));
}

#[test]
fn ragged_rows_keep_their_cells_in_their_columns() {
    let t = table(
        "<table><tr><th>A</th><th>B</th><th>C</th></tr><tr><td>1</td></tr>\
         <tr><td>x</td><td>y</td><td>z</td></tr></table>",
    );
    assert_eq!(
        grid(&t),
        rows(&[&["A", "B", "C"], &["1"], &["x", "y", "z"]])
    );
}

#[test]
fn span_clamps_both_ways() {
    let wide = |span: &str, caps: &Caps| {
        let cells = "<td>c</td>".repeat(1100);
        let t = table_with(
            &format!("<table><tr><td colspan={span}>a</td><td>b</td></tr><tr>{cells}</tr></table>"),
            caps,
        );
        t.rows[0][0].col_span
    };
    let d = Caps::default();
    assert_eq!(d.max_col_span, 1_000);
    assert_eq!(d.max_row_span, 65_534);
    assert_eq!(wide("1000", &d), 1000);
    assert_eq!(wide("1001", &d), 1000);
    assert_eq!(wide("99999999999999999999", &d), 1000);
    // The cap moves both ways: lower clamps more, higher keeps more.
    let low = Caps {
        max_col_span: 3,
        ..Caps::default()
    };
    assert_eq!(wide("4", &low), 3);
    assert_eq!(wide("3", &low), 3);
    let high = Caps {
        max_col_span: 2_000,
        ..Caps::default()
    };
    assert_eq!(wide("1001", &high), 1001);

    let tall = |span: &str, n: usize, caps: &Caps| {
        let more = "<tr><td>r</td></tr>".repeat(n);
        let t = table_with(
            &format!("<table><tr><td rowspan={span}>a</td><td>b</td></tr>{more}</table>"),
            caps,
        );
        t.rows[0][0].row_span
    };
    let low = Caps {
        max_row_span: 2,
        ..Caps::default()
    };
    assert_eq!(tall("3", 5, &low), 2);
    assert_eq!(tall("2", 5, &low), 2);
    // rowspan=0 is not a large span: it runs to the end of the group.
    assert_eq!(tall("0", 5, &low), 6);
    let high = Caps {
        max_row_span: 70_000,
        ..Caps::default()
    };
    assert_eq!(tall("65535", 65_600, &high), 65_535);
    assert_eq!(tall("65535", 65_600, &d), 65_534);
    assert_eq!(tall("65534", 65_600, &d), 65_534);
    assert_eq!(tall("99999999999999999999999", 65_600, &d), 65_534);
}

#[test]
fn a_70000_row_table_is_kept_whole() {
    let body: String = (0..70_000)
        .map(|i| format!("<tr><td>{i}</td><td>x</td></tr>"))
        .collect();
    let t = table(&format!("<table>{body}</table>"));
    assert_eq!(t.rows.len(), 70_000);
    assert_eq!(text(&t.rows[69_999][0].inlines), "69999");
    assert_eq!(text(&t.rows[0][1].inlines), "x");
}

#[test]
fn header_rows_from_thead_else_leading_th_rows() {
    let t = table(
        "<table><thead><tr><td>A</td></tr><tr><th>B</th></tr></thead>\
         <tbody><tr><th>x</th></tr></tbody></table>",
    );
    assert_eq!(t.header_rows, 2);
    let t = table(
        "<table><tr><th>A</th><th>B</th></tr><tr><th>a</th><th>b</th></tr>\
         <tr><th>x</th><td>1</td></tr></table>",
    );
    assert_eq!(t.header_rows, 2);
    let t = table("<table><tr><th>A</th><td>B</td></tr><tr><td>x</td></tr></table>");
    assert_eq!(t.header_rows, 0);
    // A thead after the body is shown first, as a browser does; a tfoot always last.
    let t = table(
        "<table><tfoot><tr><td>F</td></tr></tfoot><tbody><tr><td>x</td></tr></tbody>\
         <thead><tr><td>H</td></tr></thead></table>",
    );
    assert_eq!(grid(&t), rows(&[&["H"], &["x"], &["F"]]));
    assert_eq!(t.header_rows, 1);
    // As CSS shows them: only the first tfoot goes last, later ones stay where they are.
    let t = table(
        "<table><tfoot><tr><th>F1</th></tr></tfoot><tbody><tr><td>B</td></tr></tbody>\
         <tfoot><tr><td>F2</td></tr></tfoot><tbody><tr><td>C</td></tr></tbody></table>",
    );
    assert_eq!(grid(&t), rows(&[&["B"], &["F2"], &["C"], &["F1"]]));
    // An empty thead gives no header rows; the th rule applies.
    let t = table(
        "<table><thead></thead><tbody><tr><th>A</th></tr><tr><td>x</td></tr></tbody></table>",
    );
    assert_eq!(t.header_rows, 1);
    // A header-only table: every row is a header row.
    let t = table("<table><tr><th>A</th><th>B</th></tr></table>");
    assert_eq!(t.header_rows, 1);
    assert_eq!(t.rows.len(), 1);
    assert!(!t.header_column);
}

#[test]
fn header_column_when_every_body_row_starts_with_th() {
    let t = table(
        "<table><tr><th>N</th><th>V</th></tr><tr><th>a</th><td>1</td></tr>\
         <tr><td scope=row>b</td><td>2</td></tr></table>",
    );
    assert_eq!(t.header_rows, 1);
    assert!(t.header_column);
    let t = table(
        "<table><tr><th>N</th><th>V</th></tr><tr><th>a</th><td>1</td></tr>\
         <tr><td>b</td><td>2</td></tr></table>",
    );
    assert!(!t.header_column);
    // A header cell spanning rows starts the rows it covers.
    let t = table(
        "<table><thead><tr><td>N</td><td>V</td></tr></thead>\
         <tr><th rowspan=2>a</th><td>1</td></tr><tr><td>2</td></tr></table>",
    );
    assert!(t.header_column);
    // A header-row th spanning into the body does not start the body rows.
    let t = table("<table><tr><th rowspan=2>H</th><th>A</th></tr><tr><td>1</td></tr></table>");
    assert_eq!(t.header_rows, 1);
    assert!(!t.header_column);
    // A hidden header cell keeps its slot but is no header column.
    let t =
        table("<table><tr><th>N</th><th>V</th></tr><tr><th hidden>a</th><td>1</td></tr></table>");
    assert_eq!(t.header_rows, 1);
    assert!(!t.header_column);
}

#[test]
fn sort_value_differences_are_counted_per_column() {
    let t = table(
        "<table><tr><th>Name</th><th>Born</th><th>Size</th></tr>\
         <tr><td data-sort-value=\"Smith, A\">A Smith</td><td data-sort-value=\"1900-01-02\">2 Jan 1900</td><td data-sort-value=5>5</td></tr>\
         <tr><td data-sort-value=\"Brown, B\">B Brown</td><td><data value=\"1901-03-04\">4 Mar 1901</data></td><td>7</td></tr></table>",
    );
    assert_eq!(t.sort_keys, vec![(0, 2), (1, 2)]);
    // The data value is a sort key: it is not written into the cell.
    assert_eq!(text(&t.rows[2][1].inlines), "4 Mar 1901");
    // The column is the grid column: a rowspan above and a colspan before shift it.
    let t = table(
        "<table><tr><td rowspan=2>a</td><td colspan=2>b</td><td>c</td></tr>\
         <tr><td>d</td><td>e</td><td data-sort-value=k>f</td></tr></table>",
    );
    assert_eq!(t.sort_keys, vec![(3, 1)]);
    // Outside a table a data value stays in the text.
    let b = blocks("<p><data value=\"1901\">four</data></p>");
    assert!(format!("{b:?}").contains("(1901)"), "{b:?}");
}

/// The shape of a Wikipedia list (MediaWiki's sort templates): the sort value stands on an
/// element inside the cell, not on the cell, as a `data` value does.
#[test]
fn sort_value_on_an_element_inside_the_cell_counts() {
    let t = table(
        "<table><tr><th>Year</th><th>Name</th></tr>\
         <tr><td>1901</td><td><span data-sort-value=\"Röntgen, Wilhelm\"><a href=/w>Wilhelm Röntgen</a></span></td></tr>\
         <tr><td>1902</td><td><span data-sort-value=\"Zeeman\">Zeeman</span></td></tr></table>",
    );
    // Only the value that differs from the shown text is counted.
    assert_eq!(t.sort_keys, vec![(1, 1)]);
    // The cell's own value wins over one inside it; the first one inside it wins over later
    // ones, a `data` value counted the same.
    let t = table(
        "<table><tr><th>A</th><th>B</th><th>C</th><th>D</th></tr>\
         <tr><td data-sort-value=\"a\"><span data-sort-value=\"zz\">a</span></td>\
         <td><span data-sort-value=\"bc\">b</span><span data-sort-value=\"zz\">c</span></td>\
         <td><data value=\"cd\">c</data><span data-sort-value=\"zz\">d</span></td>\
         <td><span data-sort-value=\"q\">r</span></td></tr></table>",
    );
    assert_eq!(t.sort_keys, vec![(3, 1)]);
    // A value in a hidden part of the cell is not shown and not counted; a value inside a
    // table nested in a cell belongs to the inner cell, not to the outer one.
    let t = table(
        "<table><tr><th>K</th><th>L</th></tr>\
         <tr><td><span hidden data-sort-value=\"x\">y</span>z</td><td>w</td></tr></table>",
    );
    assert!(t.sort_keys.is_empty());
    let t = table(
        "<table><tr><th>K</th><th>L</th></tr><tr><td><table><tr><th>I</th><th>J</th></tr>\
         <tr><td><span data-sort-value=\"x\">y</span></td><td>v</td></tr></table></td>\
         <td>w</td></tr></table>",
    );
    assert!(t.sort_keys.is_empty());
}

/// MediaWiki's flag template: a picture, a no-break space, then the name the sort value
/// repeats. The no-break space does not make the key differ; a key that differs still counts.
#[test]
fn a_no_break_space_does_not_make_a_sort_key_differ() {
    let t = table(
        "<table><tr><th>Country</th><th>Name</th></tr>\
         <tr><td><span data-sort-value=\"Germany\"><img alt=\"\" src=f.png>\u{a0}Germany</span></td>\
         <td><span data-sort-value=\"Röntgen, Wilhelm\">Wilhelm\u{a0}Röntgen</span></td></tr>\
         <tr><td data-sort-value=\"France\">France\u{a0}</td><td>x</td></tr></table>",
    );
    assert_eq!(t.sort_keys, vec![(1, 1)]);
    // In a table read as layout the same comparison decides whether a sort key is lost.
    let lost = |html: &str| {
        walked_with(&tree(html), &Caps::default())
            .facts
            .table_facts_left_out
    };
    assert_eq!(
        lost("<table><tr><td data-sort-value=\"a\">a\u{a0}</td><td>b</td></tr></table>"),
        0
    );
    assert_eq!(
        lost("<table><tr><td data-sort-value=\"z\">a\u{a0}</td><td>b</td></tr></table>"),
        1
    );
}

#[test]
fn overlapping_spans_keep_their_spans_and_drop_column_facts() {
    // Row 2's colspan runs into the slot that b still holds: a table model error. The spans
    // stay as written (a consumer places them as the HTML model does); the column facts are
    // left out instead of guessed.
    let t = table(
        "<table><tr><th>A</th><th rowspan=2>b</th><th>C</th><th>D</th></tr>\
         <tr><th colspan=3>c</th><td data-sort-value=k>d</td></tr></table>",
    );
    assert_eq!(
        grid(&t),
        rows(&[&["A", "b 2x1", "C", "D"], &["c 1x3", "d"]])
    );
    assert!(t.sort_keys.is_empty());
    assert!(!t.header_column);
    // The left-out facts are counted, never a silent gap; a table without overlap is not.
    let facts = |html: &str| walked_with(&tree(html), &Caps::default()).facts;
    let f = facts(
        "<table><tr><th>A</th><th rowspan=2>b</th><th>C</th><th>D</th></tr>\
         <tr><th colspan=3>c</th><td data-sort-value=k>d</td></tr></table>\
         <table><tr><td rowspan=2>a</td><td>b</td></tr><tr><td>c</td></tr></table>",
    );
    assert_eq!(f.table_model_errors, 1);
}

#[test]
fn hidden_cells_keep_their_slot_and_hidden_rows_are_left_out() {
    let t = table(
        "<table><tr><th>A</th><th>B</th><th>C</th></tr>\
         <tr><td>1</td><td hidden>secret</td><td>3</td></tr>\
         <tr hidden><td>gone</td><td>gone</td><td>gone</td></tr>\
         <tr><td style=\"display:none\">s</td><td>5</td><td>6</td></tr></table>",
    );
    assert_eq!(
        grid(&t),
        rows(&[&["A", "B", "C"], &["1", "", "3"], &["", "5", "6"]])
    );
    assert!(!format!("{t:?}").contains("secret"));
    // A cell above that spans across a left-out row spans one row less.
    let t = table(
        "<table><tr><td rowspan=3>a</td><td>b</td></tr><tr hidden><td>h</td></tr>\
         <tr><td>c</td></tr></table>",
    );
    assert_eq!(grid(&t), rows(&[&["a 2x1", "b"], &["c"]]));
    // A hidden row with a cell that spans into a shown row is kept as empty cells, so the
    // cells below stay in their columns.
    let t = table(
        "<table><tr><td>a</td><td>b</td></tr><tr hidden><td rowspan=2>h</td><td>i</td></tr>\
         <tr><td>c</td></tr></table>",
    );
    assert_eq!(grid(&t), rows(&[&["a", "b"], &[" 2x1", ""], &["c"]]));
    // A row with no cells is left out; a row of shown empty cells stays.
    let t = table("<table role=table><tr><td>a</td></tr><tr></tr><tr><td></td></tr></table>");
    assert_eq!(grid(&t), rows(&[&["a"], &[""]]));
}

#[test]
fn ids_on_table_rows_and_cells_stay_in_the_table() {
    let b = blocks(
        "<table id=t role=table><tr id=r><td id=c>a</td><td>b</td></tr><tr id=e></tr></table><p>after</p>",
    );
    let t = &tables_in(&b)[0];
    assert_eq!(t.id.as_deref(), Some("t"));
    assert_eq!(grid(t), rows(&[&["#r#ca", "b#e"]]));
    // An id before the table with no content after it goes into the table's empty id slot.
    let b = blocks("<span id=x></span><table role=table><tr><td>a</td></tr></table>");
    assert_eq!(tables_in(&b)[0].id.as_deref(), Some("x"));
    // A table with only empty rows gives no table; its ids stay where it was.
    let b = blocks("<p>x</p><table id=t><tr id=r></tr></table><p>y</p>");
    assert_eq!(tables_in(&b).len(), 0);
    assert!(format!("{b:?}").contains("Id(\"t\")"), "{b:?}");
    assert!(format!("{b:?}").contains("Id(\"r\")"), "{b:?}");
}

#[test]
fn empty_and_caption_only_tables() {
    assert_eq!(blocks("<table></table>"), vec![]);
    // A caption with no rows is a paragraph where the table was.
    let b = blocks("<table id=t><caption>Only</caption></table>");
    assert_eq!(
        b,
        vec![HBlock::Paragraph {
            inlines: vec![HInline::Text {
                text: "Only".into(),
                em: false,
                strong: false,
                strike: false,
                code: false
            }],
            role: None,
            id: Some("t".into())
        }]
    );
    // A table of empty cells is a table: a browser shows the grid.
    let t = table("<table role=table><tr><td id=a></td><td></td></tr></table>");
    assert_eq!(grid(&t), rows(&[&["#a", ""]]));
}

#[test]
fn ids_in_a_caption_without_text_are_kept() {
    let t = table("<table><caption><span id=x></span></caption><tr><td>a</td></tr></table>");
    assert_eq!(t.caption, None);
    assert_eq!(grid(&t), rows(&[&["#xa"]]));
    let b = blocks("<table><caption id=c></caption></table>");
    assert!(format!("{b:?}").contains("Id(\"c\")"), "{b:?}");
    let b = blocks("<table id=t><caption id=c></caption><tr></tr></table>");
    assert!(format!("{b:?}").contains("Id(\"c\")"), "{b:?}");
}

#[test]
fn caption_and_description() {
    let t = table(
        "<p id=d1>Prices in <b>EUR</b>.</p><p id=d2>Rounded.<script>x()</script></p>\
         <table summary=\"Old summary\" aria-describedby=\"d1 d2 d1 nope\">\
         <caption>Prices <em>2026</em></caption><tr><td>1</td></tr></table>",
    );
    assert_eq!(text(t.caption.as_deref().unwrap_or(&[])), "Prices 2026");
    assert_eq!(
        t.description.as_deref(),
        Some("Old summary Prices in EUR. Rounded.")
    );
    let t = table("<table role=table><tr><td>1</td></tr></table>");
    assert_eq!(t.caption, None);
    assert_eq!(t.description, None);
}

#[test]
fn many_tables_naming_one_large_description_stay_bounded() {
    let note = "word ".repeat(2000);
    let tables = "<table role=table aria-describedby=n><tr><td>1</td></tr></table>".repeat(200);
    let w = walked_with(
        &tree(&format!("<p id=n>{note}</p>{tables}")),
        &Caps::default(),
    );
    let t = tables_in(&w.blocks);
    assert_eq!(t.len(), 200);
    let copied: usize = t
        .iter()
        .filter_map(|t| t.description.as_ref())
        .map(String::len)
        .sum();
    // At most the page's own text is copied into descriptions; the rest is counted.
    assert!(copied <= 2 * note.len(), "{copied}");
    assert!(t[0].description.is_some());
    assert!(w.facts.descriptions_left_out > 0);
}

#[test]
fn cell_blocks_flatten_to_inlines_with_breaks() {
    let t = table(
        "<table role=table><tr><td><p>one</p><p id=p2>two</p><ol><li>a</li><li>b</li></ol>\
         <pre>x\ny</pre></td></tr></table>",
    );
    assert_eq!(text(&t.rows[0][0].inlines), "one|#p2two|1. a|2. b|x|y");
    // A data table inside a data cell: cells joined with " / ", rows with "; " (R18).
    let t = &tables_in(&blocks(
        "<table role=table><tr><td>out<table><tr><td>a</td><td>b</td></tr><tr><td>c</td></tr></table>\
         </td></tr></table>",
    ))[0];
    assert_eq!(text(&t.rows[0][0].inlines), "out|a / b; c");
}

#[test]
fn xhtml_stray_content_in_a_table_goes_before_it_and_loose_cells_form_a_row() {
    let (parsed, _) = parse_page(
        "<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><table id=\"t\">stray<span id=\"s\"/>\
         <td>a</td><td>b</td><tr>more<td>c</td></tr></table></body></html>",
        true,
        &Caps::default(),
        &mut || true,
    );
    let w = walked_with(&parsed.tree, &Caps::default());
    // Both runs of text outside the cells are counted: they no longer sit where they were.
    assert_eq!(w.facts.table_stray_text, 2);
    let b = w.blocks;
    let s = format!("{b:?}");
    assert!(s.contains("stray") && s.contains("more"), "{s}");
    let t = &tables_in(&b)[0];
    assert!(matches!(b.last(), Some(HBlock::Table(_))), "{b:?}");
    assert_eq!(grid(t), rows(&[&["a", "b"], &["c"]]));
    assert!(s.contains("Id(\"s\")"), "{s}");
}

#[test]
fn span_work_is_linear_in_cells() {
    // Every cell spans 1000 columns and to the end of the table: a dense grid would be
    // 1000 x 65534 slots per cell.
    let cost = |n: usize| {
        let body = "<tr><td colspan=1000 rowspan=65534>a</td><td rowspan=0>b</td></tr>".repeat(n);
        let t = tree(&format!("<table>{body}</table>"));
        let before = work_steps();
        let w = walked_with(&t, &Caps::default());
        assert_eq!(tables_in(&w.blocks)[0].rows.len(), n);
        work_steps().zip(before).map(|(a, b)| a - b)
    };
    if let (Some(s), Some(l)) = (cost(100), cost(1000)) {
        assert!(l <= s * 12, "{s} {l}");
    }
}

/// Tables nested past the depth cap read as above it, wherever the cap cuts them.
#[test]
fn tables_below_the_depth_cap_read_as_above_it() {
    let cases = [
        "<table id=t><caption>Cap <b>x</b></caption><thead><tr><th>A</th><th>B</th></tr></thead>\
         <tbody><tr id=r><td rowspan=2>1 <em>e</em></td><td>2</td></tr><tr><td><p>3</p><p>4</p></td></tr>\
         <tr hidden><td>h</td></tr><tr><td hidden>s</td><td data-sort-value=k>5</td></tr></tbody></table>after",
        "<table><tr><th>a<div>b</div>c</th><td><table role=table><tr><td>n</td></tr></table></td></tr></table>",
        "<em>x<table role=grid><tr><td>a</td></tr></table>y</em>",
        // Layout tables (B4b): no table is left, at either depth.
        "<table><tr><td>a<div>b</div>c</td><td><table><tr><td>n</td></tr></table></td></tr></table>",
        "<em>x<table><tr><td>a</td></tr></table>y</em>",
        "<table id=o><tr><td><table><tr><td><table><tr><td><p>One</p><p>Two</p></td></tr></table>\
         <p>Three</p></td></tr></table></td></tr></table><p>Four</p>",
        "<table><tr id=r><td><form>N</form>t <data value=5>five</data></td><td hidden>h</td></tr>\
         <tr><td>c<span id=s></span></td><td>d</td></tr></table>after",
        "<table><tr><td>Total</td><td><b>42</b></td><td id=e>EUR</td></tr></table>",
        "<table role=presentation><caption>C</caption><tr><th>A</th><th>B</th></tr></table>",
    ];
    for case in cases {
        let page = |levels: usize| format!("<body>{}{case}", "<div>".repeat(levels));
        let above = blocks(&page(10));
        assert_eq!(
            tables_in(&above).is_empty(),
            !case.contains("<th") && !case.contains("role=table") && !case.contains("role=grid")
                || case.contains("role=presentation"),
            "{case}"
        );
        for levels in [247, 248, 249, 250, 251, 252, 253, 300] {
            assert_eq!(blocks(&page(levels)), above, "{levels}: {case}");
        }
    }
}
