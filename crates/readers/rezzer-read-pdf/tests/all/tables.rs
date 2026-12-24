// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Tables: from the tag tree, from drawn rules and from white space gutters, and the places
//! where none may be found.

use crate::common;
use std::path::PathBuf;

use crate::common::{
    Builder, DRAWN_ROWS, DrawnRows, Page, drawn_rows_grid, drawn_rows_page, helvetica_width,
    markdown, pdf, show, sized_page,
};
use rezzer_limits::{Budget, Limits};
use rezzer_model::{
    Anchor, Block, Cell, Completeness, Inline, LossReason, ReadOptions, ReadOutcome, SectionKind,
    Severity, plain_text,
};

fn corpus_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/corpus/pdf")
        .join(name)
}

fn read_with(bytes: &[u8], limits: Limits) -> ReadOutcome {
    common::read_in(bytes, &ReadOptions::default(), &Budget::new(limits))
}

fn read(bytes: &[u8]) -> ReadOutcome {
    read_with(bytes, Limits::default())
}

fn read_corpus(name: &str) -> ReadOutcome {
    read(&std::fs::read(corpus_path(name)).expect("corpus file"))
}

fn page(out: &ReadOutcome, n: u32) -> &[Block] {
    let want = Anchor(format!("p{n}"));
    out.document
        .body
        .iter()
        .find_map(|b| match b {
            Block::Section {
                kind: SectionKind::Page,
                anchor: Some(a),
                blocks,
                ..
            } if *a == want => Some(blocks.as_slice()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no section p{n}"))
}

/// The tables of a page: header rows and the text of each cell.
fn tables(blocks: &[Block]) -> Vec<(usize, Vec<Vec<String>>)> {
    blocks
        .iter()
        .filter_map(|b| match b {
            Block::Table {
                header_rows, rows, ..
            } => Some((*header_rows, texts(rows))),
            _ => None,
        })
        .collect()
}

fn texts(rows: &[Vec<Cell>]) -> Vec<Vec<String>> {
    rows.iter()
        .map(|r| r.iter().map(|c| plain_text(&c.inlines)).collect())
        .collect()
}

fn all_tables(out: &ReadOutcome) -> usize {
    out.document
        .body
        .iter()
        .map(|s| match s {
            Block::Section { blocks, .. } => tables(blocks).len(),
            _ => 0,
        })
        .sum()
}

fn paragraphs(blocks: &[Block]) -> Vec<String> {
    blocks
        .iter()
        .filter_map(|b| match b {
            Block::Paragraph { inlines, role, .. } if role.as_deref() != Some("page") => {
                Some(plain_text(inlines))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn tagged_table_with_spans_and_header() {
    let out = read_corpus("irs-f1040-2025.pdf");
    let found = tables(page(&out, 1));
    assert_eq!(found.len(), 1, "{found:?}");
    let (header_rows, rows) = &found[0];
    assert_eq!(*header_rows, 1);
    assert_eq!(rows.len(), 8);
    assert!(rows.iter().all(|r| r.len() == 5), "{rows:?}");
    assert_eq!(
        rows[0],
        [
            "",
            "Dependent 1",
            "Dependent 2",
            "Dependent 3",
            "Dependent 4"
        ]
    );
    assert!(rows[1][0].ends_with("First name"), "{:?}", rows[1]);
}

/// A tagged page with a table of two rows: a header cell over two columns, then two cells.
/// The span comes from the cell's `/A` attributes.
fn tagged_span_table() -> Vec<u8> {
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let kid = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let content = "BT /F1 12 Tf /TH <</MCID 0>> BDC 1 0 0 1 72 700 Tm (Both) Tj EMC \
                   /TD <</MCID 1>> BDC 1 0 0 1 72 680 Tm (Left) Tj EMC \
                   /TD <</MCID 2>> BDC 1 0 0 1 200 680 Tm (Right) Tj EMC ET";
    let cs = b.stream("", content.as_bytes());
    let root = b.reserve();
    let table = b.reserve();
    let (tr1, tr2) = (b.reserve(), b.reserve());
    let th = b.add(format!(
        "<< /Type /StructElem /S /TH /P {tr1} 0 R /Pg {kid} 0 R /K 0 \
         /A << /O /Table /ColSpan 2 >> >>"
    ));
    let td1 = b.add(format!(
        "<< /Type /StructElem /S /TD /P {tr2} 0 R /Pg {kid} 0 R /K 1 >>"
    ));
    let td2 = b.add(format!(
        "<< /Type /StructElem /S /TD /P {tr2} 0 R /Pg {kid} 0 R /K 2 >>"
    ));
    b.set(
        tr1,
        format!("<< /Type /StructElem /S /TR /P {table} 0 R /K [{th} 0 R] >>"),
    );
    b.set(
        tr2,
        format!("<< /Type /StructElem /S /TR /P {table} 0 R /K [{td1} 0 R {td2} 0 R] >>"),
    );
    b.set(
        table,
        format!("<< /Type /StructElem /S /Table /P {root} 0 R /K [{tr1} 0 R {tr2} 0 R] >>"),
    );
    b.set(
        root,
        format!(
            "<< /Type /StructTreeRoot /K {table} 0 R \
             /ParentTree << /Nums [0 [{th} 0 R {td1} 0 R {td2} 0 R]] >> >>"
        ),
    );
    b.set(
        kid,
        format!(
            "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] /StructParents 0 \
             /Resources << /Font << /F1 {font} 0 R >> >> /Contents {cs} 0 R >>"
        ),
    );
    b.set(
        tree,
        format!("<< /Type /Pages /Kids [{kid} 0 R] /Count 1 >>"),
    );
    b.set(
        catalog,
        format!(
            "<< /Type /Catalog /Pages {tree} 0 R /MarkInfo << /Marked true >> \
             /StructTreeRoot {root} 0 R >>"
        ),
    );
    b.finish(catalog)
}

/// A table the tag tree states stays the given table. Its region
/// is exact (the file states it, no rule typed it again), and each of its cell texts stands
/// once in the Markdown, never also in a paragraph.
#[test]
fn tagged_table_stays_given_and_once() {
    let out = read(&tagged_span_table());
    let notes: Vec<&rezzer_model::RegionNote> = out
        .document
        .regions
        .iter()
        .filter(|r| r.anchor.0 == "p1:t1")
        .collect();
    assert_eq!(notes.len(), 1, "{:#?}", out.document.regions);
    assert_eq!(notes[0].kind, rezzer_model::RegionKind::Table);
    assert_eq!(notes[0].certainty, rezzer_model::Certainty::Exact);
    let md = markdown(&out);
    // Each cell stands once in the table; the note under it names the merged cell again.
    let table = md.split("Merged cells:").next().unwrap_or_default();
    assert!(
        md.contains("Merged cells: `Both` (row 1 column 1) over 2 columns. Each has"),
        "{md}"
    );
    for cell in ["Both", "Left", "Right"] {
        assert_eq!(table.matches(cell).count(), 1, "{cell}: {md}");
    }
    assert!(paragraphs(page(&out, 1)).is_empty(), "{md}");
}

/// A tagged page with a table of eight visible columns (a bold-free header and four item rows,
/// 64 points apart) whose tags hold two cells a row: the first column, and the rest of the row
/// in one cell (an item table as some producers tag it).
fn tagged_glued_table() -> (Vec<u8>, Vec<Vec<String>>) {
    let titles = [
        "Pos", "Nr", "Text", "Menge", "Einh", "Preis", "MwSt", "Summe",
    ];
    let mut rows: Vec<Vec<String>> = vec![titles.iter().map(|t| t.to_string()).collect()];
    for k in 0..4u32 {
        rows.push(vec![
            format!("{}", k + 1),
            format!("A-10{k}"),
            "Muster".to_string(),
            format!("{}", k + 2),
            "Stk".to_string(),
            "12,50".to_string(),
            "19%".to_string(),
            "25,00".to_string(),
        ]);
    }
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let kid = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let mut content = String::from("BT /F1 9 Tf ");
    let mut mcid = 0;
    for (r, row) in rows.iter().enumerate() {
        let y = 700.0 - 13.0 * r as f32;
        let tag = if r == 0 { "TH" } else { "TD" };
        // The first cell, then the rest of the row in one marked content.
        content += &format!(
            "/{tag} <</MCID {mcid}>> BDC 1 0 0 1 40 {y} Tm ({}) Tj EMC ",
            row[0]
        );
        content += &format!("/{tag} <</MCID {}>> BDC ", mcid + 1);
        for (c, t) in row.iter().enumerate().skip(1) {
            content += &format!("1 0 0 1 {} {y} Tm ({t}) Tj ", 40.0 + 64.0 * c as f32);
        }
        content += "EMC ";
        mcid += 2;
    }
    content += "ET";
    let cs = b.stream("", content.as_bytes());
    let root = b.reserve();
    let table = b.reserve();
    let trs: Vec<u32> = rows.iter().map(|_| b.reserve()).collect();
    let mut cells = Vec::new();
    for (r, tr) in trs.iter().enumerate() {
        let tag = if r == 0 { "TH" } else { "TD" };
        let a = b.add(format!(
            "<< /Type /StructElem /S /{tag} /P {tr} 0 R /Pg {kid} 0 R /K {} >>",
            2 * r
        ));
        let z = b.add(format!(
            "<< /Type /StructElem /S /{tag} /P {tr} 0 R /Pg {kid} 0 R /K {} >>",
            2 * r + 1
        ));
        b.set(
            *tr,
            format!("<< /Type /StructElem /S /TR /P {table} 0 R /K [{a} 0 R {z} 0 R] >>"),
        );
        cells.push(format!("{a} 0 R {z} 0 R"));
    }
    let kids: Vec<String> = trs.iter().map(|t| format!("{t} 0 R")).collect();
    b.set(
        table,
        format!(
            "<< /Type /StructElem /S /Table /P {root} 0 R /K [{}] >>",
            kids.join(" ")
        ),
    );
    b.set(
        root,
        format!(
            "<< /Type /StructTreeRoot /K {table} 0 R /ParentTree << /Nums [0 [{}]] >> >>",
            cells.join(" ")
        ),
    );
    b.set(
        kid,
        format!(
            "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] /StructParents 0 \
             /Resources << /Font << /F1 {font} 0 R >> >> /Contents {cs} 0 R >>"
        ),
    );
    b.set(
        tree,
        format!("<< /Type /Pages /Kids [{kid} 0 R] /Count 1 >>"),
    );
    b.set(
        catalog,
        format!(
            "<< /Type /Catalog /Pages {tree} 0 R /MarkInfo << /Marked true >> \
             /StructTreeRoot {root} 0 R >>"
        ),
    );
    (b.finish(catalog), rows)
}

/// A tagged table whose tags
/// put the rest of each row in one cell, so two tagged columns hold eight visible ones, loses
/// its certainty: its glued cells are cut where their text stands apart, and its eight columns
/// are a table with each value in its own cell. A note says why.
#[test]
fn a_tagged_table_whose_cells_cross_its_columns_is_cut_into_them() {
    let (bytes, rows) = tagged_glued_table();
    let out = read(&bytes);
    let found = tables(page(&out, 1));
    assert_eq!(found.len(), 1, "{found:?}\n{}", markdown(&out));
    assert_eq!(found[0].1, rows, "{}", markdown(&out));
    assert_no_exact_table(&out);
    assert_glued_note(&out, 7, 1);
}

/// No table region of `out` is exact: the tag tree is no exact reading of a table it glues.
fn assert_no_exact_table(out: &ReadOutcome) {
    assert!(
        out.document
            .regions
            .iter()
            .all(|r| r.certainty != rezzer_model::Certainty::Exact
                || r.kind != rezzer_model::RegionKind::Table),
        "{:#?}",
        out.document.regions
    );
}

/// `out` says that a tagged table on page 1 holds the text of `columns` columns in `glued`
/// of its tagged columns.
fn assert_glued_note(out: &ReadOutcome, columns: usize, glued: usize) {
    let want = format!(
        "a tagged table on page 1 holds the text of {columns} columns in {glued} of its tagged \
         columns; its cells are cut where that text lines up apart over its rows"
    );
    let notes: Vec<&str> = out
        .document
        .losses
        .iter()
        .map(|l| l.what.as_str())
        .collect();
    assert!(notes.contains(&want.as_str()), "{notes:?}");
}

/// One run of a tagged table: x, baseline, size and text.
type TagRun = (f32, f32, f32, String);

/// A tagged page with a table of two tagged cells a row, the first holding the runs left of
/// `split`, the second all the others (header row `TH`), each run in a marked content of its
/// own (as a producer writes text pieces of one cell), drawn with rules that agree with the
/// tags: one column rule at `split` and a rule under each row (`bottoms`). With `legend` not
/// empty, a tagged list of one item (`L`, `LI`, `LBody`) of those runs stands under the table.
fn two_cell_tagged_table(
    rows: &[Vec<TagRun>],
    split: f32,
    bottoms: &[f32],
    legend: &[TagRun],
) -> Vec<u8> {
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let kid = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let top = rows[0].iter().map(|r| r.1).fold(f32::MIN, f32::max) + 12.0;
    let low = bottoms.iter().copied().fold(f32::MAX, f32::min);
    let mut content = format!("0.5 w 30 {top} m 520 {top} l S {split} {low} m {split} {top} l S ");
    for y in bottoms {
        content += &format!("30 {y} m 520 {y} l S ");
    }
    // The marked contents of each cell, by row and cell.
    let mut mcids: Vec<[Vec<usize>; 2]> = Vec::new();
    let mut next = 0usize;
    for (r, row) in rows.iter().enumerate() {
        let tag = if r == 0 { "TH" } else { "TD" };
        let mut cells: [Vec<usize>; 2] = [Vec::new(), Vec::new()];
        for (cell, ids) in cells.iter_mut().enumerate() {
            for (x, y, size, t) in row.iter().filter(|r| (r.0 < split) == (cell == 0)) {
                content += &format!(
                    "/{tag} <</MCID {next}>> BDC BT /F1 {size} Tf 1 0 0 1 {x} {y} Tm ({t}) Tj \
                     ET EMC "
                );
                ids.push(next);
                next += 1;
            }
        }
        mcids.push(cells);
    }
    let mut legend_ids = Vec::new();
    for (x, y, size, t) in legend {
        content += &format!(
            "/LBody <</MCID {next}>> BDC BT /F1 {size} Tf 1 0 0 1 {x} {y} Tm ({t}) Tj ET EMC "
        );
        legend_ids.push(next);
        next += 1;
    }
    let cs = b.stream("", content.as_bytes());
    let root = b.reserve();
    let table = b.reserve();
    let trs: Vec<u32> = rows.iter().map(|_| b.reserve()).collect();
    let mut parents: Vec<String> = vec![String::new(); next];
    for (r, tr) in trs.iter().enumerate() {
        let tag = if r == 0 { "TH" } else { "TD" };
        let mut elems = Vec::new();
        for ids in &mcids[r] {
            let k: Vec<String> = ids.iter().map(|m| m.to_string()).collect();
            let e = b.add(format!(
                "<< /Type /StructElem /S /{tag} /P {tr} 0 R /Pg {kid} 0 R /K [{}] >>",
                k.join(" ")
            ));
            for &m in ids {
                parents[m] = format!("{e} 0 R");
            }
            elems.push(format!("{e} 0 R"));
        }
        b.set(
            *tr,
            format!(
                "<< /Type /StructElem /S /TR /P {table} 0 R /K [{}] >>",
                elems.join(" ")
            ),
        );
    }
    let mut root_kids = format!("{table} 0 R");
    if !legend_ids.is_empty() {
        let (list, item) = (b.reserve(), b.reserve());
        let k: Vec<String> = legend_ids.iter().map(|m| m.to_string()).collect();
        let body = b.add(format!(
            "<< /Type /StructElem /S /LBody /P {item} 0 R /Pg {kid} 0 R /K [{}] >>",
            k.join(" ")
        ));
        for &m in &legend_ids {
            parents[m] = format!("{body} 0 R");
        }
        b.set(
            item,
            format!("<< /Type /StructElem /S /LI /P {list} 0 R /K [{body} 0 R] >>"),
        );
        b.set(
            list,
            format!("<< /Type /StructElem /S /L /P {root} 0 R /K [{item} 0 R] >>"),
        );
        root_kids += &format!(" {list} 0 R");
    }
    let kids: Vec<String> = trs.iter().map(|t| format!("{t} 0 R")).collect();
    b.set(
        table,
        format!(
            "<< /Type /StructElem /S /Table /P {root} 0 R /K [{}] >>",
            kids.join(" ")
        ),
    );
    b.set(
        root,
        format!(
            "<< /Type /StructTreeRoot /K [{root_kids}] /ParentTree << /Nums [0 [{}]] >> >>",
            parents.join(" ")
        ),
    );
    b.set(
        kid,
        format!(
            "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] /StructParents 0 \
             /Resources << /Font << /F1 {font} 0 R >> >> /Contents {cs} 0 R >>"
        ),
    );
    b.set(
        tree,
        format!("<< /Type /Pages /Kids [{kid} 0 R] /Count 1 >>"),
    );
    b.set(
        catalog,
        format!(
            "<< /Type /Catalog /Pages {tree} 0 R /MarkInfo << /Marked true >> \
             /StructTreeRoot {root} 0 R >>"
        ),
    );
    b.finish(catalog)
}

/// An item table tagged as two cells a row (a date, and everything else),
/// with rules that agree with the tags: in the second cell the text stands in seven columns
/// that line up over a header of two lines and every item row; descriptions wrap onto lines
/// with nothing in the other columns, and an item without a price has no tax, net or gross.
/// The tagged cells are cut into the columns: header and every row in eight columns, the
/// wrapped lines in the description cell, empty cells where the free item has no amounts.
#[test]
fn a_tagged_item_table_glued_behind_its_first_cell_is_cut_into_its_columns() {
    let out = read(&glued_item_table(&[]));
    check_glued_items(&out, "1 19 %");
}

/// The raised mark before each rate is a reference to a footnote when the
/// page's tags give a list item that opens with the same raised number: the rate cell holds
/// the rate and the reference after it, the item is the footnote, not a list item.
#[test]
fn a_raised_mark_in_a_tagged_cell_refers_to_the_tagged_legend() {
    let legend = [
        (40.0, 402.9, 5.0, "1".to_string()),
        (44.0, 400.0, 8.0, "Muster Hinweis zum Satz".to_string()),
    ];
    let out = read(&glued_item_table(&legend));
    check_glued_items(&out, "19 %");
    // The reference stands after the rate in its cell.
    let cell = page(&out, 1)
        .iter()
        .find_map(|b| match b {
            Block::Table { rows, .. } => Some(rows[1][4].inlines.clone()),
            _ => None,
        })
        .expect("a table");
    assert!(
        matches!(cell.last(), Some(rezzer_model::Inline::FootnoteRef { id }) if id == "p1-1"),
        "{cell:?}"
    );
    let md = markdown(&out);
    assert!(md.contains("[^p1-1]: Muster Hinweis zum Satz"), "{md}");
    assert!(!md.contains("- 1 Muster"), "{md}");
}

/// A tagged table whose header cell holds a title and, in a marked content of its own, a
/// raised footnote marker right after it, on a page without a legend: the title reads with
/// its marker set apart (`Tally 1`), not glued to it as one word.
#[test]
fn a_tagged_label_with_its_marker_in_its_own_span_reads_set_apart() {
    let size = 8.0f32;
    let run = |x: f32, y: f32, size: f32, t: &str| (x, y, size, t.to_string());
    let rows = vec![
        vec![
            run(40.0, 600.0, size, "Tally"),
            run(40.0 + helvetica_width("Tally", size), 603.0, 5.0, "1"),
            run(100.0, 600.0, size, "Count"),
        ],
        vec![
            run(40.0, 570.0, size, "Apples"),
            run(100.0, 570.0, size, "3"),
        ],
        vec![
            run(40.0, 540.0, size, "Pears"),
            run(100.0, 540.0, size, "12"),
        ],
    ];
    let out = read(&two_cell_tagged_table(
        &rows,
        76.0,
        &[590.0, 560.0, 530.0],
        &[],
    ));
    let found = tables(page(&out, 1));
    assert_eq!(found.len(), 1, "{}", markdown(&out));
    let (header_rows, rows) = &found[0];
    assert_eq!(*header_rows, 1, "{}", markdown(&out));
    assert_eq!(rows[0], ["Tally 1", "Count"], "{}", markdown(&out));
}

/// A tagged table whose value cell (`TD`) holds a number and, in a marked content of its own,
/// a raised footnote marker right after it: the number reads with its marker set apart
/// (`100 1`), never as another number.
#[test]
fn a_tagged_value_with_its_marker_in_its_own_span_reads_set_apart() {
    let size = 8.0f32;
    let run = |x: f32, y: f32, size: f32, t: &str| (x, y, size, t.to_string());
    let rows = vec![
        vec![
            run(40.0, 600.0, size, "Tally"),
            run(100.0, 600.0, size, "Count"),
        ],
        vec![
            run(40.0, 570.0, size, "Apples"),
            run(100.0, 570.0, size, "100"),
            run(100.0 + helvetica_width("100", size), 573.0, 5.0, "1"),
        ],
        vec![
            run(40.0, 540.0, size, "Pears"),
            run(100.0, 540.0, size, "12"),
        ],
    ];
    let out = read(&two_cell_tagged_table(
        &rows,
        76.0,
        &[590.0, 560.0, 530.0],
        &[],
    ));
    let found = tables(page(&out, 1));
    assert_eq!(found.len(), 1, "{}", markdown(&out));
    assert_eq!(found[0].1[1], ["Apples", "100 1"], "{}", markdown(&out));
}

/// A tagged row whose second cell stands on page 2 (a row an earlier page began): a raised
/// marker after the number in that cell, in a marked content of its own, reads apart from it.
#[test]
fn a_marker_in_a_cell_an_earlier_page_began_reads_set_apart() {
    let out = read(&wide_row_with_raised());
    let found = tables(page(&out, 1));
    assert_eq!(
        found,
        [(0, vec![vec!["w0".to_string(), "100 1".to_string()]])],
        "{}",
        markdown(&out)
    );
}

/// [`common::wide_row`] of two cells, the second (on page 2) holding `100` and a raised `1`
/// right after it, each in a marked content of its own.
fn wide_row_with_raised() -> Vec<u8> {
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let root = b.reserve();
    let doc = b.reserve();
    let table = b.reserve();
    let tr = b.reserve();
    let mut kids = Vec::new();
    let mut tds = Vec::new();
    let mut nums = String::new();
    for i in 0..2usize {
        let kid = b.reserve();
        let (content, k) = if i == 0 {
            (
                "/P <</MCID 0>> BDC BT /F1 12 Tf 72 700 Td (w0) Tj ET EMC".to_string(),
                "0".to_string(),
            )
        } else {
            let x = 72.0 + helvetica_width("100", 12.0);
            (
                format!(
                    "/P <</MCID 0>> BDC BT /F1 12 Tf 72 700 Td (100) Tj ET EMC \
                     /P <</MCID 1>> BDC BT /F1 7 Tf {x} 705 Td (1) Tj ET EMC"
                ),
                "[0 1]".to_string(),
            )
        };
        let cs = b.stream("", content.as_bytes());
        b.set(
            kid,
            format!(
                "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] /StructParents {i} \
                 /Resources << /Font << /F1 {font} 0 R >> >> /Contents {cs} 0 R >>"
            ),
        );
        let td = b.add(format!(
            "<< /Type /StructElem /S /TD /P {tr} 0 R /Pg {kid} 0 R /K {k} >>"
        ));
        let parents = if i == 0 {
            format!("[{td} 0 R]")
        } else {
            format!("[{td} 0 R {td} 0 R]")
        };
        nums.push_str(&format!("{i} {parents} "));
        kids.push(kid);
        tds.push(td);
    }
    let refs = |ids: &[u32]| -> String { ids.iter().map(|r| format!("{r} 0 R ")).collect() };
    b.set(
        tr,
        format!(
            "<< /Type /StructElem /S /TR /P {table} 0 R /K [{}] >>",
            refs(&tds)
        ),
    );
    b.set(
        table,
        format!("<< /Type /StructElem /S /Table /P {doc} 0 R /K [{tr} 0 R] >>"),
    );
    b.set(
        doc,
        format!("<< /Type /StructElem /S /Document /P {root} 0 R /K [{table} 0 R] >>"),
    );
    b.set(
        root,
        format!("<< /Type /StructTreeRoot /K {doc} 0 R /ParentTree << /Nums [{nums}] >> >>"),
    );
    b.set(
        tree,
        format!("<< /Type /Pages /Kids [{}] /Count 2 >>", refs(&kids)),
    );
    b.set(
        catalog,
        format!(
            "<< /Type /Catalog /Pages {tree} 0 R /MarkInfo << /Marked true >> \
             /StructTreeRoot {root} 0 R >>"
        ),
    );
    b.finish(catalog)
}

/// The item table of [`a_tagged_item_table_glued_behind_its_first_cell_is_cut_into_its_columns`]
/// with the tagged list item `legend` under it.
fn glued_item_table(legend: &[TagRun]) -> Vec<u8> {
    let size = 8.0f32;
    let right = |edge: f32, t: &str| edge - helvetica_width(t, size);
    let run = |x: f32, y: f32, t: &str| (x, y, size, t.to_string());
    // The rate column starts a little more than a quarter size after the hyphenated title
    // over the service dates; a raised mark of size 5 stands right before each rate, under
    // the end of that title and well after the date.
    let rate = 258.0 + helvetica_width("Leistungs-", size) + 2.7;
    let mark = |y: f32| {
        (
            rate - 2.9 - helvetica_width("1", 5.0),
            y + 2.9,
            5.0,
            "1".to_string(),
        )
    };
    let header = |y: f32| {
        vec![
            run(40.0, y, "Datum"),
            run(80.0, y, "Bezeichnung"),
            run(right(250.0, "Preis"), y, "Preis"),
            run(258.0, y, "Leistungs-"),
            run(rate, y, "Satz"),
            run(right(390.0, "Steuer"), y, "Steuer"),
            run(right(440.0, "Netto"), y, "Netto"),
            run(right(490.0, "Brutto"), y, "Brutto"),
            run(258.0, y - 10.0, "datum"),
            run(right(390.0, "Euro"), y - 10.0, "Euro"),
            run(right(440.0, "Euro"), y - 10.0, "Euro"),
            run(right(490.0, "Euro"), y - 10.0, "Euro"),
        ]
    };
    let item = |y: f32, v: [&str; 8], wraps: &[&str]| {
        let mut out = vec![
            run(40.0, y, v[0]),
            run(80.0, y, v[1]),
            run(right(250.0, v[2]), y, v[2]),
            run(258.0, y, v[3]),
        ];
        if !v[4].is_empty() {
            out.push(mark(y));
            out.push(run(rate, y, v[4]));
            out.push(run(right(390.0, v[5]), y, v[5]));
            out.push(run(right(440.0, v[6]), y, v[6]));
            out.push(run(right(490.0, v[7]), y, v[7]));
        }
        for (k, w) in wraps.iter().enumerate() {
            out.push(run(80.0, y - 10.0 * (k + 1) as f32, w));
        }
        out
    };
    let rows = vec![
        header(600.0),
        item(
            574.0,
            [
                "01.02.26",
                "Muster Teil A,",
                "12,50",
                "3.2.26",
                "19 %",
                "2,38",
                "12,50",
                "14,88",
            ],
            &["Lager Nord, Fach", "(Muster)"],
        ),
        item(
            530.0,
            [
                "04.02.26",
                "Muster Teil B",
                "0,00",
                "5.2.26",
                "",
                "",
                "",
                "",
            ],
            &["Lager West"],
        ),
        item(
            496.0,
            [
                "06.02.26",
                "Muster Teil C",
                "8,40",
                "7.2.26",
                "19 %",
                "1,60",
                "8,40",
                "10,00",
            ],
            &[],
        ),
    ];
    two_cell_tagged_table(&rows, 76.0, &[586.0, 542.0, 508.0, 492.0], legend)
}

/// The cells of [`glued_item_table`] as read in `out`, the rate cells holding `rate`.
fn check_glued_items(out: &ReadOutcome, rate: &str) {
    let found = tables(page(out, 1));
    assert_eq!(found.len(), 1, "{found:?}\n{}", markdown(out));
    let want: Vec<Vec<&str>> = vec![
        vec![
            "Datum",
            "Bezeichnung",
            "Preis",
            "Leistungs-datum",
            "Satz",
            "Steuer Euro",
            "Netto Euro",
            "Brutto Euro",
        ],
        vec![
            "01.02.26",
            "Muster Teil A, Lager Nord, Fach (Muster)",
            "12,50",
            // The date alone: the raised mark before the rate is no ink of the date's column; it
            // stands with the rate, the run nearest to it (the model has no inline for a bare
            // mark that no footnote of the page names).
            "3.2.26",
            rate,
            "2,38",
            "12,50",
            "14,88",
        ],
        vec![
            "04.02.26",
            "Muster Teil B Lager West",
            "0,00",
            "5.2.26",
            "",
            "",
            "",
            "",
        ],
        vec![
            "06.02.26",
            "Muster Teil C",
            "8,40",
            "7.2.26",
            rate,
            "1,60",
            "8,40",
            "10,00",
        ],
    ];
    assert_eq!(found[0].1, want, "{}", markdown(out));
    assert_no_exact_table(out);
    assert_glued_note(out, 7, 1);
}

#[test]
fn tagged_cell_spans_come_from_the_attributes() {
    let out = read(&tagged_span_table());
    let found: Vec<&Block> = page(&out, 1)
        .iter()
        .filter(|b| matches!(b, Block::Table { .. }))
        .collect();
    match found.as_slice() {
        [
            Block::Table {
                header_rows: 1,
                rows,
                anchor: Some(a),
                ..
            },
        ] => {
            assert_eq!(texts(rows), [vec!["Both"], vec!["Left", "Right"]]);
            assert_eq!(rows[0][0].col_span, 2);
            assert_eq!(a.0, "p1:t1");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn nist_tagged_tables() {
    let path = corpus_path("nist-sp800-53r5.pdf");
    if !path.exists() {
        eprintln!("skipped: {} is not fetched", path.display());
        return;
    }
    let out = read(&std::fs::read(path).expect("corpus file"));
    // 26 `/Table` elements; one holds no text and is no table.
    assert_eq!(all_tables(&out), 25);
    // The errata table goes on over nine pages as one table, with its column titles once.
    let errata = tables(page(&out, 19));
    assert_eq!(errata.len(), 1);
    let (header_rows, rows) = &errata[0];
    assert_eq!(*header_rows, 1);
    assert_eq!(rows[0], ["DATE", "TYPE", "REVISION", "PAGE"]);
    assert_eq!(rows.iter().filter(|r| r[0] == "DATE").count(), 1);
    assert!(tables(page(&out, 20)).is_empty());
    // The glossary keeps each term with its definition, in one table over its pages.
    let glossary = tables(page(&out, 421));
    assert_eq!(glossary.len(), 1);
    let rows = &glossary[0].1;
    assert!(rows.len() > 250, "{}", rows.len());
    let pair = rows
        .iter()
        .find(|r| r.first().is_some_and(|t| t == "external system service"))
        .expect("the term is a row");
    assert!(
        pair[1].starts_with("A system service that is provided"),
        "{pair:?}"
    );
    assert!(rows.iter().all(|r| r.len() == 2), "a row without two cells");
    assert!(tables(page(&out, 430)).is_empty());
}

/// A ruled table of `rows` rows of the given cells, 30 points high and 120 wide each, with
/// every line of the grid drawn, below a paragraph.
fn ruled_page(rows: &[[&str; 3]]) -> Vec<u8> {
    let (left, top) = (72.0, 700.0);
    let mut c = show("F1", 10.0, 72.0, 760.0, "A paragraph before the table.");
    c += "0.5 w ";
    let height = 30.0 * rows.len() as f32;
    for k in 0..=rows.len() {
        let y = top - 30.0 * k as f32;
        c += &format!("{left} {y} m {} {y} l S ", left + 360.0);
    }
    for k in 0..=3 {
        let x = left + 120.0 * k as f32;
        c += &format!("{x} {top} m {x} {} l S ", top - height);
    }
    for (r, row) in rows.iter().enumerate() {
        for (k, text) in row.iter().enumerate() {
            let x = left + 6.0 + 120.0 * k as f32;
            let y = top - 30.0 * r as f32 - 20.0;
            c += &show("F1", 10.0, x, y, text);
        }
    }
    c += &show("F1", 10.0, 72.0, 520.0, "A paragraph after the table.");
    pdf(&[Page::text(c)], "")
}

/// [`ruled_page`] with a raised run after the text of some cells: each `(row, cell, text)`
/// is set in size 6, 3.5 above the cell's baseline, right after its text (as a form prints a
/// footnote marker), on a page without a legend.
fn ruled_page_with_raised<const N: usize>(
    rows: &[[&str; N]],
    raised: &[(usize, usize, &str)],
) -> Vec<u8> {
    let (left, top) = (72.0, 700.0);
    let mut c = show("F1", 10.0, 72.0, 760.0, "A paragraph before the table.");
    c += "0.5 w ";
    let height = 30.0 * rows.len() as f32;
    for k in 0..=rows.len() {
        let y = top - 30.0 * k as f32;
        c += &format!("{left} {y} m {} {y} l S ", left + 110.0 * N as f32);
    }
    for k in 0..=N {
        let x = left + 110.0 * k as f32;
        c += &format!("{x} {top} m {x} {} l S ", top - height);
    }
    for (r, row) in rows.iter().enumerate() {
        for (k, text) in row.iter().enumerate() {
            let x = left + 6.0 + 110.0 * k as f32;
            let y = top - 30.0 * r as f32 - 20.0;
            c += &show("F1", 10.0, x, y, text);
            for (_, _, mark) in raised.iter().filter(|m| (m.0, m.1) == (r, k)) {
                c += &show("F1", 6.0, x + helvetica_width(text, 10.0), y + 3.5, mark);
            }
        }
    }
    c += &show("F1", 10.0, 72.0, 520.0, "A paragraph after the table.");
    pdf(&[Page::text(c)], "")
}

/// A raised footnote marker after the title of a column of a ruled table, on a page without
/// a legend, is written apart from the title (`Tally 1`, `Rate % *`), not glued to it as one
/// word, also after a digit (`Box 4 2`, never `Box 42`); a raised power after a unit stays with it
/// (`Floor m2`).
#[test]
fn a_ruled_table_header_with_a_marker_reads_set_apart() {
    let out = read(&ruled_page_with_raised(
        &[
            ["Tally", "Floor m", "Rate %", "Box 4"],
            ["Apples", "3", "1.20", "5"],
            ["Pears", "12", "0.80", "6"],
            ["Plums", "7", "2.05", "8"],
        ],
        &[(0, 0, "1"), (0, 1, "2"), (0, 2, "*"), (0, 3, "2")],
    ));
    let found = tables(page(&out, 1));
    assert_eq!(found.len(), 1, "{}", markdown(&out));
    let (header_rows, rows) = &found[0];
    assert_eq!(*header_rows, 1, "{}", markdown(&out));
    assert_eq!(
        rows[0],
        ["Tally 1", "Floor m2", "Rate % *", "Box 4 2"],
        "{}",
        markdown(&out)
    );
}

/// A raised marker in a value cell of a ruled table is set apart too, so a number never
/// reads as another number (`100` with a raised `1` is `100 1`, never `1001`), and so is one
/// in the first column of a table without a header row. A raised power after a unit stays
/// (`25 m2`).
#[test]
fn a_marker_in_a_value_cell_reads_set_apart() {
    let out = read(&ruled_page_with_raised(
        &[
            ["Tally", "Count", "Floor"],
            ["Apples", "100", "25 m"],
            ["Pears", "12", "30 m"],
            ["Plums", "7", "45 m"],
        ],
        &[(1, 1, "1"), (1, 2, "2")],
    ));
    let found = tables(page(&out, 1));
    assert_eq!(found.len(), 1, "{}", markdown(&out));
    assert_eq!(
        found[0].1[1],
        ["Apples", "100 1", "25 m2"],
        "{}",
        markdown(&out)
    );
}

/// A table of numbers only, without a header row: a raised marker after the number in its
/// first column reads apart from it.
#[test]
fn a_marker_in_the_first_column_without_a_header_reads_set_apart() {
    let out = read(&ruled_page_with_raised(
        &[
            ["100", "3", "1.20"],
            ["200", "12", "0.80"],
            ["300", "7", "2.05"],
        ],
        &[(0, 0, "1")],
    ));
    let found = tables(page(&out, 1));
    assert_eq!(found.len(), 1, "{}", markdown(&out));
    let (header_rows, rows) = &found[0];
    assert_eq!(*header_rows, 0, "{}", markdown(&out));
    assert_eq!(rows[0], ["100 1", "3", "1.20"], "{}", markdown(&out));
}

/// A row of fields between two rules (labels in a small face over bold values, a divider
/// between each two fields), as a form prints it: a raised marker after a value reads apart
/// from it, so the value stays its number; a raised power after a unit stays.
#[test]
fn a_marker_after_a_pair_value_reads_set_apart() {
    let mut c =
        String::from("0.5 w 42.4 759.88 m 270.5 759.88 l S 42.4 737.08 m 270.5 737.08 l S ");
    for x in [88.06, 145.06] {
        c += &format!("{x} 748.5 m {x} 760 l S ");
    }
    let fields = [
        (43.7, "Tally", "00123"),
        (89.3, "Count", "100"),
        (146.3, "Floor", "25 m"),
    ];
    for (x, label, value) in fields {
        c += &show("F1", 6.6, x, 751.8, label);
        c += &show("F2", 9.5, x - 1.2, 738.8, value);
    }
    let after = |x: f32, v: &str| x - 1.2 + bold_width(v, 9.5);
    c += &show("F2", 6.6, after(89.3, "100"), 741.5, "1");
    c += &show("F2", 6.6, after(146.3, "25 m"), 741.5, "2");
    c += &show("F1", 9.5, 42.5, 120.0, "Sample Works");
    let out = read(&pdf(&[Page::text(c)], ""));
    let found = tables(page(&out, 1));
    assert_eq!(found.len(), 1, "{}", markdown(&out));
    assert_eq!(
        found[0].1,
        [["Tally", "00123"], ["Count", "100 1"], ["Floor", "25 m2"]],
        "{}",
        markdown(&out)
    );
}

/// The width of `text` in Helvetica-Bold at `size`: a little wider than Helvetica.
fn bold_width(text: &str, size: f32) -> f32 {
    1.06 * helvetica_width(text, size)
}

/// A page of nine ruled tables, three across and three down, of two columns each: the tables
/// of a row start at one height and end at three.
fn page_of_ruled_tables() -> Vec<u8> {
    let words = [
        "Fruit", "Count", "Apples", "3", "Pears", "12", "Plums", "7", "Figs", "9",
    ];
    let mut c = show("F1", 10.0, 40.0, 780.0, "A paragraph before the tables.");
    c += "0.5 w ";
    for t in 0..9usize {
        let (left, top) = (
            40.0 + 180.0 * (t % 3) as f32,
            740.0 - 230.0 * (t / 3) as f32,
        );
        let rows = 3 + (t + t / 3) % 3;
        let bottom = top - 30.0 * rows as f32;
        for k in 0..=rows {
            let y = top - 30.0 * k as f32;
            c += &format!("{left} {y} m {} {y} l S ", left + 150.0);
        }
        for k in 0..=2 {
            let x = left + 75.0 * k as f32;
            c += &format!("{x} {top} m {x} {bottom} l S ");
        }
        for r in 0..rows {
            for k in 0..2 {
                let (x, y) = (left + 6.0 + 75.0 * k as f32, top - 30.0 * r as f32 - 20.0);
                c += &show("F1", 10.0, x, y, words[(2 * r + k + t) % words.len()]);
            }
        }
    }
    pdf(&[Page::text(c)], "")
}

/// Two reads of one file are the same, byte for byte: the model JSON too, with the regions
/// of the document in one order (which the Markdown does not show). The grids of a page were
/// taken from a map in its own order, which differs from one read to the next, and the
/// regions of tables side by side followed it.
#[test]
fn two_reads_of_one_file_give_the_same_json() {
    let bytes = page_of_ruled_tables();
    let json = || serde_json::to_string(&read(&bytes).document).unwrap();
    let first = json();
    assert_eq!(first.matches("\"kind\":\"table\"").count(), 9, "{first}");
    for _ in 0..7 {
        assert!(json() == first, "two reads of one page differ");
    }
}

#[test]
fn ruled_table_grid() {
    let out = read(&ruled_page(&[
        ["Fruit", "Count", "Price"],
        ["Apples", "3", "1.20"],
        ["Pears", "12", "0.80"],
        ["Plums", "7", "2.05"],
    ]));
    let blocks = page(&out, 1);
    let found = tables(blocks);
    assert_eq!(
        found,
        [(
            1,
            vec![
                vec!["Fruit", "Count", "Price"],
                vec!["Apples", "3", "1.20"],
                vec!["Pears", "12", "0.80"],
                vec!["Plums", "7", "2.05"],
            ]
            .into_iter()
            .map(|r| r.into_iter().map(String::from).collect())
            .collect()
        )]
    );
    // The table stands between the paragraphs, in reading order.
    let order: Vec<&str> = blocks
        .iter()
        .skip(1)
        .map(|b| match b {
            Block::Table { .. } => "table",
            Block::Paragraph { .. } => "paragraph",
            _ => "other",
        })
        .collect();
    assert_eq!(order, ["paragraph", "table", "paragraph"]);
    assert_eq!(
        paragraphs(blocks),
        [
            "A paragraph before the table.",
            "A paragraph after the table."
        ]
    );
}

/// A 3 x 3 ruled grid is one table region, found by the ruled pass, and holds the runs of its
/// nine cells.
#[test]
fn ruled_grid_is_a_table_region() {
    let bytes = ruled_page(&[
        ["Fruit", "Count", "Price"],
        ["Apples", "3", "1.20"],
        ["Pears", "12", "0.80"],
    ]);
    common::assert_every_run_in_one_region(&bytes);
    let (_, pages) = common::read_regions(&bytes);
    let tables: Vec<&rezzer_read_pdf::layoutregions::Region> = pages
        .iter()
        .flat_map(|p| &p.regions)
        .filter(|r| r.kind == rezzer_read_pdf::layoutregions::Kind::Table)
        .collect();
    assert_eq!(tables.len(), 1, "{pages:#?}");
    assert_eq!(tables[0].signals[0].id, "pdf.ruled");
    assert_eq!(tables[0].prims.len(), 9, "{:?}", tables[0].prims);
}

/// The bounds of a ruled table reach its outer rules, past the box of its runs, and the
/// paragraphs around it are regions of their own at their blocks.
#[test]
fn a_ruled_table_region_reaches_its_rules() {
    let out = read(&ruled_page(&[
        ["Fruit", "Count", "Price"],
        ["Apples", "3", "1.20"],
        ["Pears", "12", "0.80"],
    ]));
    let regions = &out.document.regions;
    let table = regions
        .iter()
        .find(|n| n.kind == rezzer_model::RegionKind::Table)
        .expect("a table region");
    assert_eq!(table.bounds, [72.0, 610.0, 432.0, 700.0], "{table:#?}");
    assert_eq!(table.anchor.0, "p1:t1");
    assert!(
        matches!(&table.evidence[..], [rezzer_model::Evidence::Rule { id, .. }] if id == "pdf.ruled"),
        "{table:#?}"
    );
    let paragraphs: Vec<&str> = regions
        .iter()
        .filter(|n| n.kind == rezzer_model::RegionKind::Paragraph)
        .map(|n| n.anchor.0.as_str())
        .collect();
    // The engine may decide the text above and below the table as one paragraph
    // region (one segment), at its first block; a pre-pass finder gave each block its own.
    assert!(
        paragraphs == ["p1:b1", "p1:b2"] || paragraphs == ["p1:b1"],
        "{regions:#?}"
    );
}

/// A grid of drawn rules over most of the page (the page frame) is refused: its
/// runs stay paragraphs, each in a paragraph region that says why the grid is no table.
#[test]
fn refused_grid_keeps_its_text_in_paragraph_regions_with_the_reason() {
    let mut c = String::from("0.5 w ");
    for y in [60.0, 410.0, 760.0] {
        c += &format!("30 {y} m 565 {y} l S ");
    }
    for x in [30.0, 297.0, 565.0] {
        c += &format!("{x} 60 m {x} 760 l S ");
    }
    let texts = ["Muster GmbH", "Erika Mustermann", "1.234,56"];
    c += &show("F1", 10.0, 40.0, 740.0, texts[0]);
    c += &show("F1", 10.0, 307.0, 740.0, texts[1]);
    c += &show("F1", 10.0, 40.0, 390.0, texts[2]);
    let bytes = pdf(&[Page::text(c)], "");
    common::assert_every_run_in_one_region(&bytes);
    let (out, pages) = common::read_engine_pages(&bytes);
    assert!(
        out.document
            .losses
            .iter()
            .any(|l| l.what.contains("it covers most of the page")),
        "{:?}",
        out.document.losses
    );
    let page = &pages[0];
    for t in texts {
        let holders: Vec<&rezzer_read_pdf::layoutregions::Region> = page
            .regions
            .regions
            .iter()
            .filter(|r| common::region_texts(page, r).iter().any(|x| x.contains(t)))
            .collect();
        assert_eq!(holders.len(), 1, "{t}: {holders:#?}");
        assert_eq!(
            holders[0].kind,
            rezzer_read_pdf::layoutregions::Kind::Paragraph,
            "{t}"
        );
        assert!(
            holders[0]
                .unsure
                .iter()
                .any(|u| u.contains("it covers most of the page")),
            "{t}: {:?}",
            holders[0].unsure
        );
    }
}

#[test]
fn missing_inner_rules_join_ruled_cells() {
    // A 3 x 3 grid: no rule between the first two cells of row 1, so they are one cell over
    // two columns; no rule below the first cell of row 2, so it goes down over row 3.
    let mut c = String::from("0.5 w ");
    for (y, x0) in [(700, 72), (670, 72), (640, 192), (610, 72)] {
        c += &format!("{x0} {y} m 432 {y} l S ");
    }
    for (x, y1) in [(72, 700), (192, 670), (312, 700), (432, 700)] {
        c += &format!("{x} 610 m {x} {y1} l S ");
    }
    for (x, y, text) in [
        (78.0, 680.0, "Region"),
        (318.0, 680.0, "Total"),
        (78.0, 650.0, "North"),
        (198.0, 650.0, "3"),
        (318.0, 650.0, "1.20"),
        (198.0, 620.0, "12"),
        (318.0, 620.0, "0.80"),
    ] {
        c += &show("F1", 10.0, x, y, text);
    }
    let out = read(&pdf(&[Page::text(c)], ""));
    let rows = page(&out, 1)
        .iter()
        .find_map(|b| match b {
            Block::Table { rows, .. } => Some(rows.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no table: {:?}", out.document.losses));
    assert_eq!(
        texts(&rows),
        [
            vec!["Region", "Total"],
            vec!["North", "3", "1.20"],
            vec!["12", "0.80"]
        ]
    );
    assert_eq!((rows[0][0].col_span, rows[0][0].row_span), (2, 1));
    assert_eq!((rows[1][0].col_span, rows[1][0].row_span), (1, 2));
}

#[test]
fn form_boxes_are_not_a_table() {
    // The tax form's only table is the tagged one.
    let irs = read_corpus("irs-f1040-2025.pdf");
    assert_eq!(all_tables(&irs), 1);
    // The direct deposit form is not tagged: its boxes and its sample check are no table.
    let sf = read_corpus("pdfbox-sf1199a-direct-deposit.pdf");
    assert_eq!(all_tables(&sf), 0);
    // The check's lone line may be kept as laid out (no region type has clear
    // evidence for it; a right read turned Spatial): its text stays whole.
    let laid_out = page(&sf, 4).iter().any(|b| match b {
        Block::Spatial { lines, .. } => lines
            .iter()
            .any(|l| l.pieces.iter().any(|p| p.text.contains("AUSTIN, TEXAS"))),
        _ => false,
    });
    assert!(
        laid_out
            || paragraphs(page(&sf, 4))
                .iter()
                .any(|p| p.contains("AUSTIN, TEXAS"))
    );
}

#[test]
fn borderless_table_from_gutters() {
    let out = read_corpus("pypdf-multicolumn.pdf");
    let blocks = page(&out, 3);
    let found = tables(blocks);
    assert_eq!(found.len(), 1, "{found:?}");
    let (header_rows, rows) = &found[0];
    assert_eq!(*header_rows, 1);
    assert_eq!(
        rows[0],
        [
            "Country",
            "Population (millions)",
            "Area (km2)",
            "Capital",
            "Official Language"
        ]
    );
    assert_eq!(rows.len(), 6);
    assert_eq!(
        rows[2],
        [
            "Belgium",
            "11.5",
            "30,689",
            "Brussels",
            "Dutch, French, German"
        ]
    );
    // The caption stays a paragraph before the table.
    assert_eq!(
        paragraphs(blocks).first().map(String::as_str),
        Some("Table 1: EU Countries Information")
    );
}

#[test]
fn two_column_prose_is_not_a_table() {
    let out = read_corpus("pypdf-multicolumn.pdf");
    for n in [1, 2] {
        assert!(tables(page(&out, n)).is_empty(), "page {n}");
    }
    assert!(
        !out.document
            .losses
            .iter()
            .any(|l| l.what.contains("Possible table")),
        "{:?}",
        out.document.losses
    );
}

#[test]
fn rotated_margin_text_is_not_a_table() {
    // Prose in the body, and three lines of margin text turned a quarter, each with two
    // parts far apart along it, as a stamp or a running link down the margin. Read in its
    // own frame, the turned text would line up in two columns.
    //
    // This cannot isolate the guard that keeps turned runs out of a table: the reading order
    // gives turned text lines of their own after the page's text, and all runs of one
    // turned line start at the same x on the page, so their pieces never stand side by
    // side. The test holds the result either way.
    let mut c = String::new();
    for k in 0..6 {
        c += &show(
            "F1",
            10.0,
            72.0,
            700.0 - 14.0 * k as f32,
            &format!("Body line {k} of a short paragraph that reads as prose here."),
        );
    }
    for k in 0..3 {
        let x = 560.0 + 12.0 * k as f32;
        c += &format!("BT /F1 10 Tf 0 1 -1 0 {x} 100 Tm (doi {k}) Tj ET ");
        c += &format!("BT /F1 10 Tf 0 1 -1 0 {x} 400 Tm (page {k}) Tj ET ");
    }
    let out = read(&pdf(&[Page::text(c)], ""));
    let blocks = page(&out, 1);
    assert!(tables(blocks).is_empty(), "{:?}", tables(blocks));
    let all = paragraphs(blocks).join("\n");
    assert!(all.contains("doi 0") && all.contains("page 2"), "{all}");
}

/// A caption names a table and short pieces stand in columns, but one line has text in the
/// gutter between two columns: no grid holds it.
fn gutter_region_page() -> Vec<u8> {
    let mut c = show("F1", 10.0, 72.0, 760.0, "Table 3: Sample sizes");
    let rows = [
        ("Site A", "12", "spring"),
        ("Site B", "15", "summer"),
        ("Site C", "9", "autumn"),
    ];
    for (k, (a, b, s)) in rows.iter().enumerate() {
        let y = 736.0 - 24.0 * k as f32;
        c += &show("F1", 10.0, 72.0, y, a);
        c += &show("F1", 10.0, 200.0, y, b);
        c += &show("F1", 10.0, 300.0, y, s);
    }
    c += &show("F1", 10.0, 250.0, 724.0, "late");
    pdf(&[Page::text(c)], "")
}

#[test]
fn unsure_region_keeps_paragraphs_with_note() {
    // The text of the region of `gutter_region_page` stays paragraphs, with a note where the
    // region stands and a loss.
    let out = read(&gutter_region_page());
    let blocks = page(&out, 1);
    assert!(tables(blocks).is_empty(), "{:?}", tables(blocks));
    let note = "Possible table on page 1 not rebuilt (reason: some of its text stands between \
                its columns)";
    let paras = paragraphs(blocks);
    assert!(paras.iter().any(|p| p == note), "{paras:?}");
    assert!(paras.iter().any(|p| p.contains("Site B")), "{paras:?}");
    let loss = out
        .document
        .losses
        .iter()
        .find(|l| l.what == note)
        .unwrap_or_else(|| panic!("{:?}", out.document.losses));
    assert_eq!(loss.why, LossReason::Uncertain);
    assert_eq!(loss.severity, Severity::Info);
    assert_eq!(out.completeness, Completeness::Complete);
}

#[test]
fn a_stop_inside_a_tagged_list_names_the_item_it_cut() {
    // Items `w0.` to `w11.`: the text limit lets the items with one digit through, so the
    // list keeps ten items and the stop cuts the eleventh.
    let out = read_with(
        &common::tagged_lines(12, "list", None),
        Limits {
            max_text_bytes: 4,
            ..Limits::default()
        },
    );
    match &page(&out, 1)[1..] {
        [Block::List { items, .. }] => assert_eq!(items.len(), 10),
        other => panic!("{other:?}"),
    }
    let cut: Vec<&str> = out
        .document
        .losses
        .iter()
        .filter(|l| l.why == LossReason::Limit)
        .map(|l| l.what.as_str())
        .collect();
    assert_eq!(cut.len(), 1, "{cut:?}");
    assert!(
        cut[0].ends_with("page 1 from item 11 of list p1:b1 on is not read"),
        "{cut:?}"
    );
}

#[test]
fn a_stop_inside_a_tagged_table_keeps_its_rows_before() {
    let out = read_with(
        &common::tagged_lines(12, "table", None),
        Limits {
            max_text_bytes: 4,
            ..Limits::default()
        },
    );
    let found = tables(page(&out, 1));
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].1.len(), 10);
    let cut: Vec<&str> = out
        .document
        .losses
        .iter()
        .filter(|l| l.why == LossReason::Limit)
        .map(|l| l.what.as_str())
        .collect();
    assert_eq!(cut.len(), 1, "{cut:?}");
    assert!(
        cut[0].ends_with("page 1 from row 11 of table p1:t1 on is not read"),
        "{cut:?}"
    );
}

#[test]
fn a_row_split_by_a_page_break_is_one_row() {
    // One tagged row whose first cell stands on page 1 and second cell on page 2.
    let out = read(&common::wide_row(2));
    assert_eq!(
        tables(page(&out, 1)),
        [(0, vec![vec!["w0".to_string(), "w1".to_string()]])]
    );
    assert!(tables(page(&out, 2)).is_empty());
    assert_eq!(out.completeness, Completeness::Complete);
}

#[test]
fn ticket_box_next_to_table() {
    // A 6-column ruled table, and above it a box whose left side is drawn twice, 1.5 and
    // 0.8 points left of the table's fourth column rule. The column rules stop in row 3 (one
    // cell over the whole row); in row 4 only the fourth one is drawn (two cells).
    let xs = [56.0, 105.0, 143.0, 413.0, 461.0, 500.0, 539.0];
    let ys = [600.0, 580.0, 560.0, 540.0, 520.0];
    let mut c = String::from("0.5 w ");
    c += "411.5 640 127 50 re S 412.2 640.5 126.1 49 re S ";
    c += &show("F1", 9.0, 420.0, 670.0, "Fare");
    c += &show("F1", 9.0, 420.0, 652.0, "10.00");
    for y in ys {
        c += &format!("56 {y} m 539 {y} l S ");
    }
    for x in [56.0, 539.0] {
        c += &format!("{x} 520 m {x} 600 l S ");
    }
    for x in &xs[1..6] {
        c += &format!("{x} 560 m {x} 600 l S ");
    }
    c += "413 520 m 413 540 l S ";
    let rows = [
        ["Date", "Time", "From / To", "Car", "Seat", "Class"],
        ["2030-01-02", "10:15", "Alpha / Beta", "3", "*", "2"],
    ];
    for (r, row) in rows.iter().enumerate() {
        for (k, text) in row.iter().enumerate() {
            c += &show("F1", 8.0, xs[k] + 4.0, ys[r] - 14.0, text);
        }
    }
    c += &show("F1", 8.0, 60.0, 546.0, "Reserved seats only");
    c += &show("F1", 8.0, 60.0, 526.0, "Ticket 1000001");
    c += &show("F1", 8.0, 417.0, 526.0, "Price 10.00");
    let out = read(&pdf(&[Page::text(c)], ""));
    let found = tables(page(&out, 1));
    assert_eq!(found.len(), 1, "{found:?}");
    let rows = &found[0].1;
    assert_eq!(rows.len(), 4, "{rows:?}");
    assert_eq!(rows[0].len(), 6, "{rows:?}");
    assert_eq!(rows[1].len(), 6, "{rows:?}");
    assert_eq!(rows[1][4], "*", "{rows:?}");
    assert_eq!(rows[2], ["Reserved seats only"], "{rows:?}");
    assert_eq!(rows[3], ["Ticket 1000001", "Price 10.00"], "{rows:?}");
    let md = markdown(&out);
    assert!(
        md.contains(
            "| Reserved seats only |  |  |  |  |  |\n\
             | Ticket 1000001 |  |  | Price 10.00 |  |  |\n"
        ),
        "{md}"
    );
    // The text stands once in the table; the note names the merged cell by it.
    let table = md.split("Merged cells:").next().unwrap_or_default();
    assert_eq!(table.matches("Reserved seats only").count(), 1, "{md}");
    assert!(
        md.contains(
            "\n\nMerged cells: `Reserved seats only` (row 3 column 1) over 6 columns, \
             `Ticket 1000001` (row 4 column 1) over 3 columns, `Price 10.00` (row 4 column 4) \
             over 3 columns. Each has its text in its first cell, the cells it covers are \
             empty.\n"
        ),
        "{md}"
    );
}

/// A ruled grid of 20 columns and 3 rows with text in every cell, and no caption.
fn wide_ruled_grid() -> Vec<u8> {
    let mut c = String::from("0.5 w ");
    for k in 0..=3 {
        let y = 700.0 - 20.0 * k as f32;
        c += &format!("40 {y} m 540 {y} l S ");
    }
    for k in 0..=20 {
        let x = 40.0 + 25.0 * k as f32;
        c += &format!("{x} 640 m {x} 700 l S ");
    }
    for r in 0..3 {
        for k in 0..20 {
            let x = 43.0 + 25.0 * k as f32;
            let y = 686.0 - 20.0 * r as f32;
            c += &show("F1", 8.0, x, y, &format!("{}{k}", ['a', 'b', 'c'][r]));
        }
    }
    pdf(&[Page::text(c)], "")
}

#[test]
fn wide_ruled_grid_says_so() {
    let out = read(&wide_ruled_grid());
    let blocks = page(&out, 1);
    assert!(tables(blocks).is_empty(), "{:?}", tables(blocks));
    let note = "Possible table on page 1 not rebuilt (reason: it has more than 15 columns)";
    let paras = paragraphs(blocks);
    assert!(paras.iter().any(|p| p == note), "{paras:?}");
    let losses: Vec<_> = out
        .document
        .losses
        .iter()
        .filter(|l| l.what.contains("Possible table"))
        .collect();
    assert_eq!(losses.len(), 1, "{losses:?}");
    assert_eq!(losses[0].what, note);
    assert_eq!(losses[0].why, LossReason::Uncertain);
    assert_eq!(losses[0].severity, Severity::Info);
}

/// A ruled table of 3 by `xs.len() - 1` cells between the column rules `xs`, rows of 20
/// points from y 700 down, each cell holding `<tag><row><column>`.
fn ruled_cells(xs: &[f32], tag: &str) -> String {
    let (x0, x1) = (xs[0], xs[xs.len() - 1]);
    let mut c = String::new();
    for k in 0..4 {
        let y = 700.0 - 20.0 * k as f32;
        c += &format!("{x0} {y} m {x1} {y} l S ");
    }
    for x in xs {
        c += &format!("{x} 640 m {x} 700 l S ");
    }
    for r in 0..3 {
        for (k, x) in xs[..xs.len() - 1].iter().enumerate() {
            let y = 686.0 - 20.0 * r as f32;
            c += &show("F1", 8.0, x + 4.0, y, &format!("{tag}{r}{k}"));
        }
    }
    c
}

/// A sentence printed over the last row of a ruled table, its word gap on a column
/// rule, is no text of the table's cells: it is read as a paragraph next to the table, with a
/// note that says why. The rows above keep their cells.
#[test]
fn a_sentence_over_a_ruled_row_is_a_paragraph_next_to_the_table() {
    let xs = [50.0f32, 150.0, 250.0, 350.0];
    let mut c = String::from("0.5 w ");
    for k in 0..5 {
        let y = 700.0 - 20.0 * k as f32;
        c += &format!("{} {y} m {} {y} l S ", xs[0], xs[3]);
    }
    for x in xs {
        c += &format!("{x} 620 m {x} 700 l S ");
    }
    let rows = [
        ["Teil", "Menge", "Lager"],
        ["Muster A", "2", "Nord"],
        ["Muster B", "1", "West"],
    ];
    for (r, row) in rows.iter().enumerate() {
        let y = 686.0 - 20.0 * r as f32;
        for (k, t) in row.iter().enumerate() {
            c += &show("F1", 8.0, xs[k] + 4.0, y, t);
        }
    }
    // The sentence: its first words end right before the rule at 150, the rest starts a word
    // gap after it and runs over the rule at 250.
    let first = "die Ware wird nach dem";
    let x0 = 149.0 - helvetica_width(first, 8.0);
    c += &show("F1", 8.0, x0, 626.0, first);
    c += &show(
        "F1",
        8.0,
        151.5,
        626.0,
        "Erhalt der Rechnung geliefert und bezahlt",
    );
    let out = read(&pdf(&[Page::text(c)], ""));
    let found = tables(page(&out, 1));
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(
        found[0].1,
        [
            ["Teil", "Menge", "Lager"],
            ["Muster A", "2", "Nord"],
            ["Muster B", "1", "West"],
        ],
        "{found:?}"
    );
    let paras = paragraphs(page(&out, 1));
    assert!(
        paras
            .iter()
            .any(|p| p == "die Ware wird nach dem Erhalt der Rechnung geliefert und bezahlt"),
        "{paras:?}"
    );
    let notes: Vec<&str> = out
        .document
        .losses
        .iter()
        .map(|l| l.what.as_str())
        .collect();
    assert!(
        notes.contains(
            &"text over the table on page 1 that starts with \"die Ware wird nach dem \
              Erhalt\" reads as a sentence across the columns of its row: it is read as a \
              paragraph next to the table"
        ),
        "{notes:?}"
    );
}

#[test]
fn rules_close_together_do_not_chain() {
    // Two tables 3.6 points apart with a short tick between their positions far below: two
    // tables of three columns.
    let mut c = String::from("0.5 w ");
    c += &ruled_cells(&[50.0, 130.0, 210.0, 290.0], "L");
    c += &ruled_cells(&[293.6, 373.6, 453.6, 533.6], "R");
    c += "291.8 100 m 291.8 110 l S ";
    let out = read(&pdf(&[Page::text(c)], ""));
    let found = tables(page(&out, 1));
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(
        found
            .iter()
            .all(|(_, rows)| rows.iter().all(|r| r.len() == 3)),
        "{found:?}"
    );
    // A barcode of bars every 1.8 points, stroked or filled thin, below a table whose column
    // rules lie in the bars' range: the table keeps its four columns.
    let xs = [330.0, 370.0, 410.0, 450.0, 490.0];
    for filled in [false, true] {
        let mut c = String::from("0.5 w ");
        let mut x = 400.0f32;
        while x < 500.0 {
            c += &if filled {
                format!("{x} 100 0.5 40 re f ")
            } else {
                format!("{x} 100 m {x} 140 l S ")
            };
            x += 1.8;
        }
        c += &ruled_cells(&xs, "c");
        let out = read(&pdf(&[Page::text(c)], ""));
        let found = tables(page(&out, 1));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].1[0], ["c00", "c01", "c02", "c03"], "{found:?}");
    }
}

#[test]
fn form_boxes_give_one_note_per_page() {
    // Twelve ruled boxes of three columns and two rows with a label in each row of the first
    // column: one note for the page that counts them.
    let mut c = String::from("0.5 w ");
    for i in 0..12 {
        let top = 780.0 - 60.0 * i as f32;
        for k in 0..3 {
            let y = top - 20.0 * k as f32;
            c += &format!("50 {y} m 500 {y} l S ");
        }
        for k in 0..4 {
            let x = 50.0 + 150.0 * k as f32;
            c += &format!("{x} {} m {x} {top} l S ", top - 40.0);
        }
        c += &show("F1", 8.0, 54.0, top - 14.0, &format!("Name {i}"));
        c += &show("F1", 8.0, 54.0, top - 34.0, &format!("Address {i}"));
    }
    let out = read(&pdf(&[Page::text(c)], ""));
    let note = "Possible tables on page 1 not rebuilt: 12 (most of their cells are empty)";
    let paras = paragraphs(page(&out, 1));
    assert_eq!(
        paras
            .iter()
            .filter(|p| p.contains("Possible table"))
            .count(),
        1,
        "{paras:?}"
    );
    assert!(paras.iter().any(|p| p == note), "{paras:?}");
    assert!(paras.iter().any(|p| p.contains("Address 11")), "{paras:?}");
    let losses: Vec<_> = out
        .document
        .losses
        .iter()
        .filter(|l| l.what.contains("Possible table"))
        .collect();
    assert_eq!(losses.len(), 1, "{losses:?}");
    assert_eq!(losses[0].why, LossReason::Uncertain);
}

#[test]
fn a_grid_next_to_a_figure_caption_gets_no_note() {
    // A ruled grid with text in every cell, its first row spanning, under a figure caption:
    // not a table, and no note says it may be one.
    let mut c = String::from("0.5 w ");
    c += &ruled_cells(&[50.0, 130.0, 210.0, 290.0], "f");
    c += &show("F1", 9.0, 50.0, 630.0, "Figure 3: A chart of the results");
    let out = read(&pdf(&[Page::text(c)], ""));
    assert!(tables(page(&out, 1)).is_empty());
    assert!(
        !out.document
            .losses
            .iter()
            .any(|l| l.what.contains("Possible table")),
        "{:?}",
        out.document.losses
    );
}

/// A ruled parts list whose drawing column holds "Abb. 3"
/// cells is a table read by its rules. Such a cell points to a figure, it captions none; only
/// a caption alone on its line in a grid speaks for a chart.
#[test]
fn a_ruled_table_with_figure_reference_cells_is_a_table() {
    let xs = [50.0f32, 150.0, 250.0, 350.0];
    let rows = [
        ["Teil", "Menge", "Zeichnung"],
        ["Muster A", "2", "Abb. 3"],
        ["Muster B", "1", "Abb. 4"],
        ["Muster C", "4", "Abbildung 5"],
    ];
    let mut c = String::from("0.5 w ");
    for k in 0..5 {
        let y = 700.0 - 20.0 * k as f32;
        c += &format!("{} {y} m {} {y} l S ", xs[0], xs[3]);
    }
    for x in xs {
        c += &format!("{x} 620 m {x} 700 l S ");
    }
    for (r, row) in rows.iter().enumerate() {
        let y = 686.0 - 20.0 * r as f32;
        for (k, t) in row.iter().enumerate() {
            c += &show("F1", 8.0, xs[k] + 4.0, y, t);
        }
    }
    let out = read(&pdf(&[Page::text(c)], ""));
    let found = tables(page(&out, 1));
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].1, rows, "{found:?}");
    // The grid's own rules read it, not a reader without rules after a refusal.
    let note = out
        .document
        .regions
        .iter()
        .find(|r| r.anchor.0 == "p1:t1")
        .expect("the table's region");
    assert!(
        note.evidence
            .iter()
            .any(|e| matches!(e, rezzer_model::Evidence::Rule { id, .. } if id == "pdf.ruled")),
        "{note:#?}"
    );
}

/// The drawing of a grid next to a figure caption is a figure with no media
/// block of its own and no text (the grid's text is its own region): it wrote nothing on the
/// page, so its region stands at the page. A figure or code region with text and no media block
/// keeps the block of its text (lib.rs); no such region occurs in the three dump sets.
#[test]
fn a_figure_without_a_media_block_or_text_stands_at_the_page() {
    let mut c = String::from("0.5 w ");
    c += &ruled_cells(&[50.0, 130.0, 210.0, 290.0], "f");
    c += &show("F1", 9.0, 50.0, 630.0, "Figure 3: A chart of the results");
    let out = read(&pdf(&[Page::text(c)], ""));
    let figures: Vec<&rezzer_model::RegionNote> = out
        .document
        .regions
        .iter()
        .filter(|r| r.kind == rezzer_model::RegionKind::Figure)
        .collect();
    assert_eq!(figures.len(), 1, "{:#?}", out.document.regions);
    assert_eq!(figures[0].anchor.0, "p1", "{figures:#?}");
    assert!(
        figures[0].evidence.iter().any(|e| matches!(
            e,
            rezzer_model::Evidence::Rule { id, .. } if id == "figure.drawn_caption"
        )),
        "{figures:#?}"
    );
}

#[test]
fn side_by_side_lists_are_no_table() {
    // Left: labels and values; right, 260 points away: a label and value column of another
    // pitch. The baselines of the sides do not line up. No table may mix the two sides, each
    // side reads whole and is a table of labels and values.
    let left = [
        ("Guest", "A. Sample"),
        ("Room", "101"),
        ("Arrival", "2030-01-02"),
        ("Departure", "2030-01-05"),
    ];
    let right = [("Folio", "1000"), ("Copy", "Original"), ("Cashier", "77")];
    let mut c = String::new();
    for (k, (l, v)) in left.iter().enumerate() {
        let y = 650.6 - 11.6 * k as f32;
        c += &show("F1", 8.0, 18.0, y, l);
        c += &show("F1", 8.0, 90.0, y, v);
    }
    for (k, (l, v)) in right.iter().enumerate() {
        let y = 646.3 - 15.9 * k as f32;
        c += &show("F1", 8.0, 432.0, y, l);
        c += &show("F1", 8.0, 500.0, y, v);
    }
    let out = read(&pdf(&[Page::text(c)], ""));
    let blocks = page(&out, 1);
    let left_words: Vec<&str> = left.iter().flat_map(|(l, v)| [*l, *v]).collect();
    let right_words: Vec<&str> = right.iter().flat_map(|(l, v)| [*l, *v]).collect();
    for (_, rows) in tables(blocks) {
        let cells: Vec<&String> = rows.iter().flatten().collect();
        let has = |words: &[&str]| cells.iter().any(|c| words.iter().any(|w| c.contains(w)));
        assert!(
            !(has(&left_words) && has(&right_words)),
            "a table mixes both sides: {rows:?}"
        );
    }
    // Each side is a table of labels and values.
    let kv = |rows: &[(&str, &str)]| -> Vec<Vec<String>> {
        rows.iter()
            .map(|(l, v)| vec![l.to_string(), v.to_string()])
            .collect()
    };
    assert_eq!(tables(blocks), [(0, kv(&left)), (0, kv(&right))]);
    // Each side is one stretch of the page's text.
    let mut flat = String::new();
    for b in blocks {
        match b {
            Block::Paragraph { inlines, .. } => {
                flat.push_str(&plain_text(inlines));
                flat.push('\n');
            }
            Block::Table { rows, .. } => {
                for c in rows.iter().flatten() {
                    flat.push_str(&plain_text(&c.inlines));
                    flat.push('\n');
                }
            }
            _ => {}
        }
    }
    let at = |w: &str| flat.find(w).unwrap_or_else(|| panic!("{w} in {flat}"));
    let (l0, l1) = (at("Guest"), at("2030-01-05"));
    for w in &right_words {
        let p = at(w);
        assert!(p > l1 || p < l0, "{w} inside the left side: {flat}");
    }
    let (r0, r1) = (at("Folio"), at("77"));
    for w in &left_words {
        let p = at(w);
        assert!(p > r1 || p < r0, "{w} inside the right side: {flat}");
    }
}

/// The page of rows whose two cells have different font sizes: `shape` 0 is label 8 pt and
/// value 12 pt top-aligned, 1 is label 8 pt and value 14 pt centred, 2 is code with smaller
/// line numbers a little above its baseline, 3 a glossary of bold 9 pt terms 2 points below
/// the first line of 11 pt definitions that wrap. Shapes 4 to 7 are shape 0 with a run of
/// spaces in 12 pt on each value line: before the value on its baseline, after it 0.5 point
/// higher, after it on its baseline, and after it 0.5 point lower.
fn two_size_rows(shape: usize) -> Vec<u8> {
    let mut c = String::new();
    match shape {
        4..=7 => {
            let (x, dy) = [(140.0, 0.0), (300.0, 0.5), (300.0, 0.0), (300.0, -0.5)][shape - 4];
            for r in 0..6 {
                let top = 700.0 - 20.0 * r as f32;
                let base = top - 12.0 * 0.718;
                c += &show("F1", 8.0, 50.0, top - 8.0 * 0.718, &format!("Label {r}"));
                if x < 200.0 {
                    c += &show("F1", 12.0, x, base + dy, "      ");
                }
                c += &show("F1", 12.0, 200.0, base, &format!("Value {r}"));
                if x > 200.0 {
                    c += &show("F1", 12.0, x, base + dy, "      ");
                }
            }
        }
        0 | 1 => {
            let (value, k) = if shape == 0 {
                (12.0, 0.718)
            } else {
                (14.0, 0.36)
            };
            for r in 0..6 {
                let top = 700.0 - 20.0 * r as f32;
                c += &show("F1", 8.0, 50.0, top - 8.0 * k, &format!("Label {r}"));
                c += &show("F1", value, 200.0, top - value * k, &format!("Value {r}"));
            }
        }
        2 => {
            for r in 0..15 {
                let y = 700.0 - 12.0 * r as f32;
                c += &show("F1", 7.0, 50.0, y + 1.5, &format!("{}", r + 1));
                c += &show(
                    "F1",
                    9.5,
                    75.0,
                    y,
                    &format!("let value_{r} = compute(x, {r});"),
                );
            }
        }
        _ => {
            let mut y = 720.0f32;
            for r in 0..8 {
                c += &show("F2", 9.0, 50.0, y - 2.0, &format!("Term{r}"));
                let lines = 1 + r % 3;
                for j in 0..lines {
                    let t = format!("Definition {r} part {j}");
                    c += &show("F1", 11.0, 160.0, y - 13.5 * j as f32, &t);
                }
                y -= 13.5 * lines as f32 + 6.0;
            }
        }
    }
    pdf(&[Page::text(c)], "")
}

#[test]
fn rows_of_two_sizes_stay_rows() {
    // The baselines of the two cells differ by what the size difference explains, the same
    // on every row: the cells are rows, not two columns.
    let first = [
        ["Label 0", "Value 0"],
        ["Label 0", "Value 0"],
        ["1", "let value_0 = compute(x, 0);"],
        ["Term0", "Definition 0 part 0"],
        ["Label 0", "Value 0"],
        ["Label 0", "Value 0"],
        ["Label 0", "Value 0"],
        ["Label 0", "Value 0"],
    ];
    let mut wrong = Vec::new();
    for (shape, want) in first.iter().enumerate() {
        let out = read(&two_size_rows(shape));
        let found = tables(page(&out, 1));
        let row = found.first().map(|t| t.1[0].clone()).unwrap_or_default();
        let holds = |w: &str| row.iter().any(|c| c.trim() == w);
        // With a run of spaces on the value lines, rows may stay lines of text: each label
        // is then read right before its value.
        let flat = format!("{:?} {:?}", paragraphs(page(&out, 1)), found);
        let at = |w: &str| flat.find(w).unwrap_or(usize::MAX);
        let as_rows = at("Label 0") < at("Value 0") && at("Value 0") < at("Label 1");
        let table = found.len() == 1 && want.iter().all(|w| holds(w));
        if !(table || (shape >= 4 && as_rows)) {
            wrong.push((shape, paragraphs(page(&out, 1))));
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

#[test]
fn two_refused_captioned_tables_keep_two_notes() {
    // Two captioned regions on one page, each with text between its columns: each caption
    // gets its own note.
    let table = |top: f32, n: u32| {
        let mut c = show("F2", 10.0, 50.0, top, &format!("Table {n}: Sample figures"));
        for r in 0..5 {
            let y = top - 16.0 - 14.0 * r as f32;
            if r == 2 {
                c += &show("F1", 9.0, 50.0, y, "Row 2");
                c += &show("F1", 9.0, 215.0, y, "between");
                c += &show("F1", 9.0, 400.0, y, "302");
                continue;
            }
            c += &show("F1", 9.0, 50.0, y, &format!("Row {r}"));
            c += &show("F1", 9.0, 160.0, y, &format!("{}", 100 + r));
            c += &show("F1", 9.0, 280.0, y, &format!("{}", 200 + r));
            c += &show("F1", 9.0, 400.0, y, &format!("{}", 300 + r));
        }
        c
    };
    let mut c = table(760.0, 1);
    for k in 0..10 {
        let line =
            format!("Body line {k} goes on with plain words about nothing in particular here");
        c += &show("F1", 10.0, 50.0, 660.0 - 13.0 * k as f32, &line);
    }
    c += &table(480.0, 2);
    let out = read(&pdf(&[Page::text(c)], ""));
    let notes = out
        .document
        .losses
        .iter()
        .filter(|l| l.what.starts_with("Possible table on page 1"))
        .count();
    assert_eq!(notes, 2, "{:?}", out.document.losses);
}

#[test]
fn a_dot_plot_of_many_squares_stays_complete() {
    // 4,160 small squares without text and a caption under them: no box holds text, so the
    // page has no limit to name and stays complete.
    let mut c = String::new();
    for i in 0..64 {
        for j in 0..65 {
            c += &format!(
                "{} {} 3 3 re f\n",
                60.0 + 7.0 * i as f32,
                300.0 + 7.0 * j as f32
            );
        }
    }
    c += &show(
        "F1",
        10.0,
        60.0,
        280.0,
        "Figure 1: Sample dot plot of invented values.",
    );
    let out = read(&pdf(&[Page::text(c)], ""));
    assert!(
        !out.document
            .losses
            .iter()
            .any(|l| l.what.contains("drawn boxes")),
        "{:?}",
        out.document.losses
    );
    assert_eq!(out.completeness, Completeness::Complete);
}

/// An invoice table in a landscape frame of 842 by 595 points: seven columns between column
/// rules, an outer border, a header rule, a "VAT" cell over "RATE" and "AMOUNT" and no rules
/// between the records. Two of the three records have a second line, set closer to the
/// record below than to their own first line.
fn invoice_table() -> String {
    let xs = [40.0, 130.0, 240.0, 470.0, 520.0, 600.0, 690.0, 800.0];
    let (top, sub, head, bottom) = (500.0, 485.0, 470.0, 380.0);
    let mut c = String::from("0.5 w ");
    for y in [top, head, bottom] {
        c += &format!("{} {y} m {} {y} l S ", xs[0], xs[7]);
    }
    c += &format!("{} {sub} m {} {sub} l S ", xs[4], xs[6]);
    for (k, x) in xs.iter().enumerate() {
        let upper = if k == 5 { sub } else { top };
        c += &format!("{x} {bottom} m {x} {upper} l S ");
    }
    for (k, t) in ["ISSUING DATE", "DOCUMENT NUMBER", "TYPE OF SERVICE", "QTY"]
        .iter()
        .enumerate()
    {
        c += &show("F1", 7.0, xs[k] + 4.0, 482.0, t);
    }
    c += &show("F1", 7.0, xs[4] + 4.0, 489.0, "VAT");
    c += &show("F1", 7.0, xs[4] + 4.0, 474.0, "RATE");
    c += &show("F1", 7.0, xs[5] + 4.0, 474.0, "AMOUNT");
    c += &show("F1", 7.0, xs[6] + 4.0, 482.0, "GROSS AMOUNT");
    let records = [
        (
            455.0,
            [
                "2030-01-02",
                "1000001",
                "Sample ticket AAA /",
                "1",
                "0.00",
                "0.00",
                "10.00",
            ],
            Some("BBB / CCC"),
        ),
        (
            435.0,
            [
                "2030-01-02",
                "1000002",
                "Seat Linked to",
                "1",
                "0.00",
                "0.00",
                "2.50",
            ],
            Some("document 1000001"),
        ),
        (
            410.0,
            ["2030-01-03", "1000003", "Seat", "1", "0.00", "0.00", "2.50"],
            None,
        ),
    ];
    for (y, cells, more) in records {
        for (k, t) in cells.iter().enumerate() {
            c += &show("F1", 8.0, xs[k] + 4.0, y, t);
        }
        if let Some(t) = more {
            c += &show("F1", 8.0, xs[2] + 4.0, y - 12.0, t);
        }
    }
    c
}

const INVOICE_TABLE: &str = "\
| ISSUING DATE | DOCUMENT NUMBER | TYPE OF SERVICE | QTY | VAT RATE | VAT AMOUNT | GROSS AMOUNT |
| --- | --- | --- | --- | --- | --- | --- |
| 2030-01-02 | 1000001 | Sample ticket AAA /<br>BBB / CCC | 1 | 0.00 | 0.00 | 10.00 |
| 2030-01-02 | 1000002 | Seat Linked to<br>document 1000001 | 1 | 0.00 | 0.00 | 2.50 |
| 2030-01-03 | 1000003 | Seat | 1 | 0.00 | 0.00 | 2.50 |
";

fn assert_invoice_table(out: &ReadOutcome) {
    let md = markdown(out);
    assert!(md.contains(INVOICE_TABLE), "{md}");
    assert!(!md.contains("Merged cells"), "{md}");
    assert!(
        !out.document
            .losses
            .iter()
            .any(|l| l.what.contains("Possible table")),
        "{:?}",
        out.document.losses
    );
    let found = tables(page(out, 1));
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, 2, "{found:?}");
}

#[test]
fn column_rules_without_row_rules() {
    // The records of a table whose rules part only the columns and the header are rows by
    // their baselines; a second line joins the record above it.
    let out = read(&sized_page(&invoice_table(), 842.0, 595.0, ""));
    assert_invoice_table(&out);
}

#[test]
fn turned_invoice_table() {
    // The same table on a portrait page turned for display, its content drawn upward: read
    // in the turned frame, it is the same table.
    let content = format!("q 0 1 -1 0 595 0 cm\n{}Q\n", invoice_table());
    let out = read(&sized_page(&content, 595.0, 842.0, "/Rotate 90"));
    assert_invoice_table(&out);
}

/// A page with a header band of filled cells over items without rules: on the right of an
/// address, a label and value column at other baselines; the band's four labelled cells
/// leave a gap with no label between "Description" and "Charges"; 25 items of a date, a
/// text and an amount, one with a fourth piece in the gap and the last with its amount under
/// "Credits"; a rule under the last item.
fn header_band_page(body_lines: usize, prose: bool) -> String {
    let mut c = String::new();
    for (k, t) in ["A. Sample", "Main Road 1", "1000 Town"].iter().enumerate() {
        c += &show("F1", 9.0, 40.0, 760.0 - 11.6 * k as f32, t);
    }
    for (k, (l, v)) in [
        ("Room:", "101"),
        ("Arrival:", "2030-01-02"),
        ("Departure:", "2030-01-05"),
        ("Folio:", "1000"),
    ]
    .iter()
    .enumerate()
    {
        let y = 756.3 - 15.9 * k as f32;
        c += &show("F1", 9.0, 380.0, y, l);
        c += &show("F1", 9.0, 470.0, y, v);
    }
    c += "0.9 g 30 666 60 14 re f 90 666 170 14 re f 400 666 80 14 re f 480 666 85 14 re f 0 g ";
    c += "0.5 w 30 680 m 565 680 l S 30 666 m 565 666 l S ";
    for (x, t) in [
        (34.0, "Date"),
        (94.0, "Description"),
        (404.0, "Charges"),
        (484.0, "Credits"),
    ] {
        c += &show("F2", 8.0, x, 670.0, t);
    }
    for k in 0..body_lines {
        let y = 650.0 - 14.0 * k as f32;
        if prose {
            c += &show(
                "F1",
                8.0,
                34.0,
                y,
                "and the text below the band runs on as a long line of prose across all the columns",
            );
            continue;
        }
        c += &show("F1", 8.0, 34.0, y, &format!("2030-01-{:02}", k % 28 + 1));
        c += &show("F1", 8.0, 94.0, y, &format!("Item {k}"));
        if k == 7 {
            c += &show("F1", 8.0, 300.0, y, "Card 1234");
        }
        let x = if k + 1 == body_lines { 520.0 } else { 440.0 };
        c += &show("F1", 8.0, x, y, &format!("{}.50", 10 + k));
    }
    let bottom = 650.0 - 14.0 * body_lines as f32 + 6.0;
    c += &format!("30 {bottom} m 565 {bottom} l S ");
    c += &show("F1", 9.0, 40.0, bottom - 30.0, "Thank you for your stay.");
    c
}

#[test]
fn header_band_table() {
    let out = read(&pdf(&[Page::text(header_band_page(25, false))], ""));
    let blocks = page(&out, 1);
    let found = tables(blocks);
    assert_eq!(found.len(), 2, "{found:#?}");
    let (head, kv) = &found[0];
    assert_eq!(*head, 0);
    assert_eq!(
        kv,
        &[
            ["Room:", "101"],
            ["Arrival:", "2030-01-02"],
            ["Departure:", "2030-01-05"],
            ["Folio:", "1000"],
        ]
        .iter()
        .map(|r| r.iter().map(|c| c.to_string()).collect::<Vec<_>>())
        .collect::<Vec<_>>()
    );
    let (head, rows) = &found[1];
    assert_eq!(*head, 1, "{rows:?}");
    assert_eq!(rows.len(), 26, "{rows:?}");
    assert_eq!(rows[0], ["Date", "Description", "", "Charges", "Credits"]);
    assert_eq!(rows[1], ["2030-01-01", "Item 0", "", "10.50", ""]);
    assert_eq!(rows[8], ["2030-01-08", "Item 7", "Card 1234", "17.50", ""]);
    assert_eq!(rows[25], ["2030-01-25", "Item 24", "", "", "34.50"]);
    let paras = paragraphs(blocks);
    assert!(!paras.iter().any(|p| p.contains("Item")), "{paras:?}");
    assert!(
        paras.iter().any(|p| p == "Thank you for your stay."),
        "{paras:?}"
    );
    assert!(
        !out.document
            .losses
            .iter()
            .any(|l| l.what.contains("Possible table")),
        "{:?}",
        out.document.losses
    );
}

#[test]
fn header_band_over_prose_says_so() {
    // A header band of four labelled cells over lines of prose that cross its columns: no
    // table, and one note says a table may stand there.
    let out = read(&pdf(&[Page::text(header_band_page(5, true))], ""));
    let blocks = page(&out, 1);
    let found = tables(blocks);
    assert!(
        !found
            .iter()
            .any(|(_, rows)| rows.iter().flatten().any(|c| c.contains("prose"))),
        "{found:?}"
    );
    let notes: Vec<_> = out
        .document
        .losses
        .iter()
        .filter(|l| {
            l.what
                .starts_with("Possible table on page 1 not rebuilt (reason: ")
        })
        .collect();
    assert_eq!(notes.len(), 1, "{:?}", out.document.losses);
    assert_eq!(notes[0].why, LossReason::Uncertain);
}

/// A page with a header band of four filled cells `Art | Basis | Satz | Betrag` over lines
/// without rules, each line a list of (column, text): the columns start at 40, 160, 280 and
/// 400, the lines 14 points apart from the top.
fn tax_band_page(lines: &[&[(usize, &str)]]) -> String {
    let xs = [40.0, 160.0, 280.0, 400.0];
    let mut c = String::from("0.9 g ");
    for x in xs {
        c += &format!("{} 666 120 14 re f ", x - 4.0);
    }
    c += "0 g ";
    for (x, t) in xs.iter().zip(["Art", "Basis", "Satz", "Betrag"]) {
        c += &show("F2", 8.0, *x, 670.0, t);
    }
    for (k, line) in lines.iter().enumerate() {
        let y = 650.0 - 14.0 * k as f32;
        for (col, t) in *line {
            c += &show("F1", 8.0, xs[*col], y, t);
        }
    }
    c += &show("F1", 9.0, 40.0, 500.0, "Thank you.");
    c
}

/// The rows of a table as written, for comparing.
fn owned(rows: &[&[&str]]) -> Vec<Vec<String>> {
    rows.iter()
        .map(|r| r.iter().map(|c| c.to_string()).collect())
        .collect()
}

#[test]
fn sparse_row_keeps_its_columns() {
    // A line with only an amount is a row of its own: a number never joins the row above,
    // and its empty cells stay empty.
    let page_text = tax_band_page(&[
        &[(0, "Steuer A"), (1, "1.000,00"), (2, "10 %"), (3, "100,00")],
        &[(3, "20,00")],
        &[(0, "Steuer C"), (1, "500,00"), (2, "5 %"), (3, "25,00")],
        &[(3, "5,00")],
    ]);
    let out = read(&pdf(&[Page::text(page_text)], ""));
    let found = tables(page(&out, 1));
    assert_eq!(found.len(), 1, "{found:#?} {:?}", out.document.losses);
    let (head, rows) = &found[0];
    assert_eq!(*head, 1, "{rows:?}");
    assert_eq!(
        rows,
        &owned(&[
            &["Art", "Basis", "Satz", "Betrag"],
            &["Steuer A", "1.000,00", "10 %", "100,00"],
            &["", "", "", "20,00"],
            &["Steuer C", "500,00", "5 %", "25,00"],
            &["", "", "", "5,00"],
        ])
    );
}

/// Guard: the header band of `sparse_row_keeps_its_columns` (a row of drawn cells, each
/// with only its title) is no row of empty fields: it heads its table, and no note says
/// label and value pairs were found.
#[test]
fn header_band_is_not_empty_fields() {
    let page_text = tax_band_page(&[
        &[(0, "Steuer A"), (1, "1.000,00"), (2, "10 %"), (3, "100,00")],
        &[(3, "20,00")],
        &[(0, "Steuer C"), (1, "500,00"), (2, "5 %"), (3, "25,00")],
        &[(3, "5,00")],
    ]);
    let out = read(&pdf(&[Page::text(page_text)], ""));
    let found = tables(page(&out, 1));
    assert_eq!(found.len(), 1, "{found:#?} {:?}", out.document.losses);
    assert_eq!(found[0].0, 1, "{found:?}");
    assert_eq!(
        found[0].1[0],
        ["Art", "Basis", "Satz", "Betrag"],
        "{found:?}"
    );
    let text = common::all_text(&out);
    assert!(!text.contains("Found by: label and value"), "{text}");
}

#[test]
fn wrapped_cell_still_joins() {
    // Guard: a second line of words in a column that has text above goes on that cell.
    let page_text = tax_band_page(&[
        &[(0, "Steuer A"), (1, "1.000,00"), (2, "10 %"), (3, "100,00")],
        &[(0, "mit Zuschlag")],
        &[(0, "Steuer C"), (1, "500,00"), (2, "5 %"), (3, "25,00")],
        &[(0, "Steuer D"), (1, "200,00"), (2, "5 %"), (3, "10,00")],
    ]);
    let out = read(&pdf(&[Page::text(page_text)], ""));
    let found = tables(page(&out, 1));
    assert_eq!(found.len(), 1, "{found:#?} {:?}", out.document.losses);
    let rows = &found[0].1;
    assert_eq!(rows.len(), 4, "{rows:?}");
    assert_eq!(rows[1][0], "Steuer A mit Zuschlag", "{rows:?}");
    assert_eq!(rows[2][0], "Steuer C", "{rows:?}");
}

#[test]
fn line_in_an_empty_column_starts_a_row() {
    // A line of words in a column that is empty in the row above starts a row of its own.
    let page_text = tax_band_page(&[
        &[(0, "Steuer A"), (1, "1.000,00"), (3, "100,00")],
        &[(2, "frei")],
        &[(0, "Steuer C"), (1, "500,00"), (2, "5 %"), (3, "25,00")],
    ]);
    let out = read(&pdf(&[Page::text(page_text)], ""));
    let found = tables(page(&out, 1));
    assert_eq!(found.len(), 1, "{found:#?} {:?}", out.document.losses);
    let rows = &found[0].1;
    assert_eq!(
        rows,
        &owned(&[
            &["Art", "Basis", "Satz", "Betrag"],
            &["Steuer A", "1.000,00", "", "100,00"],
            &["", "", "frei", ""],
            &["Steuer C", "500,00", "5 %", "25,00"],
        ])
    );
}

#[test]
fn a_first_cell_that_wraps_upward_joins_its_row() {
    // The first line of a label alone above the line with the values set at the middle of
    // the row: it goes on that row, not a row of its own.
    let page_text = tax_band_page(&[
        &[(0, "Steuer A")],
        &[
            (0, "mit Zuschlag"),
            (1, "1.000,00"),
            (2, "10 %"),
            (3, "100,00"),
        ],
        &[(0, "Steuer C"), (1, "500,00"), (2, "5 %"), (3, "25,00")],
        &[(0, "Steuer D"), (1, "200,00"), (2, "5 %"), (3, "10,00")],
    ]);
    let out = read(&pdf(&[Page::text(page_text)], ""));
    let found = tables(page(&out, 1));
    assert_eq!(found.len(), 1, "{found:#?} {:?}", out.document.losses);
    let rows = &found[0].1;
    assert_eq!(rows.len(), 4, "{rows:?}");
    assert_eq!(rows[1][0], "Steuer A mit Zuschlag", "{rows:?}");
}

#[test]
fn word_rows_under_a_band_stay_rows() {
    // Guard: lines of words only that each fill at least half of the columns are each a row,
    // as before the rule for sparse lines.
    let page_text = tax_band_page(&[
        &[(0, "Steuer A"), (1, "frei"), (3, "offen")],
        &[(0, "Steuer B"), (1, "frei"), (2, "keiner")],
        &[(0, "Steuer C"), (2, "keiner"), (3, "offen")],
    ]);
    let out = read(&pdf(&[Page::text(page_text)], ""));
    let found = tables(page(&out, 1));
    assert_eq!(found.len(), 1, "{found:#?} {:?}", out.document.losses);
    assert_eq!(
        found[0].1,
        owned(&[
            &["Art", "Basis", "Satz", "Betrag"],
            &["Steuer A", "frei", "", "offen"],
            &["Steuer B", "frei", "keiner", ""],
            &["Steuer C", "", "keiner", "offen"],
        ])
    );
}

#[test]
fn key_value_totals_box() {
    // A box of five labels on the left and amounts set flush right.
    let mut c = String::from("0.5 w 300 100 260 95 re S ");
    let rows = [
        ("Total excluded", "100.00"),
        ("Total tax", "0.00"),
        ("Shipping", "5.00"),
        ("Discount", "2.00"),
        ("Total", "103.00"),
    ];
    for (k, (l, v)) in rows.iter().enumerate() {
        let y = 175.0 - 15.0 * k as f32;
        c += &show("F1", 10.0, 310.0, y, l);
        c += &show("F1", 10.0, 550.0 - helvetica_width(v, 10.0), y, v);
    }
    c += &show("F1", 10.0, 40.0, 400.0, "Thank you for your order.");
    let out = read(&pdf(&[Page::text(c)], ""));
    let md = markdown(&out);
    let expected = "\
|  |  |
| --- | --- |
| Total excluded | 100.00 |
| Total tax | 0.00 |
| Shipping | 5.00 |
| Discount | 2.00 |
| Total | 103.00 |
";
    assert!(md.contains(expected), "{md}");
}

#[test]
fn header_icons_count_as_header_cells() {
    // A ruled table whose first title is a small drawn calendar, not text: the first row is
    // still the header, and the icon is said.
    let mut c = String::from("0.5 w ");
    c += &ruled_cells(&[50.0, 130.0, 210.0, 290.0], "c");
    let out = read(&pdf(&[Page::text(c.clone())], ""));
    assert_eq!(tables(page(&out, 1))[0].0, 0);
    // The same grid with an icon and titles in the first row, times below.
    let with_icon = |title: &str| {
        let mut c = String::from("0.5 w ");
        for k in 0..4 {
            let y = 700.0 - 20.0 * k as f32;
            c += &format!("50 {y} m 290 {y} l S ");
        }
        for x in [50.0, 130.0, 210.0, 290.0] {
            c += &format!("{x} 640 m {x} 700 l S ");
        }
        c += "84 684 m 96 684 l S 84 692 m 96 692 l S 84 684 m 84 694 l S 96 684 m 96 694 l S ";
        c += &show("F1", 8.0, 134.0, 686.0, title);
        c += &show("F1", 8.0, 214.0, 686.0, "Train");
        for (r, (d, t, n)) in [
            ("2030-01-02", "10:15", "IC 101"),
            ("2030-01-03", "11:20", "IC 205"),
        ]
        .iter()
        .enumerate()
        {
            let y = 666.0 - 20.0 * r as f32;
            c += &show("F1", 8.0, 54.0, y, d);
            c += &show("F1", 8.0, 134.0, y, t);
            c += &show("F1", 8.0, 214.0, y, n);
        }
        read(&pdf(&[Page::text(c)], ""))
    };
    // The first words are quoted as they are. The loss is
    // plain text, so a quote mark in them gets no backslash.
    let quoted = with_icon("5\" pipe");
    assert!(
        quoted.document.losses.iter().any(|l| l
            .what
            .starts_with("the table on page 1 that starts with \"5\" pipe\" has a drawing")),
        "{:?}",
        quoted.document.losses
    );
    let out = with_icon("Time");
    let found = tables(page(&out, 1));
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, 1, "{found:?}");
    // The cell of the icon stays empty: Rezzer writes no text the file does not hold. The
    // loss says which title is a drawing.
    assert_eq!(found[0].1[0], ["", "Time", "Train"], "{found:?}");
    let said: Vec<&str> = out
        .document
        .losses
        .iter()
        .map(|l| l.what.as_str())
        .filter(|w| w.contains("icon"))
        .collect();
    // The loss names the table by its first words: a page may hold several tables.
    assert_eq!(
        said,
        [
            "the table on page 1 that starts with \"Time\" has a drawing (an icon or a mark) and no text \
             in the cell 1 of its first row: it is left empty"
        ],
        "{:?}",
        out.document.losses
    );
}

#[test]
fn a_page_wide_grid_full_of_text_says_so() {
    // A ruled grid of 20 columns and 16 rows over most of a landscape page, with a number in
    // every cell: too many columns for a table, and as large as the page; still a note says a
    // table may stand there, as text fills it.
    let mut c = String::from("0.5 w ");
    let (cols, rows) = (20usize, 16usize);
    let (x0, top, w, h) = (30.0f32, 580.0f32, 39.0f32, 34.0f32);
    for k in 0..=rows {
        let y = top - h * k as f32;
        c += &format!("{x0} {y} m {} {y} l S ", x0 + w * cols as f32);
    }
    for k in 0..=cols {
        let x = x0 + w * k as f32;
        c += &format!("{x} {} m {x} {top} l S ", top - h * rows as f32);
    }
    for r in 0..rows {
        for k in 0..cols {
            let x = x0 + 3.0 + w * k as f32;
            let y = top - h * r as f32 - 20.0;
            c += &show("F1", 8.0, x, y, &format!("{}", r * 100 + k));
        }
    }
    let out = read(&sized_page(&c, 842.0, 595.0, ""));
    let note = "Possible table on page 1 not rebuilt (reason: it has more than 15 columns)";
    assert!(
        out.document.losses.iter().any(|l| l.what == note),
        "{:?}",
        out.document.losses
    );
}

#[test]
fn senate_expenditures_table_is_rebuilt() {
    // A page turned for display whose table has column rules in its header only and no rules
    // between the records: one table with two header rows; each record is a row, the second
    // line of a record in its description.
    let out = read_corpus("senate-expenditures.pdf");
    let found = tables(page(&out, 1));
    assert_eq!(found.len(), 1, "{found:?}");
    let (head, rows) = &found[0];
    assert_eq!(*head, 2);
    assert_eq!(rows.len(), 34);
    let md = markdown(&out);
    for expected in [
        "| **DOCUMENT NO.** | **DATE**<br>**POSTED** | **PAYEE NAME** | \
         **OBLIGATION/SERVICE**<br>**DATES** **START** | **OBLIGATION/SERVICE**<br>**DATES** **END** | \
         **DESCRIPTION** | **AMOUNT ($)** |\n| --- | --- | --- | --- | --- | --- | --- |\n\
         |  |  | BAIN, J MATTHEW |  |  | DISTRICT DIRECTOR | 37,499.96 |\n",
        "| DHAW20190001 | 05/03/2019 | CITIBANK - TRAVEL CBA CARD | 03/04/2019 | 03/06/2019 | \
         STAFF TRANSPORTATION<br>AIRFARE FOR E JOHNSON KANSAS CITY TO WASHINGTON DC AND RETURN | \
         920.68 |\n",
        "| DHAW20190070 | 09/09/2019 | CITIBANK - TRAVEL CBA CARD | 08/12/2019 | 08/14/2019 | \
         STAFF TRANSPORTATION<br>AIRFARE FOR C WEIHS WASHINGTON DC TO SPRINGFIELD AND RETURN | \
         411.49 |\n",
    ] {
        assert!(md.contains(expected), "{expected} in {md}");
    }
    assert!(
        !out.document
            .losses
            .iter()
            .any(|l| l.what.contains("Possible table")),
        "{:?}",
        out.document.losses
    );
}

#[test]
fn nics_checks_grid_is_noted() {
    // A ruled grid of about 25 columns over most of a landscape page, full of numbers: no
    // table, its text stays, and one note says a table may stand there.
    let out = read_corpus("nics-background-checks-2015-11.pdf");
    let blocks = page(&out, 1);
    assert!(tables(blocks).is_empty(), "{:?}", tables(blocks));
    let note = "Possible table on page 1 not rebuilt (reason: it has more than 15 columns)";
    let paras = paragraphs(blocks);
    assert_eq!(paras.iter().filter(|p| *p == note).count(), 1, "{paras:?}");
    assert!(
        paras.iter().any(|p| p.contains("Alabama 18,870")),
        "{paras:?}"
    );
    let losses: Vec<_> = out
        .document
        .losses
        .iter()
        .filter(|l| l.what.contains("Possible table"))
        .collect();
    assert_eq!(losses.len(), 1, "{losses:?}");
    assert_eq!(losses[0].why, LossReason::Uncertain);
}

#[test]
fn lists_that_overlap_in_part_are_no_table() {
    // A label and value list on the right whose last three lines share their baselines with a
    // short list on the left that starts lower: the lines read across, yet no table mixes the
    // two lists.
    let mut c = String::new();
    let right = [
        ("Room No.", "101"),
        ("Arrival", "2030-01-02"),
        ("Departure", "2030-01-05"),
        ("Cashier", "77"),
        ("Folio No.", "1000"),
    ];
    for (k, (l, v)) in right.iter().enumerate() {
        let y = 700.0 - 12.0 * k as f32;
        c += &show("F1", 8.0, 400.0, y, l);
        c += &show("F1", 8.0, 470.0, y, v);
    }
    let left = [
        ("Confirmation", "4711"),
        ("Group", "Sample"),
        ("Booking", "1234"),
    ];
    for (k, (l, v)) in left.iter().enumerate() {
        let y = 676.0 - 12.0 * k as f32;
        c += &show("F1", 8.0, 40.0, y, l);
        c += &show("F1", 8.0, 120.0, y, v);
    }
    let out = read(&pdf(&[Page::text(c)], ""));
    for (_, rows) in tables(page(&out, 1)) {
        let cells: Vec<&String> = rows.iter().flatten().collect();
        let has = |words: &[(&str, &str)]| {
            cells
                .iter()
                .any(|c| words.iter().any(|(l, _)| c.as_str() == *l))
        };
        assert!(
            !(has(&left) && has(&right)),
            "a table mixes both lists: {rows:?}"
        );
    }
}

#[test]
fn a_note_row_across_a_ruled_table_stays_one_cell() {
    // A fully ruled table of three columns with a row whose one cell spans the table and
    // holds a note of two lines, each set in several runs: the note stays one cell.
    let mut c = String::from("0.5 w ");
    let ys = [700.0, 680.0, 660.0, 620.0, 600.0];
    for y in ys {
        c += &format!("50 {y} m 410 {y} l S ");
    }
    for x in [50.0, 410.0] {
        c += &format!("{x} 600 m {x} 700 l S ");
    }
    for x in [170.0, 290.0] {
        c += &format!("{x} 660 m {x} 700 l S {x} 600 m {x} 620 l S ");
    }
    for (r, row) in [["Fruit", "Count", "Price"], ["Apples", "3", "1.20"]]
        .iter()
        .enumerate()
    {
        for (k, t) in row.iter().enumerate() {
            c += &show(
                "F1",
                9.0,
                56.0 + 120.0 * k as f32,
                686.0 - 20.0 * r as f32,
                t,
            );
        }
    }
    for (k, y) in [646.0, 634.0].iter().enumerate() {
        c += &format!(
            "BT /F1 9 Tf 56 {y} Td [(Note {k}: the prices) -1500 (of the season) -1500 \
             (change from week to week)] TJ ET\n"
        );
    }
    for (k, t) in ["Pears", "12", "0.80"].iter().enumerate() {
        c += &show("F1", 9.0, 56.0 + 120.0 * k as f32, 606.0, t);
    }
    let out = read(&pdf(&[Page::text(c)], ""));
    let found = tables(page(&out, 1));
    assert_eq!(found.len(), 1, "{found:?}");
    let note: Vec<&Vec<String>> = found[0].1.iter().filter(|r| r.len() == 1).collect();
    assert_eq!(note.len(), 1, "{found:?}");
    assert!(
        note[0][0].starts_with("Note 0:") && note[0][0].contains("Note 1:"),
        "{found:?}"
    );
}

#[test]
fn invoice_table_turned_down_or_upside_down() {
    // The invoice table drawn downward on a page turned the other way, and upside down on a
    // landscape page: read in the turned frame, the same table.
    let down = format!("q 0 -1 1 0 0 842 cm\n{}Q\n", invoice_table());
    assert_invoice_table(&read(&sized_page(&down, 595.0, 842.0, "/Rotate 270")));
    let half = format!("q -1 0 0 -1 842 595 cm\n{}Q\n", invoice_table());
    assert_invoice_table(&read(&sized_page(&half, 842.0, 595.0, "/Rotate 180")));
}

#[test]
fn a_cell_over_three_rows_makes_no_header() {
    // A ruled week plan without a header row whose first cell spans three rows: the records
    // stay records, the cells under the span say "same as above".
    let mut c = String::from("0.5 w ");
    let ys = [700.0, 680.0, 660.0, 640.0, 620.0, 600.0];
    for (k, y) in ys.iter().enumerate() {
        let x0 = if [1, 2, 4].contains(&k) { 150.0 } else { 50.0 };
        c += &format!("{x0} {y} m 400 {y} l S ");
    }
    for x in [50.0, 150.0, 250.0, 400.0] {
        c += &format!("{x} 600 m {x} 700 l S ");
    }
    let cells = [
        (Some("Monday"), "08:00", "Math"),
        (None, "09:00", "Art"),
        (None, "10:00", "Music"),
        (Some("Tuesday"), "08:00", "Sport"),
        (None, "09:00", "Latin"),
    ];
    for (r, (a, b, d)) in cells.iter().enumerate() {
        let y = ys[r] - 14.0;
        if let Some(a) = a {
            c += &show("F1", 9.0, 54.0, y, a);
        }
        c += &show("F1", 9.0, 154.0, y, b);
        c += &show("F1", 9.0, 254.0, y, d);
    }
    let out = read(&pdf(&[Page::text(c)], ""));
    let found = tables(page(&out, 1));
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].0 <= 1, "{found:?}");
    let md = markdown(&out);
    assert!(
        md.contains("|  | 09:00 | Art |\n|  | 10:00 | Music |\n"),
        "{md}"
    );
    assert!(md.contains("| Monday | 08:00 | Math |"), "{md}");
}

/// Statement lines whose date is printed only on the first entry of a day, under a header of
/// three filled cells (`ruled` false) or in a table of column rules without row rules.
fn blank_dates(ruled: bool) -> String {
    let xs = [50.0, 150.0, 400.0, 500.0];
    let mut c = String::new();
    if ruled {
        c += "0.5 w 50 700 m 500 700 l S 50 686 m 500 686 l S 50 590 m 500 590 l S ";
        for x in xs {
            c += &format!("{x} 590 m {x} 700 l S ");
        }
    } else {
        c += "0.9 g ";
        for w in xs.windows(2) {
            c += &format!("{} 686 {} 14 re f ", w[0], w[1] - w[0]);
        }
        c += "0 g 0.5 w 50 700 m 500 700 l S 50 686 m 500 686 l S 50 600 m 500 600 l S ";
    }
    for (x, t) in xs.iter().zip(["Date", "Text", "Amount"]) {
        c += &show("F1", 8.0, x + 4.0, 690.0, t);
    }
    let rows = [
        ("2030-01-02", "Coffee", "3.00"),
        ("", "Bread", "2.00"),
        ("", "Cheese", "7.50"),
        ("2030-01-03", "Milk", "1.00"),
        ("", "Apples", "4.20"),
        ("2030-01-04", "Tea", "2.80"),
    ];
    for (k, (d, t, a)) in rows.iter().enumerate() {
        let y = 672.0 - 12.0 * k as f32;
        if !d.is_empty() {
            c += &show("F1", 8.0, 54.0, y, d);
        }
        c += &show("F1", 8.0, 154.0, y, t);
        c += &show("F1", 8.0, 470.0, y, a);
    }
    c
}

#[test]
fn lines_with_a_blank_date_are_rows_of_their_own() {
    for ruled in [false, true] {
        let out = read(&pdf(&[Page::text(blank_dates(ruled))], ""));
        let found = tables(page(&out, 1));
        assert_eq!(found.len(), 1, "ruled {ruled}: {found:?}");
        let rows = &found[0].1;
        assert_eq!(rows.len(), 7, "ruled {ruled}: {rows:?}");
        assert_eq!(rows[1], ["2030-01-02", "Coffee", "3.00"], "ruled {ruled}");
        assert_eq!(rows[2], ["", "Bread", "2.00"], "ruled {ruled}");
        assert_eq!(rows[3], ["", "Cheese", "7.50"], "ruled {ruled}");
        assert_eq!(rows[5], ["", "Apples", "4.20"], "ruled {ruled}");
    }
}

#[test]
fn a_ruled_row_with_wrapped_cells_stays_one_row() {
    // A fully ruled table of three columns whose second record wraps in two of its three
    // cells: still one row (the rules part the records).
    let mut c = String::from("0.5 w ");
    for y in [700.0, 680.0, 650.0, 630.0] {
        c += &format!("50 {y} m 410 {y} l S ");
    }
    for x in [50.0, 170.0, 290.0, 410.0] {
        c += &format!("{x} 630 m {x} 700 l S ");
    }
    c += &show("F1", 9.0, 56.0, 686.0, "Apples");
    c += &show("F1", 9.0, 176.0, 686.0, "red and sweet");
    c += &show("F1", 9.0, 296.0, 686.0, "from the north");
    c += &show("F1", 9.0, 56.0, 668.0, "Pears");
    c += &show("F1", 9.0, 176.0, 668.0, "green and");
    c += &show("F1", 9.0, 296.0, 668.0, "from the");
    c += &show("F1", 9.0, 176.0, 656.0, "juicy");
    c += &show("F1", 9.0, 296.0, 656.0, "south");
    c += &show("F1", 9.0, 56.0, 636.0, "Plums");
    c += &show("F1", 9.0, 176.0, 636.0, "blue");
    c += &show("F1", 9.0, 296.0, 636.0, "from the east");
    let out = read(&pdf(&[Page::text(c)], ""));
    let found = tables(page(&out, 1));
    assert_eq!(found.len(), 1, "{found:?}");
    let rows = &found[0].1;
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert_eq!(
        rows[1],
        ["Pears", "green and juicy", "from the south"],
        "{rows:?}"
    );
}

/// One section of a ruled grid: rows `h` points high from `top` down between the column
/// rules `xs`, every rule drawn, and in each cell the text `cell(row, column)` in `font` at
/// 8 points (none when it is empty).
fn grid_section(
    xs: &[f32],
    top: f32,
    h: f32,
    rows: usize,
    font: &dyn Fn(usize) -> &'static str,
    cell: &dyn Fn(usize, usize) -> String,
) -> String {
    let (x0, x1) = (xs[0], xs[xs.len() - 1]);
    let bottom = top - h * rows as f32;
    let mut c = String::from("0.5 w ");
    for k in 0..=rows {
        let y = top - h * k as f32;
        c += &format!("{x0} {y} m {x1} {y} l S ");
    }
    for x in xs {
        c += &format!("{x} {bottom} m {x} {top} l S ");
    }
    for r in 0..rows {
        for (k, x) in xs[..xs.len() - 1].iter().enumerate() {
            let text = cell(r, k);
            if !text.is_empty() {
                c += &show(font(r), 8.0, x + 3.0, top - h * r as f32 - h + 7.0, &text);
            }
        }
    }
    c
}

/// `n` columns of equal width from 72 to 552.
fn columns(n: usize) -> Vec<f32> {
    (0..=n)
        .map(|k| 72.0 + 480.0 * k as f32 / n as f32)
        .collect()
}

/// The one table of page 1 with the given number of columns in every row.
fn table_of_width(out: &ReadOutcome, cols: usize) -> Vec<Vec<String>> {
    let found = tables(page(out, 1));
    let hits: Vec<_> = found
        .iter()
        .filter(|(_, rows)| rows.iter().all(|r| r.len() == cols))
        .collect();
    assert_eq!(hits.len(), 1, "{found:?}");
    hits[0].1.clone()
}

#[test]
fn two_sections_two_tables() {
    // One connected grid: a section of 4 columns and 3 rows over one of 9 columns and 4
    // rows, the rule between them shared: 13 column edges in all. Each section is a table
    // of its own.
    let bold = |r: usize| if r == 0 { "F2" } else { "F1" };
    let mut c = grid_section(&columns(4), 700.0, 20.0, 3, &bold, &|r, k| {
        format!("{}{r}{k}", ['K', 'L', 'M'][r])
    });
    c += &grid_section(&columns(9), 640.0, 20.0, 4, &bold, &|r, k| {
        format!("w{r}{k}")
    });
    let out = read(&pdf(&[Page::text(c)], ""));
    assert_eq!(
        tables(page(&out, 1)).len(),
        2,
        "{:?}",
        tables(page(&out, 1))
    );
    let upper = table_of_width(&out, 4);
    assert_eq!(upper[0], ["K00", "K01", "K02", "K03"]);
    assert_eq!(upper.len(), 3, "{upper:?}");
    let lower = table_of_width(&out, 9);
    assert_eq!(lower.len(), 4, "{lower:?}");
    assert_eq!(lower[3][8], "w38");
    assert!(out.document.losses.is_empty(), "{:?}", out.document.losses);
}

/// Guard: a header row of two cells, each over two columns of the body, stays with its
/// body: one table, its first row the header.
#[test]
fn spanned_header_is_not_a_section() {
    let xs = columns(4);
    let bold = |r: usize| if r == 0 { "F2" } else { "F1" };
    let mut c = grid_section(&[xs[0], xs[2], xs[4]], 700.0, 20.0, 1, &bold, &|_, k| {
        ["Erika Mustermann", "Muster GmbH"][k].to_string()
    });
    c += &grid_section(&xs, 680.0, 20.0, 3, &|_| "F1", &|r, k| format!("v{r}{k}"));
    let out = read(&pdf(&[Page::text(c)], ""));
    let found = tables(page(&out, 1));
    assert_eq!(found.len(), 1, "{found:?}");
    let (header, rows) = &found[0];
    assert_eq!(*header, 1, "{found:?}");
    assert_eq!(rows[0], ["Erika Mustermann", "Muster GmbH"], "{found:?}");
    assert_eq!(rows.len(), 4, "{found:?}");
    assert_eq!(rows[3], ["v20", "v21", "v22", "v23"], "{found:?}");
    assert!(out.document.losses.is_empty(), "{:?}", out.document.losses);
}

#[test]
fn calendar_grid_is_refused_with_a_loss() {
    // A month of 31 day columns: the days in the first row, two rows of names with a mark
    // on some days. One section of 31 columns is no table, and its refusal is a loss.
    let xs: Vec<f32> = (0..=31).map(|k| 40.0 + 16.0 * k as f32).collect();
    let c = grid_section(&xs, 700.0, 16.0, 3, &|_| "F1", &|r, k| match r {
        0 => format!("{}", k + 1),
        _ if k % 7 == r => "x".into(),
        _ => String::new(),
    });
    let out = read(&pdf(&[Page::text(c)], ""));
    assert!(tables(page(&out, 1)).is_empty());
    let losses = &out.document.losses;
    assert_eq!(losses.len(), 1, "{losses:?}");
    assert_eq!(losses[0].why, LossReason::Uncertain, "{losses:?}");
    assert_eq!(losses[0].severity, Severity::Info, "{losses:?}");
    assert!(
        losses[0].what.contains("more than 15 columns"),
        "{losses:?}"
    );
}

/// A ruled table of a header row and three rows whose column rules run on past its first or
/// its last horizontal rule, with no rule there (an open top or bottom), and a free rule over
/// it (a title's underline) or under it: the open row is the table's.
fn open_ruled_page(open_top: bool) -> Vec<u8> {
    let rows = [
        ["Monat", "Umsatz", "Kosten"],
        ["Januar", "1.234,56", "234,57"],
        ["Februar", "2.345,67", "345,68"],
        ["Maerz", "3.456,78", "456,79"],
    ];
    let xs = [40.0, 200.0, 380.0, 540.0];
    let mut c = show("F1", 10.0, 40.0, 760.0, "Muster GmbH Bericht");
    c += "0.5 w 40 754 m 540 754 l S ";
    // Row edges from the top; the open one has no rule.
    let ys = [740.0, 720.0, 700.0, 680.0, 660.0];
    for (k, y) in ys.iter().enumerate() {
        let open = if open_top { k == 0 } else { k == ys.len() - 1 };
        if !open {
            c += &format!("40 {y} m 540 {y} l S ");
        }
    }
    for x in xs {
        c += &format!("{x} 660 m {x} 740 l S ");
    }
    if !open_top {
        c += "40 640 m 540 640 l S ";
    }
    for (r, row) in rows.iter().enumerate() {
        for (k, text) in row.iter().enumerate() {
            c += &show("F1", 10.0, xs[k] + 5.0, ys[r] - 15.0, text);
        }
    }
    c += &show("F1", 10.0, 40.0, 600.0, "A paragraph after the table.");
    pdf(&[Page::text(c)], "")
}

/// Guard: a free rule over an open top or under an open bottom of a ruled table does not cut
/// the open row off: it holds column titles or values, no row of fields.
#[test]
fn an_open_row_of_a_ruled_table_stays_its_own() {
    for open_top in [true, false] {
        let out = read(&open_ruled_page(open_top));
        let found = tables(page(&out, 1));
        assert_eq!(found.len(), 1, "{open_top}: {found:?}");
        assert_eq!(found[0].1.len(), 4, "{open_top}: {found:?}");
        assert_eq!(found[0].1[0], ["Monat", "Umsatz", "Kosten"], "{open_top}");
        assert_eq!(found[0].1[3], ["Maerz", "3.456,78", "456,79"], "{open_top}");
    }
}

/// A grid, a header band and a region without rules refused with a note keep their text as
/// paragraphs, and the regions of those paragraphs say why the text is no table.
#[test]
fn noted_refusals_keep_their_reason_in_their_paragraphs() {
    let grid = wide_ruled_grid();
    common::assert_every_run_in_one_region(&grid);
    common::assert_kept_with_reason(&grid, "b7", "it has more than 15 columns");
    let band = pdf(&[Page::text(header_band_page(5, true))], "");
    common::assert_every_run_in_one_region(&band);
    // The band's titles: the prose under it is no text of the band, which found no body.
    for text in ["Date", "Description", "Credits"] {
        common::assert_kept_with_reason(
            &band,
            text,
            "the text below its header does not stand in its columns",
        );
    }
    let region = gutter_region_page();
    common::assert_every_run_in_one_region(&region);
    for text in ["Site B", "late"] {
        common::assert_kept_with_reason(
            &region,
            text,
            "some of its text stands between its columns",
        );
    }
}

/// A table without rules of a name and four columns of amounts set flush right, its rows 14
/// points apart: `rows` are its lines under the titles, each a name and its amounts.
fn sparse_amounts_page(rows: &[(&str, [&str; 4])]) -> Vec<u8> {
    let xs = [300.0, 370.0, 450.0, 530.0];
    let mut c = show("F1", 10.0, 72.0, 760.0, "Type");
    for (x, t) in xs.iter().zip(["Hours", "Rate", "Amount", "Year"]) {
        c += &show("F1", 10.0, x - helvetica_width(t, 10.0), 760.0, t);
    }
    for (k, (name, amounts)) in rows.iter().enumerate() {
        let y = 745.0 - 14.0 * k as f32;
        c += &show("F1", 10.0, 72.0, y, name);
        for (x, a) in xs.iter().zip(amounts) {
            if !a.is_empty() {
                c += &show("F1", 10.0, x - helvetica_width(a, 10.0), y, a);
            }
        }
    }
    pdf(&[Page::text(c)], "")
}

/// A sparse table of amounts: a line with one amount only fills fewer than half of the
/// columns. The page cannot tell such a row from the second line of the record above it,
/// so it stays a line of the row above, in its own column, and a note says that it may be
/// a row of its own. Nothing is silent.
#[test]
fn a_sparse_line_of_amounts_stays_in_the_row_above_with_a_note() {
    let out = read(&sparse_amounts_page(&[
        ("Salary", ["", "", "3.000,00", "36.000,00"]),
        ("Overtime", ["10,00", "25,00", "250,00", ""]),
        ("Bonus", ["", "", "", "1.000,00"]),
        ("Tax", ["", "", "-650,00", "-7.800,00"]),
        ("Meal", ["", "3,50", "", ""]),
    ]));
    let found = tables(page(&out, 1));
    assert_eq!(found.len(), 1, "{found:#?} {:?}", out.document.losses);
    let rows: Vec<Vec<String>> = found[0]
        .1
        .iter()
        .map(|r| r.iter().map(|c| c.trim().to_string()).collect())
        .collect();
    assert_eq!(
        rows,
        owned(&[
            &["Type", "Hours", "Rate", "Amount", "Year"],
            &["Salary", "", "", "3.000,00", "36.000,00"],
            &["Overtime Bonus", "10,00", "25,00", "250,00", "1.000,00"],
            &["Tax Meal", "", "3,50", "-650,00", "-7.800,00"],
        ])
    );
    // Each line of a cell is a line of its own: the name and the amount of the thin line
    // are never glued to the text over them.
    let md = markdown(&out);
    assert!(
        md.contains("| Overtime<br>Bonus | 10,00 | 25,00 | 250,00 | <br>1.000,00 |"),
        "{md}"
    );
    assert!(
        md.contains("| Tax<br>Meal |  | <br>3,50 | -650,00 | -7.800,00 |"),
        "{md}"
    );
    let notes: Vec<&str> = out
        .document
        .losses
        .iter()
        .map(|l| l.what.as_str())
        .filter(|w| w.contains("kept as lines of the rows above them"))
        .collect();
    assert_eq!(
        notes,
        [
            "2 lines of a table on page 1 are kept as lines of the rows above them: the page \
          does not show whether they go on those rows or are rows of their own"
        ]
    );
}

/// The note on lines that may be rows of their own touches values: `brief` keeps it where
/// it stands, `none` leaves it out and says so; the cells keep their lines at every level.
#[test]
fn the_thin_line_note_stays_in_brief() {
    let out = read(&sparse_amounts_page(&[
        ("Salary", ["", "", "3.000,00", "36.000,00"]),
        ("Overtime", ["10,00", "25,00", "250,00", ""]),
        ("Bonus", ["", "", "", "1.000,00"]),
        ("Tax", ["", "", "-650,00", "-7.800,00"]),
    ]));
    let note = "1 line of a table on page 1 is kept as a line of the row above it";
    let row = "| Overtime<br>Bonus | 10,00 | 25,00 | 250,00 | <br>1.000,00 |";
    let full = common::markdown_at(&out, rezzer_render::NoteLevel::Full);
    let brief = common::markdown_at(&out, rezzer_render::NoteLevel::Brief);
    let none = common::markdown_at(&out, rezzer_render::NoteLevel::None);
    assert!(full.contains(note), "{full}");
    assert!(brief.contains(note), "{brief}");
    assert!(!none.contains(note), "{none}");
    assert!(none.contains("Notes are not shown."), "{none}");
    for md in [&full, &brief, &none] {
        assert!(md.contains(row), "{md}");
    }
}

/// A name alone on a line of such a table, at the row pitch, may be the second line of the
/// name above it or a row without amounts: it stays a line of the row above, and a note
/// says so.
#[test]
fn a_name_alone_at_the_row_pitch_stays_in_the_row_above_with_a_note() {
    let out = read(&sparse_amounts_page(&[
        ("Salary", ["", "", "3.000,00", "36.000,00"]),
        ("Overtime", ["10,00", "25,00", "250,00", ""]),
        ("Weekend", ["", "", "", ""]),
        ("Tax", ["", "", "-650,00", "-7.800,00"]),
        ("Rent", ["", "", "-400,00", "-4.800,00"]),
    ]));
    let found = tables(page(&out, 1));
    assert_eq!(found.len(), 1, "{found:#?} {:?}", out.document.losses);
    assert_eq!(found[0].1.len(), 5, "{found:#?}");
    assert_eq!(found[0].1[2][0], "Overtime Weekend", "{found:#?}");
    let notes: Vec<&str> = out
        .document
        .losses
        .iter()
        .map(|l| l.what.as_str())
        .filter(|w| w.contains("kept as a line of the row above it"))
        .collect();
    assert_eq!(
        notes,
        [
            "1 line of a table on page 1 is kept as a line of the row above it: the page does \
          not show whether it goes on that row or is a row of its own"
        ]
    );
}

/// The evidence of a region the reader's own finder found says what found it, in words a
/// reader of the JSON knows: no name of a plan or of a step of the code.
#[test]
fn the_evidence_of_a_found_table_names_its_finder_in_plain_words() {
    let bytes = sparse_amounts_page(&[
        ("Salary", ["", "", "3.000,00", "36.000,00"]),
        ("Overtime", ["10,00", "25,00", "250,00", ""]),
        ("Tax", ["", "", "-650,00", "-7.800,00"]),
    ]);
    let (_, pages) = common::read_engine_pages(&bytes);
    let table: Vec<_> = pages[0]
        .regions
        .regions
        .iter()
        .filter(|r| r.kind == rezzer_read_pdf::layoutregions::Kind::Table)
        .collect();
    assert_eq!(table.len(), 1, "{:#?}", pages[0].regions.regions);
    assert_eq!(table[0].signals[0].id, "pdf.borderless.grid");
    assert_eq!(
        table[0].signals[0].detail,
        "a table without rules, found from its columns"
    );
    assert_eq!(table[0].score.0, 1000);
    for r in &pages[0].regions.regions {
        for s in &r.signals {
            assert!(!s.detail.contains("today"), "{s:?}");
        }
    }
}

/// Text a table finder of the reader refuses stays the paragraph it was: a refusal is no
/// evidence for a paragraph, so its region says `unsure` with the score 0, and its evidence
/// names the refusal. Nothing else follows from that: no block kept as laid out, no note
/// of one, no picture.
#[test]
fn text_a_table_finder_refuses_is_a_paragraph_marked_unsure() {
    use rezzer_read_pdf::layoutregions::{Certainty, Kind};
    let mut c = show("F2", 16.0, 72.0, 780.0, "Delivery note");
    c += &show(
        "F1",
        10.0,
        72.0,
        740.0,
        "Some opening sentence that is long enough to be read as prose by every reader.",
    );
    for (x, y, text) in [
        (72.0, 700.0, "Ref"),
        (190.0, 700.0, "Date"),
        (330.0, 700.0, "Clerk"),
        (450.0, 700.0, "Depot"),
        (84.0, 688.0, "A-1"),
        (215.0, 688.0, "05.01.2026"),
        (470.0, 688.0, "North"),
        (72.0, 676.0, "see back"),
        (300.0, 676.0, "x"),
        (410.0, 676.0, "7"),
    ] {
        c += &show("F1", 10.0, x, y, text);
    }
    c += &show(
        "F1",
        10.0,
        72.0,
        600.0,
        "A closing sentence of the note that is also long enough to be read as plain prose.",
    );
    let bytes = pdf(&[Page::text(c)], "");
    common::assert_every_run_in_one_region(&bytes);
    let (out, pages) = common::read_engine_pages(&bytes);
    let page1 = &pages[0];
    let holders: Vec<_> = page1
        .regions
        .regions
        .iter()
        .filter(|r| {
            common::region_texts(page1, r)
                .iter()
                .any(|t| t.contains("Clerk"))
        })
        .collect();
    assert_eq!(holders.len(), 1, "{holders:#?}");
    let r = holders[0];
    assert_eq!(
        (r.kind, r.certainty, r.score.0),
        (Kind::Paragraph, Certainty::Unsure, 0),
        "{r:#?}"
    );
    assert_eq!(r.signals[0].id, "pdf.borderless.refused");
    assert_eq!(
        r.signals[0].detail,
        "some of its text stands between its columns"
    );
    // The Markdown is what it was: one paragraph, the note of the refusal, nothing more.
    let paras = paragraphs(page(&out, 1));
    assert!(
        paras.contains(&"Ref Date Clerk Depot A-1 05.01.2026 North see back x 7".to_string()),
        "{paras:?}"
    );
    assert!(
        !page(&out, 1)
            .iter()
            .any(|b| matches!(b, Block::Spatial { .. }))
    );
    assert!(common::region_pictures(&out).is_empty());
    let losses: Vec<&str> = out
        .document
        .losses
        .iter()
        .map(|l| l.what.as_str())
        .collect();
    assert!(
        !losses.iter().any(|w| w.contains("kept as laid out")),
        "{losses:?}"
    );
    assert!(
        losses.iter().any(|w| w.contains("is not read as a table")),
        "{losses:?}"
    );
}

/// An item table set at the leading of its text, one record with its name and its text on
/// two lines: the second line holds words only, so nothing shows a row. The record stays one
/// row with both lines in its cells, and a note says that the line may be a row of its own.
#[test]
fn a_record_whose_name_and_text_wrap_stays_one_row_with_a_note() {
    let xs = [72.0, 180.0, 340.0, 400.0, 480.0];
    let rows: [(f32, [&str; 5]); 7] = [
        (760.0, ["Item", "Text", "Qty", "Price", "Total"]),
        (746.0, ["Paper", "White", "2", "3,00", "6,00"]),
        (
            732.0,
            ["Folders for", "Sheets of plain", "4", "90,00", "360,00"],
        ),
        (718.0, ["the desk", "white stock", "", "", ""]),
        (704.0, ["Ink", "Black", "1", "5,00", "5,00"]),
        (690.0, ["Tape", "Clear", "9", "0,10", "0,90"]),
        (676.0, ["Glue", "Solid", "3", "0,20", "0,60"]),
    ];
    let mut c = String::new();
    for (y, cells) in rows {
        for (x, t) in xs.iter().zip(cells) {
            if !t.is_empty() {
                c += &show("F1", 10.0, *x, y, t);
            }
        }
    }
    let out = read(&pdf(&[Page::text(c)], ""));
    let found = tables(page(&out, 1));
    assert_eq!(found.len(), 1, "{found:#?} {:?}", out.document.losses);
    let rows = &found[0].1;
    assert_eq!(rows.len(), 6, "{rows:#?}");
    assert_eq!(
        rows[2],
        [
            "Folders for the desk",
            "Sheets of plain white stock",
            "4",
            "90,00",
            "360,00"
        ],
        "{rows:#?}"
    );
    assert!(
        out.document.losses.iter().any(|l| l
            .what
            .starts_with("1 line of a table on page 1 is kept as a line")),
        "{:?}",
        out.document.losses
    );
}

/// A block of one piece kept as laid out keeps its note when the note names a kind the
/// region reads as: that is a doubt about what the line is, not about its layout. Only the
/// note that no type has clear evidence is left out for one piece. The direct deposit form
/// has lines that read as a running header or as a heading about equally.
#[test]
fn a_one_piece_block_keeps_a_note_that_names_a_kind() {
    let out = read_corpus("pdfbox-sf1199a-direct-deposit.pdf");
    // The blocks of one piece kept as laid out, by their anchors.
    let lone: Vec<&str> = out
        .document
        .body
        .iter()
        .flat_map(|s| match s {
            Block::Section { blocks, .. } => blocks.as_slice(),
            _ => &[],
        })
        .filter_map(|b| match b {
            Block::Spatial {
                lines,
                anchor: Some(a),
                ..
            } if lines
                .iter()
                .flat_map(|l| &l.pieces)
                .filter(|p| !p.text.trim().is_empty())
                .count()
                == 1 =>
            {
                Some(a.0.as_str())
            }
            _ => None,
        })
        .collect();
    let noted: Vec<(&str, &str)> = out
        .document
        .losses
        .iter()
        .filter(|l| lone.contains(&l.location.as_str()) && l.what.contains("kept as laid out"))
        .map(|l| (l.location.as_str(), l.what.as_str()))
        .collect();
    assert!(
        noted
            .iter()
            .any(|(_, w)| w.contains("it reads as header band or as heading about equally")),
        "{noted:?}"
    );
    assert!(
        !noted
            .iter()
            .any(|(_, w)| w.contains("no region type has clear evidence")),
        "{noted:?}"
    );
    assert!(lone.len() > noted.len(), "{} lone, {noted:?}", lone.len());
}

/// An item table set at the leading of its text, one record with its name and its text on
/// two lines, the text ending in a date on the second line. The column holds words in every
/// full row, so the date proves no row: the record stays one row, and a note says that the
/// line may be a row of its own.
#[test]
fn a_date_that_ends_a_wrapped_text_stays_in_its_record() {
    let xs = [72.0, 180.0, 340.0, 400.0, 480.0];
    let rows: [(f32, [&str; 5]); 7] = [
        (760.0, ["Item", "Text", "Qty", "Price", "Total"]),
        (746.0, ["Paper", "White", "2", "3,00", "6,00"]),
        (
            732.0,
            [
                "Folders for",
                "Kept in the hall until",
                "4",
                "90,00",
                "360,00",
            ],
        ),
        (718.0, ["the desk", "12.03.2026", "", "", ""]),
        (704.0, ["Ink", "Black", "1", "5,00", "5,00"]),
        (690.0, ["Tape", "Clear", "9", "0,10", "0,90"]),
        (676.0, ["Glue", "Solid", "3", "0,20", "0,60"]),
    ];
    let mut c = String::new();
    for (y, cells) in rows {
        for (x, t) in xs.iter().zip(cells) {
            if !t.is_empty() {
                c += &show("F1", 10.0, *x, y, t);
            }
        }
    }
    let out = read(&pdf(&[Page::text(c)], ""));
    let found = tables(page(&out, 1));
    assert_eq!(found.len(), 1, "{found:#?} {:?}", out.document.losses);
    let rows = &found[0].1;
    assert_eq!(rows.len(), 6, "{rows:#?}");
    assert_eq!(rows[2][0], "Folders for the desk", "{rows:#?}");
    assert_eq!(rows[2][1], "Kept in the hall until 12.03.2026", "{rows:#?}");
    assert!(
        out.document.losses.iter().any(|l| l
            .what
            .starts_with("1 line of a table on page 1 is kept as a line")),
        "{:?}",
        out.document.losses
    );
}

/// One cell of [`tagged_timetable`]: its lines, each its text (empty: no text on that line).
type TaggedCell<'a> = &'a [&'a str];

/// A tagged
/// timetable, its table stated by the tag tree, each row a departure over an arrival in cells
/// of two lines: the stops, a date and a time on each line, a platform on one line, a product
/// on the first line, and a note that wraps to the table's right end. `size` is the text size
/// (the columns scale with it), `rows` the rows of the body.
fn tagged_timetable(size: f32, rows: &[[TaggedCell<'_>; 6]]) -> Vec<u8> {
    let f = size / 8.33;
    let xs = [42.52, 170.08, 209.76, 249.45, 283.46, 340.16].map(|x| x * f);
    let titles = ["Halt", "Datum", "Zeit", "Gleis", "Produkt", "Hinweis"];
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let kid = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let bold = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >>");
    let root = b.reserve();
    let table = b.reserve();
    let mut content = String::new();
    let mut mcid = 0u32;
    // Each element: its role, its row and its marked content ids.
    let mut cells: Vec<(&str, usize, Vec<u32>)> = Vec::new();
    let top = 700.0;
    let pitch = 1.2 * size;
    let mut show = |font: &str, x: f32, y: f32, text: &str, role: &str, mcid: &mut u32| {
        let t = text.replace('(', "\\(").replace(')', "\\)");
        content.push_str(&format!(
            "/{role} <</MCID {m}>> BDC BT /{font} {size} Tf 1 0 0 1 {x} {y} Tm ({t}) Tj ET EMC\n",
            m = *mcid
        ));
        *mcid += 1;
        *mcid - 1
    };
    let mut header = Vec::new();
    for (x, t) in xs.iter().zip(titles) {
        header.push(("TH", 0, vec![show("F2", *x, top, t, "TH", &mut mcid)]));
    }
    cells.extend(header);
    for (r, row) in rows.iter().enumerate() {
        let first = top - 1.6 * size - 2.0 * pitch * r as f32 - 0.5 * size * r as f32;
        for (x, lines) in xs.iter().zip(row.iter()) {
            let ids: Vec<u32> = lines
                .iter()
                .enumerate()
                .filter(|(_, l)| !l.is_empty())
                .map(|(n, l)| show("F1", *x, first - pitch * n as f32, l, "TD", &mut mcid))
                .collect();
            cells.push(("TD", r + 1, ids));
        }
    }
    let cs = b.stream("", content.as_bytes());
    let rows_n = rows.len() + 1;
    let trs: Vec<u32> = (0..rows_n).map(|_| b.reserve()).collect();
    let mut by_mcid: Vec<(u32, u32)> = Vec::new();
    let mut tr_kids: Vec<Vec<u32>> = vec![Vec::new(); rows_n];
    for (role, r, ids) in &cells {
        let k = match ids.as_slice() {
            [one] => format!("{one}"),
            many => format!(
                "[{}]",
                many.iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
        };
        let el = b.add(format!(
            "<< /Type /StructElem /S /{role} /P {} 0 R /Pg {kid} 0 R /K {k} >>",
            trs[*r]
        ));
        tr_kids[*r].push(el);
        by_mcid.extend(ids.iter().map(|&m| (m, el)));
    }
    for (r, kids) in tr_kids.iter().enumerate() {
        b.set(
            trs[r],
            format!(
                "<< /Type /StructElem /S /TR /P {table} 0 R /K [{}] >>",
                kids.iter()
                    .map(|k| format!("{k} 0 R"))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
        );
    }
    b.set(
        table,
        format!(
            "<< /Type /StructElem /S /Table /P {root} 0 R /K [{}] >>",
            trs.iter()
                .map(|k| format!("{k} 0 R"))
                .collect::<Vec<_>>()
                .join(" ")
        ),
    );
    by_mcid.sort_unstable();
    b.set(
        root,
        format!(
            "<< /Type /StructTreeRoot /K {table} 0 R /ParentTree << /Nums [0 [{}]] >> >>",
            by_mcid
                .iter()
                .map(|(_, e)| format!("{e} 0 R"))
                .collect::<Vec<_>>()
                .join(" ")
        ),
    );
    b.set(
        kid,
        format!(
            "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] /StructParents 0 \
             /Resources << /Font << /F1 {font} 0 R /F2 {bold} 0 R >> >> /Contents {cs} 0 R >>"
        ),
    );
    b.set(
        tree,
        format!("<< /Type /Pages /Kids [{kid} 0 R] /Count 1 >>"),
    );
    b.set(
        catalog,
        format!(
            "<< /Type /Catalog /Pages {tree} 0 R /MarkInfo << /Marked true >> \
             /StructTreeRoot {root} 0 R >>"
        ),
    );
    b.finish(catalog)
}

/// Private shape S1, across sizes and row counts: each cell of the tagged table keeps its lines,
/// as in a table read from rules or from lines (one shared rule): each stop on the line of its
/// date and time, the platform after an empty first line where it stands on the arrival's line.
/// The times stand in a column too narrow for the next word (`an` after `ab 08:15`) and open
/// with a small letter: they stay lines because the stops beside them do. So does the note that
/// wraps on those lines (a line break in its sentence, every word in its cell); the note whose
/// second line is a long number keeps it on a line of its own.
#[test]
fn a_tagged_row_keeps_its_cell_lines() {
    let note = [
        "Bitte beachten Sie den Hinweis zur Fahrradmitnahme im Zug",
        "und am Bahnsteig",
    ];
    // A note whose first line ends in a label and whose second line is its value,
    // a long number that would not have fit after the label: one note, never a pair with the
    // arrival's line.
    let numbered = [
        "Bitte die Nummer fuer Rueckfragen bereithalten, Ref.-Nr.",
        "123456789012",
    ];
    let all: [[TaggedCell<'_>; 6]; 3] = [
        [
            &["Musterstadt Hbf, Nordseite", "Beispielheim Bahnhof, Ost"],
            &["01.10.", "01.10."],
            &["ab 08:15", "an 09:40"],
            &["", "4"],
            &["ICE 571"],
            &note,
        ],
        [
            &["Beispielheim Bahnhof, Ost", "Probedorf Mitte"],
            &["01.10.", "01.10."],
            &["ab 09:52", "an 10:30"],
            &["2", "5"],
            &["RE 4711"],
            &note,
        ],
        [
            &["Probedorf Mitte", "Musterstadt Hbf, Nordseite"],
            &["02.10.", "02.10."],
            &["ab 17:05", "an 18:20"],
            &["1", "3"],
            &["RB 4712"],
            &numbered,
        ],
    ];
    for size in [7.5f32, 8.33] {
        for n in [2usize, 3] {
            let out = read(&tagged_timetable(size, &all[..n]));
            let blocks = page(&out, 1);
            let rows: Vec<&Vec<Cell>> = blocks
                .iter()
                .filter_map(|b| match b {
                    Block::Table { rows, .. } => Some(rows),
                    _ => None,
                })
                .flatten()
                .collect();
            assert_eq!(rows.len(), n + 1, "{size} {n}");
            // Each cell's lines, parted at its line breaks.
            let lines = |c: &Cell| -> Vec<String> {
                c.inlines
                    .split(|i| matches!(i, Inline::LineBreak))
                    .map(|p| {
                        plain_text(p)
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .collect()
            };
            for (r, row) in all[..n].iter().enumerate() {
                let have: Vec<Vec<String>> = rows[r + 1].iter().map(lines).collect();
                let want: Vec<Vec<String>> = row
                    .iter()
                    .map(|cell| {
                        let mut l: Vec<String> = cell.iter().map(|s| s.to_string()).collect();
                        while l.last().is_some_and(String::is_empty) {
                            l.pop();
                        }
                        l
                    })
                    .collect();
                assert_eq!(have, want, "{size} {n} row {r}");
            }
        }
    }
}

/// In a row
/// whose other cells hold one line each, a note whose first line is full joins its second line
/// when the text goes on, in a small letter (with a space) or after a hyphen in a word (with
/// nothing between); a full line before a capital stays a line.
#[test]
fn a_tagged_cell_joins_a_full_line_that_goes_on() {
    let notes: [([&str; 2], &[&str]); 3] = [
        (
            [
                "Bitte beachten Sie den Hinweis zur Fahrradmitnahme im Zug",
                "und am Bahnsteig",
            ],
            &["Bitte beachten Sie den Hinweis zur Fahrradmitnahme im Zug und am Bahnsteig"],
        ),
        (
            [
                "Bitte beachten Sie den Hinweis zur Mitnahme der Fahr-",
                "raeder im Zug",
            ],
            &["Bitte beachten Sie den Hinweis zur Mitnahme der Fahr-raeder im Zug"],
        ),
        (
            [
                "Bitte beachten Sie den Hinweis zur Fahrradmitnahme im",
                "Zug nach Beispielheim",
            ],
            &[
                "Bitte beachten Sie den Hinweis zur Fahrradmitnahme im",
                "Zug nach Beispielheim",
            ],
        ),
    ];
    for (note, want) in notes {
        let row: [TaggedCell<'_>; 6] = [
            &["Musterstadt Hbf"],
            &["01.10."],
            &["ab 08:15"],
            &["4"],
            &["ICE 571"],
            &note,
        ];
        let out = read(&tagged_timetable(8.33, &[row]));
        let blocks = page(&out, 1);
        let rows: Vec<&Vec<Cell>> = blocks
            .iter()
            .filter_map(|b| match b {
                Block::Table { rows, .. } => Some(rows),
                _ => None,
            })
            .flatten()
            .collect();
        assert_eq!(rows.len(), 2, "{note:?}");
        let have: Vec<String> = rows[1][5]
            .inlines
            .split(|i| matches!(i, Inline::LineBreak))
            .map(|p| plain_text(p).trim().to_string())
            .collect();
        assert_eq!(have, want, "{note:?}");
        // The cells of one line take no empty line before them.
        assert_eq!(plain_text(&rows[1][3].inlines), "4");
        assert!(!matches!(rows[1][3].inlines[0], Inline::LineBreak));
    }
}

/// A label over a line of its own with its value under it, left of a grid with a row of bold
/// header cells over empty rows; the label on the baseline of the header cells. `rule` is the
/// line under the label (from, to, height), `titles` the header cells. A second such field
/// stands under the first, and the line of a third farther right at a height between the two
/// (one field alone with a line as long as its label is a pair by that line, and two lines
/// alone bound a strip).
fn field_left_of_a_header_row(rule: Option<(f32, f32, f32)>, titles: &[&str]) -> Vec<String> {
    let xs = [117.0, 312.0, 383.0, 454.0];
    let mut c = String::from("1 w\n");
    for r in 0..7 {
        let y = 707.5 - 10.0 * r as f32;
        c += &format!("{} {y} m {} {y} l S\n", xs[0], xs[3]);
    }
    for x in xs {
        c += &format!("{x} 707.5 m {x} 647.5 l S\n");
    }
    for (title, x) in titles.iter().zip(xs) {
        c += &format!("BT /F2 8 Tf {} 700 Td ({title}) Tj ET\n", x + 3.0);
    }
    c += "BT /F1 7 Tf 31 700.9 Td (Checked by) Tj ET\n";
    c += "BT /F1 7 Tf 31 692.9 Td (A/B) Tj ET\n";
    c += "BT /F1 7 Tf 31 676.8 Td (Passed on to) Tj ET\n";
    c += "0.5 w 31 676.2 m 110.3 676.2 l S\n";
    c += "BT /F1 7 Tf 31 668.7 Td (C/D) Tj ET\n";
    c += "0.5 w 480 687.5 m 540 687.5 l S\n";
    if let Some((x0, x1, y)) = rule {
        c += &format!("0.5 w {x0} {y} m {x1} {y} l S\n");
    }
    let out = common::read(&common::pdf(&[Page::text(c)], ""));
    // The paragraphs and the rows of the tables of labels and values, in their order.
    page(&out, 1)
        .iter()
        .flat_map(|b| match b {
            Block::Paragraph { inlines, role, .. } if role.as_deref() != Some("page") => {
                vec![plain_text(inlines)]
            }
            Block::Table { rows, .. } => texts(rows).iter().map(|r| r.join(" ")).collect(),
            _ => Vec::new(),
        })
        .collect()
}

/// A label that starts the line of a table's header
/// cells, over a drawn line of its own with its value under it. The header cells are read
/// before the label, so the label stands with its value. Each part of the evidence moved the
/// other way keeps the line of the text pass: without the line under the label the page looks
/// like a column of row labels beside a grid whose first row alone is filled, where each
/// label reads with the cells of its row.
#[test]
fn header_cells_after_a_field_over_its_own_line_are_read_before_it() {
    let titles = ["Part of the frame", "Count", "Note"];
    let moved = [
        "Part of the frame Count Note",
        "Checked by A/B",
        "Passed on to C/D",
    ];
    let kept = [
        "Checked by Part of the frame Count Note",
        "A/B",
        "Passed on to C/D",
    ];
    let read = |rule| {
        field_left_of_a_header_row(rule, &titles)
            .iter()
            .map(|p| p.split_whitespace().collect::<Vec<_>>().join(" "))
            // A line that reaches the grid makes its note a paragraph: no text of the page.
            .filter(|p| !p.starts_with("Possible table"))
            .collect::<Vec<_>>()
    };
    // The line of a field: under the label, as long as a field, ending before the grid.
    assert_eq!(read(Some((31.0, 78.45, 700.35))), moved);
    // From the middle of the label on. (A line as long as the label's words makes the field a
    // pair, which is placed by another path.)
    assert_eq!(read(Some((50.0, 110.0, 700.35))), moved);
    // At the baseline, and right over the value's baseline.
    assert_eq!(read(Some((31.0, 78.45, 700.9))), moved);
    assert_eq!(read(Some((31.0, 78.45, 693.0))), moved);
    // No line.
    assert_eq!(read(None), kept);
    // A line over the label's baseline (through the label or over it), and one under the
    // value.
    assert_eq!(read(Some((31.0, 78.45, 701.0))), kept);
    assert_eq!(read(Some((31.0, 78.45, 692.8))), kept);
    // A line that starts after the label, and one that goes on to the text of the grid.
    assert_eq!(read(Some((69.0, 110.0, 700.35))), kept);
    assert_eq!(read(Some((31.0, 121.0, 700.35))), kept);
    // One cell after the label may be its value: it stays on the label's line.
    let one = field_left_of_a_header_row(Some((31.0, 78.45, 700.35)), &titles[..1]);
    assert_eq!(one.len(), 3, "{one:?}");
    assert!(one[0].starts_with("Checked by"), "{one:?}");
}

/// A filled circle of radius `r` around (`cx`, `cy`) as a subpath of four curves.
fn circle(cx: f32, cy: f32, r: f32) -> String {
    let k = 0.5523 * r;
    format!(
        "{} {cy} m {} {} {} {} {cx} {} c {} {} {} {} {} {cy} c {} {} {} {} {cx} {} c \
         {} {} {} {} {} {cy} c h ",
        cx + r,
        cx + r,
        cy + k,
        cx + k,
        cy + r,
        cy + r,
        cx - k,
        cy + r,
        cx - r,
        cy + k,
        cx - r,
        cx - r,
        cy - k,
        cx - k,
        cy - r,
        cy - r,
        cx + k,
        cy - r,
        cx + r,
        cy - k,
        cx + r,
    )
}

/// A clock icon of filled curves only, 22.4 points wide before the scale of 0.75, its lower
/// left corner at (`x`, `y`): a ring, a dot in its middle and two hands, each a thin shape
/// of two curves. No line and no rectangle is in it.
fn clock_icon(x: f32, y: f32) -> String {
    let hand = |x1: f32, y1: f32| {
        format!(
            "11.2 11.2 m 11.7 11.7 {} {} {x1} {y1} c {} {} 10.7 10.7 11.2 11.2 c f ",
            x1 + 0.5,
            y1 - 0.5,
            x1 - 0.5,
            y1 + 0.5
        )
    };
    format!(
        "q 0.75 0 0 0.75 {x} {y} cm {}{}f* {}f {}{}Q\n",
        circle(11.2, 11.2, 11.2),
        circle(11.2, 11.2, 9.6),
        circle(11.2, 11.2, 1.2),
        hand(11.2, 19.0),
        hand(17.0, 11.2),
    )
}

/// A calendar icon at (`x`, `y`), scaled 0.75: an outline of lines and corner curves, two
/// tabs, a bar and eleven filled squares.
fn calendar_icon(x: f32, y: f32) -> String {
    let mut c = format!("q 0.75 0 0 0.75 {x} {y} cm 0.8 w ");
    c += "2 0 m 18 0 l 19.1 0 20 0.9 20 2 c 20 17 l 20 18.1 19.1 19 18 19 c 2 19 l \
          0.9 19 0 18.1 0 17 c 0 2 l 0 0.9 0.9 0 2 0 c h S ";
    c += "4 18 1.5 3 re f 14.5 18 1.5 3 re f 0 13.5 20 1.5 re f ";
    for k in 0..11 {
        let (col, row) = (k % 4, k / 4);
        c += &format!(
            "{} {} 1.77 1.77 re f ",
            3.0 + 4.0 * col as f32,
            9.5 - 3.5 * row as f32
        );
    }
    c + "Q\n"
}

/// The losses of `out` that name an icon.
fn icon_losses(out: &rezzer_model::ReadOutcome) -> Vec<&str> {
    out.document
        .losses
        .iter()
        .map(|l| l.what.as_str())
        .filter(|w| w.contains("icon"))
        .collect()
}

/// A ruled table of thin filled rules whose first row holds a calendar icon in cells 1 and
/// 6, a clock icon in cells 2 and 7, titles in cells 3, 4 and 8 and nothing in cell 5, over
/// two rows of text. `icons` leaves the icons out when false.
fn timetable(icons: bool) -> String {
    let xs = [
        56.25, 105.2, 143.02, 247.27, 301.84, 413.7, 461.9, 500.46, 539.03,
    ];
    let ys = [672.2, 641.5, 620.0, 598.5];
    let mut c = String::new();
    for y in ys {
        c += &format!("{} {} {} 0.5 re f ", xs[0], y - 0.25, xs[8] - xs[0]);
    }
    for x in xs {
        c += &format!("{} {} 0.5 {} re f ", x - 0.25, ys[3], ys[0] - ys[3]);
    }
    if icons {
        for k in [0, 5] {
            c += &calendar_icon((xs[k] + xs[k + 1]) / 2.0 - 7.5, 650.3);
        }
        for k in [1, 6] {
            c += &clock_icon((xs[k] + xs[k + 1]) / 2.0 - 8.4, 649.0);
        }
    }
    for (k, title) in [(2, "Station"), (3, "Track"), (7, "Train")] {
        c += &show("F1", 8.0, xs[k] + 4.0, 654.0, title);
    }
    let rows = [
        [
            "02.01.",
            "10:15",
            "Musterstadt Nord",
            "4",
            "Change here",
            "02.01.",
            "11:20",
            "IC 101",
        ],
        [
            "03.01.",
            "11:20",
            "Musterstadt Ost",
            "2",
            "Ends here",
            "03.01.",
            "12:05",
            "IC 205",
        ],
    ];
    for (r, row) in rows.iter().enumerate() {
        for (k, cell) in row.iter().enumerate() {
            c += &show("F1", 8.0, xs[k] + 4.0, ys[r + 1] - 14.0, cell);
        }
    }
    c
}

/// An icon of filled curves only (a clock: a ring and two hands) in a cell of
/// the first row is a drawing in that cell as much as an icon of lines and rectangles (a
/// calendar). The loss named the calendar cells only, so the clock cells were empty without
/// a word. Every cell with a drawing and no text is named; a cell that holds nothing is not.
#[test]
fn icons_of_curves_only_are_named_in_the_icon_loss() {
    let out = read(&pdf(&[Page::text(timetable(true))], ""));
    let found = tables(page(&out, 1));
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(
        found[0].1[0],
        ["", "", "Station", "Track", "", "", "", "Train"],
        "{found:?}"
    );
    assert_eq!(
        icon_losses(&out),
        [
            "the table on page 1 that starts with \"Station\" has a drawing (an icon or a mark) and no \
             text in the cells 1, 2, 6 and 7 of its first row: they are left empty"
        ],
        "{:?}",
        out.document.losses
    );
    // The same table without the drawings: empty cells are no icons.
    let out = read(&pdf(&[Page::text(timetable(false))], ""));
    assert_eq!(icon_losses(&out), [""; 0], "{:?}", out.document.losses);
}

/// A page keeps the boxes of `MAX_SHAPES` drawn paths (8,192), the limit pinned exactly. The
/// icons of the table hold 8 paths that are no rule (4 for each clock: its ring, its dot and
/// its two hands; the outline of a calendar is a box with round corners, a rule). With 8,184
/// paths before the table the last hand is the 8,192nd path: all are kept and nothing is
/// said. With one more that hand is not kept, and the table says that it looked at the
/// drawings only in part. With the whole room used up before the table the icons of curves
/// are not found.
#[test]
fn drawings_past_the_shape_limit_are_said() {
    let said = |out: &rezzer_model::ReadOutcome| {
        out.document.losses.iter().any(|l| {
            l.what
                .contains("drawings on page 1 past the first 8192 paths")
        })
    };
    // Exactly at the limit all are kept and nothing is said.
    let out = read(&pdf(&[Page::text(chart(8_192 - 8) + &timetable(true))], ""));
    assert!(!said(&out), "{:?}", out.document.losses);
    assert!(
        icon_losses(&out)
            .iter()
            .any(|l| l.contains("cells 1, 2, 6 and 7")),
        "{:?}",
        out.document.losses
    );
    // One path more: the last path of the page (a hand of the second clock) is not kept,
    // and the table says that it looked at the drawings in part.
    let out = read(&pdf(&[Page::text(chart(8_192 - 7) + &timetable(true))], ""));
    assert!(said(&out), "{:?}", out.document.losses);
    // The whole room used up before the table: the icons of curves are not found.
    let out = read(&pdf(&[Page::text(chart(8_192) + &timetable(true))], ""));
    assert!(said(&out), "{:?}", out.document.losses);
    assert!(
        icon_losses(&out)
            .iter()
            .all(|l| l.contains("cells 1 and 6")),
        "{:?}",
        out.document.losses
    );
}

/// `n` small filled circles in a grid under the table: a drawing of `n` paths of curves.
fn chart(n: usize) -> String {
    (0..n)
        .map(|k| {
            let (x, y) = (
                60.0 + (k % 128) as f32 * 3.0,
                100.0 + (k / 128) as f32 * 3.0,
            );
            format!("{}f ", circle(x, y, 1.0))
        })
        .collect()
}

/// A page with more drawn paths than it keeps and no
/// table that looks for icons says nothing about its drawings: a map or a chart is no loss
/// of a table. The same drawing over a ruled table whose first row is all text says nothing
/// either: no cell was looked at for an icon.
#[test]
fn many_drawn_paths_without_an_icon_cell_write_no_note() {
    let noted = |c: String| {
        let out = read(&pdf(&[Page::text(c)], ""));
        out.document
            .losses
            .iter()
            .any(|l| l.what.contains("drawings on page 1"))
    };
    let words = show(
        "F1",
        10.0,
        72.0,
        760.0,
        "A map of Musterstadt in many small circles.",
    );
    assert!(!noted(chart(9_000) + &words));
    let mut table = String::from("0.5 w ");
    table += &ruled_cells(&[50.0, 130.0, 210.0, 290.0], "c");
    assert!(!noted(chart(9_000) + &table));
}

/// An empty cell of the first row that is struck out
/// with a cross of two slanted lines (as forms mark a field that does not apply) holds a
/// drawing and no text, as a cell with an icon does. The page shows something there that
/// Rezzer does not read, so the cell is named: saying nothing would hide a mark of the page,
/// and Rezzer cannot tell a cross from a small icon. The cell stays empty.
#[test]
fn an_empty_cell_struck_out_with_a_cross_is_named_as_a_drawing() {
    let (x0, x1) = (301.84 + 6.0, 413.7 - 6.0);
    let cross = format!("0.5 w {x0} 646 m {x1} 668 l S {x0} 668 m {x1} 646 l S\n");
    let out = read(&pdf(&[Page::text(timetable(false) + &cross)], ""));
    let found = tables(page(&out, 1));
    assert_eq!(found[0].1[0][4], "", "{found:?}");
    assert_eq!(
        icon_losses(&out),
        [
            "the table on page 1 that starts with \"Station\" has a drawing (an icon or a mark) and no \
             text in the cell 5 of its first row: it is left empty"
        ],
        "{:?}",
        out.document.losses
    );
}

/// A path that puts no ink on the page is no drawing.
/// The clock icons stroked or filled in pure white leave their cells unnamed, and so does a
/// fill with no opacity; in black they are named.
#[test]
fn white_or_transparent_paths_are_no_icons() {
    let clocks = |paint: &str| {
        let xs = [56.25, 105.2];
        let icon = clock_icon((xs[0] + xs[1]) / 2.0 - 8.4, 649.0);
        format!("{}q {paint} {icon} Q\n", timetable(false))
    };
    let named = |c: String, extra: &str| {
        let out = read(&with_gstate(&c, extra));
        !icon_losses(&out).is_empty()
    };
    assert!(named(clocks("0 g"), ""));
    assert!(!named(clocks("1 g"), ""));
    assert!(!named(clocks("1 1 1 rg"), ""));
    // The same icon as strokes (`f` and `f*` of the icon are `S`; the table is as it was):
    // in black it is named, in white it is not.
    let stroked = |paint: &str| {
        let xs = [56.25, 105.2];
        let icon = clock_icon((xs[0] + xs[1]) / 2.0 - 8.4, 649.0)
            .replace("f* ", "S ")
            .replace("f ", "S ");
        format!("{}q 0.5 w {paint} {icon} Q\n", timetable(false))
    };
    assert!(named(stroked("0 0 0 RG"), ""));
    assert!(!named(stroked("1 1 1 RG"), ""));
    // A black fill with no opacity at all.
    assert!(!named(
        clocks("0 g /T0 gs"),
        "/ExtGState << /T0 << /ca 0 /CA 0 >> >>"
    ));
    assert!(named(
        clocks("0 g /T1 gs"),
        "/ExtGState << /T1 << /ca 0.5 >> >>"
    ));
}

/// A page with `content`, the fonts of [`pdf`] and `resources` more in its resources.
fn with_gstate(content: &str, resources: &str) -> Vec<u8> {
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let c = b.stream("", content.as_bytes());
    let kid = b.add(format!(
        "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] \
         /Resources << /Font << /F1 {font} 0 R >> {resources} >> /Contents {c} 0 R >>"
    ));
    b.set(
        tree,
        format!("<< /Type /Pages /Kids [{kid} 0 R] /Count 1 >>"),
    );
    b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
    b.finish(catalog)
}

/// Two tables on one page that both looked for icons, on a page
/// that draws more paths than it keeps. The page says once that its drawings were looked at
/// only in part.
#[test]
fn the_shape_limit_is_said_once_for_a_page_of_two_tables() {
    let second = format!("q 1 0 0 1 0 -300 cm {} Q\n", timetable(true));
    let out = read(&pdf(
        &[Page::text(chart(8_192) + &timetable(true) + &second)],
        "",
    ));
    assert_eq!(tables(page(&out, 1)).len(), 2);
    let said = out
        .document
        .losses
        .iter()
        .filter(|l| {
            l.what
                .contains("drawings on page 1 past the first 8192 paths")
        })
        .count();
    assert_eq!(said, 1, "{:?}", out.document.losses);
}

/// Two tables on one page that start with the same words and hold
/// icons in the same cells give the same words in their icon losses. Each table has its
/// loss: only a note of the page as a whole is said once.
#[test]
fn two_tables_with_the_same_icon_cells_each_have_their_loss() {
    let second = format!("q 1 0 0 1 0 -300 cm {} Q\n", timetable(true));
    let out = read(&pdf(&[Page::text(timetable(true) + &second)], ""));
    assert_eq!(tables(page(&out, 1)).len(), 2);
    let losses = icon_losses(&out);
    assert_eq!(losses.len(), 2, "{:?}", out.document.losses);
    assert_eq!(losses[0], losses[1]);
}

/// A ruled table of three columns 120 wide: a header row of `titles` (`\n` parts the lines of
/// a title), then one drawn band for each of `bands`, each cell its lines from the top, 12
/// points apart (an empty text leaves its line empty). Each row is as high as its most lines.
/// The content `extra` is drawn too (runs set by hand).
fn lined_page_with(titles: [&str; 3], bands: &[[&[&str]; 3]], extra: &str) -> Vec<u8> {
    pdf(&[Page::text(lined_content(titles, bands, extra))], "")
}

/// The content of the page of [`lined_page_with`].
fn lined_content(titles: [&str; 3], bands: &[[&[&str]; 3]], extra: &str) -> String {
    let (left, mut top) = (72.0f32, 700.0f32);
    let mut c = show("F1", 10.0, 72.0, 760.0, "A paragraph before the table.");
    c += "0.5 w ";
    let head: Vec<Vec<&str>> = titles.iter().map(|t| t.split('\n').collect()).collect();
    let mut rows: Vec<Vec<Vec<&str>>> = vec![head];
    rows.extend(bands.iter().map(|b| b.iter().map(|c| c.to_vec()).collect()));
    let mut ys = vec![top];
    for row in &rows {
        let most = row.iter().map(Vec::len).max().unwrap_or(1);
        for (k, cell) in row.iter().enumerate() {
            for (n, text) in cell.iter().enumerate() {
                if !text.is_empty() {
                    let (x, y) = (left + 6.0 + 120.0 * k as f32, top - 14.0 - 12.0 * n as f32);
                    c += &show("F1", 10.0, x, y, text);
                }
            }
        }
        top -= 8.0 + 12.0 * most as f32;
        ys.push(top);
    }
    for y in &ys {
        c += &format!("{left} {y} m {} {y} l S ", left + 360.0);
    }
    for k in 0..=3 {
        let x = left + 120.0 * k as f32;
        c += &format!("{x} {} m {x} {top} l S ", ys[0]);
    }
    c += extra;
    c += &show("F1", 10.0, 72.0, top - 40.0, "A paragraph after the table.");
    c
}

/// The cells of the tables of page 1, each line break written `<br>`.
fn lined_cells(out: &ReadOutcome) -> Vec<Vec<Vec<String>>> {
    page(out, 1)
        .iter()
        .filter_map(|b| match b {
            Block::Table { rows, .. } => Some(
                rows.iter()
                    .map(|r| {
                        r.iter()
                            .map(|c| {
                                c.inlines
                                    .iter()
                                    .map(|i| match i {
                                        Inline::LineBreak => "<br>".to_string(),
                                        other => plain_text(std::slice::from_ref(other)),
                                    })
                                    .collect::<String>()
                            })
                            .collect()
                    })
                    .collect(),
            ),
            _ => None,
        })
        .collect()
}

/// Two item bands that agree with titles of one, two and two lines, then `odd`, a band the
/// titles do not explain: the table and its cells.
fn kept_band(odd: [&[&str]; 3]) -> Vec<String> {
    kept_band_with(odd, "").expect("the kept band is a row")
}

/// [`kept_band`] with `extra` drawn too: the kept band's row, or `None` when it is no row of
/// the table (its text kept as laid out).
fn kept_band_with(odd: [&[&str]; 3], extra: &str) -> Option<Vec<String>> {
    let bands: [[&[&str]; 3]; 3] = [
        [
            &["Bolt small", "Code 17"],
            &["100,00", "119,00"],
            &["200,00", "238,00"],
        ],
        [
            &["Nut wide", "Code 18"],
            &["50,00", "59,50"],
            &["150,00", "178,50"],
        ],
        odd,
    ];
    let out = read(&lined_page_with(
        ["Part", "Price plain\nwith fee", "Sum plain\nwith fee"],
        &bands,
        extra,
    ));
    let mut all = lined_cells(&out);
    assert_eq!(all.len(), 1, "{all:?}");
    let rows = all.remove(0);
    assert!(rows.len() == 3 || rows.len() == 4, "{rows:?}");
    assert_eq!(rows[1][1], "100,00<br>119,00");
    rows.get(3).cloned()
}

/// A band the titles do not explain is kept whole and written by its line slots: a value on
/// the band's second line keeps an empty first line in its cell, so it stays beside the
/// second record, never beside the first.
#[test]
fn a_kept_band_keeps_a_value_on_its_own_line() {
    let row = kept_band([&["Pin", "Nail"], &["7,00", "8,00"], &["", "8,00"]]);
    assert_eq!(row, ["Pin<br>Nail", "7,00<br>8,00", "<br>8,00"]);
}

/// The honest side: a value on the band's first line only, and three full lines, read as they
/// stand.
#[test]
fn a_kept_band_filled_from_the_top_reads_as_it_stands() {
    let row = kept_band([&["Pin", "Nail"], &["7,00", "8,00"], &["7,00"]]);
    assert_eq!(row, ["Pin<br>Nail", "7,00<br>8,00", "7,00"]);
    let row = kept_band([
        &["Pin", "Nail", "Tack"],
        &["7,00", "8,00", "9,00"],
        &["7,00", "8,00", "9,00"],
    ]);
    assert_eq!(
        row,
        [
            "Pin<br>Nail<br>Tack",
            "7,00<br>8,00<br>9,00",
            "7,00<br>8,00<br>9,00"
        ]
    );
}

/// An empty line between two lines of a cell of a kept band stays an empty line.
#[test]
fn a_kept_band_keeps_an_empty_line_between_two_lines() {
    let row = kept_band([
        &["Pin", "Nail", "Tack"],
        &["7,00", "8,00", "9,00"],
        &["7,00", "", "9,00"],
    ]);
    assert_eq!(
        row,
        [
            "Pin<br>Nail<br>Tack",
            "7,00<br>8,00<br>9,00",
            "7,00<br><br>9,00"
        ]
    );
}

/// R8: a tall value (14 points, 1 point over the line) in the sum beside a price 2.5 points
/// under the same line. The price stays on its record's line, as without the tall value, or
/// the band is kept as laid out; it never moves to another line. The kept band starts at 604:
/// its first line at 590, its second at 578; the price column at 198, the sum column at 318.
#[test]
fn a_tall_value_does_not_move_a_price_off_its_line() {
    let odd: [&[&str]; 3] = [&["Pin", "Nail"], &["", "8,00"], &[""]];
    let price = show("F1", 10.0, 198.0, 587.5, "7,00");
    let plain = kept_band_with(
        odd,
        &(price.clone() + &show("F1", 10.0, 318.0, 590.0, "5,00")),
    );
    assert_eq!(
        plain.as_deref(),
        Some(&["Pin<br>Nail", "7,00<br>8,00", "5,00"].map(String::from)[..])
    );
    let tall = kept_band_with(odd, &(price + &show("F1", 14.0, 318.0, 591.0, "5,00")));
    assert!(tall.is_none() || tall == plain, "{tall:?}");
}

/// J1 in the middle of a table: a band whose lines cannot be set for sure (a price 2.5 points
/// under its line beside a sum 4.5 points under it) between two item bands above and one below.
/// The table parts at the band: the rows before it, then the band's text as laid out, then the
/// rows after it as a table again under the same header, and the read says that the table goes
/// on.
#[test]
fn a_table_parts_at_a_band_kept_as_laid_out() {
    let bands: [[&[&str]; 3]; 4] = [
        [
            &["Bolt small", "Code 17"],
            &["100,00", "119,00"],
            &["200,00", "238,00"],
        ],
        [
            &["Nut wide", "Code 18"],
            &["50,00", "59,50"],
            &["150,00", "178,50"],
        ],
        [&["Pin", "Nail"], &["", "8,00"], &[""]],
        [
            &["Peg tall", "Code 20"],
            &["30,00", "35,70"],
            &["90,00", "107,10"],
        ],
    ];
    // The third band starts at 604: its lines at 590 and 578; price column 198, sum 318.
    let extra = show("F1", 10.0, 198.0, 587.5, "7,00") + &show("F1", 10.0, 318.0, 585.5, "5,00");
    let out = read(&lined_page_with(
        ["Part", "Price plain\nwith fee", "Sum plain\nwith fee"],
        &bands,
        &extra,
    ));
    let blocks = page(&out, 1);
    let kinds: Vec<String> = blocks
        .iter()
        .map(|b| match b {
            Block::Table { rows, .. } => {
                format!("table {}", plain_text(&rows[rows.len() - 1][0].inlines))
            }
            other => format!("text {other:?}"),
        })
        .collect();
    let first = kinds
        .iter()
        .position(|k| k.starts_with("table"))
        .expect("a table");
    let pin = kinds
        .iter()
        .position(|k| k.contains("Pin"))
        .expect("the band's text");
    let last = kinds
        .iter()
        .rposition(|k| k.starts_with("table"))
        .expect("a table");
    assert!(first < pin && pin < last, "{kinds:?}");
    assert!(kinds[first].contains("Nut wide"), "{kinds:?}");
    assert!(kinds[last].contains("Peg tall"), "{kinds:?}");
    let all = lined_cells(&out);
    assert_eq!(all.len(), 2, "{all:?}");
    assert_eq!(all[1][0], all[0][0], "the header again");
    assert_eq!(all[1].len(), 2, "{all:?}");
    assert!(
        out.document
            .losses
            .iter()
            .any(|l| l.what.contains("goes on")),
        "{:?}",
        out.document.losses
    );
}

/// The J1 band right under the header: the page's order stays. A table of the header rows
/// alone, then the band's text as laid out, then the two items as a table under the header
/// again, with the note that the table goes on.
#[test]
fn a_band_kept_as_laid_out_under_the_header_keeps_the_order_of_the_page() {
    let bands: [[&[&str]; 3]; 3] = [
        [&["Pin", "Nail"], &["", "8,00"], &[""]],
        [
            &["Bolt small", "Code 17"],
            &["100,00", "119,00"],
            &["200,00", "238,00"],
        ],
        [
            &["Nut wide", "Code 18"],
            &["50,00", "59,50"],
            &["150,00", "178,50"],
        ],
    ];
    // The first band starts at 668: its lines at 654 and 642; price column 198, sum 318.
    let extra = show("F1", 10.0, 198.0, 651.5, "7,00") + &show("F1", 10.0, 318.0, 649.5, "5,00");
    let out = read(&lined_page_with(
        ["Part", "Price plain\nwith fee", "Sum plain\nwith fee"],
        &bands,
        &extra,
    ));
    let blocks = page(&out, 1);
    let at: Vec<usize> = blocks
        .iter()
        .enumerate()
        .filter(|(_, b)| matches!(b, Block::Table { .. }))
        .map(|(k, _)| k)
        .collect();
    assert_eq!(at.len(), 2, "{blocks:?}");
    let pin = blocks
        .iter()
        .position(|b| !matches!(b, Block::Table { .. }) && format!("{b:?}").contains("Pin"))
        .expect("the band's text");
    assert!(at[0] < pin && pin < at[1], "{blocks:?}");
    let found = tables(blocks);
    let (head, rows) = &found[0];
    assert_eq!((*head, rows.len()), (1, 1), "{rows:?}");
    assert_eq!(rows[0][0], "Part");
    let (head, rows) = &found[1];
    assert_eq!((*head, rows.len()), (1, 3), "{rows:?}");
    assert_eq!(rows[0], found[0].1[0]);
    assert!(rows[1][0].starts_with("Bolt small"), "{rows:?}");
    assert!(
        out.document
            .losses
            .iter()
            .any(|l| l.what.contains("goes on")),
        "{:?}",
        out.document.losses
    );
}

/// The row of column titles of the tests below over the `values` (each at its left edge) on
/// the baseline `y` (see [`a_row_of_fields_with_two_line_titles_is_kept_as_laid_out`]): its
/// titles of two lines when `tall`, else each title its first line alone. Its row-of-fields
/// losses, and its Markdown.
fn title_row(tall: bool, values: &[(f32, &str)], y: f32) -> (Vec<String>, String) {
    let titles: [(f32, &str, &str, &str); 9] = [
        (50.0, "", "Plim", ""),
        (78.0, "1b", "Brack", "Gorm"),
        (118.0, "1c", "Wex", "Tolt"),
        (158.0, "1a", "Quint", "Vorp"),
        (201.0, "1d", "Zelt", ""),
        (256.0, "1e", "Darn or", "Other Fisk"),
        (300.0, "", "Hab (-)", ""),
        (345.0, "1g", "Wosh Sal", "Lam Dist"),
        (395.0, "4", "Fedra Inc", "Tax Held"),
    ];
    let mut c = String::from("0.5 w 48 399 m 505 399 l S\n0.5 w 48 378 m 505 378 l S\n");
    for (x, num, first, second) in titles {
        let mut at = x;
        if !num.is_empty() {
            c += &show("F2", 7.0, at, 390.0, num);
            at += helvetica_width(num, 7.0) + 2.0;
        }
        c += &show("F1", 7.0, at, 390.0, first);
        if tall && !second.is_empty() {
            c += &show("F1", 7.0, x, 383.0, second);
        }
    }
    for &(x, v) in values {
        c += &show("F1", 7.0, x, y, v);
    }
    c += "0.5 w 48 350 m 505 350 l S\n";
    let out = common::read(&pdf(&[Page::text(c)], ""));
    let losses = out
        .document
        .losses
        .iter()
        .map(|l| l.what.clone())
        .filter(|w| w.contains("row of fields"))
        .collect();
    (losses, markdown(&out))
}

/// The values under the titles of [`title_row`]: three of them start under a title.
const UNDER_TITLES: [(f32, &str); 4] = [
    (50.0, "Sale"),
    (78.0, "01/02/2026"),
    (118.0, "03/04/2026"),
    (213.0, "2,000.00"),
];

/// A row of column titles between two rules, without dividers, in one style but for the
/// numbers: titles of two lines (the second opens with a capital, so it keeps its line) beside
/// titles of one line, over a row of values under the frame. The row of fields is not read as
/// labels and values, and its titles are kept as laid out, aligned: one fenced block in which
/// each title's lines start in one column of characters. Read as it stands, the first lines of
/// all titles would come before their second lines.
#[test]
fn a_row_of_fields_with_two_line_titles_is_kept_as_laid_out() {
    let (losses, md) = title_row(true, &UNDER_TITLES, 364.0);
    assert!(
        losses
            .iter()
            .any(|w| w.contains("not read as labels and values")),
        "{losses:?}"
    );
    assert!(
        losses
            .iter()
            .all(|w| w.ends_with("their text is kept as laid out")),
        "{losses:?}"
    );
    let fence: Vec<&str> = md
        .split("```text\n")
        .nth(1)
        .and_then(|f| f.split("\n```").next())
        .map(|f| f.lines().collect())
        .unwrap_or_default();
    let col = |line: &str, word: &str| line.find(word).map(|b| line[..b].chars().count());
    let [first, second] = fence[..] else {
        panic!("one fence of two lines:\n{md}");
    };
    for (head, under) in [
        ("1b Brack", "Gorm"),
        ("1a Quint", "Vorp"),
        ("1e Darn or", "Other Fisk"),
        ("1g Wosh Sal", "Lam Dist"),
    ] {
        assert_eq!(col(first, head), col(second, under), "{head}:\n{md}");
    }
    assert!(first.contains("Plim") && first.contains("Hab (-)"), "{md}");
}

/// The same row with every title on one line: no title of several lines beside one of one, so
/// nothing is kept as laid out; the row's text is read as it stands, as before.
#[test]
fn a_row_of_fields_with_one_line_titles_keeps_its_text() {
    let (losses, md) = title_row(false, &UNDER_TITLES, 364.0);
    assert!(
        losses.iter().all(|w| !w.contains("kept as laid out")),
        "{losses:?}"
    );
    assert!(!md.contains("```text"), "{md}");
}

/// The same titles of two lines with no values under them, with a value under one title
/// alone, and with the values further under them than five text sizes: no two columns of
/// values start under their titles, so the titles may be labels over their values, and
/// nothing is kept as laid out. The values under two titles, and the values within five
/// sizes, are kept (the evidence moves both ways).
#[test]
fn a_row_of_two_line_titles_without_values_under_it_keeps_its_text() {
    let kept = |values: &[(f32, &str)], y: f32| {
        let (losses, md) = title_row(true, values, y);
        let laid = losses.iter().any(|w| w.contains("kept as laid out"));
        assert_eq!(laid, md.contains("```text"), "{losses:?}\n{md}");
        laid
    };
    assert!(!kept(&[], 364.0));
    assert!(!kept(&UNDER_TITLES[..1], 364.0));
    assert!(kept(&UNDER_TITLES[..2], 364.0));
    // The bottom rule stands at 378 and the text size is 7: five sizes reach down to 343.
    assert!(kept(&UNDER_TITLES, 345.0));
    assert!(!kept(&UNDER_TITLES, 340.0));
}

/// Whether the read says that a grid of drawn rules is refused quietly (the form's frame): the
/// path the drawn rows tests go, before the reader without rules reads the grid.
fn frame_refused_quietly(out: &ReadOutcome) -> bool {
    out.document
        .losses
        .iter()
        .any(|l| l.what.contains("its text is read without the grid"))
}

/// The cells of the tables of page 1 of `bytes`, white space collapsed.
fn table_cells(bytes: &[u8]) -> Vec<Vec<Vec<String>>> {
    let out = read(bytes);
    tables(page(&out, 1))
        .into_iter()
        .map(|(_, rows)| {
            rows.into_iter()
                .map(|r| {
                    r.into_iter()
                        .map(|c| c.split_whitespace().collect::<Vec<_>>().join(" "))
                        .collect()
                })
                .collect()
        })
        .collect()
}

/// Three drawn rows (rules across, no rule between the columns), each a label of three lines
/// that runs on like prose beside lettered records of an item and how often it comes, one
/// record a line; a record in the middle of the first drawn row and the first record of the
/// second leave how often empty. The lines of one drawn row are the lines of its tall cells.
/// Its cells, each line break written `<br>`, and its Markdown.
fn lettered_records_page() -> (Vec<Vec<Vec<String>>>, String) {
    lettered_records_page_with([0.0, 0.0])
}

/// [`lettered_records_page_captioned`] without a caption.
fn lettered_records_page_with(drop: [f32; 2]) -> (Vec<Vec<Vec<String>>>, String) {
    lettered_records_page_captioned(drop, "")
}

/// [`lettered_records_page`] with the item and the value of the first record set lower by
/// `drop` (item, value) points, and `caption` (if any) over the drawn rows.
fn lettered_records_page_captioned(
    drop: [f32; 2],
    caption: &str,
) -> (Vec<Vec<Vec<String>>>, String) {
    let mut c = String::from("0.5 w ");
    for y in [700.0f32, 664.0, 628.0, 592.0] {
        c += &format!("72 {y} m 432 {y} l S ");
    }
    c += "\n";
    // Each drawn row: its label's lines, and its records (item, how often).
    type Drawn<'a> = ([&'a str; 3], &'a [(&'a str, &'a str)]);
    let rows: [Drawn<'_>; 3] = [
        (
            ["(1) Costs of the plorn", "for the wex and", "the gorm"],
            &[
                ("(a) Rent", "monthly"),
                ("(b) Food", ""),
                ("(c) Fuel", "weekly"),
            ],
        ),
        (
            ["(2) Tolt of the zarn", "over the dorn and", "the quib"],
            &[("(a) Fees", ""), ("(b) Toll", "daily")],
        ),
        (
            ["(3) Lorn of the vell", "under the plim and", "the wex"],
            &[("(a) Dues", "weekly"), ("(b) Rates", "monthly")],
        ),
    ];
    for (k, (label, records)) in rows.iter().enumerate() {
        let top = 690.0 - 36.0 * k as f32;
        for (j, line) in label.iter().enumerate() {
            c += &show("F1", 9.0, 78.0, top - 10.0 * j as f32, line);
        }
        for (j, (item, often)) in records.iter().enumerate() {
            let [a, b] = if k + j == 0 { drop } else { [0.0, 0.0] };
            c += &show("F1", 9.0, 220.0, top - a - 10.0 * j as f32, item);
            if !often.is_empty() {
                c += &show("F1", 9.0, 330.0, top - b - 10.0 * j as f32, often);
            }
        }
    }
    if !caption.is_empty() {
        c += &show("F1", 9.0, 72.0, 712.0, caption);
    }
    let out = read(&pdf(&[Page::text(c)], ""));
    (lined_cells(&out), markdown(&out))
}

/// Lettered records in one drawn row (`(a) Rent | monthly` over `(b) Food | weekly`) joined
/// into the tall cells of their drawn row keep each record on its own line: line k of each cell
/// stands on the same line, so each letter stays with its value, also after a record whose value
/// is empty (`weekly` stays beside `(c) Fuel` and does not move up beside `(b) Food`).
#[test]
fn lettered_records_in_one_drawn_row_keep_each_letter_with_its_value() {
    let (tables, md) = lettered_records_page();
    let [table] = &tables[..] else {
        panic!("one table:\n{md}");
    };
    for (item, often) in [
        ("(a) Rent", "monthly"),
        ("(c) Fuel", "weekly"),
        ("(b) Toll", "daily"),
        ("(a) Dues", "weekly"),
        ("(b) Rates", "monthly"),
    ] {
        let line = |cell: &str, word: &str| {
            cell.split("<br>")
                .position(|l| l.split_whitespace().collect::<Vec<_>>().join(" ") == word)
        };
        let found = table.iter().any(|row| {
            row.iter().any(|a| {
                let at = line(a, item);
                at.is_some() && row.iter().any(|b| line(b, often) == at)
            })
        });
        assert!(found, "{item} with {often}: {table:?}\n{md}");
    }
}

/// The lettered records with the first record's item set 3.5 points and its value 1.4 points
/// lower: the drawn rows hold the lines of tall cells, but the value lies near two lines of the
/// first drawn row, so the lines cannot be set beside each other for sure. Read as paragraphs,
/// the lines of the cells were interleaved; the region is kept as laid out, aligned, and says
/// so: each label's lines in their order, each record's value on its line.
#[test]
fn drawn_rows_whose_lines_are_unsure_keep_the_region_laid_out() {
    let (tables, md) = lettered_records_page_with([3.5, 1.4]);
    assert!(tables.is_empty(), "{tables:?}\n{md}");
    assert!(
        md.contains("its drawn rows hold tall cells whose lines cannot be set beside each other")
            && md.contains("its text is kept as laid out"),
        "{md}"
    );
    assert!(!md.contains("its text stays paragraphs"), "{md}");
    let fences = fences(&md);
    let [fence] = &fences[..] else {
        panic!("one fence:\n{md}");
    };
    let line = |w: &str| fence.iter().position(|l| l.contains(w));
    for w in [
        "(1) Costs of the plorn",
        "for the wex and",
        "(2) Tolt of the zarn",
        "daily",
    ] {
        assert!(line(w).is_some(), "{w}:\n{md}");
    }
    assert!(
        line("(1) Costs of the plorn") < line("for the wex and"),
        "{md}"
    );
    assert_eq!(line("(b) Toll"), line("daily"), "{md}");
    assert_eq!(line("(c) Fuel"), line("weekly"), "{md}");
}

/// The drawn rows whose lines are unsure under a table caption: the region is kept as laid
/// out, and the page says why as it does without the caption (the region's loss and the loss
/// of its block), with no note of the caption beside them and no doubt given twice.
#[test]
fn a_captioned_region_of_unsure_drawn_lines_says_so_once() {
    let why = "cannot be set beside each other for sure";
    let (_, plain) = lettered_records_page_with([3.5, 1.4]);
    let (tables, md) =
        lettered_records_page_captioned([3.5, 1.4], "Table 3: Plorn costs of the wex");
    assert!(tables.is_empty(), "{tables:?}\n{md}");
    assert_eq!(md.matches(why).count(), plain.matches(why).count(), "{md}");
    assert!(!md.contains("not rebuilt"), "{md}");
    assert_eq!(fences(&md).len(), 1, "{md}");
}

/// The f1040 page 1 shape in invented words: a grid of tall cells cut into lines, each cell's
/// lines read as rows of their own, so the third row's cells run on like prose from one line
/// to the next and the grid was refused, its text one paragraph. The rules across the grid
/// state its rows: it is rebuilt with one row per drawn row and cells by column, each check
/// box's piece kept inside its cell, and no note says that a line's row is unsure.
#[test]
fn a_grid_of_tall_cells_in_drawn_rows_is_rebuilt_by_its_drawn_rows() {
    let bytes = drawn_rows_page(DrawnRows::Rules);
    let out = read(&bytes);
    assert!(frame_refused_quietly(&out), "{:?}", out.document.losses);
    let found = table_cells(&bytes);
    let want: Vec<Vec<String>> = DRAWN_ROWS
        .iter()
        .map(|[label, cell]| {
            std::iter::once(label.to_string())
                .chain(std::iter::repeat_n(cell.to_string(), 4))
                .collect()
        })
        .collect();
    assert!(found.contains(&want), "{found:#?}\n{}", markdown(&out));
    assert!(
        out.document
            .losses
            .iter()
            .all(|l| !l.what.contains("kept as a line of the row above")),
        "{:?}",
        out.document.losses
    );
}

/// The same grid drawn with its rules across in pieces: the pieces make one rule, so the grid
/// is rebuilt the same way.
#[test]
fn a_grid_of_tall_cells_in_drawn_rows_of_rules_in_pieces_is_rebuilt_too() {
    let whole = table_cells(&drawn_rows_page(DrawnRows::Rules));
    let pieces = table_cells(&drawn_rows_page(DrawnRows::RulesInPieces));
    assert!(!whole.is_empty());
    assert_eq!(whole, pieces);
}

/// The same grid with no rule across it: only the form's frame stands over and under it, so
/// all its lines are in one drawn row, which is one row, too few for a table. Nothing states its
/// rows: its lines still run on like prose and it is read as before, as a paragraph.
#[test]
fn a_grid_of_tall_cells_without_drawn_rows_keeps_its_read() {
    let bytes = drawn_rows_page(DrawnRows::NoRules);
    let out = read(&bytes);
    // Without the rules across, the frame and the dividers make no grid of many columns: the
    // reader without rules reads the lines and refuses them as prose.
    assert!(
        out.document
            .losses
            .iter()
            .any(|l| l.what.contains("runs on from row to row like prose")),
        "{:?}",
        out.document.losses
    );
    assert!(table_cells(&bytes).is_empty(), "{}", markdown(&out));
    // The check boxes before the pieces are runs without text: the words keep their order.
    let text = paragraphs(page(&out, 1)).join("\n");
    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(words.contains("Small levy Grant for"), "{text}");
    assert!(
        markdown(&out).contains("[ ] Small levy [ ] Grant for"),
        "{text}"
    );
}

/// The same grid with a rule through its third row: the lines of its cells run on like prose
/// across the drawn rule, so the drawn rows are not the rows of tall cells and the grid is read
/// as before, as a paragraph.
#[test]
fn a_grid_whose_text_runs_on_across_a_drawn_rule_keeps_its_read() {
    let bytes = drawn_rows_page(DrawnRows::RuleThroughCells);
    let out = read(&bytes);
    assert!(frame_refused_quietly(&out), "{:?}", out.document.losses);
    assert!(table_cells(&bytes).is_empty(), "{}", markdown(&out));
    // The check boxes before the pieces are runs without text: the words keep their order.
    let text = paragraphs(page(&out, 1)).join("\n");
    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(words.contains("Small levy Grant for"), "{text}");
    assert!(
        markdown(&out).contains("[ ] Small levy [ ] Grant for"),
        "{text}"
    );
}

/// A real wide grid: 17 columns, each between dividers of its own, in three drawn rows whose
/// first cells hold two lines that run on. It is not a page's frame, so it is refused for its
/// many columns with its note, and its text is not read again without its rules: the rebuild by
/// drawn rows does not reach it.
#[test]
fn a_wide_grid_of_many_real_columns_is_not_rebuilt_by_its_drawn_rows() {
    let mut c = String::new();
    let xs: Vec<f32> = (0..=17).map(|k| 40.0 + 32.0 * k as f32).collect();
    for (r, top) in [600.0f32, 570.0, 540.0].iter().enumerate() {
        c += &show("F1", 7.0, 42.0, top - 10.0, "Plorn of the");
        c += &show("F1", 7.0, 42.0, top - 19.0, "hall");
        for (k, x) in xs[1..17].iter().enumerate() {
            c += &show("F1", 7.0, x + 2.0, top - 10.0, &format!("{}", 10 * r + k));
        }
    }
    for y in [600.0f32, 570.0, 540.0, 510.0] {
        c += &format!("0.5 w 40 {y} m 584 {y} l S\n");
    }
    for x in &xs {
        c += &format!("0.5 w {x} 510 m {x} 600 l S\n");
    }
    let bytes = pdf(&[Page::text(c)], "");
    let out = read(&bytes);
    assert!(table_cells(&bytes).is_empty(), "{}", markdown(&out));
    assert!(
        out.document
            .losses
            .iter()
            .any(|l| l.what.contains("more than 15 columns")),
        "{:?}",
        out.document.losses
    );
}

/// Two grids of tall cells in drawn rows on a page with a form field, inside the frame of the
/// form: each grid is read on its own area, and each reading refuses the frame again (it
/// covers most of the page). Both grids are rebuilt, and the page says once that the frame is not read as
/// a table.
#[test]
fn a_frame_refused_for_each_table_area_is_said_once() {
    let grid = drawn_rows_grid(DrawnRows::Rules);
    let c = format!("0.5 w 28 30 560 740 re S\n{grid}q 1 0 0 1 0 250 cm\n{grid}Q\n");
    let page = Page {
        content: c,
        annots: vec![
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T (plorn) /Rect [400 720 560 735] >>"
                .to_string(),
        ],
        ..Page::default()
    };
    let bytes = pdf(&[page], "");
    let out = read(&bytes);
    assert_eq!(table_cells(&bytes).len(), 2, "{}", markdown(&out));
    let frame: Vec<&str> = out
        .document
        .losses
        .iter()
        .map(|l| l.what.as_str())
        .filter(|w| w.contains("a grid of drawn rules on page 1"))
        .collect();
    assert_eq!(frame.len(), 1, "{frame:#?}");
}

/// How [`title_band_page`] draws its row of column titles.
#[derive(Clone, Copy, PartialEq)]
enum TitleBand {
    /// Titles of three lines in each column beside a title of one line, over rows of values.
    Tall,
    /// The same titles with no values under them.
    NoValues,
    /// Every title on one line.
    Flat,
    /// The tall titles beside a label at the right that wraps onto a second line, running on
    /// in a small letter, in place of the title of three lines, over rows of values.
    Label,
}

/// The dol-wh347 page 2 shape in invented words: in the drawn frame of a form (one grid of many
/// columns over most of the page, refused quietly), a header row between two rules across the
/// text: a title of one line at the left, six columns of titles of three lines (each line in a
/// drawn sub-row of its own, the sub-rules only under the six columns) and a title of three
/// lines at the right, over rows of values that start under the titles. Its Markdown and the
/// page's losses.
fn title_band_page(how: TitleBand) -> (String, Vec<String>) {
    title_band_page_moved(how, "1 0 0 1 0 0")
}

/// The page of [`title_band_page`] with its content moved by the matrix `cm`.
fn title_band_page_moved(how: TitleBand, cm: &str) -> (String, Vec<String>) {
    let xs: Vec<f32> = (0..6).map(|k| 140.0 + 55.0 * k as f32).collect();
    let mut c = format!("q {cm} cm\n0.5 w 28 30 560 740 re S\n");
    c += &show(
        "F1",
        8.0,
        60.0,
        612.0,
        "Glorp the plim and wex for each gorm listed under it.",
    );
    for y in [605.0f32, 560.0, 545.0, 530.0] {
        c += &format!("0.5 w 28 {y} m 588 {y} l S\n");
    }
    if how != TitleBand::Flat {
        for y in [587.0f32, 576.0] {
            c += &format!("0.5 w 135 {y} m 465 {y} l S\n");
        }
    }
    for &x in &xs {
        c += &format!("0.5 w {} 530 m {} 605 l S\n", x - 4.0, x - 4.0);
        c += &format!("0.5 w {} 530 m {} 560 l S\n", x + 25.0, x + 25.0);
        c += &format!("0.5 w {} 530 m {} 560 l S\n", x + 40.0, x + 40.0);
    }
    c += "0.5 w 470 530 m 470 605 l S\n";
    let tall = how != TitleBand::Flat;
    c += &show("F1", 8.0, 60.0, 578.0, "Name of gorm");
    for &x in &xs {
        if tall {
            c += &show("F1", 7.0, x, 590.0, "Plim");
            // A short word in capitals with a stop is an abbreviation, no sentence end.
            c += &show("F1", 7.0, x, 579.0, "Kind NO.");
            c += &show("F1", 7.0, x, 567.0, "Code");
        } else {
            c += &show("F1", 7.0, x, 578.0, "Plim");
        }
    }
    if how == TitleBand::Label {
        c += &show("F1", 6.0, 480.0, 588.0, "Total wex for its plim");
        c += &show("F1", 6.0, 480.0, 580.0, "and gorm");
    } else if tall {
        c += &show("F1", 8.0, 480.0, 588.0, "Total");
        c += &show("F1", 8.0, 480.0, 578.0, "Wexing");
        c += &show("F1", 8.0, 480.0, 567.0, "Credo");
    } else {
        c += &show("F1", 8.0, 480.0, 578.0, "Total");
    }
    if how != TitleBand::NoValues {
        for y in [550.0f32, 535.0] {
            for &x in &xs {
                c += &show("F1", 6.0, x, y, "Zarn");
                c += &show("F1", 8.0, x + 28.0, y, "$");
            }
            c += &show("F1", 8.0, 480.0, y, "$");
        }
    }
    c += "Q\n";
    let out = read(&pdf(&[Page::text(c)], ""));
    let losses = out.document.losses.iter().map(|l| l.what.clone()).collect();
    (markdown(&out), losses)
}

/// The fenced blocks of `md`, each its lines.
fn fences(md: &str) -> Vec<Vec<&str>> {
    md.split("```text\n")
        .skip(1)
        .filter_map(|f| f.split("\n```").next())
        .map(|f| f.lines().collect())
        .collect()
}

/// The header row of the dol-wh347 page 2 shape: the grid is refused quietly (the form's
/// frame), and read as text the lines of its titles were interleaved (the first lines of the
/// tall titles, then the title of one line with the second lines). The band between the rules
/// across the text holds titles of several lines beside a title of one, over values that start
/// under them: it is kept as laid out, aligned, one fenced block in which each title's lines
/// stand in one column of characters.
#[test]
fn a_refused_header_row_of_one_band_prints_aligned() {
    let (md, losses) = title_band_page(TitleBand::Tall);
    assert!(
        losses
            .iter()
            .any(|l| l.contains("its text is read without the grid")),
        "{losses:?}"
    );
    let fences = fences(&md);
    let [fence] = &fences[..] else {
        panic!("one fence:\n{md}");
    };
    let col = |line: &str, word: &str| line.find(word).map(|b| line[..b].chars().count());
    let at = |word: &str| {
        fence
            .iter()
            .position(|l| l.contains(word))
            .unwrap_or_else(|| panic!("{word} in the fence:\n{md}"))
    };
    for stack in [["Plim", "Kind", "Code"], ["Total", "Wexing", "Credo"]] {
        let rows: Vec<usize> = stack.iter().map(|w| at(w)).collect();
        assert!(rows.windows(2).all(|w| w[0] < w[1]), "{stack:?}:\n{md}");
        let cols: Vec<Option<usize>> = stack
            .iter()
            .zip(&rows)
            .map(|(w, &r)| col(fence[r], w))
            .collect();
        assert!(cols.windows(2).all(|w| w[0] == w[1]), "{stack:?}:\n{md}");
    }
    assert_eq!(fence[at("Name of gorm")].matches("Kind").count(), 6, "{md}");
    // No title's text stays in a paragraph besides the fence.
    let outside = md.replace(&fence.join("\n"), "");
    assert!(
        !outside.contains("Wexing") && !outside.contains("Kind"),
        "{md}"
    );
}

/// A row of box labels in which one long label wraps, running on like prose, beside the tall
/// titles over their values (the irs-f6744 page 104 shape): the stacks that read as prose hold
/// a small share of the band's text, so the band is still kept as laid out, aligned.
#[test]
fn a_refused_header_row_with_a_wrapped_label_prints_aligned() {
    let (md, _) = title_band_page(TitleBand::Label);
    let fences = fences(&md);
    let [fence] = &fences[..] else {
        panic!("one fence:\n{md}");
    };
    assert!(fence.iter().any(|l| l.contains("Total wex")), "{md}");
    assert!(fence.iter().any(|l| l.matches("Kind").count() == 6), "{md}");
}

/// The same titles without values under them: nothing shows that they are column titles (a
/// label over its value has the same stacks), so the band keeps its read, without a fence.
#[test]
fn a_refused_header_row_without_values_under_it_keeps_its_read() {
    let (md, losses) = title_band_page(TitleBand::NoValues);
    assert!(
        losses
            .iter()
            .any(|l| l.contains("its text is read without the grid")),
        "{losses:?}"
    );
    assert!(fences(&md).is_empty(), "{md}");
}

/// The same row with every title on one line, over its values: no title of several lines
/// stands beside one of one, so its text reads in order as it is, without a fence.
#[test]
fn a_refused_header_row_of_one_line_titles_keeps_its_read() {
    let (md, losses) = title_band_page(TitleBand::Flat);
    assert!(
        losses
            .iter()
            .any(|l| l.contains("its text is read without the grid")),
        "{losses:?}"
    );
    assert!(fences(&md).is_empty(), "{md}");
}

/// A refused frame of a form whose bands between rules across the text hold the items of a
/// statement under a line of text: a mark beside the lines of its text (`lines`, the first
/// item's), over the next item laid out the same way; under the items a row of boxes whose dividers make the frame one
/// grid of many columns over most of the page, refused quietly. Its Markdown.
fn item_bands_page(lines: &[&str]) -> String {
    let mut c = String::from("0.5 w 28 30 560 740 re S\n");
    for y in [605.0f32, 560.0, 530.0, 500.0] {
        c += &format!("0.5 w 28 {y} m 588 {y} l S\n");
    }
    for k in 0..18 {
        let x = 40.0 + 30.0 * k as f32;
        c += &format!("0.5 w {x} 500 m {x} 530 l S\n");
    }
    c += &show("F1", 8.0, 60.0, 612.0, "Zarn the plim for each gorm.");
    c += &show("F1", 8.0, 60.0, 590.0, "(a)");
    for (k, line) in lines.iter().enumerate() {
        c += &show("F1", 8.0, 90.0, 590.0 - 10.0 * k as f32, line);
    }
    c += &show("F1", 8.0, 60.0, 548.0, "(b)");
    c += &show(
        "F1",
        8.0,
        90.0,
        548.0,
        "Each gorm was paid in full on the day",
    );
    c += &show("F1", 8.0, 90.0, 538.0, "the wex was due for the plim.");
    markdown(&read(&pdf(&[Page::text(c)], "")))
}

/// Item bands of a refused frame read as prose keep their paragraphs: a mark beside sentences
/// that end inside its stack, or beside one sentence that runs on from a short line, over the
/// next item, is no row of column titles over values (the mark and the text of the next item
/// start under its stacks), so no fence is written and each sentence stays whole. The header
/// row of titles over values still is (`a_refused_header_row_of_one_band_prints_aligned`).
#[test]
fn item_bands_of_prose_in_a_refused_frame_keep_their_paragraphs() {
    let sentences = [
        "Each gorm listed was paid the wex.",
        "No part of it was taken back.",
        "The plim was kept for each day.",
    ];
    // A short first line: the next line's first word would fit after it, so the line is kept,
    // though the sentence runs on in a small letter.
    let runs_on = [
        "Each gorm listed was paid",
        "the full wex for the plim of each day and",
        "no part of it was taken back from the gorm",
    ];
    for lines in [&sentences, &runs_on] {
        let md = item_bands_page(lines);
        assert!(fences(&md).is_empty(), "{md}");
        // The text in its order, a kept line break (a backslash at the line's end) as a space.
        let flat = md
            .replace("\\\n", " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert!(flat.contains(&lines.join(" ")), "{md}");
    }
}

/// Records in narrow cells between drawn rules (the review of the drawn rows rebuild): a
/// header row under a rule, then records of a code and a meaning, some meanings on two lines,
/// with rules only between groups of records (`groups`) or only around the body, under a table
/// caption (`caption`). The cells of its tables.
fn grouped_records(caption: bool, groups: bool) -> Vec<Vec<Vec<String>>> {
    let mut c = String::new();
    if caption {
        c += &show("F2", 10.0, 72.0, 640.0, "Table 3: Codes");
    }
    let lines: [(&str, &str, bool); 6] = [
        ("Code", "Meaning", true),
        ("A1", "Paid by the plan holder at", true),
        ("", "the end of each month", false),
        ("B2", "Not paid", true),
        ("C3", "Refund of the", false),
        ("", "fee", false),
    ];
    let mut y = 620.0f32;
    for (k, (code, meaning, rule_over)) in lines.iter().enumerate() {
        if k < 2 || (groups && *rule_over) {
            c += &format!("0.5 w 60 {} m 300 {} l S\n", y + 11.0, y + 11.0);
        }
        if !code.is_empty() {
            c += &show("F1", 10.0, 72.0, y, code);
        }
        c += &show("F1", 10.0, 120.0, y, meaning);
        y -= 14.0;
    }
    c += &format!("0.5 w 60 {} m 300 {} l S\n", y + 11.0, y + 11.0);
    table_cells(&pdf(&[Page::text(c)], ""))
}

/// No rebuild by drawn rows joins records of their own: with a caption and rules around the
/// body only, or without a caption and rules between groups, no cell holds two records' codes
/// or two meanings. The grid of tall cells in drawn rows is still rebuilt (see
/// `a_grid_of_tall_cells_in_drawn_rows_is_rebuilt_by_its_drawn_rows`).
#[test]
fn records_between_drawn_rules_are_not_joined_into_one_row() {
    for (caption, groups) in [(true, false), (false, true), (true, true), (false, false)] {
        let tables = grouped_records(caption, groups);
        for cell in tables.iter().flatten().flatten() {
            let joined = (cell.contains("A1") && cell.contains("B2"))
                || (cell.contains("Paid by") && cell.contains("Not paid"))
                || (cell.contains("Not paid") && cell.contains("Refund"));
            assert!(!joined, "caption {caption}, groups {groups}: {tables:?}");
        }
    }
}

/// The grid of tall cells in drawn rows read through the reader's own path (the reader without
/// rules, the drawn rules across in points), the whole page shifted, and scaled about its
/// middle, a little and to half its size: the same table. (Double size does not fit the page.)
#[test]
fn a_grid_of_tall_cells_in_drawn_rows_reads_the_same_moved() {
    let plain = table_cells(&drawn_rows_page(DrawnRows::Rules));
    assert!(!plain.is_empty());
    for (k, dx, dy) in [
        (1.0f32, 7.0f32, -11.0f32),
        (0.9, 30.6, 39.6),
        (1.05, -15.3, -19.8),
        (0.5, 153.0, 198.0),
    ] {
        let grid = drawn_rows_grid(DrawnRows::Rules);
        let c = format!("q {k} 0 0 {k} {dx} {dy} cm\n0.5 w 28 30 560 740 re S\n{grid}Q\n");
        let moved = table_cells(&pdf(&[Page::text(c)], ""));
        assert_eq!(moved, plain, "scale {k}, shift {dx} {dy}");
    }
    // At half size the frame is no page frame: the ruled reader reads the grid. Its many
    // columns are the sides of check boxes and its rows would part a drawn cell, so it is
    // refused quietly; its runs go on to the reader without rules, which rebuilds the lines by
    // the drawn rows: every cell's pieces in one row, no text lost.
    let grid = drawn_rows_grid(DrawnRows::Rules);
    let c = format!("q 0.5 0 0 0.5 153 198 cm\n0.5 w 28 30 560 740 re S\n{grid}Q\n");
    let out = read(&pdf(&[Page::text(c)], ""));
    let md = markdown(&out);
    assert!(
        out.document.losses.iter().any(|l| l
            .what
            .contains("kept as laid out where no table without rules takes it")),
        "{:?}",
        out.document.losses
    );
    for word in [
        "plorn",
        "Aye",
        "Also in the town",
        "unfitted",
        "relatives",
        "Grants",
    ] {
        assert!(md.contains(word), "{word}:\n{md}");
    }
}

/// The band of a ruled table whose lines cannot be set for sure (b2's J1 band) is kept as laid
/// out between the parts of its table, aligned: one fenced block in which each value stands in
/// its column of characters, and each value on the line of its own line: the prices of the
/// first line (7,00, 5,00) on the line of `Pin`, the price of the second line (8,00) on the
/// line of `Nail`. Written as plain lines, the values of a line stood one after the other,
/// apart from their columns. Read on two paths: the page alone, where the pre-pass reads the
/// table and its unsure runs reach the layout as text it keeps (the left part of the table
/// area's decision, aligned by the runs the pre-pass names as laid out), and the same page with
/// a form field, where the table area's reader reads it (its own laid runs).
#[test]
fn a_band_kept_as_laid_out_prints_aligned() {
    let bands: [[&[&str]; 3]; 4] = [
        [
            &["Bolt small", "Code 17"],
            &["100,00", "119,00"],
            &["200,00", "238,00"],
        ],
        [
            &["Nut wide", "Code 18"],
            &["50,00", "59,50"],
            &["150,00", "178,50"],
        ],
        [&["Pin", "Nail"], &["", "8,00"], &[""]],
        [
            &["Peg tall", "Code 20"],
            &["30,00", "35,70"],
            &["90,00", "107,10"],
        ],
    ];
    let extra = show("F1", 10.0, 198.0, 587.5, "7,00") + &show("F1", 10.0, 318.0, 585.5, "5,00");
    let content = lined_content(
        ["Part", "Price plain\nwith fee", "Sum plain\nwith fee"],
        &bands,
        &extra,
    );
    let field = Page {
        content: content.clone(),
        annots: vec![
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T (plorn) /Rect [400 720 560 735] >>"
                .to_string(),
        ],
        ..Page::default()
    };
    for (path, page) in [("alone", Page::text(content)), ("with a field", field)] {
        let out = read(&pdf(&[page], ""));
        let md = markdown(&out);
        let fences = fences(&md);
        let [fence] = &fences[..] else {
            panic!("{path}: one fence:\n{md}");
        };
        let at = |word: &str| {
            fence
                .iter()
                .enumerate()
                .find_map(|(k, l)| l.find(word).map(|b| (k, l[..b].chars().count())))
        };
        let (line, col) = (|w: &str| at(w).map(|a| a.0), |w: &str| at(w).map(|a| a.1));
        assert!(
            col("Pin").is_some() && col("Nail").is_some(),
            "{path}:\n{md}"
        );
        assert_eq!(col("Pin"), col("Nail"), "{path}:\n{md}");
        // The price of the second line stands under the price of the first, the sum of the
        // first in a column of its own.
        assert!(col("8,00").is_some(), "{path}:\n{md}");
        assert_eq!(col("8,00"), col("7,00"), "{path}:\n{md}");
        assert!(col("5,00") > col("7,00"), "{path}:\n{md}");
        // Each value on the line of its own line.
        assert_eq!(line("7,00"), line("Pin"), "{path}:\n{md}");
        assert_eq!(line("5,00"), line("Pin"), "{path}:\n{md}");
        assert_eq!(line("8,00"), line("Nail"), "{path}:\n{md}");
    }
}

/// The header row of the dol-wh347 page 2 shape, the page shifted, and scaled a little about
/// its middle: the same aligned fence, line for line.
#[test]
fn a_refused_header_row_prints_the_same_moved() {
    let fence = |cm: &str| {
        let (md, _) = title_band_page_moved(TitleBand::Tall, cm);
        let lines: Vec<String> = fences(&md)
            .concat()
            .iter()
            .map(|l| l.trim_end().to_string())
            .collect();
        (lines, md)
    };
    let (plain, md) = fence("1 0 0 1 0 0");
    assert!(!plain.is_empty(), "{md}");
    for cm in [
        "1 0 0 1 9 -13",
        "0.95 0 0 0.95 15.3 19.8",
        "1.05 0 0 1.05 -15.3 -19.8",
    ] {
        let (moved, md) = fence(cm);
        assert_eq!(moved, plain, "{cm}:\n{md}");
    }
}

/// A ruled grid of three drawn rows, each a label of three lines beside two cells of two
/// lines, on the first and the third line of the label; the third line of the label opens
/// with `third` (a small letter: it goes on from the second). Its Markdown and the cells of
/// its tables.
fn parted_label_page(third: &str) -> (String, Vec<Vec<Vec<String>>>) {
    parted_label_page_moved(third, "1 0 0 1 0 0")
}

/// [`parted_label_page`] with its content under the matrix `cm`.
fn parted_label_page_moved(third: &str, cm: &str) -> (String, Vec<Vec<Vec<String>>>) {
    let mut c = format!("q {cm} cm\n0.5 w ");
    for y in [700.0f32, 660.0, 620.0, 580.0] {
        c += &format!("72 {y} m 432 {y} l S ");
    }
    for x in [72.0f32, 192.0, 312.0, 432.0] {
        c += &format!("{x} 700 m {x} 580 l S ");
    }
    c += "\n";
    for (k, word) in ["Plim", "Gorm", "Zarn"].iter().enumerate() {
        let top = 688.0 - 40.0 * k as f32;
        c += &show("F1", 9.0, 78.0, top, &format!("{word} the wex"));
        c += &show("F1", 9.0, 78.0, top - 10.0, "for the gorm and");
        c += &show("F1", 9.0, 78.0, top - 20.0, &format!("{third} the plim"));
        c += &show("F1", 9.0, 198.0, top, "Aye");
        c += &show("F1", 9.0, 198.0, top - 20.0, "Nay");
        c += &show("F1", 9.0, 318.0, top, "Tolt");
        c += &show("F1", 9.0, 318.0, top - 20.0, "Dorn");
    }
    c += "Q\n";
    let bytes = pdf(&[Page::text(c)], "");
    (markdown(&read(&bytes)), table_cells(&bytes))
}

/// A ruled grid whose rows the reader would cut at the lines that fill the drawn row (two
/// records to a drawn row), where the label of each drawn row runs on from its second line into
/// its third in a small letter: the cut would put the end of the label in another row, so the
/// grid is refused quietly; no table without rules takes its runs, so its text is kept as laid
/// out, aligned, and the loss says so once. With the third
/// line opening anew (a capital), each drawn row holds two records and is cut into its rows.
#[test]
fn rows_that_part_a_drawn_cell_keep_the_grid_laid_out() {
    let (md, cells) = parted_label_page("with");
    assert!(cells.is_empty(), "{cells:?}\n{md}");
    assert!(
        md.contains(
            "its rows would part the lines of one drawn cell; its text is read without the grid \
             and kept as laid out where no table without rules takes it"
        ),
        "{md}"
    );
    // Each loss says once that the text is kept as laid out.
    for line in md.lines().filter(|l| l.contains("would part the lines")) {
        assert_eq!(line.matches("kept as laid out").count(), 1, "{line}");
    }
    let fences = fences(&md);
    let [fence] = &fences[..] else {
        panic!("one fence:\n{md}");
    };
    let col = |w: &str| {
        fence
            .iter()
            .find_map(|l| l.find(w).map(|b| l[..b].chars().count()))
    };
    assert_eq!(col("for the gorm"), col("with the plim"), "{md}");
    let (md, cells) = parted_label_page("With");
    let [table] = &cells[..] else {
        panic!("one table:\n{md}");
    };
    assert!(
        table
            .iter()
            .any(|r| r[0] == "With the plim" && r[1] == "Nay"),
        "{cells:?}"
    );
}

/// A grid refused because its rows would part a drawn cell is refused quietly, so its runs go
/// on to the reader without rules. That reader builds no table from them either: the label
/// page, moved and scaled, has the refusal's note and no table, and its text is kept as laid
/// out, each label's lines together in one fence. A pin, not a failure reproduced: no guarded
/// shape is known where the reader without rules builds a table (the half size form frame is
/// rebuilt by its drawn rows, as wanted); this holds the read of this shape under five moves.
#[test]
fn the_reader_without_rules_builds_no_table_from_a_grid_refused_for_a_parted_cell() {
    for cm in [
        "1 0 0 1 0 0",
        "1 0 0 1 9 -13",
        "0.75 0 0 0.75 76.5 99",
        "0.5 0 0 0.5 153 198",
        "1.2 0 0 1.2 -61.2 -79.2",
    ] {
        let (md, cells) = parted_label_page_moved("with", cm);
        assert!(
            md.contains("would part the lines of one drawn cell"),
            "{cm}:\n{md}"
        );
        assert!(cells.is_empty(), "{cm}: {cells:?}\n{md}");
        let fences = fences(&md);
        let [fence] = &fences[..] else {
            panic!("{cm}: one fence:\n{md}");
        };
        for word in ["for the gorm and", "with the plim", "Tolt", "Dorn"] {
            assert!(
                fence.iter().any(|l| l.contains(word)),
                "{cm}: {word}:\n{md}"
            );
        }
    }
}

/// A page that draws many short lines of one left end about a point apart, each height with
/// ten lengths, beside its text: the look for check boxes drawn as lines stops past its budget,
/// no line is a check box, a note says so, and the text is read whole.
#[test]
fn a_page_built_against_the_look_for_check_boxes_says_so_and_keeps_its_text() {
    let mut c = String::from("0.3 w ");
    for k in 0..400 {
        let y = 300.0 + 1.05 * k as f32;
        for j in 0..10 {
            c += &format!("40 {y} m {} {y} l S ", 42.0 + 1.05 * j as f32);
        }
    }
    c += "\n";
    for (k, line) in ["Plorn the wex", "gorm of the zarn", "Tolt and dorn"]
        .iter()
        .enumerate()
    {
        c += &show("F1", 10.0, 200.0, 700.0 - 14.0 * k as f32, line);
    }
    let out = read(&pdf(&[Page::text(c)], ""));
    let md = markdown(&out);
    assert!(
        out.document.losses.iter().any(|l| l
            .what
            .contains("check boxes drawn as lines on page 1 are not looked for")),
        "{:?}",
        out.document.losses
    );
    for line in ["Plorn the wex", "gorm of the zarn", "Tolt and dorn"] {
        assert!(md.contains(line), "{line}:\n{md}");
    }
}

/// A ruled table of options: rules over and under its header and under its body, and a rule
/// between each two columns, so its body is one drawn row. Each record is a key, a value and a
/// description in small letters; the description of the first wraps onto a second line, alone
/// on its line and without a stop, over the next record's description. Its Markdown and the
/// cells of its tables.
fn options_page() -> (String, Vec<Vec<Vec<String>>>) {
    let mut c = String::from("0.5 w ");
    for y in [700.0f32, 685.0, 620.0] {
        c += &format!("72 {y} m 432 {y} l S ");
    }
    for x in [72.0f32, 160.0, 230.0, 432.0] {
        c += &format!("{x} 700 m {x} 620 l S ");
    }
    c += "\n";
    for (x, word) in [(78.0, "Name"), (166.0, "Value"), (236.0, "Meaning")] {
        c += &show("F1", 9.0, x, 690.0, word);
    }
    for (y, key, value, meaning) in [
        (672.0, "plorn", "30", "wex to wait for the gorm"),
        (662.0, "", "", "over the tolt"),
        (650.0, "zarn", "3", "dorn the plim again"),
        (638.0, "vell", "9", "lorn of the quib"),
    ] {
        if !key.is_empty() {
            c += &show("F1", 9.0, 78.0, y, key);
            c += &show("F1", 9.0, 166.0, y, value);
        }
        c += &show("F1", 9.0, 236.0, y, meaning);
    }
    let bytes = pdf(&[Page::text(c)], "");
    (markdown(&read(&bytes)), table_cells(&bytes))
}

/// The rows of a ruled table part a drawn cell only where the line after the cut holds no text
/// left of it: a record's key stands left of its description. The options table keeps its
/// table, the wrapped description in its record and the next description in its own; the
/// label of the drawn rows, whose next line has no key beside it, is still kept as laid out.
#[test]
fn a_record_whose_description_opens_small_is_no_parted_cell() {
    let (md, cells) = options_page();
    let [table] = &cells[..] else {
        panic!("one table:\n{md}");
    };
    assert!(
        table.iter().any(|r| r[0] == "plorn"
            && r[1] == "30"
            && r[2] == "wex to wait for the gorm over the tolt"),
        "{cells:?}"
    );
    assert!(
        table
            .iter()
            .any(|r| r[0] == "zarn" && r[1] == "3" && r[2] == "dorn the plim again"),
        "{cells:?}"
    );
    assert!(
        !md.contains("would part the lines of one drawn cell"),
        "{md}"
    );
    let (md, cells) = parted_label_page("with");
    assert!(cells.is_empty(), "{cells:?}\n{md}");
    assert!(
        md.contains("would part the lines of one drawn cell"),
        "{md}"
    );
}

/// A block of lines without rules, each a label, a number set close before a second label (a
/// gap under the piece gap) and the second label's number far right; `firsts` holds the first
/// number of each line and its left end, drawn after the rest (filled in, so each is a run of
/// its own), `cm` moves the page. The numbers of a line whose
/// first number has the same width end at one place, and every second label starts at one
/// place. Its cells.
fn close_values_page(firsts: &[(&str, f32)], cm: &str) -> Vec<Vec<Vec<String>>> {
    table_cells(&close_values_pdf(firsts, cm))
}

/// The file of [`close_values_page`].
fn close_values_pdf(firsts: &[(&str, f32)], cm: &str) -> Vec<u8> {
    close_values_with(firsts, cm, "")
}

/// [`close_values_pdf`] with `more` drawn on the page too.
fn close_values_with(firsts: &[(&str, f32)], cm: &str, more: &str) -> Vec<u8> {
    let mut c = format!("q {cm} cm\n{more}");
    let labels = ["Plorn", "Wexle", "Gormet", "Zarnby", "Tolvik", "Quiber"];
    let seconds = [
        "Dorn kind",
        "Quib set",
        "Vell rate",
        "Lorn mark",
        "Plim band",
        "Gant row",
    ];
    for k in 0..firsts.len() {
        let y = 700.0 - 14.0 * k as f32;
        c += &show("F1", 8.0, 72.0, y, labels[k]);
        c += &show("F1", 8.0, 194.4, y, seconds[k]);
        c += &show("F1", 8.0, 300.0, y, &format!("{}", 3 + 2 * k));
    }
    // The first numbers are filled in after the printed form, as a form's values are.
    for (k, (first, at)) in firsts.iter().enumerate() {
        c += &show("F1", 8.0, *at, 700.0 - 14.0 * k as f32, first);
    }
    c += "Q\n";
    pdf(&[Page::text(c)], "")
}

/// Two digits at 180 end 8.9 points later (Helvetica digits are 0.556 of the size), 5.5
/// points before the second labels at 194.4: under the piece gap of 6.4 at size 8.
const CLOSE_TWO: (&str, f32) = ("17", 180.0);

/// The lines of a block of labels and numbers bound one white stretch between each number and
/// the label after it: the stretch is a column bound though the gap is under the piece gap, so
/// each number is a cell of its own and not glued to the next label. Moved, scaled and jittered
/// (each first number a little off its place, the ends of right-aligned numbers) it stays cut.
#[test]
fn numbers_set_close_before_labels_are_cut_at_the_gutter_the_lines_show() {
    let firsts = [
        CLOSE_TWO,
        ("42", 180.0),
        ("93", 180.0),
        ("58", 180.0),
        ("61", 180.0),
    ];
    let plain = close_values_page(&firsts, "1 0 0 1 0 0");
    let [table] = &plain[..] else {
        panic!("one table: {plain:?}");
    };
    assert!(
        table
            .iter()
            .any(|r| r.len() == 4 && r[0] == "Plorn" && r[1] == "17" && r[2] == "Dorn kind"),
        "{plain:?}"
    );
    assert!(
        !table.iter().flatten().any(|c| c.contains("17 Dorn")),
        "{plain:?}"
    );
    for cm in ["1 0 0 1 9 -13", "0.9 0 0 0.9 30 40", "1.1 0 0 1.1 -30 -40"] {
        assert_eq!(close_values_page(&firsts, cm), plain, "{cm}");
    }
    // Right-aligned numbers end a little apart; a number of one digit stands right of the
    // others' first digit.
    let jittered = [
        ("17", 180.4),
        ("42", 179.7),
        ("93", 180.2),
        ("58", 179.9),
        ("61", 180.0),
    ];
    assert_eq!(close_values_page(&jittered, "1 0 0 1 0 0"), plain);
}

/// Whether the gutter needs most lines: of four lines, three that bound the stretch cut the
/// pieces (one line set otherwise does not hide it), two do not (numbers of three digits end
/// later, so their gap does not line up).
#[test]
fn a_gutter_inside_pieces_needs_most_lines_of_the_block() {
    let glued = |cells: &[Vec<Vec<String>>]| {
        cells
            .iter()
            .flatten()
            .flatten()
            .any(|c| c.contains("17 Dorn") || c.contains("42 Quib"))
    };
    let three = close_values_page(
        &[CLOSE_TWO, ("42", 180.0), ("93", 180.0), ("305", 180.0)],
        "1 0 0 1 0 0",
    );
    assert!(!glued(&three), "{three:?}");
    let two = close_values_page(
        &[CLOSE_TWO, ("42", 180.0), ("930", 180.0), ("305", 180.0)],
        "1 0 0 1 0 0",
    );
    assert!(glued(&two), "{two:?}");
}

/// A table of short words whose word gaps line up in some lines only is no table of more
/// columns: the first words have other widths, so the words of each cell stay together.
#[test]
fn a_word_gap_that_lines_up_in_some_lines_is_no_gutter() {
    let cells = close_values_page(
        &[
            CLOSE_TWO,
            ("4", 180.0),
            ("305", 180.0),
            ("17", 180.0),
            ("9", 180.0),
        ],
        "1 0 0 1 0 0",
    );
    assert!(
        cells
            .iter()
            .flatten()
            .flatten()
            .any(|c| c.contains("305") && c.contains("Vell")),
        "{cells:?}"
    );
}

/// A form grid whose labels stand in an open column: a frame, the boxes of the line numbers and
/// the amounts ruled row by row, but no rule across the labels, and a first row whose text runs
/// over the place of the boxes (no box there). Its Markdown and the cells of its tables.
fn open_label_column_page() -> (String, Vec<Vec<Vec<String>>>) {
    let mut c = String::from("0.5 w ");
    for y in [700.0f32, 600.0] {
        c += &format!("72 {y} m 430 {y} l S ");
    }
    for y in [680.0f32, 660.0, 640.0, 620.0] {
        c += &format!("300 {y} m 430 {y} l S ");
    }
    for (x, top) in [
        (72.0f32, 700.0f32),
        (300.0, 680.0),
        (330.0, 680.0),
        (430.0, 700.0),
    ] {
        c += &format!("{x} 600 m {x} {top} l S ");
    }
    c += "\n";
    c += &show("F1", 9.0, 78.0, 688.0, "Wexle total of the plorn.");
    for (k, (label, amount)) in [
        ("Gorm.", "17"),
        ("Zarn.", "42"),
        ("Tolby.", "93"),
        ("Quib.", "58"),
    ]
    .iter()
    .enumerate()
    {
        let y = 668.0 - 20.0 * k as f32;
        c += &show("F1", 9.0, 78.0, y, label);
        c += &show("F1", 9.0, 306.0, y, &format!("{}", k + 1));
        c += &show("F1", 9.0, 340.0, y, amount);
    }
    let bytes = pdf(&[Page::text(c)], "");
    (markdown(&read(&bytes)), table_cells(&bytes))
}

/// The labels of a form grid stand in one drawn area with no rule between them, while the
/// grid's rows come from the boxes beside them: read by the grid, the labels would stand in
/// one tall cell, apart from the line numbers of their rows. The drawn area holds text in rows
/// of two grid rows, so the grid is refused quietly and its text kept as laid out: each label
/// on the line of its number.
#[test]
fn labels_in_an_open_drawn_column_keep_the_grid_laid_out() {
    let (md, cells) = open_label_column_page();
    assert!(
        !cells
            .iter()
            .flatten()
            .flatten()
            .any(|c| c.contains("Gorm.") && c.contains("Zarn.")),
        "{cells:?}\n{md}"
    );
    assert!(
        md.contains("would part the lines of one drawn cell"),
        "{md}"
    );
    let line = md.lines().find(|l| l.contains("Zarn.")).unwrap_or_default();
    assert!(line.contains("42"), "{md}");
}

/// A gutter that four of six lines show (more than half, fewer than most) is unsure: cut, the
/// two lines whose numbers end later would part a number from its label wrongly; glued, the
/// four would glue a number to the next label. The block is no table: its text is kept as laid
/// out, aligned, with a note, and no cell glues a number to a label.
#[test]
fn a_gutter_that_some_lines_deny_keeps_the_block_laid_out() {
    let firsts = [
        CLOSE_TWO,
        ("42", 180.0),
        ("93", 180.0),
        ("58", 180.0),
        ("305", 180.0),
        ("610", 180.0),
    ];
    let bytes = close_values_pdf(&firsts, "1 0 0 1 0 0");
    let md = markdown(&read(&bytes));
    let cells = table_cells(&bytes);
    assert!(
        !cells
            .iter()
            .flatten()
            .flatten()
            .any(|c| c.contains("17 Dorn") || c.contains("42 Quib")),
        "{cells:?}\n{md}"
    );
    assert!(
        md.contains("show a column bound inside their text that other lines do not"),
        "{md}"
    );
    let line = md.lines().find(|l| l.contains("Wexle")).unwrap_or_default();
    assert!(line.contains("42") && line.contains("Quib set"), "{md}");
}

/// A line of the block with two more cells than the others (flags between the second label and
/// its number) has gaps enough to tell a word gap, and its cell gaps make that word gap wide:
/// by its own gaps alone, the gap before its second label would be a word gap. The other lines
/// show the gutter there, and the line bounds the same white stretch, so it is cut with them:
/// no number is glued to the next label.
#[test]
fn a_line_whose_own_gaps_call_the_gutter_a_word_gap_is_cut_with_the_others() {
    let firsts = [
        CLOSE_TWO,
        ("42", 180.0),
        ("93", 180.0),
        ("58", 180.0),
        ("61", 180.0),
    ];
    let more = show("F1", 8.0, 240.0, 700.0 - 28.0, "nein") + &show("F1", 8.0, 268.0, 672.0, "ja");
    let bytes = close_values_with(&firsts, "1 0 0 1 0 0", &more);
    let cells = table_cells(&bytes);
    let md = markdown(&read(&bytes));
    assert!(
        !cells
            .iter()
            .flatten()
            .flatten()
            .any(|c| c.contains("93 Vell") || c.contains("17 Dorn")),
        "{cells:?}\n{md}"
    );
    assert!(
        cells.iter().flatten().flatten().any(|c| c == "Vell rate"),
        "{cells:?}\n{md}"
    );
}

/// The heads of a blank form's columns, each a stack of lines over its own drawn box (a white
/// box ruled in four rows for the values, its left edge at the head's left edge), as a year-end
/// certificate draws them, with a currency sign right over two boxes. All words invented;
/// sizes and places as drawn there (size 9, lines 10.8 apart). `shift` moves each head's lines
/// right of its box's edge, in sizes. Its file.
fn heads_over_boxes_pdf(shift: f32) -> Vec<u8> {
    heads_over_boxes_drawn(shift, "1 0 0 1 0 0")
}

/// [`heads_over_boxes_pdf`] drawn through the matrix `cm`.
fn heads_over_boxes_drawn(shift: f32, cm: &str) -> Vec<u8> {
    heads_over_boxes_with_row(shift, cm, None)
}

/// [`heads_over_boxes_drawn`] with a row `Part | Year end | Code` at the boxes' left edges
/// `above` line pitches over the heads' first line, if any.
fn heads_over_boxes_with_row(shift: f32, cm: &str, above: Option<f32>) -> Vec<u8> {
    heads_over_boxes_row_in(shift, cm, above.map(|d| (d, "F1", 9.0)))
}

/// [`heads_over_boxes_with_row`] with the row in the font `font` at the size `size`.
fn heads_over_boxes_row_in(shift: f32, cm: &str, above: Option<(f32, &str, f32)>) -> Vec<u8> {
    heads_over_boxes_full(shift, cm, above, 0)
}

/// [`heads_over_boxes_row_in`] with `more` white boxes under each box at its left edge, each ten
/// points tall and three points lower than the one before.
fn heads_over_boxes_full(
    shift: f32,
    cm: &str,
    above: Option<(f32, &str, f32)>,
    more: usize,
) -> Vec<u8> {
    let heads: [(f32, &[&str]); 3] = [
        (90.7, &["QIC", "table", "letter"]),
        (
            127.6,
            &[
                "Eornings at the",
                "Lower Eornings",
                "Limit {LFL}",
                "{where eornings",
                "are equal to or",
                "exceed the LFL}",
            ],
        ),
        (
            221.1,
            &[
                "Eornings above",
                "the LFL, up to",
                "and including the",
                "Primary",
                "Threshold {PT}",
            ],
        ),
    ];
    let boxes: [(f32, f32); 3] = [(90.8, 119.4), (127.7, 212.5), (221.2, 306.0)];
    // The bar of the section over the heads, with its title, and the bar of the next section
    // under the boxes, filled across the form.
    let mut c = format!("q {cm} cm\n0.9 g 80.8 513.4 518.7 16 re f 80.8 314.1 518.7 16 re f 0 g\n");
    c += &show(
        "F1",
        10.0,
        85.0,
        518.0,
        "Quib dorn tolvings in this plimment",
    );
    c += "0.5 w ";
    for (x0, x1) in boxes {
        // Each box filled white and stroked, as the form draws it.
        c += &format!(
            "1 g {x0} 336.7 {w} 96.4 re f 0 g {x0} 336.7 {w} 96.4 re S ",
            w = x1 - x0
        );
        for y in [409.2f32, 385.2, 361.2] {
            c += &format!("{x0} {y} m {x1} {y} l S ");
        }
    }
    c += "\n";
    for (x, lines) in heads {
        for (k, line) in lines.iter().enumerate() {
            c += &show("F1", 9.0, x + shift * 9.0, 499.6 - 10.8 * k as f32, line);
        }
    }
    for x in [164.5f32, 258.3] {
        c += &show("F1", 9.0, x, 435.0, "$");
    }
    for (x0, x1) in boxes {
        for k in 0..more {
            c += &format!(
                "1 g {x0} {} {} 10 re f 0 g ",
                320.0 - 3.0 * k as f32,
                x1 - x0
            );
        }
    }
    c += "\n";
    if let Some((d, font, size)) = above {
        for (x, word) in [(90.7f32, "Part"), (127.6, "Year end"), (221.1, "Code")] {
            c += &show(font, size, x, 499.6 + 10.8 * d, word);
        }
    }
    c += "Q\n";
    pdf(&[Page::text(c)], "")
}

/// Each head's lines joined into one text, by the head's first word, as the cells of the
/// tables read them, and whether two heads share a cell.
fn heads_read(bytes: &[u8]) -> (Vec<String>, bool) {
    let cells: Vec<String> = table_cells(bytes).into_iter().flatten().flatten().collect();
    let shared = cells.iter().any(|c| {
        ["QIC", "Eornings at", "Eornings above"]
            .iter()
            .filter(|h| c.contains(*h))
            .count()
            >= 2
    });
    (cells, shared)
}

/// A row at the boxes' left edges five line pitches over the heads of a blank form is not
/// glued to the heads: the heads are read as without it, each a cell of its own. A pin: the
/// reader puts such a row in a region of its own.
#[test]
fn a_row_far_over_head_stacks_over_drawn_boxes_stays_apart() {
    let bytes = heads_over_boxes_with_row(0.0, "1 0 0 1 0 0", Some(5.0));
    let md = markdown(&read(&bytes));
    if std::env::var_os("SHOW_MD").is_some() {
        println!("{md}");
    }
    let (cells, shared) = heads_read(&bytes);
    assert!(!shared, "{cells:?}\n{md}");
    assert!(
        !cells
            .iter()
            .any(|c| c.contains("Part one") && c.contains("QIC")),
        "{cells:?}\n{md}"
    );
    for head in [
        "QIC table letter",
        "Eornings at the Lower Eornings Limit {LFL} {where eornings are equal to or exceed the LFL}",
        "Eornings above the LFL, up to and including the Primary Threshold {PT}",
    ] {
        assert!(cells.iter().any(|c| c == head), "{head}: {cells:?}\n{md}");
    }
}

/// The heads of a blank form over their own drawn boxes, as [`heads_over_boxes_pdf`] draws
/// them, with a change of style inside each head: `bold first` sets each head's first line in
/// Helvetica-Bold, `number` puts a bold box number in front of the first line, `small last`
/// sets each head's last line at size 7 against 9.
fn styled_heads_pdf(style: &str) -> Vec<u8> {
    let heads: [(f32, &[&str]); 3] = [
        (90.7, &["QIC", "table", "letter"]),
        (
            127.6,
            &[
                "Eornings at the",
                "Lower Eornings",
                "Limit {LFL}",
                "{where eornings",
                "are equal to or",
                "exceed the LFL}",
            ],
        ),
        (
            221.1,
            &[
                "Eornings above",
                "the LFL, up to",
                "and including the",
                "Primary",
                "Threshold {PT}",
            ],
        ),
    ];
    let boxes: [(f32, f32); 3] = [(90.8, 119.4), (127.7, 212.5), (221.2, 306.0)];
    let mut c = String::from("0.9 g 80.8 513.4 518.7 16 re f 80.8 314.1 518.7 16 re f 0 g\n");
    c += &show(
        "F1",
        10.0,
        85.0,
        518.0,
        "Quib dorn tolvings in this plimment",
    );
    c += "0.5 w ";
    for (x0, x1) in boxes {
        c += &format!(
            "1 g {x0} 336.7 {w} 96.4 re f 0 g {x0} 336.7 {w} 96.4 re S ",
            w = x1 - x0
        );
        for y in [409.2f32, 385.2, 361.2] {
            c += &format!("{x0} {y} m {x1} {y} l S ");
        }
    }
    c += "\n";
    for (n, (x, lines)) in heads.iter().enumerate() {
        for (k, line) in lines.iter().enumerate() {
            let y = 499.6 - 10.8 * k as f32;
            let last = k + 1 == lines.len();
            let mut at = *x;
            if style == "number" && k == 0 {
                let number = format!("{}", n + 1);
                c += &show("F2", 9.0, at, y, &number);
                at += bold_width(&number, 9.0) + 2.5;
            }
            let font = if style == "bold first" && k == 0 {
                "F2"
            } else {
                "F1"
            };
            let size = if style == "small last" && last {
                7.0
            } else {
                9.0
            };
            c += &show(font, size, at, y, line);
        }
    }
    for x in [164.5f32, 258.3] {
        c += &show("F1", 9.0, x, 435.0, "$");
    }
    pdf(&[Page::text(c)], "")
}

/// A head of a blank form whose lines change style (a bold first line, a bold box number in
/// front, a smaller last line) is still one head over its box: each head is one cell, and no
/// line of a head stands in another row.
#[test]
fn heads_over_drawn_boxes_whose_lines_change_style_stay_one_cell() {
    for (style, first) in [
        ("bold first", ["QIC", "Eornings at the", "Eornings above"]),
        ("number", ["1 QIC", "2 Eornings at the", "3 Eornings above"]),
        ("small last", ["QIC", "Eornings at the", "Eornings above"]),
    ] {
        let bytes = styled_heads_pdf(style);
        let md = markdown(&read(&bytes));
        let (cells, _) = heads_read(&bytes);
        for head in [
            format!("{} table letter", first[0]),
            format!(
                "{} Lower Eornings Limit {{LFL}} {{where eornings are equal to or exceed the LFL}}",
                first[1]
            ),
            format!(
                "{} the LFL, up to and including the Primary Threshold {{PT}}",
                first[2]
            ),
        ] {
            assert!(cells.contains(&head), "{style} {head}: {cells:?}\n{md}");
        }
    }
}

/// The heads of a blank form, each a stack of lines over its own drawn box, are read through
/// the reader without rules (no rule stands between the heads). A stack over its own box is
/// one cell, the head of that box: its lines are not rows of their own, and no two heads share
/// a cell.
#[test]
fn a_stack_of_head_lines_over_its_own_drawn_box_is_one_cell() {
    let bytes = heads_over_boxes_pdf(0.0);
    if std::env::var_os("SHOW_MD").is_some() {
        println!("{}", markdown(&read(&bytes)));
    }
    let (_, pages) = common::read_engine_pages(&bytes);
    let found: Vec<_> = pages[0]
        .regions
        .regions
        .iter()
        .map(|r| (r.kind, r.signals.first().map(|s| s.id.to_string())))
        .collect();
    assert!(
        found
            .iter()
            .any(|(_, s)| s.as_deref() == Some("pdf.borderless.grid")),
        "{found:?}"
    );
    let md = markdown(&read(&bytes));
    let (cells, shared) = heads_read(&bytes);
    assert!(!shared, "{cells:?}\n{md}");
    for head in [
        "QIC table letter",
        "Eornings at the Lower Eornings Limit {LFL} {where eornings are equal to or exceed the LFL}",
        "Eornings above the LFL, up to and including the Primary Threshold {PT}",
    ] {
        assert!(cells.iter().any(|c| c == head), "{head}: {cells:?}\n{md}");
    }
    // The same form at half and twice its size, and moved, reads the same.
    for cm in ["0.5 0 0 0.5 0 0", "2 0 0 2 -300 -500", "1 0 0 1 9 -13"] {
        assert_eq!(
            heads_read(&heads_over_boxes_drawn(0.0, cm)),
            (cells.clone(), shared),
            "{cm}"
        );
    }
}

/// The head of a list of members on a form, as a return draws it: a section label with its
/// note at the left (`Members`, `(see the notes)`), the heads of four columns (`Member 1` to
/// `Member 4`), a column of row heads, each a bold number and its label a word space after it
/// (`(1) First word`), some of them stacks of lines, and between the label and the row heads a
/// side note of its own, a stack of short lines (`If over / four members, / tick / here`) set
/// on baselines between those of the row heads. All words invented; sizes and places as drawn
/// there (top-down places turned to the page's).
fn side_note_beside_head_stacks_pdf() -> Vec<u8> {
    let y = |top: f32| 792.0 - top;
    // The drawn rows of the row heads and the columns, the top and bottom rules of the label's
    // cell, the check box of the side note and those of row (5).
    let mut c = String::from("0.5 w ");
    for r in [274.7f32, 285.2, 295.8, 306.3, 322.2, 332.7, 364.4, 385.5] {
        c += &format!("110 {} m 534.7 {} l S ", y(r), y(r));
    }
    for r in [274.7f32, 385.5] {
        c += &format!("59.4 {} m 110.5 {} l S ", y(r), y(r));
    }
    for x in [110.3f32, 154.6, 249.6, 344.5, 439.5, 534.7] {
        c += &format!("{x} {} m {x} {} l S ", y(274.4), y(385.8));
    }
    // Row (6) parts each column in two, a check box in each part, drawn as four lines.
    for x in [198.9f32, 293.9, 388.9, 483.9] {
        c += &format!("{x} {} m {x} {} l S ", y(364.2), y(385.8));
    }
    for x in [158.1f32, 202.4, 253.1, 297.4, 348.1, 392.4, 443.0, 487.4] {
        let (y0, y1, x1) = (y(373.2), y(366.1), x + 7.0);
        c += &format!(
            "{x} {y0} m {x1} {y0} l S {x1} {y0} m {x1} {y1} l S {x1} {y1} m {x} {y1} l S \
             {x} {y1} m {x} {y0} l S "
        );
    }
    c += "\n";
    c += &show("F2", 9.0, 59.6, y(284.4), "Members");
    c += &show("F1", 6.6, 59.6, y(294.0), "(see the notes)");
    for (k, line) in [
        "If over",
        "four of",
        "members,",
        "see the notes",
        "and tick",
        "here",
    ]
    .iter()
    .enumerate()
    {
        c += &show("F1", 6.6, 59.6, y(315.4 + 7.3 * k as f32), line);
    }
    for (k, x) in [183.4f32, 278.4, 373.4, 468.4].iter().enumerate() {
        c += &show("F2", 6.6, *x, y(282.0), &format!("Member {}", k + 1));
    }
    // Each row head: its number in bold, its label a word space after it, and the lines under.
    type Head<'a> = (f32, &'a str, &'a str, &'a [(f32, &'a str)]);
    let heads: [Head; 6] = [
        (292.6, "(1)", "First word", &[]),
        (303.1, "(2)", "Last word", &[]),
        (312.9, "(3)", "Plimming", &[(319.8, "number")]),
        (329.4, "(4)", "Kinship", &[]),
        (
            340.4,
            "(5)",
            "Tick if",
            &[
                (347.5, "dwelt with you"),
                (354.6, "more than"),
                (361.6, "half of the year"),
            ],
        ),
        (371.3, "(6)", "Gains", &[]),
    ];
    for (top, num, label, under) in heads {
        c += &show("F2", 6.6, 112.0, y(top), num);
        let at = 112.0 + bold_width(num, 6.6) + 1.7;
        c += &show("F1", 6.2, at, y(top), label);
        for (t, line) in under {
            c += &show("F1", 6.2, 112.0, y(*t), line);
        }
    }
    for x in [202.4f32, 297.4, 392.4, 487.4] {
        c += &show("F1", 6.2, x, y(351.0), "Yes");
    }
    // The book the form is printed in: its body text is set much larger than the form's.
    for k in 0..24 {
        c += &show(
            "F1",
            11.0,
            59.6,
            y(420.0 + 14.0 * k as f32),
            "The plim of the wex is told in the notes of the dorn, line by line.",
        );
    }
    for x in [167.8f32, 262.8, 357.8, 452.8] {
        c += &show("F1", 6.2, x, y(371.3), "Kid gain");
        c += &show("F1", 6.2, x + 44.3, y(371.3), "Gain for");
        c += &show("F1", 6.2, x + 44.3, y(377.0), "other");
        c += &show("F1", 6.2, x + 44.3, y(382.7), "members");
    }
    pdf(&[Page::text(c)], "")
}

/// A side note beside a column of row heads whose numbers stand a word space before their
/// labels: the word space lines up in most of the lines (six of the ten that have text there),
/// a share that is no sure gutter and no sure word gap. The region is kept as laid out,
/// aligned: the side note never stands in a paragraph with a row head, its lines interleaved
/// with theirs.
#[test]
fn a_side_note_beside_head_stacks_is_never_read_into_their_paragraph() {
    let md = markdown(&read(&side_note_beside_head_stacks_pdf()));
    if std::env::var_os("SHOW_MD").is_some() {
        println!("{md}");
    }
    let lines: Vec<&str> = md.lines().collect();
    let in_fence = |at: usize| {
        lines[..at]
            .iter()
            .rfind(|l| l.starts_with("```"))
            .is_some_and(|l| *l == "```text")
    };
    for note in ["If over", "four of", "and tick"] {
        let at = lines
            .iter()
            .position(|l| l.contains(note))
            .unwrap_or_else(|| panic!("{note} is lost:\n{md}"));
        assert!(in_fence(at), "{note} stands in a paragraph:\n{md}");
    }
}
