// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Layout tables and nested tables in the neutral walk: which tables are page layout, how
//! their content is read again as flow, and how a data table inside a data table is
//! flattened.

use htmlparts::{
    Caps, ControlMap, HBlock, HInline, HTable, Tree, WalkOptions, Walked, hidden, parse_html, walk,
    work_steps,
};

fn tree(html: &str) -> Tree {
    parse_html(html, &Caps::default(), &mut || true).tree
}

fn walked(html: &str) -> Walked {
    let t = tree(html);
    let h = hidden(&t, &[], &|_| false);
    walk(
        &t,
        &h,
        &ControlMap::default(),
        &WalkOptions::default(),
        &Caps::default(),
        &mut || true,
    )
}

fn blocks(html: &str) -> Vec<HBlock> {
    walked(html).blocks
}

fn tables_in(b: &[HBlock]) -> Vec<HTable> {
    b.iter()
        .filter_map(|b| match b {
            HBlock::Table(t) => Some(t.clone()),
            _ => None,
        })
        .collect()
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

/// Each block as a short line: `P:` paragraph, `H2:` heading, `L:` list (items with `,`),
/// `T` a table; a block id after `#`.
fn shape(b: &[HBlock]) -> Vec<String> {
    b.iter()
        .map(|b| match b {
            HBlock::Paragraph { inlines, id, .. } => {
                format!("{}P:{}", id_of(id), text(inlines))
            }
            HBlock::Heading { level, inlines, id } => {
                format!("{}H{level}:{}", id_of(id), text(inlines))
            }
            HBlock::List { items, id, .. } => format!(
                "{}L:{}",
                id_of(id),
                items
                    .iter()
                    .map(|i| shape(i).join("+"))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            HBlock::Table(_) => "T".to_owned(),
            other => format!("{other:?}"),
        })
        .collect()
}

fn id_of(id: &Option<String>) -> String {
    id.as_ref().map(|v| format!("#{v} ")).unwrap_or_default()
}

fn lines(spec: &[&str]) -> Vec<String> {
    spec.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn role_presentation_unwraps() {
    for role in ["presentation", "none", " Presentation  "] {
        let w = walked(&format!(
            "<table role=\"{role}\"><tr><th>A</th><th>B</th></tr>\
             <tr><td><p>x</p><p>y</p></td><td>c</td></tr></table>after"
        ));
        assert_eq!(
            shape(&w.blocks),
            lines(&["P:A", "P:B", "P:x", "P:y", "P:c", "P:after"]),
            "{role}"
        );
        // A table taken by its role is not a guess: not counted as layout by the rules.
        assert_eq!(w.facts.layout_tables, 0);
        // Its header row is a fact the page wrote and the unwrap drops: counted.
        assert_eq!(w.facts.table_facts_left_out, 1);
    }
    // A caption is content: it comes first, as a paragraph. A summary is left out, counted.
    let w = walked(
        "<table role=presentation summary=S><caption>Cap</caption><tr><td>a</td>\
         <td>b</td></tr><tr><td>c</td><td>d</td></tr></table>",
    );
    assert_eq!(
        shape(&w.blocks),
        lines(&["P:Cap", "P:a", "P:b", "P:c", "P:d"])
    );
    assert_eq!(w.facts.table_facts_left_out, 1);
    // Other roles do not unwrap: a markless one-row `role=table` stays a table.
    assert_eq!(
        shape(&blocks(
            "<table role=table><tr><td>a</td><td>b</td></tr></table>"
        )),
        lines(&["T"])
    );
}

#[test]
fn heading_in_a_markless_cell_unwraps() {
    let w = walked(
        "<table><tr><td><h2>News</h2>text</td><td>side</td></tr>\
         <tr><td>more</td><td>end</td></tr></table>",
    );
    assert_eq!(
        shape(&w.blocks),
        lines(&["H2:News", "P:text", "P:side", "P:more", "P:end"])
    );
    assert_eq!(w.facts.layout_tables, 1);
    // A form and a nested table are block structure too; so is a list next to other blocks.
    for cell in [
        "<form>f</form>",
        "<table><tr><td>i</td><td>j</td></tr><tr><td>k</td><td>l</td></tr></table>",
        "<p>p</p><ul><li>u</li></ul>",
    ] {
        let w = walked(&format!(
            "<table><tr><td>{cell}</td><td>b</td></tr><tr><td>c</td><td>d</td></tr></table>"
        ));
        let b = shape(&w.blocks);
        assert_eq!(b.last().map(String::as_str), Some("P:d"), "{cell}: {b:?}");
        assert_eq!(w.facts.layout_tables, 1, "{cell}");
    }
    // A nested data table stays a table when its outer table is unwrapped.
    let b = blocks(
        "<table><tr><td>x<table><tr><td>i</td><td>j</td></tr><tr><td>k</td><td>l</td></tr>\
         </table></td><td>b</td></tr><tr><td>c</td><td>d</td></tr></table>",
    );
    assert_eq!(shape(&b), lines(&["P:x", "T", "P:b", "P:c", "P:d"]));
    // A list alone in a cell is data: the table stays.
    let b = blocks(
        "<table><tr><td><ul><li>u</li><li>v</li></ul></td><td>b</td></tr>\
         <tr><td>c</td><td>d</td></tr></table>",
    );
    assert_eq!(shape(&b), lines(&["T"]));
    // With a data mark the block rule does not apply.
    for mark in [
        "<caption>C</caption>",
        "<thead><tr><td>h</td><td>g</td></tr></thead>",
    ] {
        let b = blocks(&format!(
            "<table>{mark}<tr><td><h2>N</h2></td><td>b</td></tr><tr><td>c</td><td>d</td></tr></table>"
        ));
        assert_eq!(tables_in(&b).len(), 1, "{mark}");
    }
    for attr in ["scope=col", "headers=x", "x-th"] {
        let (tag, attr) = if attr == "x-th" {
            ("th", "")
        } else {
            ("td", attr)
        };
        let b = blocks(&format!(
            "<table><tr><{tag} {attr}>h</{tag}><td><h2>N</h2></td></tr><tr><td>c</td><td>d</td></tr></table>"
        ));
        assert_eq!(tables_in(&b).len(), 1, "{tag} {attr}");
    }
    for attr in ["summary=s", "role=grid", "role=table"] {
        let b = blocks(&format!(
            "<table {attr}><tr><td><h2>N</h2></td><td>b</td></tr><tr><td>c</td><td>d</td></tr></table>"
        ));
        assert_eq!(tables_in(&b).len(), 1, "{attr}");
    }
}

#[test]
fn one_row_and_one_column_tables_without_marks_unwrap() {
    let w = walked(
        "<table><tr><td>a</td></tr><tr><td><p>b</p><p>c</p></td></tr><tr><td>d</td></tr></table>",
    );
    assert_eq!(shape(&w.blocks), lines(&["P:a", "P:b", "P:c", "P:d"]));
    assert_eq!(w.facts.layout_tables, 1);
    // Outlook-like: 1x1 tables nested three deep around paragraphs.
    let w = walked(
        "<table><tr><td><table><tr><td><table><tr><td><p>One</p><p>Two</p></td></tr></table>\
         <p>Three</p></td></tr></table></td></tr></table><p>Four</p>",
    );
    assert_eq!(
        shape(&w.blocks),
        lines(&["P:One", "P:Two", "P:Three", "P:Four"])
    );
    assert_eq!(w.facts.layout_tables, 3);
    // A hidden row does not count: one shown row is one row.
    let b =
        blocks("<table><tr><td>a</td><td>b</td></tr><tr hidden><td>h</td><td>i</td></tr></table>");
    assert_eq!(shape(&b), lines(&["P:a b"]));
    // A cell spanning two columns in a one-column table: still one column.
    let b = blocks("<table><tr><td colspan=2>a</td></tr><tr><td>b</td></tr></table>");
    assert_eq!(shape(&b), lines(&["P:a", "P:b"]));
}

#[test]
fn one_row_label_value_cells_stay_one_paragraph() {
    let w = walked("<table><tr><td>Total</td><td>42</td><td>EUR</td></tr></table>");
    assert_eq!(shape(&w.blocks), lines(&["P:Total 42 EUR"]));
    assert_eq!(w.facts.layout_tables, 1);
    // Empty cells give no space; hidden cells stay hidden; marks stay with their cell.
    let b = blocks(
        "<table><tr><td></td><td><b>Total</b></td><td hidden>h</td><td> </td><td>42 </td></tr></table>",
    );
    assert_eq!(shape(&b), lines(&["P:Total 42"]));
    // Ids stay where they are: the table's id first, a cell id at the start of its cell.
    let b = blocks("<table id=t><tr><td id=a>x</td><td id=b></td><td>y</td></tr></table>");
    assert_eq!(shape(&b), lines(&["P:#t#ax#b y"]));
    // A one-row table whose cells hold blocks gives the blocks of each cell, in order.
    let b = blocks("<table><tr><td><p>a</p><p>b</p></td><td>c</td></tr></table>");
    assert_eq!(shape(&b), lines(&["P:a", "P:b", "P:c"]));
}

#[test]
fn a_markless_2x2_text_grid_stays_a_table() {
    let w = walked("<table><tr><td>a</td><td>b</td></tr><tr><td>c</td><td>d</td></tr></table>");
    assert_eq!(shape(&w.blocks), lines(&["T"]));
    assert_eq!(w.facts.layout_tables, 0);
}

#[test]
fn nested_data_table_keeps_row_breaks() {
    let w = walked(
        "<table><tr><th>K</th><th>V</th></tr><tr><td>k</td><td>out<table summary=S>\
         <tr><th>a</th><th>b</th></tr><tr><td>c</td><td>d</td></tr></table></td></tr></table>",
    );
    let t = &tables_in(&w.blocks)[0];
    assert_eq!(text(&t.rows[1][1].inlines), "out|a / b; c / d");
    assert_eq!(w.facts.nested_tables, 1);
    // Its summary and its header row are left out: counted.
    assert_eq!(w.facts.table_facts_left_out, 1);
    // A markless 2x2 grid inside a data table is a data table too: flattened, counted, with
    // no facts left out.
    let w = walked(
        "<table><tr><th>K</th></tr><tr><td><table><tr><td>a</td><td>b</td></tr>\
         <tr><td>c</td><td>d</td></tr></table></td></tr></table>",
    );
    assert_eq!(
        text(&tables_in(&w.blocks)[0].rows[1][0].inlines),
        "a / b; c / d"
    );
    assert_eq!(w.facts.nested_tables, 1);
    assert_eq!(w.facts.table_facts_left_out, 0);
    // A layout table inside a data cell is unwrapped into the cell: not a nested table.
    let w = walked(
        "<table><tr><th>K</th></tr><tr><td><table><tr><td>a</td><td>b</td></tr></table>\
         </td></tr></table>",
    );
    assert_eq!(text(&tables_in(&w.blocks)[0].rows[1][0].inlines), "a b");
    assert_eq!(w.facts.nested_tables, 0);
    assert_eq!(w.facts.layout_tables, 1);
}

#[test]
fn data_values_in_unwrapped_tables_are_written_once() {
    // As flow (B3b): the value after the text when it differs, else nothing more.
    let b = blocks(
        "<table><tr><td><data value=5>five</data> and <data value=6>6</data> \
         <time datetime=2026-01-02>today</time></td></tr></table>",
    );
    assert_eq!(shape(&b), lines(&["P:five (5) and 6 today (2026-01-02)"]));
    // The same content alone reads the same.
    assert_eq!(
        b,
        blocks(
            "<data value=5>five</data> and <data value=6>6</data> \
             <time datetime=2026-01-02>today</time>"
        )
    );
    // An empty `data` gives its value; marks and links stay around it.
    let b = blocks(
        "<table><tr><td><em>x <data value=V></data></em> <a href=u><data value=W>w</data></a></td><td>y</td></tr></table>",
    );
    assert_eq!(shape(&b), lines(&["P:x V w (W) y"]));
    // Known difference, pinned: in a layout cell a value inside raised text is not raised
    // with it (the visible text decides the form), where flow raises both.
    let b = blocks("<table><tr><td><sup><data value=3>2</data></sup></td></tr></table>");
    assert_eq!(shape(&b), lines(&["P:\u{b2} (3)"]));
    assert_eq!(
        shape(&blocks("<sup><data value=3>2</data></sup>")),
        lines(&["P:^(2 (3))"])
    );
    // In a data table the value stays a sort key and is not written.
    let w = walked(
        "<table><tr><td><data value=5>five</data></td><td>b</td></tr>\
         <tr><td>c</td><td>d</td></tr></table>",
    );
    let t = &tables_in(&w.blocks)[0];
    assert_eq!(text(&t.rows[0][0].inlines), "five");
    assert_eq!(t.sort_keys, vec![(0, 1)]);
    // A layout table inside a data cell: the value belongs to the layout cell, written.
    let w = walked(
        "<table><tr><th>K</th></tr><tr><td><table><tr><td><data value=5>five</data></td>\
         </tr></table></td></tr></table>",
    );
    assert_eq!(
        text(&tables_in(&w.blocks)[0].rows[1][0].inlines),
        "five (5)"
    );
}

#[test]
fn unwrapping_keeps_ids_and_hidden_cells_in_place() {
    // Row ids go to the start of the next cell, an id after the last cell to the end.
    let b = blocks(
        "<table id=t><tr id=r1><td><h2>H</h2></td><td hidden>secret</td></tr>\
         <tr id=r2><td><p>p</p></td><td>q<span id=s></span></td></tr></table>",
    );
    assert_eq!(shape(&b), lines(&["P:#t#r1", "H2:H", "#r2 P:p", "P:q#s"]));
    assert!(!format!("{b:?}").contains("secret"));
    // Content outside the cells (XHTML) goes before the content.
    let (parsed, _) = htmlparts::parse_page(
        "<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><table role=\"presentation\">\
         stray<tr><td>a</td><td>b</td></tr></table></body></html>",
        true,
        &Caps::default(),
        &mut || true,
    );
    let h = hidden(&parsed.tree, &[], &|_| false);
    let w = walk(
        &parsed.tree,
        &h,
        &ControlMap::default(),
        &WalkOptions::default(),
        &Caps::default(),
        &mut || true,
    );
    assert_eq!(shape(&w.blocks), lines(&["P:stray", "P:a b"]));
    assert_eq!(w.facts.table_stray_text, 1);
    // A sort key on a cell of an unwrapped table is not shown: counted as left out.
    let w = walked("<table><tr><td data-sort-value=k>a</td><td>b</td></tr></table>");
    assert_eq!(shape(&w.blocks), lines(&["P:a b"]));
    assert_eq!(w.facts.table_facts_left_out, 1);
}

/// Steps for a page, when the build counts them.
fn steps(html: &str) -> Option<u64> {
    let t = tree(html);
    let h = hidden(&t, &[], &|_| false);
    let before = work_steps();
    walk(
        &t,
        &h,
        &ControlMap::default(),
        &WalkOptions::default(),
        &Caps::default(),
        &mut || true,
    );
    work_steps().zip(before).map(|(a, b)| a - b)
}

#[test]
fn nested_layout_tables_are_read_in_linear_work() {
    // A word at each level, and some content after each inner table: every level unwraps
    // the content of all levels inside it.
    let page = |n: usize| {
        format!(
            "<body>{}{}",
            "<table><tr><td>x<table><tr><td>".repeat(n),
            "</td></tr></table>y</td></tr></table>".repeat(n)
        )
    };
    // Both sizes stay under the parser's nesting bounds (about 140 levels of this shape),
    // so all of the content is read: five times the levels, about five times the work.
    let small = page(20);
    let large = page(100);
    for (n, page) in [(20, &small), (100, &large)] {
        let b = blocks(page);
        assert!(tables_in(&b).is_empty());
        assert_eq!(b.len(), 2 * n);
    }
    if let (Some(s), Some(l)) = (steps(&small), steps(&large)) {
        assert!(l <= s * 6, "{s} {l}");
    }
}

#[test]
fn nested_data_table_cells_keep_their_slots() {
    // An empty or hidden cell keeps its slot up to the last cell with content in its row, so
    // a value stays in its column.
    let w = walked(
        "<table><tr><th>K</th></tr><tr><td><table><tr><th>Name</th><th>Age</th></tr>\
         <tr><td></td><td>42</td></tr><tr><td hidden>h</td><td>7</td></tr>\
         <tr><td>Bob</td><td></td></tr><tr><td></td><td></td></tr></table></td></tr></table>",
    );
    let t = &tables_in(&w.blocks)[0];
    assert_eq!(text(&t.rows[1][0].inlines), "Name / Age;  / 42;  / 7; Bob");
    // Ids of empty cells stay in place.
    let w = walked(
        "<table><tr><th>K</th></tr><tr><td><table><tr><th>A</th><th>B</th></tr>\
         <tr><td id=e></td><td>2</td><td id=f></td></tr></table></td></tr></table>",
    );
    assert_eq!(
        text(&tables_in(&w.blocks)[0].rows[1][0].inlines),
        "A / B; #e / 2#f"
    );
}

#[test]
fn nested_data_table_rows_keep_slots_held_by_spans() {
    // A slot held by a rowspan from above, or by the further columns of a colspan, stays an
    // empty slot: the spanning cell's text is not repeated, and later values keep their
    // column.
    let flat = |inner: &str| {
        let w = walked(&format!(
            "<table><tr><th>K</th></tr><tr><td><table>{inner}</table></td></tr></table>"
        ));
        text(&tables_in(&w.blocks)[0].rows[1][0].inlines)
    };
    assert_eq!(
        flat(
            "<tr><th>A</th><th>B</th></tr><tr><td rowspan=2>r</td><td>1</td></tr><tr><td>2</td></tr>"
        ),
        "A / B; r / 1;  / 2"
    );
    assert_eq!(
        flat(
            "<tr><th>A</th><th>B</th><th>C</th></tr>\
             <tr><td colspan=2 rowspan=2>w</td><td>1</td></tr><tr><td>2</td></tr>\
             <tr><td>x</td><td colspan=2>y</td></tr><tr><td colspan=2>z</td></tr>"
        ),
        "A / B / C; w /  / 1;  /  / 2; x / y; z"
    );
}

#[test]
fn a_list_directly_in_a_cell_decides_the_same_below_the_depth_cap() {
    for (cell, layout) in [
        ("<p>p</p><ul><li>u</li></ul>", true),
        ("t<ul><li>u</li></ul>", true),
        ("<ul><li>u</li></ul>t", true),
        ("<ul><li>a</li><li>b</li></ul>", false),
        ("<ol><li>a</li></ol><ul><li>b</li></ul>", false),
        (
            "<blockquote><p>p</p><ul><li>u</li></ul></blockquote>",
            false,
        ),
    ] {
        let case = format!(
            "<table><tr><td>{cell}</td><td>b</td></tr><tr><td>c</td><td>d</td></tr></table>"
        );
        for levels in [10, 300] {
            let w = walked(&format!("<body>{}{case}", "<div>".repeat(levels)));
            assert_eq!(
                (tables_in(&w.blocks).is_empty(), w.facts.layout_tables),
                (layout, u32::from(layout)),
                "{levels}: {cell}"
            );
        }
    }
}

/// A data table inside a data table, `n` levels, around `k` runs of text.
fn nested_data(n: usize, k: usize) -> String {
    format!(
        "<body>{}{}{}",
        "<table><tr><th>h</th></tr><tr><td>x".repeat(n),
        "a<b>b</b>".repeat(k),
        "</td></tr></table>".repeat(n)
    )
}

#[test]
fn nested_data_tables_are_flattened_in_linear_work() {
    let w = walked(&nested_data(4, 2));
    assert_eq!(w.facts.nested_tables, 3);
    assert_eq!(
        text(&tables_in(&w.blocks)[0].rows[1][0].inlines),
        "x|h; x|h; x|h; xabab"
    );
    // Twice the levels and twice the text: about twice the work, not four times.
    if let (Some(s), Some(l)) = (steps(&nested_data(40, 1000)), steps(&nested_data(80, 2000))) {
        assert!(l <= s * 5 / 2, "{s} {l}");
    }
}

#[test]
fn a_stopped_walk_does_not_flatten_what_is_left() {
    let page = nested_data(60, 2000);
    let t = tree(&page);
    let h = hidden(&t, &[], &|_| false);
    let run = |limit: Option<u64>| {
        let mut n = 0u64;
        let before = work_steps();
        let w = walk(
            &t,
            &h,
            &ControlMap::default(),
            &WalkOptions::default(),
            &Caps::default(),
            &mut || {
                n += 1;
                limit.is_none_or(|l| n <= l)
            },
        );
        (w, n, work_steps().zip(before).map(|(a, b)| a - b))
    };
    let (full, ticks, _) = run(None);
    assert!(!full.facts.stopped);
    assert_eq!(full.facts.nested_tables, 59);
    // Stopped where the tables start to close (each level ends a cell, a row, a row group
    // and the table): every table still open is closed without being flattened, and its
    // text is kept.
    let (part, _, _) = run(Some(ticks - 4 * 60 + 4));
    assert!(part.facts.stopped);
    assert!(part.facts.nested_tables < 5, "{}", part.facts.nested_tables);
    assert!(format!("{:?}", part.blocks).contains("\"a\""));
}

#[test]
fn layout_rows_are_read_in_shown_order() {
    // The first tfoot is shown last (as CSS does); a later one stays in its place.
    let b = blocks(
        "<table role=presentation><tfoot><tr><td>F1</td></tr></tfoot><tbody><tr><td>B</td>\
         </tr></tbody><tfoot><tr><td>F2</td></tr></tfoot><tbody><tr><td>C</td></tr></tbody></table>",
    );
    assert_eq!(shape(&b), lines(&["P:B", "P:F2", "P:C", "P:F1"]));
}

#[test]
fn presentation_with_an_aria_name_or_description_keeps_the_table() {
    // ARIA: a global naming or describing attribute makes a browser ignore the role.
    for attr in ["aria-label=x", "aria-labelledby=x", "aria-describedby=x"] {
        let w = walked(&format!(
            "<p id=x>d</p><table role=presentation {attr}><tr><td>a</td><td>b</td></tr>\
             <tr><td>c</td><td>d</td></tr></table>"
        ));
        assert_eq!(tables_in(&w.blocks).len(), 1, "{attr}");
    }
}
